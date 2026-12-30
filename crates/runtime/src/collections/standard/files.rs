use super::*;

use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, Read},
};

mod operations;

pub(in crate::collections) enum OpenFile {
    Reader(File),
    Buffered(Box<BufReader<File>>),
    Writer(File),
}

impl OpenFile {
    pub(super) fn new(file: File, readable: bool) -> Self {
        if readable {
            Self::Reader(file)
        } else {
            Self::Writer(file)
        }
    }
}

// Keep ordinary binary handles unbuffered until their first line read.
fn buffered(file: &mut Option<OpenFile>) -> Result<&mut BufReader<File>, i32> {
    if matches!(file, Some(OpenFile::Reader(_))) {
        let Some(OpenFile::Reader(raw)) = file.take() else {
            unreachable!()
        };
        *file = Some(OpenFile::Buffered(Box::new(BufReader::new(raw))));
    }
    match file {
        Some(OpenFile::Buffered(reader)) => Ok(reader),
        _ => Err(FILE_ERROR),
    }
}

fn next_line(reader: &mut impl BufRead) -> Result<Option<String>, i32> {
    let mut line = Vec::new();
    if reader
        .read_until(b'\n', &mut line)
        .map_err(|_| FILE_ERROR)?
        == 0
    {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    String::from_utf8(line).map(Some).map_err(|_| VALUE_ERROR)
}

// No XBN handles are retained. Dropping any state releases its path or file.
pub(in crate::collections) enum FileLines {
    Fresh(String),
    Started(String),
    Reading(BufReader<File>),
    Closed,
}

impl FileLines {
    pub(in crate::collections) fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    pub(in crate::collections) fn operation(&mut self, op: Option<Operation>) -> (i32, Word) {
        use Operation::*;
        match op {
            Some(StreamBegin) => match self {
                Self::Fresh(path) => {
                    *self = Self::Started(std::mem::take(path));
                    (0, 0)
                }
                Self::Closed => (0, 0),
                _ => (xb_abi::STREAM_ACTIVE, 0),
            },
            Some(StreamClose) => {
                *self = Self::Closed;
                (0, 0)
            }
            Some(StreamPoll | StreamNext) => {
                if let Self::Started(path) = self {
                    match File::open(path) {
                        Ok(file) => *self = Self::Reading(BufReader::new(file)),
                        Err(_) => {
                            *self = Self::Closed;
                            return (FILE_ERROR, 0);
                        }
                    }
                }
                let Self::Reading(reader) = self else {
                    return (0, 0);
                };
                match next_line(reader) {
                    Ok(Some(line)) if op == Some(StreamPoll) => {
                        (xb_abi::STREAM_YIELDED, text(line))
                    }
                    Ok(Some(line)) => (0, optional(Some(managed(Object::Text(line.into()))))),
                    Ok(None) => {
                        *self = Self::Closed;
                        (0, 0)
                    }
                    Err(e) => {
                        *self = Self::Closed;
                        (e, 0)
                    }
                }
            }
            _ => (VALUE_ERROR, 0),
        }
    }
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    let file_error = |_| FILE_ERROR;
    match op {
        FilesReadText => {
            let data = fs::read(&*args.text(0)).map_err(file_error)?;
            Ok(text(String::from_utf8(data).map_err(|_| VALUE_ERROR)?))
        }
        FilesWriteText => fs::write(&*args.text(0), args.text(1).as_bytes())
            .map(|_| 0)
            .map_err(file_error),
        FilesReadBytes => fs::read(&*args.text(0)).map(bytes).map_err(file_error),
        FilesWriteBytes => fs::write(&*args.text(0), &*args.bytes(1))
            .map(|_| 0)
            .map_err(file_error),
        FilesOpen => {
            let mut options = OpenOptions::new();
            let mode = args.text(1);
            match &*mode {
                "rb" => options.read(true),
                "wb" => options.write(true).create(true).truncate(true),
                "ab" => options.append(true).create(true),
                _ => return Err(VALUE_ERROR),
            };
            let file = options.open(&*args.text(0)).map_err(file_error)?;
            Ok(object(Object::File(Some(OpenFile::new(
                file,
                &*mode == "rb",
            )))))
        }
        FilesLines => Ok(object(Object::FileLines(Box::new(FileLines::Fresh(
            args.text(0).to_string(),
        ))))),
        FilesSize => operations::size(Path::new(&*args.text(0))).map_err(file_error),
        FilesCopy | FilesRename => {
            let src = args.text(0);
            let dst = args.text(1);
            let act = if op == FilesCopy {
                operations::copy
            } else {
                operations::rename
            };
            act(Path::new(&*src), Path::new(&*dst))
                .map(|()| 0)
                .map_err(file_error)
        }
        FilesRemove => operations::remove(Path::new(&*args.text(0)))
            .map(|()| 0)
            .map_err(file_error),
        FilesReadLine | FilesClose | FilesRead | FilesWrite => {
            let mut target = args.get_mut(0);
            let Object::File(file) = &mut *target else {
                unreachable!()
            };
            if op == FilesClose {
                file.take();
                return Ok(0);
            }
            if op == FilesReadLine {
                return next_line(buffered(file)?)
                    .map(|line| optional(line.map(|s| managed(Object::Text(s.into())))));
            }
            let count = if op == FilesRead {
                u64::try_from(args.word(1)).map_err(|_| VALUE_ERROR)?
            } else {
                0
            };
            let file = file.as_mut().ok_or(FILE_ERROR)?;
            match (op, file) {
                (FilesRead, OpenFile::Reader(raw)) => read_bytes(raw, count),
                (FilesRead, OpenFile::Buffered(reader)) => read_bytes(reader, count),
                (FilesWrite, OpenFile::Writer(raw)) => raw
                    .write_all(&args.bytes(1))
                    .map(|()| 0)
                    .map_err(file_error),
                _ => Err(FILE_ERROR),
            }
        }
        FilesExists | FilesIsDir => match fs::metadata(&*args.text(0)) {
            Ok(info) => Ok(Word::from(op == FilesExists || info.is_dir())),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(0)
            }
            Err(_) => Err(FILE_ERROR),
        },
        FilesListDir => {
            let mut entries = fs::read_dir(&*args.text(0))
                .map_err(file_error)?
                .map(|entry| {
                    entry
                        .map_err(file_error)?
                        .file_name()
                        .into_string()
                        .map_err(|_| VALUE_ERROR)
                })
                .collect::<Result<Vec<_>, _>>()?;
            entries.sort_unstable();
            Ok(strings(entries))
        }
        FilesCreateDir => fs::create_dir(&*args.text(0))
            .map(|_| 0)
            .map_err(file_error),
        _ => Err(VALUE_ERROR),
    }
}

fn read_bytes(reader: &mut impl Read, count: u64) -> Result<Word, i32> {
    // Keep the existing binary-read allocation policy, including cheap EOF.
    const PREALLOC_LIMIT: u64 = 8 * 1024;
    let mut data = Vec::new();
    if count <= PREALLOC_LIMIT {
        let _ = data.try_reserve_exact(count as usize);
    }
    reader
        .take(count)
        .read_to_end(&mut data)
        .map_err(|_| FILE_ERROR)?;
    if data.is_empty() {
        data = Vec::new();
    } else if count <= PREALLOC_LIMIT
        && data.capacity() >= 1024
        && data.len() <= data.capacity() / 4
    {
        data.shrink_to_fit();
    }
    Ok(bytes(data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;

    // Observe the descriptor, not just is_closed(): a separate open of the same
    // file cannot acquire the lock while the stream still owns its reader.
    #[test]
    fn lines_releases_reader_and_bounds_read_ahead() {
        for case in ["eof", "break", "error", "drop"] {
            let path =
                std::env::temp_dir().join(format!("xbn-lines-{}-{case}", std::process::id()));
            let mut probe = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            probe
                .write_all(if case == "error" {
                    b"ok\n\xff"
                } else {
                    b"ok\n"
                })
                .unwrap();
            if case == "break" {
                probe.set_len(64 << 20).unwrap();
            }
            let mut lines = FileLines::Fresh(path.to_str().unwrap().to_owned());
            assert_eq!(lines.operation(Some(Operation::StreamBegin)), (0, 0));
            let (rc, val) = lines.operation(Some(Operation::StreamPoll));
            assert_eq!(rc, xb_abi::STREAM_YIELDED);
            // StreamPoll transferred one owned string handle to this caller.
            unsafe { ownership::release(val) };
            let FileLines::Reading(reader) = &mut lines else {
                panic!("reader missing")
            };
            assert!(reader.get_mut().stream_position().unwrap() <= reader.capacity() as u64);
            reader.get_ref().lock_shared().unwrap();
            assert!(matches!(
                probe.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            match case {
                "eof" => assert_eq!(lines.operation(Some(Operation::StreamPoll)), (0, 0)),
                "error" => assert_eq!(
                    lines.operation(Some(Operation::StreamPoll)),
                    (VALUE_ERROR, 0)
                ),
                "break" => assert_eq!(lines.operation(Some(Operation::StreamClose)), (0, 0)),
                _ => drop(lines),
            }
            probe.try_lock().unwrap();
            drop(probe);
            fs::remove_file(path).unwrap();
        }
    }
}
