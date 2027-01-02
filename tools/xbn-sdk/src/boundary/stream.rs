//! Rust iterators registered by generated stream-result adapters.
use super::{Error, PendingRecord, invoke};
use std::{
    ffi::c_void,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
    rc::Rc,
};
use xb_abi::{STREAM_YIELDED, library::copy::OK};

type IteratorBox<T> = Box<dyn Iterator<Item = Result<T, Error>>>;
type Pull = unsafe extern "C" fn(*mut c_void, i64, *mut i64) -> i32;
type Dispose = unsafe extern "C" fn(*mut c_void);
type Create = unsafe extern "C" fn(*mut c_void, Pull, Dispose, i64, *mut i64) -> i32;

/// An owned, lazy Rust iterator. Its state is thread-confined and contains no
/// call-scoped XBN reference. Each successful pull yields one owned value;
/// exhaustion and a yielded optional null are distinct. Dropping the stream
/// releases the iterator, including if it was never started.
///
/// ```compile_fail
/// use xb_library_sdk::NativeStream;
/// fn require_send<T: Send>() {}
/// require_send::<NativeStream<i32>>();
/// ```
/// ```compile_fail
/// use xb_library_sdk::NativeStream;
/// fn require_sync<T: Sync>() {}
/// require_sync::<NativeStream<i32>>();
/// ```
/// ```compile_fail
/// use xb_library_sdk::{NativeRef, NativeStream};
/// fn cannot_capture(value: NativeRef<'_, i32>) -> NativeStream<i32> {
///     NativeStream::new(std::iter::once_with(move || Ok(*value.borrow()?)))
/// }
/// ```
pub struct NativeStream<T: 'static> {
    // The outer Box owns a sized fat pointer; only this thin pointer crosses
    // the C boundary. Its creator supplies the matching pull and destructor.
    pointer: NonNull<IteratorBox<T>>,
    _owner: PhantomData<(Box<IteratorBox<T>>, Rc<()>)>,
}

impl<T: 'static> NativeStream<T> {
    pub fn new(iter: impl Iterator<Item = Result<T, Error>> + 'static) -> Self {
        let iter: IteratorBox<T> = Box::new(iter);
        Self {
            pointer: NonNull::new(Box::into_raw(Box::new(iter)))
                .expect("Box allocation is nonnull"),
            _owner: PhantomData,
        }
    }
}

impl<T: 'static> Drop for NativeStream<T> {
    fn drop(&mut self) {
        unsafe { dispose::<T>(self.pointer.as_ptr().cast()) };
    }
}

/// # Safety
/// The pointer is the unique, live Box<IteratorBox<T>> from NativeStream.
unsafe extern "C" fn dispose<T: 'static>(ptr: *mut c_void) {
    let owner = unsafe { Box::from_raw(ptr.cast::<IteratorBox<T>>()) };
    // A publisher may implement Drop on its iterator. Ordinary unwinding
    // must not cross the ABI, including when registering a failed factory.
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(owner))) {
        if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
            std::mem::forget(second);
        }
    }
}

/// # Safety
/// The pull callback is generated for this T. Create and discard are services
/// from the same runtime. Storage matches the yielded word representation.
/// Create consumes this allocation only on success, and discard rolls back
/// the resulting unpublished share in that runtime.
pub unsafe fn return_stream<T: 'static>(
    value: NativeStream<T>,
    pull: Pull,
    create: Create,
    discard: unsafe extern "C" fn(i64),
    storage: i64,
) -> Result<PendingRecord, Error> {
    let mut word = 0;
    let status = unsafe {
        create(
            value.pointer.as_ptr().cast(),
            pull,
            dispose::<T>,
            storage,
            &mut word,
        )
    };
    if status != OK {
        return Err(Error::value("invalid native stream result"));
    }
    // Only the runtime owns the iterator now.
    std::mem::forget(value);
    if word == 0 {
        return Err(Error::value("invalid native stream result"));
    }
    Ok(PendingRecord {
        word,
        discard,
        _thread: PhantomData,
    })
}

/// # Safety
/// Ptr is the live unique iterator allocation for T, and the caller prevents
/// overlapping pulls. Env and out obey invoke's slot contract. Convert is the
/// generated typed adapter; on success it transfers an immediate or exactly
/// one owned XBN word (zero for optional null), after all fallible work. No
/// borrowed XBN handles are kept in the iterator between invocations.
pub unsafe fn poll_stream<T: 'static>(
    ptr: *mut c_void,
    env: i64,
    out: *mut i64,
    convert: impl FnOnce(T) -> Result<i64, Error>,
) -> i32 {
    let mut yielded = false;
    let status = unsafe {
        invoke(env, out, || {
            let iterator = &mut *ptr.cast::<IteratorBox<T>>();
            match iterator.next() {
                None => Ok(0),
                Some(Ok(value)) => {
                    let word = convert(value)?;
                    yielded = true;
                    Ok(word)
                }
                Some(Err(error)) => Err(error),
            }
        })
    };
    if status == 0 && yielded {
        STREAM_YIELDED
    } else {
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    use xb_abi::{EXCEPTION_SIGNAL, library::copy::INVALID};

    // The SDK unit tests supply a local failure service. Actual linking and
    // exception ownership across runtime and publisher are covered by fixtures.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn xbn_sdk_v1_fail(env: i64, kind: u32, _: *const u8, _: usize) -> i32 {
        unsafe { (env as *mut i64).write(i64::from(kind) + 1) };
        EXCEPTION_SIGNAL
    }

    struct Probe {
        pulls: Rc<Cell<usize>>,
        drops: Rc<Cell<usize>>,
        panic_pull: bool,
        panic_drop: bool,
    }

    impl Iterator for Probe {
        type Item = Result<Option<i64>, Error>;
        fn next(&mut self) -> Option<Self::Item> {
            let n = self.pulls.get();
            self.pulls.set(n + 1);
            match n {
                0 => Some(Ok(None)),
                1 if self.panic_pull => panic!("iterator panic"),
                1 => Some(Ok(Some(31))),
                2 => Some(Err(Error::value("iterator error"))),
                _ => None,
            }
        }
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            if self.panic_drop {
                panic!("iterator destructor panic");
            }
        }
    }

    const WORD: i64 = 37;
    struct Registered {
        ptr: *mut c_void,
        pull: Pull,
        dispose: Dispose,
    }
    thread_local! {
        static REG: RefCell<Option<Registered>> = const { RefCell::new(None) };
    }

    unsafe extern "C" fn create(
        ptr: *mut c_void,
        pull: Pull,
        dispose: Dispose,
        storage: i64,
        out: *mut i64,
    ) -> i32 {
        if ptr.is_null() || out.is_null() || storage != 3 {
            return INVALID;
        }
        REG.with(|reg| {
            let mut slot = reg.borrow_mut();
            if slot.is_some() {
                return INVALID;
            }
            *slot = Some(Registered { ptr, pull, dispose });
            unsafe { out.write(WORD) };
            OK
        })
    }

    unsafe extern "C" fn discard(word: i64) {
        assert_eq!(word, WORD);
        let reg = REG.with(|slot| slot.borrow_mut().take().unwrap());
        unsafe { (reg.dispose)(reg.ptr) };
    }

    unsafe extern "C" fn pull(ptr: *mut c_void, env: i64, out: *mut i64) -> i32 {
        unsafe { poll_stream::<Option<i64>>(ptr, env, out, |value| Ok(value.unwrap_or(0))) }
    }

    fn probe(
        pulls: &Rc<Cell<usize>>,
        drops: &Rc<Cell<usize>>,
        panic_pull: bool,
        panic_drop: bool,
    ) -> NativeStream<Option<i64>> {
        NativeStream::new(Probe {
            pulls: pulls.clone(),
            drops: drops.clone(),
            panic_pull,
            panic_drop,
        })
    }

    fn step(pending: &mut i64) -> (i32, i64) {
        let mut out = -77;
        let env = std::ptr::from_mut(pending) as i64;
        REG.with(|reg| {
            let reg = reg.borrow();
            let reg = reg.as_ref().unwrap();
            (unsafe { (reg.pull)(reg.ptr, env, &mut out) }, out)
        })
    }

    #[test]
    fn registration_is_lazy_and_poll_distinguishes_null_error_and_panic() {
        for panic in [false, true] {
            let pulls = Rc::new(Cell::new(0));
            let drops = Rc::new(Cell::new(0));
            let pending_owner = unsafe {
                return_stream(
                    probe(&pulls, &drops, panic, false),
                    pull,
                    create,
                    discard,
                    3,
                )
            }
            .unwrap();
            assert_eq!(pulls.get(), 0);
            let word = unsafe { pending_owner.publish() };
            let mut pending = 0;
            assert_eq!(step(&mut pending), (STREAM_YIELDED, 0));
            assert_eq!(pending, 0);
            if !panic {
                assert_eq!(step(&mut pending), (STREAM_YIELDED, 31));
            }
            assert_eq!(step(&mut pending), (EXCEPTION_SIGNAL, -77));
            assert_eq!(pending, if panic { 1 } else { 2 });
            unsafe { discard(word) };
            assert_eq!(drops.get(), 1);
        }
    }

    #[test]
    fn exhaustion_and_conversion_failure_do_not_publish() {
        let empty = NativeStream::<Option<i64>>::new(std::iter::empty());
        let pending_owner = unsafe { return_stream(empty, pull, create, discard, 3) }.unwrap();
        let word = unsafe { pending_owner.publish() };
        let mut pending = 0;
        assert_eq!(step(&mut pending), (0, 0));
        assert_eq!(pending, 0);
        unsafe { discard(word) };

        unsafe extern "C" fn failing_convert(ptr: *mut c_void, env: i64, out: *mut i64) -> i32 {
            unsafe {
                poll_stream::<Option<i64>>(ptr, env, out, |_| Err(Error::value("conversion")))
            }
        }
        let value = NativeStream::new(std::iter::once(Ok(Some(1i64))));
        let pending_owner =
            unsafe { return_stream(value, failing_convert, create, discard, 3) }.unwrap();
        let word = unsafe { pending_owner.publish() };
        assert_eq!(step(&mut pending), (EXCEPTION_SIGNAL, -77));
        assert_eq!(pending, 2);
        unsafe { discard(word) };
    }

    #[test]
    fn rollback_and_drop_during_unwind_release_once() {
        let pulls = Rc::new(Cell::new(0));
        let drops = Rc::new(Cell::new(0));
        // Registration failure never transferred ownership.
        assert!(
            unsafe {
                return_stream(
                    probe(&pulls, &drops, false, false),
                    pull,
                    create,
                    discard,
                    0,
                )
            }
            .is_err()
        );
        assert_eq!(drops.get(), 1);
        let owner =
            unsafe { return_stream(probe(&pulls, &drops, false, true), pull, create, discard, 3) }
                .unwrap();
        drop(owner);
        assert_eq!(drops.get(), 2);
        let unwind = catch_unwind(AssertUnwindSafe(|| {
            let _owner = probe(&pulls, &drops, false, true);
            panic!("factory failure");
        }));
        assert!(unwind.is_err());
        assert_eq!(drops.get(), 3);
        assert_eq!(pulls.get(), 0);
    }
}
