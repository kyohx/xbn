use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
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
        if crate::source::read(path).map_err(io::Error::other)? != source {
            return Err(io::Error::other("整形中に入力ファイルが変更されました"));
        }
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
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
