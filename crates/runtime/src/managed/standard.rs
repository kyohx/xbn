use super::*;

mod base64;
mod datetime;
mod files;
mod format;
mod http;
mod json;
pub(super) use json::{Json, JsonDrain};
mod net;
mod shared_socket;
mod tcp;
mod udp;
pub(super) use shared_socket::WeakSocket;
pub(super) use tcp::TcpConnection;
pub(super) use udp::UdpEndpoint;
mod socket_readiness;
mod listener;
pub(super) use listener::TcpListenerResource;
mod number;
pub(super) use number::display_float;
mod string;
mod system;
pub(super) use system::{thread_environment, install_thread_environment};
mod testing;
mod url_api;

pub(super) use files::{FileLines, OpenFile};
use xb_abi::standard::PublicType;

#[cfg(test)]
mod gc_resources_test;

use std::{
    cell::{Ref, RefMut},
    io::BufRead,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use xb_abi::{EOF_ERROR, FILE_ERROR, NETWORK_ERROR, PROCESS_ERROR, STDIN_BUSY_ERROR};

macro_rules! export {
    ($name:ident, $dispatch:path) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(
            operation: Word,
            args: *const Word,
            len: usize,
            result: *mut Word,
            _pending: *mut Word,
        ) -> i32 {
            let Some(operation) = Operation::from_word(operation) else {
                return VALUE_ERROR;
            };
            let args = Arguments(unsafe { std::slice::from_raw_parts(args, len) });
            match $dispatch(operation, args) {
                Ok(value) => {
                    unsafe { result.write(value) };
                    0
                }
                Err(status) => status,
            }
        }
    };
}

export!(xb_base64_op, base64::dispatch);
export!(xb_url_op, url_api::dispatch);
export!(xb_gc_op, garbage_collection);
export!(xb_path_op, path);
export!(xb_files_op, files::dispatch);
export!(xb_env_op, system::environment);
export!(xb_system_op, system::dispatch);
export!(xb_system_sleep, system::sleep);
export!(xb_net_op, net::dispatch);
export!(xb_tcp_op, tcp::dispatch);
export!(xb_tcp_accept_timeout, listener::dispatch);
export!(xb_console_op, console);
export!(xb_numeric_op, number::dispatch);
export!(xb_math_op, number::math);
export!(xb_random_op, number::random);
export!(xb_regex_op, regex);
export!(xb_string_op, string::dispatch);
export!(xb_json_op, json::dispatch);
export!(xb_datetime_op, datetime::dispatch);
export!(xb_http_op, http::dispatch);
export!(xb_format_op, format::dispatch);
export!(xb_test_op, testing::failure);

fn garbage_collection(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    if !args.0.is_empty() {
        return Err(VALUE_ERROR);
    }
    match op {
        Operation::GcCollect => super::gc::collect(),
        Operation::GcPending => Ok(Word::from(super::gc::pending())),
        _ => Err(VALUE_ERROR),
    }
}

fn regex(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let pattern = args.get(0);
    let compiled;
    let regex = match &*pattern {
        Object::Text(text) => {
            compiled = regex::Regex::new(text.as_str()).map_err(|_| VALUE_ERROR)?;
            if op == Operation::RegexCompile {
                return Ok(object(Object::Regex(compiled)));
            }
            &compiled
        }
        Object::Regex(regex) => regex,
        _ => return Err(VALUE_ERROR),
    };
    let input = args.text(1);
    if op == Operation::RegexIsMatch {
        Ok(Word::from(regex.is_match(&input)))
    } else if op == Operation::RegexFind {
        Ok(optional(
            regex
                .find(&input)
                .map(|found| managed(Object::Text(found.as_str().into()))),
        ))
    } else {
        regex_many(op, regex, &input, args)
    }
}

// Iterators and output buffers add large stack slots. Keep their work out of
// the existing single-match entry's frame and preserve its first branch.
#[inline(never)]
fn regex_many(
    op: Operation,
    regex: &regex::Regex,
    input: &str,
    args: Arguments<'_>,
) -> Result<Word, i32> {
    Ok(match op {
        Operation::RegexFindAll => text_array(regex.find_iter(input).map(|m| m.as_str())),
        Operation::RegexSplit => text_array(regex.split(input)),
        Operation::RegexReplace => {
            let replacement = args.text(2);
            let mut result = String::new();
            let mut end = 0;
            for m in regex.find_iter(input) {
                string::append(&mut result, &input[end..m.start()], &replacement)?;
                end = m.end();
            }
            string::append(&mut result, &input[end..], "")?;
            text(result)
        }
        _ => return Err(VALUE_ERROR),
    })
}

#[derive(Clone, Copy)]
struct Arguments<'a>(&'a [Word]);

impl Arguments<'_> {
    fn word(&self, index: usize) -> Word {
        self.0[index]
    }

    fn get(&self, index: usize) -> Ref<'_, Object> {
        // The generated code guarantees a live handle of the declared type.
        unsafe { object_at(&self.0[index]) }.borrow()
    }

    fn get_mut(&self, index: usize) -> RefMut<'_, Object> {
        unsafe { object_at(&self.0[index]) }.borrow_mut()
    }

    fn text(&self, index: usize) -> Ref<'_, str> {
        Ref::map(self.get(index), |value| match value {
            Object::Text(text) => text.as_str(),
            _ => unreachable!("standard ABI requires a string"),
        })
    }

    fn bytes(&self, index: usize) -> Ref<'_, [u8]> {
        Ref::map(self.get(index), |value| match value {
            Object::Bytes(bytes) => bytes.as_slice(),
            _ => unreachable!("standard ABI requires bytes"),
        })
    }
}

fn text(value: impl Into<String>) -> Word {
    let value: String = value.into();
    object(Object::Text(value.into()))
}

fn bytes(value: Vec<u8>) -> Word {
    object(Object::Bytes(value))
}

fn managed(value: Object) -> Value {
    Value::Ref(Handle::new(value))
}

fn optional(value: Option<Value>) -> Word {
    value.map_or(0, |value| object(Object::Optional(value)))
}

fn text_array<'a>(parts: impl Iterator<Item = &'a str>) -> Word {
    let elements: Vec<_> = parts
        .map(|part| managed(Object::Text(part.into())))
        .collect();
    let len = elements.len();
    Array::from_elements(
        elements,
        vec![len],
        StorageKind::Reference.element().as_leaf(),
    )
}

fn strings(values: Vec<String>) -> Word {
    let len = values.len();
    let values = values
        .into_iter()
        .map(|value| managed(Object::Text(value.into())));
    Array::from_elements(
        values.collect(),
        vec![len],
        StorageKind::Reference.element().as_leaf(),
    )
}

fn record(ty: PublicType, fields: Vec<Value>) -> Word {
    debug_assert_eq!(fields.len(), ty.fields().len());
    Handle::new_classified(Object::Record(fields), !ty.gc_leaf()).into_word()
}

fn path(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let first = args.text(0);
    let path = Path::new(&*first);
    Ok(match op {
        Operation::PathJoin => text(path.join(&*args.text(1)).to_str().ok_or(VALUE_ERROR)?),
        Operation::PathBasename => text(
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(""),
        ),
        Operation::PathDirname => {
            let parent = path.parent().unwrap_or(if path.has_root() {
                path
            } else {
                Path::new(".")
            });
            text(
                parent
                    .to_str()
                    .filter(|part| !part.is_empty())
                    .unwrap_or("."),
            )
        }
        Operation::PathExtension => optional(
            path.extension()
                .and_then(|ext| ext.to_str())
                .filter(|ext| !ext.is_empty())
                .map(|ext| managed(Object::Text(ext.into()))),
        ),
        Operation::PathIsAbsolute => Word::from(path.is_absolute()),
        _ => return Err(VALUE_ERROR),
    })
}

// Standard input is process-wide. Do not wait on std::io's blocking lock
// when another XBN call already owns the next line. The reservation also
// covers the prompt, so unsuccessful acquisition has no visible side effect.
static STDIN_READING: AtomicBool = AtomicBool::new(false);

struct StdinReservation<'a>(&'a AtomicBool);

impl<'a> StdinReservation<'a> {
    fn acquire(reading: &'a AtomicBool) -> Result<Self, i32> {
        reading
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map(|_| Self(reading))
            .map_err(|_| STDIN_BUSY_ERROR)
    }
}

impl Drop for StdinReservation<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn console(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let _reservation = StdinReservation::acquire(&STDIN_READING)?;
    if !args.0.is_empty() {
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(args.text(0).as_bytes())
            .and_then(|_| stdout.flush())
            .map_err(|_| FILE_ERROR)?;
    }
    let mut line = Vec::new();
    if io::stdin()
        .lock()
        .read_until(b'\n', &mut line)
        .map_err(|_| FILE_ERROR)?
        == 0
    {
        return if op == Operation::Input {
            Err(EOF_ERROR)
        } else {
            Ok(0)
        };
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    let line = String::from_utf8(line).map_err(|_| VALUE_ERROR)?;
    Ok(if op == Operation::Input {
        text(line)
    } else {
        optional(Some(managed(Object::Text(line.into()))))
    })
}

#[cfg(test)]
mod console_reservation_tests {
    use super::*;

    #[test]
    fn competing_input_does_not_wait_and_reservation_releases_on_error() {
        let reading = AtomicBool::new(false);
        let owner = StdinReservation::acquire(&reading).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(matches!(
                    StdinReservation::acquire(&reading),
                    Err(STDIN_BUSY_ERROR)
                ));
            });
        });
        drop(owner);
        fn read_fails(reading: &AtomicBool, error: i32) -> Result<(), i32> {
            let _reservation = StdinReservation::acquire(reading)?;
            Err(error)
        }
        for error in [FILE_ERROR, EOF_ERROR, VALUE_ERROR] {
            assert_eq!(read_fails(&reading, error), Err(error));
            assert!(!reading.load(Ordering::Relaxed));
        }
        assert!(StdinReservation::acquire(&reading).is_ok());
    }
}
