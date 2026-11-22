use super::{Object, Word};
use std::{cell::RefCell, marker::PhantomData, ops::Deref, ptr::NonNull, rc::Rc};

type Raw = *const RefCell<Object>;

/// One owned strong reference. A nonzero ABI word can carry the same ownership share.
pub(super) struct Handle {
    pointer: NonNull<RefCell<Object>>,
    // The pointer comes from Rc and must stay on the language thread.
    owner: PhantomData<Rc<RefCell<Object>>>,
}

impl Handle {
    pub(super) fn new(value: Object) -> Self {
        #[cfg(feature = "track-allocations")]
        LIVE.with(|count| count.set(count.get() + 1));
        let pointer = NonNull::new(Rc::into_raw(Rc::new(RefCell::new(value))).cast_mut())
            .expect("Rc allocates a nonnull pointer");
        Self {
            pointer,
            owner: PhantomData,
        }
    }

    /// Adopts an existing share without changing the strong count. Zero is absent.
    pub(super) unsafe fn from_owned_word(word: Word) -> Option<Self> {
        NonNull::new(word as *mut RefCell<Object>).map(|pointer| Self {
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
    type Target = RefCell<Object>;

    fn deref(&self) -> &Self::Target {
        unsafe { self.pointer.as_ref() }
    }
}

/// The caller keeps the pointee alive for the lifetime of the returned borrow.
pub(super) unsafe fn object_at(word: &Word) -> &RefCell<Object> {
    unsafe { &*(*word as Raw) }
}

/// The word is null or points to a live Rc allocation.
pub(super) unsafe fn retain(word: Word) {
    if word != 0 {
        unsafe { Rc::increment_strong_count(word as Raw) };
    }
}

/// Consumes one owned share, with zero treated as absent.
pub(super) unsafe fn release(word: Word) {
    if word != 0 {
        unsafe { Rc::decrement_strong_count(word as Raw) };
    }
}

#[cfg(feature = "track-allocations")]
thread_local! {
    static LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "track-allocations")]
impl Drop for Object {
    fn drop(&mut self) {
        LIVE.with(|count| count.set(count.get() - 1));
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
    use std::mem::ManuallyDrop;

    #[test]
    fn owned_words_transfer_shares_and_borrowed_words_acquire_them() {
        let handle = Handle::new(Object::Text(String::from("owned")));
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
