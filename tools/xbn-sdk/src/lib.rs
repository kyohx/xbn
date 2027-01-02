//! Rust-side adapters for the versioned XBN native-library ABI.
//!
//! Native callbacks operate on Rust-owned values and return `Result<T, Error>`.
//! Do not link the XBN runtime into a library: the executable supplies its services.

#[derive(Debug, Clone)]
pub struct Error {
    kind: u32,
    message: String,
}

impl Error {
    /// An XBN `Error`.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            kind: 0,
            message: message.into(),
        }
    }

    /// An XBN `ValueError`, for example an invalid argument.
    pub fn value(message: impl Into<String>) -> Self {
        Self {
            kind: 1,
            message: message.into(),
        }
    }
}

/// Only for generated ABI wrappers. Raw words are never part of a callback's Rust signature.
#[doc(hidden)]
pub mod boundary {
    mod native;
    mod stream;
    mod value_copy;
    mod views;
    use super::Error;
    pub use native::{
        NativeOwned, NativeRef, NativeReturn, NativeScope, return_native, return_native_result, with_native_refs,
    };
    pub use stream::{NativeStream, poll_stream, return_stream};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    pub use value_copy::{Array, Decoder, Encoder, copy_argument, copy_result};
    pub use views::{
        ArrayRef, BytesRef, DictRef, MatrixRef, ViewDecoder, ViewServices, ViewValue, with_views,
    };
    pub use xb_abi::library::record::Field;
    pub use xb_abi::library::view::{Info, Slot};

    unsafe extern "C" {
        fn xbn_sdk_v1_read_bytes(
            value: i64,
            kind: u32,
            ptr: *mut *const u8,
            len: *mut usize,
        ) -> i32;
        fn xbn_sdk_v1_new_bytes(bytes: *const u8, len: usize, kind: u32) -> i64;
        fn xbn_sdk_v1_fail(env: i64, kind: u32, message: *const u8, len: usize) -> i32;
    }

    /// # Safety
    /// `value` is a live byte or text handle on the current XBN thread.
    unsafe fn copy_bytes(value: i64, kind: u32) -> Result<Vec<u8>, Error> {
        let mut ptr = std::ptr::null();
        let mut len = 0;
        if unsafe { xbn_sdk_v1_read_bytes(value, kind, &mut ptr, &mut len) } != 0 {
            return Err(Error::value("invalid native string or bytes argument"));
        }
        // The caller owns the value for this call. Copy before calling application
        // code, allocating any XBN object, or calling back into the runtime.
        Ok(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
    }

    /// # Safety
    /// The caller owns a live XBN string for the duration of this operation.
    pub unsafe fn string(value: i64) -> Result<String, Error> {
        // The runtime guarantees that a text view contains valid UTF-8.
        Ok(unsafe { String::from_utf8_unchecked(copy_bytes(value, 0)?) })
    }

    /// # Safety
    /// The caller owns a live XBN bytes value for the duration of this operation.
    pub unsafe fn bytes(value: i64) -> Result<Vec<u8>, Error> {
        unsafe { copy_bytes(value, 1) }
    }

    pub fn boolean(word: i64) -> Result<bool, Error> {
        match word {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::value("invalid native bool argument")),
        }
    }
    pub fn byte(word: i64) -> Result<u8, Error> {
        u8::try_from(word).map_err(|_| Error::value("invalid native byte argument"))
    }

    // Only the generated wrapper publishes this reference, exactly once after
    // the callback returns. Rust allocations never cross the boundary.
    /// # Safety
    /// Called by a generated wrapper on the current XBN thread during a
    /// native invocation. The returned word is one unpublished owned share;
    /// transfer it exactly once to the caller, or release it in that runtime.
    pub unsafe fn return_string(s: String) -> i64 {
        unsafe { xbn_sdk_v1_new_bytes(s.as_ptr(), s.len(), 0) }
    }
    /// # Safety
    /// Same current-thread and single owned-share contract as return_string.
    pub unsafe fn return_bytes(bytes: Vec<u8>) -> i64 {
        unsafe { xbn_sdk_v1_new_bytes(bytes.as_ptr(), bytes.len(), 1) }
    }

    // Keep ownership while dropping the Rust value. A library author can
    // implement Drop (including on nested generated structs) and panic there.
    pub struct PendingRecord {
        word: i64,
        discard: unsafe extern "C" fn(i64),
        _thread: std::marker::PhantomData<std::rc::Rc<()>>,
    }

    impl PendingRecord {
        /// # Safety
        /// Transfer this unpublished share exactly once from the generated
        /// wrapper to the current XBN caller, after all fallible work.
        pub unsafe fn publish(self) -> i64 {
            let word = self.word;
            std::mem::forget(self);
            word
        }
    }

    impl Drop for PendingRecord {
        fn drop(&mut self) {
            unsafe { (self.discard)(self.word) }
        }
    }

    /// # Safety
    /// `materialize` is the matching executable's v1 record constructor.
    /// `discard` releases the returned share in that same runtime.
    /// Passing the import from the generated wrapper keeps scalar-only
    /// archives independent of it, including on COFF.
    pub unsafe fn return_record(
        fields: &[Field<'_>],
        materialize: unsafe extern "C" fn(*const Field<'_>, usize) -> i64,
        discard: unsafe extern "C" fn(i64),
    ) -> Result<PendingRecord, Error> {
        let word = unsafe { materialize(fields.as_ptr(), fields.len()) };
        if word == 0 {
            Err(Error::value("invalid native struct result"))
        } else {
            Ok(PendingRecord {
                word,
                discard,
                _thread: std::marker::PhantomData,
            })
        }
    }

    /// # Safety
    /// `env` addresses the caller's initialized pending-transfer slot; `out`
    /// is a writable, disjoint word. `f` returns an immediate or a newly owned
    /// managed reference, which is transferred to the caller only on success.
    pub unsafe fn invoke(env: i64, out: *mut i64, f: impl FnOnce() -> Result<i64, Error>) -> i32 {
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(Ok(word)) => {
                unsafe { out.write(word) };
                0
            }
            Ok(Err(error)) => unsafe {
                xbn_sdk_v1_fail(env, error.kind, error.message.as_ptr(), error.message.len())
            },
            Err(payload) => {
                // panic_any permits a payload with a panicking destructor. Never
                // let even that second panic unwind through the C entry point.
                if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
                    std::mem::forget(second);
                }
                let msg = b"Rust native library panicked";
                unsafe { xbn_sdk_v1_fail(env, 0, msg.as_ptr(), msg.len()) }
            }
        }
    }
}

/// Owned rectangular array used by native SDK callbacks.
pub use boundary::Array;

/// Scoped read-only views for native callbacks.
pub use boundary::{ArrayRef, BytesRef, DictRef, MatrixRef, ViewValue};

/// Typed, thread-confined Rust-owned results and call-scoped shared references.
pub use boundary::{NativeOwned, NativeRef, NativeReturn};

/// A lazy, thread-confined Rust iterator transferred to an XBN stream.
pub use boundary::NativeStream;
