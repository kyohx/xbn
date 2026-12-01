use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use xb_syntax::Span;
use xb_syntax::limits::{Limit, MAX_SOURCE_BYTES};

use crate::render;

pub(crate) fn read(path: &Path) -> Result<String, String> {
    let file = File::open(path)
        .map_err(|error| format!("{}: 入力を読み込めません: {error}", path.display()))?;
    read_from(file, path)
}

fn read_from(reader: impl Read, path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_SOURCE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{}: 入力を読み込めません: {error}", path.display()))?;
    if bytes.len() > MAX_SOURCE_BYTES {
        // A partial UTF-8 character at the read boundary is not a decoding error.
        let prefix = match std::str::from_utf8(&bytes[..MAX_SOURCE_BYTES]) {
            Ok(prefix) => prefix,
            Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap(),
        };
        let span = Span {
            start: prefix.len(),
            end: prefix.len(),
        };
        return Err(render(path, prefix, &Limit::SourceBytes.diagnostic(span)));
    }
    String::from_utf8(bytes).map_err(|error| {
        let error = io::Error::new(io::ErrorKind::InvalidData, error);
        format!("{}: 入力を読み込めません: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_only_the_limit_plus_one_even_for_an_unbounded_stream() {
        struct Stream(usize);
        impl Read for Stream {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer.fill(b' ');
                self.0 += buffer.len();
                Ok(buffer.len())
            }
        }
        let mut stream = Stream(0);
        let error = read_from(&mut stream, Path::new("large.xbn")).unwrap_err();
        assert_eq!(stream.0, MAX_SOURCE_BYTES + 1);
        assert!(error.contains("1 MiB"));
        assert!(!error.contains('^'));
    }
}
