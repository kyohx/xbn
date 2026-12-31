//! Type-erased Rust-owned values are leaves in the XBN ownership graph.
//! Only the originating publisher knows their Rust layout or destructor.
use super::super::{Handle, Object, Word, object_at};
use std::{ffi::c_void, ptr::NonNull};
use xb_abi::library::copy::{INVALID, OK};

type Dispose = unsafe extern "C" fn(*mut c_void);

pub(in crate::managed) struct OpaqueNative {
    pointer: NonNull<c_void>,
    token: *const c_void,
    dispose: Dispose,
}

impl Drop for OpaqueNative {
    fn drop(&mut self) {
        // This object owns the only publisher allocation. References in XBN
        // share the surrounding Rc, not the publisher pointer. The generated
        // SDK destructor is responsible for containing Rust unwind.
        unsafe { (self.dispose)(self.pointer.as_ptr()) };
    }
}

/// # Safety
/// The pointer is a uniquely owned Rust allocation from the publisher, and
/// the nonnull token is its static type/owner identity. The destructor is
/// paired with that allocation, does not unwind and cannot re-enter XBN.
/// On success the runtime consumes the publisher owner and writes exactly one
/// owned XBN share; on failure ownership and the output remain unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_new_native(
    ptr: *mut c_void,
    token: *const c_void,
    dispose: Dispose,
    out: *mut Word,
) -> i32 {
    let Some(pointer) = NonNull::new(ptr) else {
        return INVALID;
    };
    if token.is_null() || out.is_null() {
        return INVALID;
    }
    // The safe SDK cannot retain an XBN reference in the Rust payload.
    // Consequently the opaque allocation cannot contribute a GC edge.
    let owner = Handle::new_classified(
        Object::OpaqueNative(OpaqueNative {
            pointer,
            token,
            dispose,
        }),
        false,
    );
    unsafe { out.write(owner.into_word()) };
    OK
}

/// # Safety
/// A nonzero word points to a live XBN allocation rooted by the compiler for
/// the whole synchronous invocation. The output is writable. The token is
/// the originating publisher's static type identity. Returned pointers remain
/// borrowed: callers must not transfer them to a different invocation/thread
/// or reclaim the publisher's allocation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_native_ptr(
    word: Word,
    token: *const c_void,
    out: *mut *mut c_void,
) -> i32 {
    if word == 0 || token.is_null() || out.is_null() {
        return INVALID;
    }
    let Ok(object) = unsafe { object_at(&word) }.try_borrow() else {
        return INVALID;
    };
    let Object::OpaqueNative(native) = &*object else {
        return INVALID;
    };
    // Static non-mergeable tokens encode both nominal type and library owner.
    if native.token != token {
        return INVALID;
    }
    unsafe { out.write(native.pointer.as_ptr()) };
    OK
}

/// # Safety
/// A nonzero word is a live managed allocation rooted by this invocation.
/// The token is the return type/owner identity and the output is writable.
/// On success this transfers exactly one *additional* owned XBN share to
/// the output. It never clones or re-registers the Rust allocation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_share_native(
    word: Word,
    token: *const c_void,
    out: *mut Word,
) -> i32 {
    if word == 0 || token.is_null() || out.is_null() {
        return INVALID;
    }
    {
        let Ok(object) = unsafe { object_at(&word) }.try_borrow() else {
            return INVALID;
        };
        let Object::OpaqueNative(native) = &*object else {
            return INVALID;
        };
        if native.token != token {
            return INVALID;
        }
    }
    // The compiler still owns the root, even after closing the object
    // borrow. Acquire a distinct reference before publishing the result.
    let Some(owner) = (unsafe { Handle::acquire(word) }) else {
        return INVALID;
    };
    unsafe { out.write(owner.into_word()) };
    OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::{
        Array, Dict, StorageKind, Value, gc,
        ownership::{xb_check_allocations, xb_release},
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
        sync::atomic::AtomicU8,
    };

    static TYPE_A: AtomicU8 = AtomicU8::new(0);
    static TYPE_B: AtomicU8 = AtomicU8::new(0);
    static OWNER_B: AtomicU8 = AtomicU8::new(0);

    fn a() -> *const c_void {
        std::ptr::addr_of!(TYPE_A).cast()
    }
    fn b() -> *const c_void {
        std::ptr::addr_of!(TYPE_B).cast()
    }
    fn other_owner() -> *const c_void {
        std::ptr::addr_of!(OWNER_B).cast()
    }

    struct Probe(Rc<Cell<usize>>);
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    unsafe extern "C" fn dispose(ptr: *mut c_void) {
        drop(unsafe { Box::from_raw(ptr.cast::<RefCell<Probe>>()) });
    }

    fn native(count: &Rc<Cell<usize>>) -> (Handle, *mut c_void) {
        let ptr = Box::into_raw(Box::new(RefCell::new(Probe(count.clone())))).cast();
        let mut word = 0;
        assert_eq!(
            unsafe { xbn_sdk_v1_new_native(ptr, a(), dispose, &mut word) },
            OK
        );
        let owner = unsafe { Handle::from_owned_word(word) }.unwrap();
        (owner, ptr)
    }

    fn lookup(word: Word, token: *const c_void) -> (i32, *mut c_void) {
        let mut out = std::ptr::dangling_mut::<c_void>();
        let status = unsafe { xbn_sdk_v1_native_ptr(word, token, &mut out) };
        (status, out)
    }

    #[test]
    fn native_identity_and_failure_leave_output_and_ownership_unchanged() {
        let counter = Rc::new(Cell::new(0));
        let ptr = Box::into_raw(Box::new(RefCell::new(Probe(counter.clone())))).cast::<c_void>();
        let mut word = -19;
        let untouched = std::ptr::dangling_mut::<c_void>();
        assert_eq!(
            unsafe { xbn_sdk_v1_new_native(ptr, std::ptr::null(), dispose, &mut word) },
            INVALID
        );
        assert_eq!(word, -19);
        assert_eq!(
            unsafe { xbn_sdk_v1_new_native(ptr, a(), dispose, std::ptr::null_mut()) },
            INVALID
        );
        assert_eq!(
            unsafe { xbn_sdk_v1_new_native(std::ptr::null_mut(), a(), dispose, &mut word) },
            INVALID
        );
        assert_eq!(word, -19);
        assert_eq!(counter.get(), 0);
        // Failed registration did not consume the publisher-owned Box.
        assert_eq!(
            unsafe { xbn_sdk_v1_new_native(ptr, a(), dispose, &mut word) },
            OK
        );
        assert_eq!(lookup(word, a()), (OK, ptr));
        for token in [b(), other_owner(), std::ptr::null()] {
            assert_eq!(lookup(word, token), (INVALID, untouched));
        }
        assert_eq!(lookup(0, a()), (INVALID, untouched));
        assert_eq!(
            unsafe { xbn_sdk_v1_native_ptr(word, a(), std::ptr::null_mut()) },
            INVALID
        );
        let text = Handle::new(Object::Text("wrong kind".into()));
        assert_eq!(lookup(text.borrowed_word(), a()), (INVALID, untouched));
        drop(text);
        let borrowed = unsafe { object_at(&word) }.borrow_mut();
        assert_eq!(lookup(word, a()), (INVALID, untouched));
        drop(borrowed);
        assert_eq!(lookup(word, a()), (OK, ptr));
        unsafe { xb_release(word) };
        assert_eq!(counter.get(), 1);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn aliases_and_collection_slots_share_exactly_one_native_owner() {
        let counter = Rc::new(Cell::new(0));
        let (root, ptr) = native(&counter);
        assert!(!root.tracked);
        assert_eq!(root.borrow().gc_slot(0), None);
        let raw = root.borrowed_word();
        let alias = root.clone();
        let optional = Handle::new(Object::Optional(Value::Ref(root.clone())));
        let kind = StorageKind::Reference.element().as_leaf();
        let array = Handle::new(Object::Array(Array {
            elements: vec![Value::Ref(root.clone()), Value::Ref(root.clone())],
            shape: vec![2],
            element_storage: kind,
        }));
        let mut dict = Dict::empty_copy(StorageKind::Immediate.element(), kind);
        dict.insert_copy(Value::Word(7), Value::Ref(root.clone()))
            .unwrap();
        let dict = Handle::new(Object::Dict(dict));
        assert!(!optional.tracked && !array.tracked && !dict.tracked);
        drop(root);
        drop(alias);
        drop(optional);
        drop(array);
        assert_eq!(lookup(raw, a()), (OK, ptr));
        assert_eq!(counter.get(), 0);
        drop(dict);
        assert_eq!(counter.get(), 1);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn cycle_collection_releases_opaque_leaf_once() {
        let counter = Rc::new(Cell::new(0));
        let (leaf, _) = native(&counter);
        let root = Handle::new_classified(
            Object::Record(vec![Value::Ref(leaf), Value::Nullable(None)]),
            true,
        );
        {
            let back = Handle::new(Object::Optional(Value::Record(root.clone())));
            let mut object = root.borrow_mut();
            let Object::Record(fields) = &mut *object else {
                panic!("record")
            };
            fields[1] = Value::Nullable(Some(back));
        }
        let _ = gc::collect().unwrap();
        assert_eq!(counter.get(), 0);
        drop(root);
        let _ = gc::collect().unwrap();
        assert_eq!(counter.get(), 1);
        let _ = gc::collect().unwrap();
        assert_eq!(counter.get(), 1);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn opaque_payload_is_three_machine_words() {
        // The payload must fit inside the existing Object representation.
        assert_eq!(
            std::mem::size_of::<OpaqueNative>(),
            3 * std::mem::size_of::<usize>()
        );
        eprintln!("Object size: {}", std::mem::size_of::<Object>());
    }

    #[test]
    fn sharing_checks_identity_and_acquires_one_owner() {
        use crate::managed::ownership::observe;
        let counter = Rc::new(Cell::new(0));
        let (root, ptr) = native(&counter);
        let word = root.borrowed_word();
        let shares = || {
            let rc = unsafe { observe(word) };
            Rc::strong_count(&rc)
        };
        assert_eq!(shares(), 1);
        let mut out = -21;
        for token in [b(), other_owner(), std::ptr::null()] {
            assert_eq!(
                unsafe { xbn_sdk_v1_share_native(word, token, &mut out) },
                INVALID
            );
            assert_eq!(out, -21);
            assert_eq!(shares(), 1);
        }
        assert_eq!(
            unsafe { xbn_sdk_v1_share_native(0, a(), &mut out) },
            INVALID
        );
        assert_eq!(
            unsafe { xbn_sdk_v1_share_native(word, a(), std::ptr::null_mut()) },
            INVALID
        );
        assert_eq!(out, -21);
        let text = Handle::new(Object::Text("wrong kind".into()));
        assert_eq!(
            unsafe { xbn_sdk_v1_share_native(text.borrowed_word(), a(), &mut out) },
            INVALID
        );
        assert_eq!(out, -21);
        drop(text);
        let object = root.borrow_mut();
        assert_eq!(
            unsafe { xbn_sdk_v1_share_native(word, a(), &mut out) },
            INVALID
        );
        assert_eq!(out, -21);
        drop(object);
        assert_eq!(shares(), 1);

        assert_eq!(unsafe { xbn_sdk_v1_share_native(word, a(), &mut out) }, OK);
        assert_eq!(out, word);
        assert_eq!(shares(), 2);
        // Failure after the wrapper acquires an unpublished share releases
        // only that share, leaving the original live.
        unsafe { xb_release(out) };
        assert_eq!(shares(), 1);
        assert_eq!(lookup(word, a()), (OK, ptr));

        assert_eq!(unsafe { xbn_sdk_v1_share_native(word, a(), &mut out) }, OK);
        let alias = unsafe { Handle::from_owned_word(out) }.unwrap();
        drop(root);
        assert_eq!(lookup(alias.borrowed_word(), a()), (OK, ptr));
        assert_eq!(counter.get(), 0);

        // A collected cycle can hold another share of the same leaf without
        // reclaiming the still-rooted method result.
        let cycle = Handle::new_classified(
            Object::Record(vec![Value::Ref(alias.clone()), Value::Nullable(None)]),
            true,
        );
        {
            let back = Handle::new(Object::Optional(Value::Record(cycle.clone())));
            let mut object = cycle.borrow_mut();
            let Object::Record(fields) = &mut *object else {
                panic!("record")
            };
            fields[1] = Value::Nullable(Some(back));
        }
        drop(cycle);
        gc::collect().unwrap();
        assert_eq!(counter.get(), 0);
        assert_eq!(lookup(alias.borrowed_word(), a()), (OK, ptr));
        drop(alias);
        assert_eq!(counter.get(), 1);
        assert_eq!(xb_check_allocations(), 0);
    }
}
