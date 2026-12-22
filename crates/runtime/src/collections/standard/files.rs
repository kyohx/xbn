use super::*;

use std::{
    fs::{self, File, OpenOptions},
    io::Read,
};

pub(in crate::collections) struct OpenFile {
    file: File,
    readable: bool,
}

impl OpenFile {
    pub(super) fn new(file: File, readable: bool) -> Self {
        Self { file, readable }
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
        FilesClose | FilesRead | FilesWrite => {
            let mut target = args.get_mut(0);
            let Object::File(file) = &mut *target else {
                unreachable!()
            };
            if op == FilesClose {
                file.take();
                return Ok(0);
            }
            let count = if op == FilesRead {
                u64::try_from(args.word(1)).map_err(|_| VALUE_ERROR)?
            } else {
                0
            };
            let file = file.as_mut().ok_or(FILE_ERROR)?;
            if op == FilesRead && file.readable {
                // Do not reserve a whole chunk for an unbounded request at EOF.
                // On allocation failure, grow with the bytes read as before.
                const PREALLOC_LIMIT: u64 = 8 * 1024;
                let mut data = Vec::new();
                if count <= PREALLOC_LIMIT {
                    let _ = data.try_reserve_exact(count as usize);
                }
                (&mut file.file)
                    .take(count)
                    .read_to_end(&mut data)
                    .map_err(file_error)?;
                if data.is_empty() {
                    data = Vec::new();
                } else if count <= PREALLOC_LIMIT
                    && data.capacity() >= 1024
                    && data.len() <= data.capacity() / 4
                {
                    // Release most of a preallocated chunk only for a short result.
                    data.shrink_to_fit();
                }
                Ok(bytes(data))
            } else if op == FilesWrite && !file.readable {
                file.file
                    .write_all(&args.bytes(1))
                    .map(|_| 0)
                    .map_err(file_error)
            } else {
                Err(FILE_ERROR)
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
