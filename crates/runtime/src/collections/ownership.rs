use super::{Object, Word, gc};
use std::{
    cell::{Cell, RefCell},
    mem::{self, ManuallyDrop},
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

// An ABI word points to the payload, not to an Rc handle. Neither owned nor
// borrowed words may leave the language thread.
pub(super) fn borrowed_rc_word(rc: &Rc<Allocation>) -> Word {
    // SAFETY: into_raw consumes the bitwise copy without running its destructor.
    // The word adds no strong share. At least one strong share must keep the
    // allocation alive through its last use; GC protection can take over from
    // the original Rc. Adopting or releasing a share through this word requires
    // a separate transfer of ownership. Use into_raw because observers use from_raw.
    Rc::into_raw(unsafe { std::ptr::read(rc) }) as Word
}

/// Views a live allocation without acquiring a share.
///
/// # Safety
/// The word must originate from Rc::into_raw on this thread. An owner must
/// keep it alive for the entire observation. Do not drop the wrapped Rc.
pub(super) unsafe fn observe(word: Word) -> ManuallyDrop<Rc<Allocation>> {
    ManuallyDrop::new(unsafe { Rc::from_raw(word as Raw) })
}

/// Owns one strong share on the language thread (Rc is neither Send nor Sync).
pub(super) struct Handle(Rc<Allocation>);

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
        // SAFETY: the unique slot above was initialized exactly once.
        Self(unsafe { allocation.assume_init() })
    }

    /// Adopts an existing share without changing its strong count. Zero is absent.
    ///
    /// # Safety
    /// A nonzero word must transfer one live share from into_word or retain on
    /// this thread. The previous owner may not release that share again.
    pub(super) unsafe fn from_owned_word(word: Word) -> Option<Self> {
        (word != 0).then(|| Self(unsafe { Rc::from_raw(word as Raw) }))
    }

    /// Acquires a share from a borrowed word. Zero is absent.
    ///
    /// # Safety
    /// A nonzero word must identify a live allocation on this thread, as for observe.
    pub(super) unsafe fn acquire(word: Word) -> Option<Self> {
        (word != 0).then(|| {
            let rc = unsafe { observe(word) };
            Self::share(&rc)
        })
    }

    fn share(rc: &Rc<Allocation>) -> Self {
        rc.changed();
        Self(Rc::clone(rc))
    }

    /// Transfers the existing share without firing a GC change notification.
    pub(super) fn into_word(self) -> Word {
        let word = self.borrowed_word();
        mem::forget(self);
        word
    }

    /// The word borrows this allocation; it neither owns nor releases a share.
    pub(super) fn borrowed_word(&self) -> Word {
        borrowed_rc_word(&self.0)
    }
}

impl Clone for Handle {
    fn clone(&self) -> Self {
        Self::share(&self.0)
    }
}

fn before_release(rc: &Rc<Allocation>) {
    rc.changed();
    // The trial holds one protection share, not a language-level owner.
    if rc.tracked && Rc::strong_count(rc) > 1 + usize::from(rc.trial.get().is_some()) {
        gc::candidate(rc);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        before_release(&self.0);
        // Rust drops the Rc field after this hook and releases exactly one share.
    }
}

impl Deref for Handle {
    type Target = Allocation;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// # Safety
/// The word must be a nonzero live allocation on this thread, and its owner
/// must keep it alive for the lifetime of the returned borrow.
pub(super) unsafe fn object_at(word: &Word) -> &Allocation {
    unsafe { &*(*word as Raw) }
}

/// # Safety
/// Same borrowed-word contract as acquire. The caller must release the new share.
pub(super) unsafe fn retain(word: Word) {
    mem::forget(unsafe { Handle::acquire(word) });
}

/// # Safety
/// Same owned-word contract as from_owned_word: consumes one share, if nonzero.
pub(super) unsafe fn release(word: Word) {
    if word != 0 {
        let rc = unsafe { observe(word) };
        before_release(&rc);
        // Keep the hot ABI path direct. Materializing a Handle here adds a
        // drop-glue call even when another strong owner keeps the object alive.
        // SAFETY: the caller transferred one share and observation has ended.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_words_transfer_shares_and_borrowed_words_acquire_them() {
        let handle = Handle::new(Object::Text("owned".into()));
        assert_eq!(size_of::<Handle>(), size_of::<Word>());
        assert_eq!(size_of::<Option<Handle>>(), size_of::<Word>());
        let weak = Rc::downgrade(&handle.0);
        let borrowed = handle.borrowed_word();
        assert_eq!(weak.strong_count(), 1);

        let word = handle.into_word();
        assert_eq!(borrowed, word);
        let owner = unsafe { Handle::from_owned_word(word) }.unwrap();
        assert_eq!(weak.strong_count(), 1);
        let copy = owner.clone();
        let acquired = unsafe { Handle::acquire(word) }.unwrap();
        assert_eq!(weak.strong_count(), 3);

        unsafe { super::super::xb_retain(word) };
        assert_eq!(weak.strong_count(), 4);
        unsafe { super::super::xb_release(word) };
        drop((owner, copy));
        assert_eq!(weak.strong_count(), 1);
        drop(acquired);
        assert_eq!(weak.strong_count(), 0);

        assert!(unsafe { Handle::acquire(0) }.is_none());
        assert!(unsafe { Handle::from_owned_word(0) }.is_none());
        unsafe { super::super::xb_release(0) };
    }
}
