//! Generated wrappers use this typed adapter; user callbacks never receive
//! serialized values, raw words or pointers.
use super::{Error, PendingRecord};
use std::ffi::c_void;
use xb_abi::library::copy::{self as wire, Reader, Writer};

/// Owned, rectangular array. Elements use XBN's row-major order.
pub struct Array<T, const N: usize> {
    pub shape: [usize; N],
    pub elements: Vec<T>,
}

fn failure(status: i32) -> Error {
    Error::value(match status {
        wire::CYCLE => "cyclic reference cannot be copied through Rust SDK",
        wire::LIMIT => "Rust SDK value copy exceeds its size or depth limit",
        _ => "invalid Rust SDK value copy (type, shape or duplicate dictionary key)",
    })
}

type Receive = unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i32;
type Materialize = unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut i64) -> i32;

unsafe extern "C" fn receive(ctx: *mut c_void, ptr: *const u8, len: usize) -> i32 {
    // No user code or infallible growing allocation in this callback; it is
    // called synchronously with a borrowed runtime-owned byte sequence.
    if ctx.is_null() || len > wire::MAX_COPY_BYTES || (ptr.is_null() && len != 0) {
        return wire::INVALID;
    }
    let target = unsafe { &mut *ctx.cast::<Option<Vec<u8>>>() };
    if target.is_some() {
        return wire::INVALID;
    }
    let mut owned = Vec::new();
    if owned.try_reserve_exact(len).is_err() {
        return wire::LIMIT;
    }
    if len != 0 {
        owned.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    }
    *target = Some(owned);
    wire::OK
}

/// # Safety
/// word is the compiler's live value for schema, and read is the matching
/// runtime service. Any views are copied before decoding/user code executes.
pub unsafe fn copy_argument<T>(
    word: i64,
    schema: &[u8],
    read: unsafe extern "C" fn(i64, *const u8, usize, Receive, *mut c_void) -> i32,
    decode: impl FnOnce(&mut Decoder<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut packet: Option<Vec<u8>> = None;
    let status = unsafe {
        read(
            word,
            schema.as_ptr(),
            schema.len(),
            receive,
            (&mut packet as *mut Option<Vec<u8>>).cast(),
        )
    };
    if status != wire::OK {
        return Err(failure(status));
    }
    let packet = packet.ok_or_else(|| failure(wire::INVALID))?;
    let mut decoder = Decoder {
        wire: Reader::new(&packet),
        remaining: wire::MAX_COPY_NODES,
        depth: 0,
    };
    let result = decode(&mut decoder)?;
    if decoder.wire.remaining() != 0 {
        return Err(failure(wire::INVALID));
    }
    Ok(result)
}

/// # Safety
/// schema matches the runtime's result type. materialize and discard are
/// matching runtime services, and the result is a managed reference or null.
pub unsafe fn copy_result(
    schema: &[u8],
    materialize: Materialize,
    discard: unsafe extern "C" fn(i64),
    encode: impl FnOnce(&mut Encoder) -> Result<(), Error>,
) -> Result<PendingRecord, Error> {
    let mut encoder = Encoder {
        wire: Writer::default(),
        remaining: wire::MAX_COPY_NODES,
        depth: 0,
    };
    encode(&mut encoder)?;
    let mut word = 0;
    let data = encoder.wire.as_bytes();
    let status = unsafe {
        materialize(
            schema.as_ptr(),
            schema.len(),
            data.as_ptr(),
            data.len(),
            &mut word,
        )
    };
    if status != wire::OK {
        return Err(failure(status));
    }
    Ok(PendingRecord {
        word,
        discard,
        _thread: std::marker::PhantomData,
    })
}

pub struct Decoder<'a> {
    wire: Reader<'a>,
    remaining: usize,
    depth: usize,
}

impl Decoder<'_> {
    fn node<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        if self.remaining == 0 || self.depth >= wire::MAX_DEPTH {
            return Err(failure(wire::LIMIT));
        }
        self.remaining -= 1;
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    pub fn int(&mut self) -> Result<i64, Error> {
        self.node(|d| Ok(d.wire.word().map_err(failure)? as i64))
    }
    pub fn float(&mut self) -> Result<f64, Error> {
        self.node(|d| Ok(f64::from_bits(d.wire.word().map_err(failure)?)))
    }
    pub fn boolean(&mut self) -> Result<bool, Error> {
        self.node(|d| super::boolean(d.wire.word().map_err(failure)? as i64))
    }
    pub fn byte(&mut self) -> Result<u8, Error> {
        self.node(|d| super::byte(d.wire.word().map_err(failure)? as i64))
    }
    pub fn bytes(&mut self) -> Result<Vec<u8>, Error> {
        self.node(|d| {
            let data = d.wire.buffer().map_err(failure)?;
            let mut owned = Vec::new();
            owned
                .try_reserve_exact(data.len())
                .map_err(|_| failure(wire::LIMIT))?;
            owned.extend_from_slice(data);
            Ok(owned)
        })
    }
    pub fn text(&mut self) -> Result<String, Error> {
        String::from_utf8(self.bytes()?).map_err(|_| failure(wire::INVALID))
    }
    pub fn optional<T>(
        &mut self,
        decode: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        self.node(|d| match d.wire.flag().map_err(failure)? {
            0 => Ok(None),
            1 => decode(d).map(Some),
            _ => Err(failure(wire::INVALID)),
        })
    }
    fn elements<T>(
        &mut self,
        count: usize,
        mut decode: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        if count > self.remaining {
            return Err(failure(wire::LIMIT));
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| failure(wire::LIMIT))?;
        for _ in 0..count {
            values.push(decode(self)?);
        }
        Ok(values)
    }
    pub fn array<T>(
        &mut self,
        f: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        self.node(|d| {
            let len = d.wire.len().map_err(failure)?;
            d.elements(len, f)
        })
    }
    pub fn matrix<T, const N: usize>(
        &mut self,
        f: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Array<T, N>, Error> {
        self.node(|d| {
            let mut shape = [0; N];
            for dim in &mut shape {
                *dim = d.wire.len().map_err(failure)?;
            }
            let count = wire::element_count(&shape).map_err(failure)?;
            Ok(Array {
                shape,
                elements: d.elements(count, f)?,
            })
        })
    }
    pub fn dict<K, V>(
        &mut self,
        mut key: impl FnMut(&mut Self) -> Result<K, Error>,
        mut value: impl FnMut(&mut Self) -> Result<V, Error>,
    ) -> Result<Vec<(K, V)>, Error> {
        self.node(|d| {
            let count = d.wire.len().map_err(failure)?;
            if count > d.remaining / 2 {
                return Err(failure(wire::LIMIT));
            }
            d.elements(count, |d| Ok((key(d)?, value(d)?)))
        })
    }
    pub fn record<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        self.node(f)
    }
}

pub struct Encoder {
    wire: Writer,
    remaining: usize,
    depth: usize,
}

impl Encoder {
    fn node(&mut self, f: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        if self.remaining == 0 || self.depth >= wire::MAX_DEPTH {
            return Err(failure(wire::LIMIT));
        }
        self.remaining -= 1;
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }
    pub fn int(&mut self, v: &i64) -> Result<(), Error> {
        self.node(|e| e.wire.word(*v as u64).map_err(failure))
    }
    pub fn float(&mut self, v: &f64) -> Result<(), Error> {
        self.node(|e| e.wire.word(v.to_bits()).map_err(failure))
    }
    pub fn boolean(&mut self, v: &bool) -> Result<(), Error> {
        self.node(|e| e.wire.word(u64::from(*v)).map_err(failure))
    }
    pub fn byte(&mut self, v: &u8) -> Result<(), Error> {
        self.node(|e| e.wire.word(u64::from(*v)).map_err(failure))
    }
    pub fn bytes(&mut self, v: &[u8]) -> Result<(), Error> {
        self.node(|e| e.wire.buffer(v).map_err(failure))
    }
    pub fn text(&mut self, v: &str) -> Result<(), Error> {
        self.bytes(v.as_bytes())
    }
    pub fn optional<T>(
        &mut self,
        v: &Option<T>,
        f: impl FnOnce(&mut Self, &T) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.node(|e| {
            e.wire.flag(u8::from(v.is_some())).map_err(failure)?;
            if let Some(v) = v {
                f(e, v)?;
            }
            Ok(())
        })
    }
    fn elements<T>(
        &mut self,
        v: &[T],
        mut f: impl FnMut(&mut Self, &T) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if v.len() > self.remaining {
            return Err(failure(wire::LIMIT));
        }
        for v in v {
            f(self, v)?;
        }
        Ok(())
    }
    pub fn array<T>(
        &mut self,
        v: &[T],
        f: impl FnMut(&mut Self, &T) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.node(|e| {
            e.wire.len(v.len()).map_err(failure)?;
            e.elements(v, f)
        })
    }
    pub fn matrix<T, const N: usize>(
        &mut self,
        v: &Array<T, N>,
        f: impl FnMut(&mut Self, &T) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.node(|e| {
            if wire::element_count(&v.shape).map_err(failure)? != v.elements.len() {
                return Err(failure(wire::INVALID));
            }
            for dim in v.shape {
                e.wire.len(dim).map_err(failure)?;
            }
            e.elements(&v.elements, f)
        })
    }
    pub fn dict<K, V>(
        &mut self,
        v: &[(K, V)],
        mut key: impl FnMut(&mut Self, &K) -> Result<(), Error>,
        mut value: impl FnMut(&mut Self, &V) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.node(|e| {
            if v.len() > e.remaining / 2 {
                return Err(failure(wire::LIMIT));
            }
            e.wire.len(v.len()).map_err(failure)?;
            for (k, v) in v {
                key(e, k)?;
                value(e, v)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_shape_validation() {
        let mut e = Encoder {
            wire: Writer::default(),
            remaining: 2,
            depth: 0,
        };
        assert!(e.array(&[1, 2], Encoder::int).is_err());
        let mut e = Encoder {
            wire: Writer::default(),
            remaining: 10,
            depth: 0,
        };
        assert!(
            e.matrix(
                &Array {
                    shape: [2, 2],
                    elements: vec![1, 2]
                },
                Encoder::int
            )
            .is_err()
        );
        let enormous = u64::MAX.to_le_bytes();
        let mut d = Decoder {
            wire: Reader::new(&enormous),
            remaining: 10,
            depth: 0,
        };
        assert!(d.array(Decoder::int).is_err());
    }
}
