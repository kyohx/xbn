use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::{check_source_extension, render};

pub fn file(input: &Path) -> Result<(), String> {
    check_source_extension(input)?;
    let read_error = |error| format!("{}: 入力を読み込めません: {error}", input.display());
    // Resolve symlinks so replacement updates the target and leaves the link intact.
    let path = input.canonicalize().map_err(read_error)?;
    let metadata = fs::metadata(&path).map_err(read_error)?;
    if !metadata.is_file() {
        return Err(format!(
            "{}: 通常のファイルを指定してください",
            input.display()
        ));
    }
    let source = crate::source::read(&path)?;
    let formatted =
        xb_syntax::format_source(&source).map_err(|error| render(input, &source, &error))?;
    if formatted != source {
        replace(&path, &source, &formatted, metadata.permissions())
            .map_err(|error| format!("{}: 整形結果を書き込めません: {error}", input.display()))?;
    }
    Ok(())
}

fn replace(
    path: &Path,
    source: &str,
    formatted: &str,
    permissions: fs::Permissions,
) -> io::Result<()> {
    let directory = path
        .parent()
        .expect("canonical file has a parent directory");
    let (temporary, mut file) = temporary_file(directory)?;
    let result = (|| {
        file.write_all(formatted.as_bytes())?;
        file.set_permissions(permissions)?;
        drop(file);
        if !matches_source(File::open(path)?, source)? {
            return Err(io::Error::other("整形中に入力ファイルが変更されました"));
        }
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

// Compare the original bytes, allowing one extra byte to detect growth.
// Keep rereads bounded even if another writer enlarges the file.
fn matches_source(reader: impl Read, source: &str) -> io::Result<bool> {
    let mut current = Vec::new();
    reader
        .take(source.len() as u64 + 1)
        .read_to_end(&mut current)?;
    Ok(current == source.as_bytes())
}

fn temporary_file(directory: &Path) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut attempt = 0;
    loop {
        let path = directory.join(format!(".xbn-fmt-{}-{attempt}.tmp", std::process::id()));
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::TemporaryDirectory;
    use xb_syntax::limits::MAX_SOURCE_BYTES;

    const SOURCE: &str = "func main()\nprint(1)\nendfunc\n";
    const FORMATTED: &str = "func main()\n    print(1)\nendfunc\n";
    const CONFLICT: &str = "整形中に入力ファイルが変更されました";

    fn changed_file_error(source: &str, current: &[u8]) -> io::Error {
        let directory = TemporaryDirectory::new(&std::env::temp_dir()).unwrap();
        let path = directory.path().join("source.xbn");
        fs::write(&path, current).unwrap();
        let permissions = fs::metadata(&path).unwrap().permissions();
        // The snapshot was read before another writer supplied `current`.
        let formatted = xb_syntax::format_source(source).unwrap();
        let error = replace(&path, source, &formatted, permissions).unwrap_err();
        assert_eq!(
            fs::read(&path).unwrap(),
            current,
            "concurrent edits must survive"
        );
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            1,
            "temporary output must be removed on failure"
        );
        error
    }

    #[test]
    fn replace_reports_conflict_when_the_input_grows_above_the_limit() {
        let mut current = SOURCE.as_bytes().to_vec();
        current.extend(std::iter::repeat_n(b'x', MAX_SOURCE_BYTES * 4));
        let error = changed_file_error(SOURCE, &current);
        assert_eq!(error.to_string(), CONFLICT);
    }

    #[test]
    fn replace_detects_one_appended_byte_after_a_limit_sized_snapshot() {
        let source = format!("  '{}", "x".repeat(MAX_SOURCE_BYTES - 3));
        assert_eq!(source.len(), MAX_SOURCE_BYTES);
        let mut current = source.as_bytes().to_vec();
        current.push(b'x');
        assert_eq!(changed_file_error(&source, &current).to_string(), CONFLICT);
    }

    #[test]
    fn comparison_reads_at_most_the_snapshot_length_plus_one() {
        struct Stream(usize);
        impl Read for Stream {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer.fill(b'x');
                self.0 += buffer.len();
                Ok(buffer.len())
            }
        }
        for length in [0, 10, MAX_SOURCE_BYTES] {
            let source = "x".repeat(length);
            let mut stream = Stream(0);
            assert!(!matches_source(&mut stream, &source).unwrap());
            assert_eq!(stream.0, length + 1);
        }
    }

    #[test]
    fn replace_reports_conflict_for_invalid_utf8_edits() {
        let mut current = SOURCE.as_bytes().to_vec();
        current[0] = 0xff;
        let error = changed_file_error(SOURCE, &current);
        assert_eq!(error.to_string(), CONFLICT);
    }

    #[test]
    fn replace_reports_other_byte_changes_as_conflicts() {
        for current in [
            b"".as_slice(),
            b"changed",
            &SOURCE.as_bytes()[..SOURCE.len() - 1],
            format!("{SOURCE}x").as_bytes(),
        ] {
            assert_eq!(changed_file_error(SOURCE, current).to_string(), CONFLICT);
        }
    }

    #[test]
    fn replace_accepts_an_identical_snapshot() {
        let directory = TemporaryDirectory::new(&std::env::temp_dir()).unwrap();
        let path = directory.path().join("source.xbn");
        fs::write(&path, SOURCE).unwrap();
        let permissions = fs::metadata(&path).unwrap().permissions();
        replace(&path, SOURCE, FORMATTED, permissions).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), FORMATTED);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn replace_preserves_io_errors_and_cleans_temporary_output() {
        let directory = TemporaryDirectory::new(&std::env::temp_dir()).unwrap();
        let path = directory.path().join("source.xbn");
        fs::write(&path, SOURCE).unwrap();
        let permissions = fs::metadata(&path).unwrap().permissions();
        fs::remove_file(&path).unwrap();
        let error = replace(&path, SOURCE, FORMATTED, permissions).unwrap_err();
        assert!(!path.exists());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
