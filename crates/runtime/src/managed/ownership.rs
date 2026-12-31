use super::{Object, Word, gc};
use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    ops::Deref,
    ptr::NonNull,
    rc::Rc,
};

type Raw = *const Allocation;

// The ABI word points to the Rc payload, never to a Rust borrow. GC metadata
// is independent of Object's borrow state: a slot can release its old value
// while the containing array (possibly that same allocation) is borrowed.
pub(super) struct Allocation {
    pub(super) value: RefCell<Object>,
    pub(super) tracked: bool,
    pub(super) ticket: Cell<Option<Box<gc::Ticket>>>,
    pub(super) trial: Cell<Option<NonNull<gc::Entry>>>,
    pub(super) next_drop: Cell<Word>,
}

impl Allocation {
    pub(super) fn changed(&self) {
        if self.trial.get().is_some() {
            gc::changed();
        }
    }
}

impl Deref for Allocation {
    type Target = RefCell<Object>;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

/// Temporarily views a known live allocation without acquiring a strong share.
pub(super) unsafe fn observe(word: Word) -> std::mem::ManuallyDrop<Rc<Allocation>> {
    std::mem::ManuallyDrop::new(unsafe { Rc::from_raw(word as Raw) })
}

/// One owned strong reference. A nonzero ABI word can carry the same ownership share.
pub(super) struct Handle {
    pointer: NonNull<Allocation>,
    // The pointer comes from Rc and must stay on the language thread.
    owner: PhantomData<Rc<Allocation>>,
}

impl Handle {
    pub(super) fn new(value: Object) -> Self {
        let tracked = value.gc_candidate();
        Self::new_classified(value, tracked)
    }
    pub(super) fn new_classified(value: Object, tracked: bool) -> Self {
        #[cfg(feature = "track-allocations")]
        LIVE.with(|count| count.set(count.get() + 1));
        // Allocate uncommon collector storage before assembling the payload.
        // Initialize in the final Rc allocation rather than copying a large
        // Object through two stack temporaries (notably in typed JSON decode).
        let ticket = tracked.then(gc::Ticket::new);
        let mut allocation = Rc::<Allocation>::new_uninit();
        Rc::get_mut(&mut allocation)
            .expect("a fresh Rc is unique")
            .write(Allocation {
                value: RefCell::new(value),
                tracked,
                ticket: Cell::new(ticket),
                trial: Cell::new(None),
                next_drop: Cell::new(0),
            });
        // The unique slot above was initialized exactly once.
        let allocation = unsafe { allocation.assume_init() };
        let pointer = NonNull::new(Rc::into_raw(allocation).cast_mut())
            .expect("Rc allocates a nonnull pointer");
        Self {
            pointer,
            owner: PhantomData,
        }
    }

    /// Adopts an existing share without changing the strong count. Zero is absent.
    pub(super) unsafe fn from_owned_word(word: Word) -> Option<Self> {
        NonNull::new(word as *mut Allocation).map(|pointer| Self {
            pointer,
            owner: PhantomData,
        })
    }

    /// Acquires a share from a live borrowed value, or returns None for zero.
    pub(super) unsafe fn acquire(word: Word) -> Option<Self> {
        unsafe { retain(word) };
        unsafe { Self::from_owned_word(word) }
    }

    /// Transfers the share to the caller, which now owns the returned word.
    pub(super) fn into_word(self) -> Word {
        let word = self.borrowed_word();
        std::mem::forget(self);
        word
    }

    pub(super) fn borrowed_word(&self) -> Word {
        self.pointer.as_ptr() as Word
    }
}

impl Clone for Handle {
    fn clone(&self) -> Self {
        unsafe { retain(self.borrowed_word()) };
        Self {
            pointer: self.pointer,
            owner: PhantomData,
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { release(self.borrowed_word()) };
    }
}

impl Deref for Handle {
    type Target = Allocation;

    fn deref(&self) -> &Self::Target {
        unsafe { self.pointer.as_ref() }
    }
}

/// The caller keeps the pointee alive for the lifetime of the returned borrow.
pub(super) unsafe fn object_at(word: &Word) -> &Allocation {
    unsafe { &*(*word as Raw) }
}

/// The word is null or points to a live Rc allocation.
pub(super) unsafe fn retain(word: Word) {
    if word != 0 {
        let allocation = unsafe { &*(word as Raw) };
        allocation.changed();
        unsafe { Rc::increment_strong_count(word as Raw) };
    }
}

/// Consumes one owned share, with zero treated as absent.
pub(super) unsafe fn release(word: Word) {
    if word != 0 {
        let allocation = unsafe { &*(word as Raw) };
        allocation.changed();
        if allocation.tracked {
            let rc = unsafe { observe(word) };
            if Rc::strong_count(&rc) > 1 + usize::from(allocation.trial.get().is_some()) {
                gc::candidate(&rc);
            }
        }
        unsafe { Rc::decrement_strong_count(word as Raw) };
    }
}

#[cfg(feature = "track-allocations")]
thread_local! {
    static LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "track-allocations")]
impl Drop for Allocation {
    fn drop(&mut self) {
        let _ = LIVE.try_with(|count| count.set(count.get() - 1));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn xb_check_allocations() -> i32 {
    #[cfg(feature = "track-allocations")]
    {
        use std::io::{self, Write};

        let live = LIVE.with(std::cell::Cell::get);
        if live != 0 {
            let _ = writeln!(
                io::stderr().lock(),
                "ランタイム検証: 生存オブジェクト {live} 件"
            );
            return 1;
        }
    }
    0
}

/// The pointer must be null or an already owned live reference of the generated program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_retain(value: Word) {
    unsafe { retain(value) };
}

/// The pointer must be null or an owned live reference. Consumes one ownership share.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_release(value: Word) {
    unsafe { release(value) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::ManuallyDrop;

    #[test]
    fn owned_words_transfer_shares_and_borrowed_words_acquire_them() {
        let handle = Handle::new(Object::Text("owned".into()));
        let raw = handle.borrowed_word() as Raw;
        let observer = ManuallyDrop::new(unsafe { Rc::from_raw(raw) });
        let weak = Rc::downgrade(&observer);
        assert_eq!(weak.strong_count(), 1);

        let word = handle.into_word();
        let owner = unsafe { Handle::from_owned_word(word) }.unwrap();
        assert_eq!(weak.strong_count(), 1);
        let copy = owner.clone();
        let acquired = unsafe { Handle::acquire(word) }.unwrap();
        assert_eq!(weak.strong_count(), 3);

        unsafe { xb_retain(word) };
        assert_eq!(weak.strong_count(), 4);
        unsafe { xb_release(word) };
        drop((owner, copy));
        assert_eq!(weak.strong_count(), 1);
        drop(acquired);
        assert_eq!(weak.strong_count(), 0);

        assert!(unsafe { Handle::acquire(0) }.is_none());
        assert!(unsafe { Handle::from_owned_word(0) }.is_none());
        unsafe { xb_release(0) };
    }
}
