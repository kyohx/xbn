//! Scoped native Rust objects. The SDK owns their Rust layout and destructor;
//! XBN owns the shared reference once the factory's result is published.
use super::{Error, PendingRecord};
use std::{
    cell::{Ref, RefCell, RefMut},
    ffi::c_void,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
    rc::Rc,
};
use xb_abi::library::copy::OK;

type Dispose = unsafe extern "C" fn(*mut c_void);
type Create = unsafe extern "C" fn(*mut c_void, *const c_void, Dispose, *mut i64) -> i32;
type Read = unsafe extern "C" fn(i64, *const c_void, *mut *mut c_void) -> i32;
type Share = unsafe extern "C" fn(i64, *const c_void, *mut i64) -> i32;

/// An owned Rust result that can be transferred to the XBN runtime. The
/// payload must be owned Rust data, not a call-scoped XBN reference.
///
/// Both this owner and the borrowed NativeRef are confined to their thread.
/// An ordinary destructor panic is contained; destruction is not retried.
///
/// ```compile_fail
/// use xb_library_sdk::NativeOwned;
/// fn require_send<T: Send>() {}
/// require_send::<NativeOwned<i32>>();
/// ```
/// ```compile_fail
/// use xb_library_sdk::NativeOwned;
/// fn require_sync<T: Sync>() {}
/// require_sync::<NativeOwned<i32>>();
/// ```
pub struct NativeOwned<T: 'static> {
    // This raw pointer, never exposed to a safe callback, owns one Box.
    // Keeping an explicit owner permits the exact same pointer to transfer
    // into XBN without a temporary Rust reference retagging it.
    pointer: NonNull<RefCell<T>>,
    _owner: PhantomData<(Box<RefCell<T>>, Rc<()>)>,
}

impl<T: 'static> NativeOwned<T> {
    pub fn new(value: T) -> Self {
        Self {
            pointer: NonNull::new(Box::into_raw(Box::new(RefCell::new(value))))
                .expect("Box allocation is nonnull"),
            _owner: PhantomData,
        }
    }
}

impl<T: 'static> Drop for NativeOwned<T> {
    fn drop(&mut self) {
        // Also contains destructor panic when the factory itself unwinds or
        // when runtime registration failed and never consumed the Box.
        unsafe { dispose::<T>(self.pointer.as_ptr().cast()) };
    }
}

/// # Safety
/// The pointer is exactly the unique Box<RefCell<T>> allocation created by
/// NativeOwned<T>::new and has not already been reclaimed.
unsafe extern "C" fn dispose<T: 'static>(ptr: *mut c_void) {
    let owner = unsafe { Box::from_raw(ptr.cast::<RefCell<T>>()) };
    // Destructors run on runtime release, including GC and rollback. Never
    // unwind through a C service or during an unrelated Rust panic.
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(owner))) {
        // As with the invocation adapter, a custom panic payload may itself
        // panic when destroyed. Contain that unwind too; the owner has
        // already been released.
        if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
            std::mem::forget(second);
        }
    }
}

/// A non-owning, call-scoped reference to an XBN-held Rust object. All aliases
/// of an XBN native value refer to the same RefCell. Ordinary borrowed Rust
/// accesses are checked dynamically and report a ValueError on conflict.
///
/// This wrapper is neither Send nor Sync and never reveals the ABI pointer
/// or the nominal type token.
///
/// ```compile_fail
/// use xb_library_sdk::NativeRef;
/// fn require_send<T: Send>() {}
/// require_send::<NativeRef<'static, i32>>();
/// ```
/// ```compile_fail
/// use xb_library_sdk::NativeRef;
/// fn require_sync<T: Sync>() {}
/// require_sync::<NativeRef<'static, i32>>();
/// ```
/// ```compile_fail
/// use xb_library_sdk::{NativeOwned, NativeRef};
/// fn cannot_retain<'call>(reference: NativeRef<'call, i32>) {
///     let _ = NativeOwned::new(reference);
/// }
/// ```
pub struct NativeRef<'call, T: 'static> {
    cell: &'call RefCell<T>,
    // Only the generated alias-return adapter uses this compiler-rooted word.
    word: i64,
    _thread: PhantomData<Rc<()>>,
}

impl<T: 'static> NativeRef<'_, T> {
    /// Borrow the Rust payload for reading. Multiple shared borrows may coexist.
    pub fn borrow(&self) -> Result<Ref<'_, T>, Error> {
        self.cell
            .try_borrow()
            .map_err(|_| Error::value("native reference is already mutably borrowed"))
    }

    /// Borrow the Rust payload exclusively. Conflicting borrows are ValueError.
    /// Deliberately forgetting a borrow guard can leave subsequent borrows denied.
    pub fn borrow_mut(&self) -> Result<RefMut<'_, T>, Error> {
        self.cell
            .try_borrow_mut()
            .map_err(|_| Error::value("native reference is already borrowed"))
    }
}

/// Internal scope created by the generated wrapper, not by a safe callback.
///
/// ```compile_fail
/// use xb_library_sdk::boundary::{NativeScope, with_native_refs};
/// fn escape<'a>() -> &'a NativeScope {
///     unsafe { with_native_refs(|scope| Ok(scope)).unwrap() }
/// }
/// ```
pub struct NativeScope {
    _thread: PhantomData<Rc<()>>,
}

/// # Safety
/// All borrowed native arguments are rooted by the caller during f. The
/// publisher must neither re-enter XBN nor move a borrowed reference into
/// another invocation. The higher-ranked lifetime prevents a safe borrow
/// escaping the scope's result.
pub unsafe fn with_native_refs<R>(
    f: impl for<'call> FnOnce(&'call NativeScope) -> Result<R, Error>,
) -> Result<R, Error> {
    f(&NativeScope {
        _thread: PhantomData,
    })
}

impl NativeScope {
    /// # Safety
    /// The supplied token identifies exactly T for this publisher. Word is a
    /// live argument rooted by the compiler and read is the matching runtime
    /// service; successful reads return this type's live RefCell<T>.
    pub unsafe fn read_native<T: 'static>(
        &self,
        word: i64,
        token: *const c_void,
        read: Read,
    ) -> Result<NativeRef<'_, T>, Error> {
        if word == 0 || token.is_null() {
            return Err(Error::value("invalid native reference"));
        }
        let mut ptr = std::ptr::null_mut();
        let status = unsafe { read(word, token, &mut ptr) };
        if status != OK || ptr.is_null() {
            return Err(Error::value("invalid native reference (type or owner)"));
        }
        Ok(NativeRef {
            cell: unsafe { &*ptr.cast::<RefCell<T>>() },
            word,
            _thread: PhantomData,
        })
    }
}

/// # Safety
/// The publisher token identifies T, and the create/discard entries belong
/// to the caller's runtime. Create consumes the publisher allocation only on
/// success and produces one unpublished owned XBN share. Discard releases
/// precisely that share. No call can unwind across these C entries.
pub unsafe fn return_native<T: 'static>(
    value: NativeOwned<T>,
    token: *const c_void,
    create: Create,
    discard: unsafe extern "C" fn(i64),
) -> Result<PendingRecord, Error> {
    if token.is_null() {
        return Err(Error::value("invalid native reference result"));
    }
    let mut word = 0;
    let code = unsafe {
        create(
            value.pointer.as_ptr().cast(),
            token,
            dispose::<T>,
            &mut word,
        )
    };
    if code != OK {
        // Rust still owns the allocation, including when the caller later
        // converts this error to an XBN exception.
        return Err(Error::value("invalid native reference result"));
    }
    std::mem::forget(value);
    if word == 0 {
        return Err(Error::value("invalid native reference result"));
    }
    // On success the runtime has taken the owner; the raw Rust pointer is
    // no longer ours. Keep the XBN owner guarded until the wrapper publishes.
    Ok(PendingRecord {
        word,
        discard,
        _thread: PhantomData,
    })
}

/// The result of a method returning a Rust-managed XBN reference. An owned
/// result registers a fresh Rust object; an alias returns another XBN share
/// of an object borrowed in this call. Neither form exposes an ABI word.
///
/// ```compile_fail
/// use xb_library_sdk::NativeReturn;
/// fn require_send<T: Send>() {}
/// require_send::<NativeReturn<'static, i32>>();
/// ```
/// ```compile_fail
/// use xb_library_sdk::NativeReturn;
/// fn require_sync<T: Sync>() {}
/// require_sync::<NativeReturn<'static, i32>>();
/// ```
/// ```compile_fail
/// use xb_library_sdk::{NativeRef, NativeReturn};
/// fn escape<'call>(value: NativeRef<'call, i32>) -> NativeReturn<'static, i32> {
///     value.into()
/// }
/// ```
pub enum NativeReturn<'call, T: 'static> {
    Owned(NativeOwned<T>),
    Alias(NativeRef<'call, T>),
}

impl<'call, T: 'static> From<NativeOwned<T>> for NativeReturn<'call, T> {
    fn from(value: NativeOwned<T>) -> Self {
        Self::Owned(value)
    }
}

impl<'call, T: 'static> From<NativeRef<'call, T>> for NativeReturn<'call, T> {
    fn from(value: NativeRef<'call, T>) -> Self {
        Self::Alias(value)
    }
}

/// # Safety
/// The token identifies the declared return type T of this publisher. All
/// alias arguments remain compiler-rooted until this wrapper returns. The
/// create/share/discard services belong to the caller's runtime. Share
/// validates the alias's owner/type and acquires exactly one owned XBN share;
/// discard releases it if the result is not published.
pub unsafe fn return_native_result<T: 'static>(
    value: NativeReturn<'_, T>,
    token: *const c_void,
    create: Create,
    share: Share,
    discard: unsafe extern "C" fn(i64),
) -> Result<PendingRecord, Error> {
    match value {
        NativeReturn::Owned(owned) => unsafe { return_native(owned, token, create, discard) },
        NativeReturn::Alias(alias) => {
            if token.is_null() {
                return Err(Error::value("invalid native reference result"));
            }
            let mut word = 0;
            let status = unsafe { share(alias.word, token, &mut word) };
            if status != OK || word == 0 {
                return Err(Error::value(
                    "invalid native reference result (type or owner)",
                ));
            }
            Ok(PendingRecord {
                word,
                discard,
                _thread: PhantomData,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, sync::atomic::AtomicU8};
    use xb_abi::library::copy::INVALID;

    static TYPE_A: AtomicU8 = AtomicU8::new(0);
    static TYPE_B: AtomicU8 = AtomicU8::new(0);
    const WORD: i64 = 41;

    fn a() -> *const c_void {
        std::ptr::addr_of!(TYPE_A).cast()
    }
    fn b() -> *const c_void {
        std::ptr::addr_of!(TYPE_B).cast()
    }

    // Simulate only the runtime service ownership contract in these unit
    // tests. Actual runtime lifetime/GC and linked publisher fixtures
    // exercise the other side of the ABI.
    struct Registration {
        ptr: *mut c_void,
        token: *const c_void,
        dispose: Dispose,
        shares: usize,
    }

    thread_local! {
        static REG: RefCell<Option<Registration>> = const { RefCell::new(None) };
    }

    unsafe extern "C" fn create(
        ptr: *mut c_void,
        token: *const c_void,
        dispose: Dispose,
        out: *mut i64,
    ) -> i32 {
        REG.with(|cell| {
            let Ok(mut slot) = cell.try_borrow_mut() else {
                return INVALID;
            };
            if slot.is_some() || ptr.is_null() || token.is_null() || out.is_null() {
                return INVALID;
            }
            *slot = Some(Registration {
                ptr,
                token,
                dispose,
                shares: 1,
            });
            unsafe { out.write(WORD) };
            OK
        })
    }

    unsafe extern "C" fn reject(
        _ptr: *mut c_void,
        _token: *const c_void,
        _dispose: Dispose,
        _out: *mut i64,
    ) -> i32 {
        INVALID
    }

    unsafe extern "C" fn read(word: i64, token: *const c_void, out: *mut *mut c_void) -> i32 {
        REG.with(|cell| {
            let Ok(slot) = cell.try_borrow() else {
                return INVALID;
            };
            let Some(reg) = slot.as_ref() else {
                return INVALID;
            };
            if word != WORD || reg.token != token || out.is_null() {
                return INVALID;
            }
            unsafe { out.write(reg.ptr) };
            OK
        })
    }

    unsafe extern "C" fn share(word: i64, token: *const c_void, out: *mut i64) -> i32 {
        REG.with(|cell| {
            let Ok(mut slot) = cell.try_borrow_mut() else {
                return INVALID;
            };
            let Some(reg) = slot.as_mut() else {
                return INVALID;
            };
            if word != WORD || reg.token != token || out.is_null() {
                return INVALID;
            }
            reg.shares += 1;
            unsafe { out.write(word) };
            OK
        })
    }

    unsafe extern "C" fn discard(word: i64) {
        if word != WORD {
            return;
        }
        let reg = REG.with(|cell| {
            let mut slot = cell.borrow_mut();
            let current = slot.as_mut()?;
            current.shares -= 1;
            if current.shares == 0 {
                slot.take()
            } else {
                None
            }
        });
        if let Some(reg) = reg {
            unsafe { (reg.dispose)(reg.ptr) };
        }
    }

    struct Probe {
        drops: Rc<Cell<usize>>,
        value: i32,
        panic: bool,
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            if self.panic {
                panic!("test native destructor")
            }
        }
    }

    fn owner(drops: &Rc<Cell<usize>>, panic: bool) -> NativeOwned<Probe> {
        NativeOwned::new(Probe {
            drops: drops.clone(),
            value: 7,
            panic,
        })
    }

    fn publish(drops: &Rc<Cell<usize>>, panic: bool) -> i64 {
        let pending = unsafe { return_native(owner(drops, panic), a(), create, discard) }.unwrap();
        unsafe { pending.publish() }
    }

    #[test]
    fn checked_borrows_and_alias_conflicts_are_value_errors() {
        let drops = Rc::new(Cell::new(0));
        let word = publish(&drops, false);
        unsafe {
            with_native_refs(|scope| {
                let first = scope.read_native::<Probe>(word, a(), read)?;
                let second = scope.read_native::<Probe>(word, a(), read)?;
                let wrong = scope.read_native::<Probe>(word, b(), read).err().unwrap();
                assert_eq!(wrong.kind, 1);
                let sharing = first.borrow()?;
                assert_eq!(sharing.value, 7);
                assert_eq!(second.borrow()?.value, 7);
                assert_eq!(second.borrow_mut().err().unwrap().kind, 1);
                drop(sharing);
                let mut write = second.borrow_mut()?;
                write.value += 3;
                assert_eq!(first.borrow().err().unwrap().kind, 1);
                assert_eq!(first.borrow_mut().err().unwrap().kind, 1);
                drop(write);
                assert_eq!(first.borrow()?.value, 10);
                Ok(())
            })
            .unwrap();
            // The publisher data survives a call and is visible in the next.
            with_native_refs(|scope| {
                let value = scope.read_native::<Probe>(word, a(), read)?;
                assert_eq!(value.borrow()?.value, 10);
                Ok(())
            })
            .unwrap();
            discard(word);
        };
        assert_eq!(drops.get(), 1);
        assert_eq!(Rc::strong_count(&drops), 1);
    }

    #[test]
    fn forgotten_borrow_flag_only_denies_later_borrows() {
        let drops = Rc::new(Cell::new(0));
        let word = publish(&drops, false);
        unsafe {
            with_native_refs(|scope| {
                let value = scope.read_native::<Probe>(word, a(), read)?;
                // Safe Rust can deliberately forget a guard; the borrow
                // flag then stays set, but no usable reference escapes.
                std::mem::forget(value.borrow_mut()?);
                Ok(())
            })
            .unwrap();
            with_native_refs(|scope| {
                let value = scope.read_native::<Probe>(word, a(), read)?;
                assert_eq!(value.borrow().err().unwrap().kind, 1);
                assert_eq!(value.borrow_mut().err().unwrap().kind, 1);
                Ok(())
            })
            .unwrap();
            discard(word);
        };
        assert_eq!(drops.get(), 1);
        assert_eq!(Rc::strong_count(&drops), 1);
    }

    #[test]
    fn exact_drop_on_registration_rollback_and_destructor_panic() {
        let drops = Rc::new(Cell::new(0));
        // Failed runtime registration retains publisher ownership.
        assert!(unsafe { return_native(owner(&drops, false), a(), reject, discard) }.is_err());
        assert_eq!(drops.get(), 1);
        // Null tokens are rejected before calling runtime.
        assert!(
            unsafe { return_native(owner(&drops, false), std::ptr::null(), create, discard) }
                .is_err()
        );
        assert_eq!(drops.get(), 2);
        // Unpublished runtime owner is rolled back if the wrapper fails.
        let pending = unsafe { return_native(owner(&drops, false), a(), create, discard) }.unwrap();
        drop(pending);
        assert_eq!(drops.get(), 3);
        // Normal destructor panic is contained during final XBN release.
        let word = publish(&drops, true);
        unsafe { discard(word) };
        assert_eq!(drops.get(), 4);
        // Also contain a destructor panic while dropping an unpublished owner
        // on an unrelated unwind. The publisher callback still reports its
        // original panic and does not retry a destroyed allocation.
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _pending =
                unsafe { return_native(owner(&drops, true), a(), create, discard) }.unwrap();
            panic!("wrapper failure");
        }));
        assert!(panic.is_err());
        assert_eq!(drops.get(), 5);
        // A factory-owned NativeOwned whose creator unwinds has not crossed
        // the ABI; its destructor is still contained during that unwind.
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _unpublished = owner(&drops, true);
            panic!("factory failure");
        }));
        assert!(panic.is_err());
        assert_eq!(drops.get(), 6);
        assert_eq!(Rc::strong_count(&drops), 1);
        REG.with(|cell| assert!(cell.borrow().is_none()));
    }

    #[test]
    fn method_result_owned_and_alias_transfer_exactly_one_share() {
        let drops = Rc::new(Cell::new(0));

        // The owned arm uses the same factory registration contract.
        let pending = unsafe {
            return_native_result(owner(&drops, false).into(), a(), create, share, discard)
        }
        .unwrap();
        let word = unsafe { pending.publish() };
        assert_eq!(word, WORD);
        let shares = || REG.with(|cell| cell.borrow().as_ref().map_or(0, |r| r.shares));
        assert_eq!(shares(), 1);

        let alias = unsafe {
            with_native_refs(|scope| {
                let reference = scope.read_native::<Probe>(word, a(), read)?;
                reference.borrow_mut()?.value += 1;
                let pending = return_native_result(reference.into(), a(), create, share, discard)?;
                Ok(pending.publish())
            })
        }
        .unwrap();
        assert_eq!(word, alias);
        assert_eq!(shares(), 2);

        // Distinct nominal declarations may use the same Rust payload type.
        // A mismatched result token must not transfer the existing owner.
        unsafe {
            with_native_refs(|scope| {
                let reference = scope.read_native::<Probe>(word, a(), read)?;
                let wrong = return_native_result(reference.into(), b(), create, share, discard)
                    .err()
                    .unwrap();
                assert_eq!(wrong.kind, 1);
                Ok(())
            })
            .unwrap()
        };
        assert_eq!(shares(), 2);
        assert_eq!(drops.get(), 0);

        // A pending alias is rolled back if the wrapper unwinds.
        let caught = catch_unwind(AssertUnwindSafe(|| unsafe {
            let _: Result<(), Error> = with_native_refs(|scope| {
                let reference = scope.read_native::<Probe>(word, a(), read)?;
                let _pending = return_native_result(reference.into(), a(), create, share, discard)?;
                assert_eq!(shares(), 3);
                panic!("after acquiring share");
            });
        }));
        assert!(caught.is_err());
        assert_eq!(shares(), 2);

        // Removing the original owner doesn't invalidate the method result.
        unsafe {
            discard(word);
            assert_eq!(shares(), 1);
            with_native_refs(|scope| {
                let result = scope.read_native::<Probe>(alias, a(), read)?;
                assert_eq!(result.borrow()?.value, 8);
                Ok(())
            })
            .unwrap();
            discard(alias);
        }
        assert_eq!(shares(), 0);
        assert_eq!(drops.get(), 1);
        assert_eq!(Rc::strong_count(&drops), 1);
    }

    #[test]
    fn native_method_view_sizes_fit_metadata_budget() {
        let word = std::mem::size_of::<usize>();
        assert_eq!(std::mem::size_of::<NativeRef<'static, i32>>(), 2 * word);
        assert!(std::mem::size_of::<NativeReturn<'static, i32>>() <= 4 * word);
    }
}
