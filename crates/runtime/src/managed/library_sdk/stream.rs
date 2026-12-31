//! A Rust iterator owns only publisher data, never XBN graph edges.
use super::super::{Handle, Object, Value, Word, object, ownership::Allocation};
use std::{cell::RefMut, ffi::c_void, ptr::NonNull};
use xb_abi::library::copy::{INVALID, OK};
use xb_abi::storage::StorageKind;
use xb_abi::{EXCEPTION_SIGNAL, Operation, STREAM_ACTIVE, STREAM_YIELDED, VALUE_ERROR};

type Pull = unsafe extern "C" fn(*mut c_void, Word, *mut Word) -> i32;
type Dispose = unsafe extern "C" fn(*mut c_void);

struct IteratorOwner {
    pointer: NonNull<c_void>,
    pull: Pull,
    dispose: Dispose,
}

impl Drop for IteratorOwner {
    fn drop(&mut self) {
        // As with opaque Rust values, only the publisher can free its
        // allocation. The SDK destructor contains ordinary Rust unwind.
        unsafe { (self.dispose)(self.pointer.as_ptr()) };
    }
}

pub(in crate::managed) struct NativeStream {
    state: Option<IteratorOwner>,
    storage: StorageKind,
    active: bool,
    busy: bool,
}

impl NativeStream {
    pub(in crate::managed) fn is_closed(&self) -> bool {
        self.state.is_none() && !self.busy
    }
}

/// Register a thread-confined iterator without pulling an element.
///
/// # Safety
/// The nonnull pointer is the publisher's unique allocation. Pull and
/// dispose are its paired, non-unwinding functions and cannot re-enter XBN.
/// Pull transfers one owned word only on STREAM_YIELDED (including optional
/// null), sets pending on EXCEPTION_SIGNAL, or returns 0 at exhaustion.
/// The storage word describes each yielded representation. On success the
/// runtime consumes the allocation and writes one owned stream reference.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_new_stream(
    ptr: *mut c_void,
    pull: Pull,
    dispose: Dispose,
    storage: Word,
    out: *mut Word,
) -> i32 {
    let Some(pointer) = NonNull::new(ptr) else {
        return INVALID;
    };
    if out.is_null() {
        return INVALID;
    }
    let storage = match storage {
        0 => StorageKind::Immediate,
        1 => StorageKind::Reference,
        3 => StorageKind::Optional,
        _ => return INVALID,
    };
    // A safe iterator cannot capture scoped XBN views or native references.
    // It is a leaf even when each yielded value has managed storage.
    let owner = Handle::new_classified(
        Object::NativeStream(NativeStream {
            state: Some(IteratorOwner {
                pointer,
                pull,
                dispose,
            }),
            storage,
            active: false,
            busy: false,
        }),
        false,
    );
    unsafe { out.write(owner.into_word()) };
    OK
}

/// # Safety
/// The caller keeps cell rooted throughout the operation. Result and pending
/// are writable ABI slots and object_ref is the borrow of this same cell.
#[inline(never)]
pub(in crate::managed) unsafe fn native_stream_operation(
    cell: &Allocation,
    mut object_ref: RefMut<'_, Object>,
    operation: Option<Operation>,
    result: *mut Word,
    pending: *mut Word,
) -> i32 {
    let Object::NativeStream(stream) = &mut *object_ref else {
        unreachable!("native stream ABI requires a native stream");
    };
    if stream.busy {
        return STREAM_ACTIVE;
    }
    let closing = match operation {
        Some(Operation::StreamBegin) => {
            if stream.active {
                return STREAM_ACTIVE;
            }
            stream.active = stream.state.is_some();
            return 0;
        }
        Some(Operation::StreamNext | Operation::StreamPoll) => false,
        Some(Operation::StreamClose) => true,
        _ => return VALUE_ERROR,
    };
    let Some(state) = stream.state.take() else {
        unsafe { result.write(0) };
        return 0;
    };
    let storage = stream.storage;
    stream.busy = true;
    // Run foreign code with no runtime payload borrow. The local state owns
    // the allocation until it is restored on yield or dropped on termination.
    drop(object_ref);
    let mut yielded = 0;
    let status = if closing {
        0
    } else {
        unsafe { (state.pull)(state.pointer.as_ptr(), pending as Word, &mut yielded) }
    };
    let status = match status {
        STREAM_YIELDED if storage == StorageKind::Reference && yielded == 0 => VALUE_ERROR,
        STREAM_YIELDED | EXCEPTION_SIGNAL | 0 => status,
        _ => VALUE_ERROR,
    };

    let mut object_ref = cell.borrow_mut();
    let Object::NativeStream(stream) = &mut *object_ref else {
        unreachable!("stream object cannot change type");
    };
    stream.busy = false;
    if status == STREAM_YIELDED {
        stream.state = Some(state);
        drop(object_ref);
        if operation == Some(Operation::StreamPoll) {
            unsafe { result.write(yielded) };
            return STREAM_YIELDED;
        }
        // Old generated XBN objects expect the StreamNext Optional envelope.
        // An optional null is a yielded value, not an absent outer envelope.
        let value = match storage {
            StorageKind::Immediate => Value::Word(yielded),
            StorageKind::Reference => {
                Value::Ref(unsafe { Handle::from_owned_word(yielded) }.unwrap())
            }
            StorageKind::Optional => Value::Nullable(unsafe { Handle::from_owned_word(yielded) }),
            StorageKind::Record => unreachable!("unsupported SDK stream storage"),
        };
        unsafe { result.write(object(Object::Optional(value))) };
        return 0;
    }

    stream.active = false;
    // Release the publisher allocation exactly once, including before any
    // first pull, at exhaustion, and when the conversion or iterator fails.
    drop(object_ref);
    drop(state);
    if status == 0 {
        unsafe { result.write(0) };
    }
    status
}

#[cfg(test)]
mod tests {
    use super::super::super::{
        gc, object_at,
        ownership::{xb_check_allocations, xb_release},
        streams::xb_stream_op,
    };
    use super::*;
    use std::{cell::Cell, rc::Rc};

    struct Probe {
        pulls: Rc<Cell<usize>>,
        drops: Rc<Cell<usize>>,
        last: usize,
        fail: bool,
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }

    unsafe extern "C" fn pull(ptr: *mut c_void, env: Word, out: *mut Word) -> i32 {
        let probe = unsafe { &mut *ptr.cast::<Probe>() };
        let n = probe.pulls.get();
        probe.pulls.set(n + 1);
        if n < probe.last {
            unsafe { out.write(n as Word) };
            STREAM_YIELDED
        } else if probe.fail {
            let message = b"iterator failure";
            unsafe { super::super::xbn_sdk_v1_fail(env, 1, message.as_ptr(), message.len()) }
        } else {
            0
        }
    }

    unsafe extern "C" fn dispose(ptr: *mut c_void) {
        drop(unsafe { Box::from_raw(ptr.cast::<Probe>()) });
    }

    fn stream(probe: Probe, storage: Word) -> Handle {
        let ptr = Box::into_raw(Box::new(probe)).cast();
        let mut word = 0;
        assert_eq!(
            unsafe { xbn_sdk_v1_new_stream(ptr, pull, dispose, storage, &mut word) },
            OK
        );
        unsafe { Handle::from_owned_word(word) }.unwrap()
    }

    fn op(owner: &Handle, op: Operation, pending: &mut Word) -> (i32, Word) {
        let mut out = -77;
        let status = unsafe {
            xb_stream_op(
                op as Word,
                [owner.borrowed_word()].as_ptr(),
                1,
                &mut out,
                pending,
            )
        };
        (status, out)
    }

    fn closed(owner: &Handle) -> bool {
        let object = owner.borrow();
        let Object::NativeStream(stream) = &*object else {
            unreachable!()
        };
        stream.is_closed()
    }

    #[test]
    fn lazy_alias_and_each_terminal_state_release_once() {
        for (last, fail, stop) in [(0, false, 0), (3, false, 0), (3, true, 0), (4, false, 2)] {
            let pulls = Rc::new(Cell::new(0));
            let drops = Rc::new(Cell::new(0));
            let owner = stream(
                Probe {
                    pulls: pulls.clone(),
                    drops: drops.clone(),
                    last,
                    fail,
                },
                0,
            );
            let alias = owner.clone();
            let mut pending = 0;
            assert!(!owner.tracked);
            assert!(!closed(&owner));
            assert_eq!(pulls.get(), 0);
            assert_eq!(op(&owner, Operation::StreamBegin, &mut pending).0, 0);
            assert_eq!(
                op(&alias, Operation::StreamBegin, &mut pending).0,
                STREAM_ACTIVE
            );
            assert_eq!(pulls.get(), 0);
            for n in 0..if stop == 0 { last } else { stop } {
                assert_eq!(
                    op(&alias, Operation::StreamPoll, &mut pending),
                    (STREAM_YIELDED, n as Word)
                );
                assert!(!closed(&owner));
                assert_eq!(pulls.get(), n + 1);
                assert_eq!(drops.get(), 0);
            }
            let status = if stop == 0 {
                op(&owner, Operation::StreamPoll, &mut pending).0
            } else {
                op(&owner, Operation::StreamClose, &mut pending).0
            };
            assert_eq!(status, if fail { EXCEPTION_SIGNAL } else { 0 });
            assert!(closed(&alias));
            assert_eq!(drops.get(), 1);
            if fail {
                assert_ne!(pending, 0);
                unsafe { xb_release(std::mem::take(&mut pending)) };
            } else {
                assert_eq!(pending, 0);
            }
            let pulled = pulls.get();
            assert_eq!(op(&owner, Operation::StreamBegin, &mut pending).0, 0);
            assert_eq!(op(&owner, Operation::StreamPoll, &mut pending), (0, 0));
            assert_eq!(op(&owner, Operation::StreamClose, &mut pending), (0, 0));
            assert_eq!(pulls.get(), pulled);
            drop(owner);
            drop(alias);
            assert_eq!(drops.get(), 1);
            assert_eq!(xb_check_allocations(), 0);
        }
    }

    #[test]
    fn legacy_optional_null_and_unstarted_gc_release() {
        let pulls = Rc::new(Cell::new(0));
        let drops = Rc::new(Cell::new(0));
        let make = |last| {
            stream(
                Probe {
                    pulls: pulls.clone(),
                    drops: drops.clone(),
                    last,
                    fail: false,
                },
                3,
            )
        };
        let owner = make(1);
        let mut pending = 0;
        let (status, outer) = op(&owner, Operation::StreamNext, &mut pending);
        assert_eq!(status, 0);
        let value = unsafe { Handle::from_owned_word(outer) }.unwrap();
        assert!(matches!(
            *value.borrow(),
            Object::Optional(Value::Nullable(None))
        ));
        drop(value);
        assert_eq!(op(&owner, Operation::StreamNext, &mut pending), (0, 0));
        assert_eq!(drops.get(), 1);
        drop(owner);
        let unstarted = make(10);
        let record = Handle::new(Object::Record(vec![
            Value::Ref(unstarted),
            Value::Nullable(None),
        ]));
        {
            let optional = Handle::new(Object::Optional(Value::Record(record.clone())));
            let mut record = record.borrow_mut();
            let Object::Record(fields) = &mut *record else {
                unreachable!()
            };
            fields[1] = Value::Nullable(Some(optional));
        }
        let _ = gc::collect().unwrap();
        assert_eq!(drops.get(), 1);
        drop(record);
        while gc::pending() {
            gc::collect().unwrap();
        }
        assert_eq!(drops.get(), 2);
        assert_eq!(pulls.get(), 2);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn registration_rejects_invalid_storage_without_consuming_owner() {
        let pulls = Rc::new(Cell::new(0));
        let drops = Rc::new(Cell::new(0));
        let ptr = Box::into_raw(Box::new(Probe {
            pulls: pulls.clone(),
            drops: drops.clone(),
            last: 1,
            fail: false,
        }))
        .cast();
        let mut out = -83;
        for storage in [-1, 2, 4, 256] {
            assert_eq!(
                unsafe { xbn_sdk_v1_new_stream(ptr, pull, dispose, storage, &mut out) },
                INVALID
            );
            assert_eq!(out, -83);
        }
        assert_eq!(
            unsafe { xbn_sdk_v1_new_stream(ptr, pull, dispose, 0, std::ptr::null_mut()) },
            INVALID
        );
        assert_eq!(
            unsafe { xbn_sdk_v1_new_stream(std::ptr::null_mut(), pull, dispose, 0, &mut out) },
            INVALID
        );
        assert_eq!(drops.get(), 0);
        unsafe { dispose(ptr) };
        assert_eq!(drops.get(), 1);
        assert_eq!(pulls.get(), 0);
        assert_eq!(out, -83);
    }

    #[test]
    fn operation_releases_payload_borrow_and_denies_active_pull_reentry() {
        struct BusyProbe {
            alias: Word,
            check: Rc<Cell<bool>>,
            dropped: Rc<Cell<bool>>,
        }
        unsafe extern "C" fn pull_busy(ptr: *mut c_void, _: Word, out: *mut Word) -> i32 {
            let probe = unsafe { &*ptr.cast::<BusyProbe>() };
            let cell = unsafe { object_at(&probe.alias) };
            let open = cell.try_borrow().is_ok_and(
                |object| matches!(&*object, Object::NativeStream(stream) if !stream.is_closed()),
            );
            if !open {
                return VALUE_ERROR;
            }
            // A synthetic ABI test exercises the busy guard independently of
            // the SDK, which does not expose re-entry to safe Rust callbacks.
            let mut pending = 0;
            let guarded = [
                Operation::StreamBegin,
                Operation::StreamPoll,
                Operation::StreamClose,
            ]
            .into_iter()
            .all(|op| {
                let mut untouched = -9;
                let status = unsafe {
                    xb_stream_op(
                        op as Word,
                        [probe.alias].as_ptr(),
                        1,
                        &mut untouched,
                        &mut pending,
                    )
                };
                status == STREAM_ACTIVE && untouched == -9
            });
            probe.check.set(guarded);
            unsafe { out.write(42) };
            STREAM_YIELDED
        }
        unsafe extern "C" fn dispose_busy(ptr: *mut c_void) {
            let probe = unsafe { Box::from_raw(ptr.cast::<BusyProbe>()) };
            // This test closes explicitly, so the outer word is still rooted
            // while disposing. The runtime payload must not be borrowed.
            let cell = unsafe { object_at(&probe.alias) };
            let closed = cell.try_borrow().is_ok_and(
                |object| matches!(&*object, Object::NativeStream(stream) if stream.is_closed()),
            );
            probe.dropped.set(closed);
        }

        let check = Rc::new(Cell::new(false));
        let dropped = Rc::new(Cell::new(false));
        let ptr = Box::into_raw(Box::new(BusyProbe {
            alias: 0,
            check: check.clone(),
            dropped: dropped.clone(),
        }));
        let mut word = 0;
        assert_eq!(
            unsafe { xbn_sdk_v1_new_stream(ptr.cast(), pull_busy, dispose_busy, 0, &mut word) },
            OK
        );
        let owner = unsafe { Handle::from_owned_word(word) }.unwrap();
        unsafe { (*ptr).alias = word };
        let mut pending = 0;
        assert_eq!(
            op(&owner, Operation::StreamPoll, &mut pending),
            (STREAM_YIELDED, 42)
        );
        assert!(check.get());
        assert_eq!(op(&owner, Operation::StreamClose, &mut pending), (0, 0));
        assert!(dropped.get());
        drop(owner);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn managed_yields_transfer_each_owner_to_the_consumer() {
        unsafe extern "C" fn pull_text(_: *mut c_void, _: Word, out: *mut Word) -> i32 {
            let text = object(Object::Text("yielded".into()));
            unsafe { out.write(text) };
            STREAM_YIELDED
        }

        for (operation, storage) in [(Operation::StreamPoll, 1), (Operation::StreamNext, 1)] {
            let drops = Rc::new(Cell::new(0));
            let ptr = Box::into_raw(Box::new(Probe {
                pulls: Rc::new(Cell::new(0)),
                drops: drops.clone(),
                last: 1,
                fail: false,
            }))
            .cast();
            let mut word = 0;
            assert_eq!(
                unsafe { xbn_sdk_v1_new_stream(ptr, pull_text, dispose, storage, &mut word) },
                OK
            );
            let owner = unsafe { Handle::from_owned_word(word) }.unwrap();
            let (status, result) = op(&owner, operation, &mut 0);
            assert_eq!(
                status,
                if operation == Operation::StreamPoll {
                    STREAM_YIELDED
                } else {
                    0
                }
            );
            let result = unsafe { Handle::from_owned_word(result) }.unwrap();
            assert_eq!(op(&owner, Operation::StreamClose, &mut 0), (0, 0));
            drop(owner);
            assert_eq!(drops.get(), 1);
            let text = if operation == Operation::StreamPoll {
                result
            } else {
                let text = match &*result.borrow() {
                    Object::Optional(Value::Ref(text)) => text.clone(),
                    _ => panic!("legacy envelope"),
                };
                drop(result);
                text
            };
            assert!(matches!(&*text.borrow(), Object::Text(text) if text.as_bytes() == b"yielded"));
            drop(text);
            assert_eq!(xb_check_allocations(), 0);
        }

        // A reference result cannot be zero. Reject it without publishing an
        // invalid handle, even though a generated typed adapter never yields it.
        let pulls = Rc::new(Cell::new(0));
        let drops = Rc::new(Cell::new(0));
        let owner = stream(
            Probe {
                pulls: pulls.clone(),
                drops: drops.clone(),
                last: 1,
                fail: false,
            },
            1,
        );
        assert_eq!(
            op(&owner, Operation::StreamPoll, &mut 0),
            (VALUE_ERROR, -77)
        );
        assert!(closed(&owner));
        assert_eq!(pulls.get(), 1);
        assert_eq!(drops.get(), 1);
        drop(owner);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn native_iterator_fits_existing_stream_payload() {
        assert!(size_of::<NativeStream>() <= size_of::<super::super::super::streams::Stream>());
        eprintln!("Object size: {}", size_of::<Object>());
    }
}
