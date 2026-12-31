//! Versioned services for Rust-native library wrappers. Only C scalars and
//! opaque, runtime-owned words cross the boundary; never transfer an allocator.
use super::{Handle, Object, Value, Word, exceptions, object, object_at};
use xb_abi::{EXCEPTION_SIGNAL, ExceptionKind};

mod copy;
mod view;
mod native;
mod stream;
pub(super) use native::OpaqueNative;
pub(super) use stream::{NativeStream, native_stream_operation};

/// # Safety
/// `value` is a borrowed live word or zero. Output pointers are disjoint and
/// writable. The SDK must copy the view while the caller keeps the word alive
/// and before calling user code or re-entering XBN.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_read_bytes(
    value: Word,
    kind: u32,
    ptr: *mut *const u8,
    len: *mut usize,
) -> i32 {
    if value == 0 {
        return 1;
    }
    let data = unsafe { object_at(&value) }.borrow();
    let bytes = match (kind, &*data) {
        (0, Object::Text(text)) => text.as_bytes(),
        (1, Object::Bytes(bytes)) => bytes,
        _ => return 1,
    };
    unsafe {
        ptr.write(bytes.as_ptr());
        len.write(bytes.len());
    }
    0
}

/// # Safety
/// Nonempty input is readable for `len` bytes. Returns one owned reference
/// or zero for an unknown kind or malformed UTF-8. A null, empty view is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_new_bytes(ptr: *const u8, len: usize, kind: u32) -> Word {
    let bytes = if len == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    match kind {
        0 => std::str::from_utf8(bytes).map_or(0, |s| object(Object::Text(s.into()))),
        1 => object(Object::Bytes(bytes.to_vec())),
        _ => 0,
    }
}

/// # Safety
/// `ptr` describes `len` readable C descriptors. Pointers of nonempty
/// string/bytes fields must be readable for their declared lengths. The SDK
/// keeps the whole Rust result alive during this call. Nothing is retained.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_new_record(
    ptr: *const xb_abi::library::record::Field<'_>,
    len: usize,
) -> Word {
    use xb_abi::library::record::{Field, RECORD};
    if ptr.is_null() || len == 0 || len > isize::MAX as usize / size_of::<Field>() {
        return 0;
    }
    let fields = unsafe { std::slice::from_raw_parts(ptr, len) };
    if fields[0].kind() != RECORD {
        return 0;
    }
    let mut it = fields.iter();
    // Local owners clean up on all failures, including a trailing descriptor.
    match unsafe { native_value(&mut it, 0) } {
        Some(Value::Record(handle)) if it.len() == 0 => handle.into_word(),
        _ => 0,
    }
}

/// # Safety
/// All descriptors satisfy the foreign pointer lifetime contract above.
unsafe fn native_value<'a>(
    it: &mut std::slice::Iter<'a, xb_abi::library::record::Field<'a>>,
    depth: usize,
) -> Option<Value> {
    use xb_abi::library::record::*;
    let f = it.next()?;
    match f.kind() {
        INT | FLOAT => Some(Value::Word(f.bits() as i64)),
        BOOL if f.bits() <= 1 => Some(Value::Word(f.bits() as i64)),
        BYTE if f.bits() <= 255 => Some(Value::Word(f.bits() as i64)),
        TEXT | BYTES => {
            let n = usize::try_from(f.bits()).ok()?;
            let bytes = if n == 0 {
                &[][..]
            } else {
                if f.ptr().is_null() || n > isize::MAX as usize {
                    return None;
                }
                unsafe { std::slice::from_raw_parts(f.ptr(), n) }
            };
            let object = if f.kind() == TEXT {
                Object::Text(std::str::from_utf8(bytes).ok()?.into())
            } else {
                Object::Bytes(bytes.to_vec())
            };
            Some(Value::Ref(Handle::new(object)))
        }
        RECORD if depth < 128 => {
            let count = usize::try_from(f.bits()).ok()?;
            if count > it.len() {
                return None;
            }
            let mut fields = Vec::new();
            fields.try_reserve_exact(count).ok()?;
            for _ in 0..count {
                fields.push(unsafe { native_value(it, depth + 1) }?);
            }
            // This SDK subset has a fixed, acyclic layout of scalar and byte
            // leaves. No later well-typed field update can introduce a cycle.
            Some(Value::Record(Handle::new_classified(
                Object::Record(fields),
                false,
            )))
        }
        _ => None,
    }
}

/// Roll back a native return if dropping its Rust source unwinds.
///
/// # Safety
/// `word` is the unpublished owned share from `xbn_sdk_v1_new_record` or
/// `xbn_sdk_v1_new_copy`, or zero for a null optional.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_drop_record(word: Word) {
    drop(unsafe { Handle::from_owned_word(word) });
}

/// # Safety
/// `env` points to a live initialized pending slot. The message is borrowed
/// bytes for this call only. Replacing pending consumes its previous owner.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_fail(env: Word, kind: u32, msg: *const u8, len: usize) -> i32 {
    let bytes = if len == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(msg, len) }
    };
    let message = String::from_utf8_lossy(bytes).into_owned();
    let kind = if kind == 1 {
        ExceptionKind::ValueError
    } else {
        ExceptionKind::Error
    };
    let error = exceptions::exception_value(kind, message);
    let previous = unsafe { (env as *mut Word).replace(error) };
    drop(unsafe { Handle::from_owned_word(previous) });
    EXCEPTION_SIGNAL
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::exceptions::xb_pending_kind;
    use std::ptr;

    #[test]
    fn copy_outlives_foreign_buffer_and_refcounts_do_not_change_on_borrow() {
        for (input, kind) in [
            (b"\xe9\x9b\xaa\0".to_vec(), 0),
            (vec![0xff, 0, 1], 1),
            (vec![], 1),
        ] {
            let mut src = input.clone();
            let owned = unsafe { xbn_sdk_v1_new_bytes(src.as_ptr(), src.len(), kind) };
            src.fill(0);
            let (mut ptr, mut n) = (ptr::null(), 0);
            assert_eq!(
                unsafe { xbn_sdk_v1_read_bytes(owned, kind, &mut ptr, &mut n) },
                0
            );
            assert_eq!(unsafe { std::slice::from_raw_parts(ptr, n) }, input);
            assert_ne!(
                unsafe { xbn_sdk_v1_read_bytes(owned, 1 - kind, &mut ptr, &mut n) },
                0
            );
            let h = unsafe { Handle::from_owned_word(owned) }.unwrap();
            assert!(!h.tracked); // a string/bytes leaf never holds a GC edge
            drop(h);
        }
    }

    #[test]
    fn accepts_null_empty_view_but_not_invalid_text_or_kind() {
        let empty = unsafe { xbn_sdk_v1_new_bytes(ptr::null(), 0, 0) };
        assert_ne!(empty, 0);
        drop(unsafe { Handle::from_owned_word(empty) });
        assert_eq!(unsafe { xbn_sdk_v1_new_bytes([0xff].as_ptr(), 1, 0) }, 0);
        assert_eq!(unsafe { xbn_sdk_v1_new_bytes(ptr::null(), 0, 2) }, 0);
    }

    #[test]
    fn record_copies_rust_buffers_and_preserves_owned_nested_values() {
        use xb_abi::library::record::Field;
        let make = || {
            let text = String::from("雪\0");
            let data = vec![0, 255, 1];
            let frame = [
                Field::record(3),
                Field::text(&text),
                Field::record(1),
                Field::bytes(&data),
                Field::float(-0.0),
            ];
            let word = unsafe { xbn_sdk_v1_new_record(frame.as_ptr(), frame.len()) };
            unsafe { Handle::from_owned_word(word) }.unwrap()
        };
        for _ in 0..32 {
            let value = make();
            assert!(!value.tracked);
            let object = value.borrow();
            let Object::Record(fields) = &*object else {
                panic!("record")
            };
            let [Value::Ref(text), Value::Record(inner), Value::Word(n)] = fields.as_slice() else {
                panic!("fields")
            };
            assert!(matches!(&*text.borrow(), Object::Text(t) if t.as_str()=="雪\0"));
            let inner = inner.borrow();
            let Object::Record(fields) = &*inner else {
                panic!("nested record")
            };
            assert!(
                matches!(&fields[0], Value::Ref(data) if matches!(&*data.borrow(), Object::Bytes(b) if b==&[0,255,1]))
            );
            assert_eq!(*n as u64, (-0.0f64).to_bits());
        }
        assert_eq!(super::super::ownership::xb_check_allocations(), 0);
    }

    #[test]
    fn invalid_or_incomplete_frames_publish_nothing_and_drop_staged_fields() {
        use xb_abi::library::record::*;
        let call = |v: &[Field<'_>]| unsafe { xbn_sdk_v1_new_record(v.as_ptr(), v.len()) };
        let failure = |v: &[Field<'_>]| {
            assert_eq!(call(v), 0);
            assert_eq!(super::super::ownership::xb_check_allocations(), 0);
        };
        failure(&[]);
        failure(&[Field::int(5)]);
        failure(&[Field::record(2), Field::text("x"), Field::record(1)]);
        failure(&[Field::record(1), Field::bytes(b"a"), Field::int(4)]);
        for (kind, bits) in [
            (BOOL, 2),
            (BYTE, 256),
            (TEXT, 1),
            (BYTES, u64::MAX),
            (RECORD, u64::MAX),
            (88, 0),
        ] {
            failure(&[
                Field::record(2),
                Field::text("already owned"),
                Field::scalar(kind, bits),
            ]);
        }
        // Exactly the depth accepted by metadata may be materialized.
        let mut deep: Vec<_> = (0..127).map(|_| Field::record(1)).collect();
        deep.push(Field::record(0));
        drop(unsafe { Handle::from_owned_word(call(&deep)) }.unwrap());
        deep.insert(0, Field::record(1));
        failure(&deep);
    }

    #[test]
    fn exception_sets_and_replaces_caller_owned_pending() {
        let mut pending: Word = 0;
        let env = (&mut pending as *mut Word) as Word;
        for (kind, expected) in [(1, ExceptionKind::ValueError), (0, ExceptionKind::Error)] {
            assert_eq!(
                unsafe { xbn_sdk_v1_fail(env, kind, b"bad".as_ptr(), 3) },
                EXCEPTION_SIGNAL
            );
            assert_eq!(unsafe { xb_pending_kind(&pending) }, expected as Word);
        }
        drop(unsafe { Handle::from_owned_word(pending) });
    }
}
