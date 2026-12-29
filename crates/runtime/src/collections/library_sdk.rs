//! Versioned services for Rust-native library wrappers. Only C scalars and
//! opaque, runtime-owned words cross the boundary; never transfer an allocator.
use super::{Handle, Object, Word, exceptions, object, object_at};
use xb_abi::{EXCEPTION_SIGNAL, ExceptionKind};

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
/// `ptr` is readable for `len` bytes. Kind 0 supplies valid UTF-8 (a Rust
/// String); kind 1 arbitrary bytes. The returned word owns one runtime share.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_new_bytes(ptr: *const u8, len: usize, kind: u32) -> Word {
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    match kind {
        0 => object(Object::Text(
            unsafe { std::str::from_utf8_unchecked(bytes) }.into(),
        )),
        1 => object(Object::Bytes(bytes.to_vec())),
        _ => std::process::abort(), // Impossible with a conforming SDK.
    }
}

/// # Safety
/// `env` points to a live initialized pending slot. The message is borrowed
/// UTF-8 for this call only. Replacing pending consumes its previous owner.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_fail(env: Word, kind: u32, msg: *const u8, len: usize) -> i32 {
    let message = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(msg, len)) };
    let kind = if kind == 1 {
        ExceptionKind::ValueError
    } else {
        ExceptionKind::Error
    };
    let error = exceptions::exception_value(kind, message.to_owned());
    let previous = unsafe { (env as *mut Word).replace(error) };
    drop(unsafe { Handle::from_owned_word(previous) });
    EXCEPTION_SIGNAL
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::exceptions::xb_pending_kind;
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
