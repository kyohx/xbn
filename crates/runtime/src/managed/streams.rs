use super::{Handle, Object, Value, Word, object, object_at, ownership};
use xb_abi::storage::{StorageKind, StreamStorage};
use xb_abi::{Operation, STREAM_ACTIVE, STREAM_YIELDED, VALUE_ERROR};

type Resume = unsafe extern "C" fn(
    frame: *mut Word,
    closing: Word,
    result: *mut Word,
    pending: *mut Word,
) -> i32;

struct Frame {
    words: Vec<Word>,
    managed_slots: &'static [usize],
}

impl Drop for Frame {
    fn drop(&mut self) {
        for &slot in self.managed_slots.iter().rev() {
            // The first word is the resumption point.
            let value = std::mem::take(&mut self.words[slot + 1]);
            unsafe { ownership::release(value) };
        }
    }
}

pub(super) struct Stream {
    resume: Resume,
    storage: StreamStorage,
    pub(super) frame_may_cycle: bool,
    frame: Option<Frame>,
    active: bool,
}

impl Stream {
    pub(super) fn gc_slot(&self, index: usize) -> Option<Word> {
        let frame = self.frame.as_ref()?;
        let &slot = frame.managed_slots.get(index)?;
        Some(frame.words[slot + 1])
    }

    pub(super) fn gc_pop(&mut self) -> Option<Word> {
        let frame = self.frame.as_mut()?;
        let (&slot, remaining) = frame.managed_slots.split_last()?;
        frame.managed_slots = remaining;
        Some(std::mem::take(&mut frame.words[slot + 1]))
    }

    pub(super) fn is_closed(&self) -> bool {
        // The frame is also absent while the resume function is running.
        !self.active && self.frame.is_none()
    }
}

/// The compiler supplies a native resume function, static slot metadata and live arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_stream_new(
    resume: Resume,
    frame_size: usize,
    managed_slots: *const usize,
    managed_count: usize,
    args: *const Word,
    argc: usize,
    stream_kind: Word,
) -> Word {
    let managed_slots = unsafe { std::slice::from_raw_parts(managed_slots, managed_count) };
    let args = unsafe { std::slice::from_raw_parts(args, argc) };
    let mut words = vec![0; frame_size];
    words[1..1 + argc].copy_from_slice(args);
    for &slot in managed_slots.iter().filter(|&&slot| slot < argc) {
        unsafe { ownership::retain(words[slot + 1]) };
    }
    let storage = StreamStorage::from_word(stream_kind);
    object(Object::Stream(Stream {
        resume,
        storage,
        // Old factories have no leaf bit and keep the conservative behavior.
        frame_may_cycle: storage.frame_may_cycle() && !managed_slots.is_empty(),
        frame: Some(Frame {
            words,
            managed_slots,
        }),
        active: false,
    }))
}

/// The generated loop calls Begin once before installing its cleanup, then Next and Close.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_stream_op(
    operation: Word,
    args: *const Word,
    len: usize,
    result: *mut Word,
    pending: *mut Word,
) -> i32 {
    let args = unsafe { std::slice::from_raw_parts(args, len) };
    let cell = unsafe { object_at(&args[0]) };
    let mut object_ref = cell.borrow_mut();
    let Object::Stream(stream) = &mut *object_ref else {
        if let Object::FileLines(lines) = &mut *object_ref {
            let (status, value) = lines.operation(Operation::from_word(operation));
            unsafe { result.write(value) };
            return status;
        }
        if matches!(*object_ref, Object::NativeStream(_)) {
            return unsafe {
                super::library_sdk::native_stream_operation(
                    cell,
                    object_ref,
                    Operation::from_word(operation),
                    result,
                    pending,
                )
            };
        }
        unreachable!("stream ABI requires a stream");
    };
    let closing = match Operation::from_word(operation) {
        Some(Operation::StreamBegin) => {
            if stream.active {
                return STREAM_ACTIVE;
            }
            stream.active = stream.frame.is_some();
            return 0;
        }
        Some(Operation::StreamNext | Operation::StreamPoll) => false,
        Some(Operation::StreamClose) => true,
        _ => return VALUE_ERROR,
    };

    let mut yielded = 0;
    let mut status = 0;
    if let Some(mut frame) = stream.frame.take() {
        // The shares now belong to the running frame, not to the stream.
        // A safepoint in resume must see them as external roots.
        cell.changed();
        let resume = stream.resume;
        let storage = stream.storage;
        // Generated code may refer to this stream through a different owner.
        drop(object_ref);
        if !closing || frame.words[0] != 0 {
            status = unsafe {
                resume(
                    frame.words.as_mut_ptr(),
                    Word::from(closing),
                    &mut yielded,
                    pending,
                )
            };
        }
        let mut object_ref = cell.borrow_mut();
        let Object::Stream(stream) = &mut *object_ref else {
            unreachable!("stream object cannot change type");
        };
        if status == STREAM_YIELDED {
            debug_assert!(!closing);
            stream.frame = Some(frame);
            cell.changed();
            if operation == Operation::StreamPoll as Word {
                // The consumer takes the owned word, including a yielded null.
                unsafe { result.write(yielded) };
                return STREAM_YIELDED;
            }
            // Older objects still expect the outer Optional from StreamNext.
            let value = match storage.yielded() {
                StorageKind::Immediate => Value::Word(yielded),
                StorageKind::Reference => {
                    Value::Ref(unsafe { Handle::from_owned_word(yielded) }.unwrap())
                }
                StorageKind::Record => {
                    Value::Record(unsafe { Handle::from_owned_word(yielded) }.unwrap())
                }
                StorageKind::Optional => {
                    Value::Nullable(unsafe { Handle::from_owned_word(yielded) })
                }
            };
            // The envelope distinguishes a yielded null from completion.
            unsafe { result.write(object(Object::Optional(value))) };
            return 0;
        }
        stream.active = false;
        drop(object_ref);
        drop(frame);
    }
    if status == 0 {
        unsafe { result.write(0) };
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn resume(_: *mut Word, _: Word, _: *mut Word, _: *mut Word) -> i32 {
        unreachable!()
    }

    // Exercise the historical StreamNext envelope with unflagged and leaf frames.
    #[test]
    fn legacy_next_keeps_a_yielded_null_distinct_from_completion() {
        unsafe extern "C" fn yield_null(
            frame: *mut Word,
            _: Word,
            out: *mut Word,
            _: *mut Word,
        ) -> i32 {
            unsafe {
                if *frame != 0 {
                    return 0;
                }
                *frame = 1;
                out.write(0);
            }
            STREAM_YIELDED
        }

        static SLOTS: [usize; 1] = [0];
        for (wire, tracked) in [(3, true), (259, false)] {
            let stream = unsafe {
                Handle::from_owned_word(xb_stream_new(
                    yield_null,
                    2,
                    SLOTS.as_ptr(),
                    1,
                    [0].as_ptr(),
                    1,
                    wire,
                ))
                .unwrap()
            };
            assert_eq!(stream.tracked, tracked);
            let args = [stream.borrowed_word()];
            let (mut result, mut pending) = (0, 0);
            let mut next = || {
                assert_eq!(
                    unsafe {
                        xb_stream_op(
                            Operation::StreamNext as Word,
                            args.as_ptr(),
                            1,
                            &mut result,
                            &mut pending,
                        )
                    },
                    0
                );
                unsafe { Handle::from_owned_word(result) }
            };
            let envelope = next().expect("yielded null is a value");
            assert!(matches!(
                *envelope.borrow(),
                Object::Optional(Value::Nullable(None))
            ));
            assert!(next().is_none());
        }
    }

    #[test]
    fn cycle_held_only_by_running_frame_lives_through_manual_collection() {
        use super::super::{Array, gc};
        use std::rc::Rc;

        unsafe extern "C" fn collect_while_running(
            frame: *mut Word,
            _: Word,
            out: *mut Word,
            _: *mut Word,
        ) -> i32 {
            // Managed slot 0 owns the array; the second word is a non-owning
            // test probe for the stream whose frame is executing now.
            let args = unsafe { std::slice::from_raw_parts(frame.add(1), 3) };
            let stream = unsafe { object_at(&args[1]) };
            let no_saved_frame = stream.borrow().gc_slot(0).is_none();
            while gc::pending() {
                if gc::collect().is_err() {
                    return VALUE_ERROR;
                }
            }
            let observer = unsafe { &*(args[2] as *const std::rc::Weak<ownership::Allocation>) };
            let still_live = observer
                .upgrade()
                .is_some_and(|node| node.borrow().gc_slot(0) == Some(args[0]));
            unsafe {
                out.write(Word::from(no_saved_frame && still_live));
            }
            STREAM_YIELDED
        }

        static SLOTS: [usize; 1] = [0];
        let array = Handle::new(Object::Array(Array {
            elements: vec![],
            shape: vec![1],
            element_storage: StorageKind::Reference.element(),
        }));
        let array_word = array.borrowed_word();
        let observer = Rc::downgrade(&*unsafe { ownership::observe(array_word) });
        if let Object::Array(a) = &mut *array.borrow_mut() {
            a.elements.push(Value::Ref(array.clone()));
        }
        let word = unsafe {
            xb_stream_new(
                collect_while_running,
                4,
                SLOTS.as_ptr(),
                1,
                [array_word, 0, std::ptr::from_ref(&observer) as Word].as_ptr(),
                3,
                0,
            )
        };
        let stream = unsafe { Handle::from_owned_word(word) }.unwrap();
        if let Object::Stream(s) = &mut *stream.borrow_mut() {
            s.frame.as_mut().unwrap().words[2] = word;
        }
        drop(array);
        let mut result = 0;
        let mut pending = 0;
        assert_eq!(
            unsafe {
                xb_stream_op(
                    Operation::StreamPoll as Word,
                    [word].as_ptr(),
                    1,
                    &mut result,
                    &mut pending,
                )
            },
            STREAM_YIELDED
        );
        assert_eq!(result, 1);
        assert_eq!(stream.borrow().gc_slot(0), Some(array_word));
        drop(stream);
        while gc::pending() {
            gc::collect().unwrap();
        }
        assert_eq!(observer.strong_count(), 0);
    }

    #[test]
    fn frame_scans_only_managed_slots_and_transfers_each_share_once() {
        static SLOTS: [usize; 3] = [0, 2, 3];
        let owner = Handle::new(Object::Text("frame".into()));
        let word = owner.borrowed_word();
        let stream = unsafe {
            xb_stream_new(
                resume,
                5,
                SLOTS.as_ptr(),
                3,
                [word, word, word, 0].as_ptr(),
                4,
                0,
            )
        };
        let stream = unsafe { Handle::from_owned_word(stream) }.unwrap();
        let mut stream = stream.borrow_mut();
        assert_eq!(stream.gc_slot(0), Some(word));
        assert_eq!(stream.gc_slot(1), Some(word));
        assert_eq!(stream.gc_slot(2), Some(0));
        assert_eq!(stream.gc_slot(3), None);
        assert_eq!(stream.gc_pop(), Some(0));
        for _ in 0..2 {
            let share = stream.gc_pop().unwrap();
            assert_eq!(share, word);
            unsafe { ownership::release(share) };
        }
        assert_eq!(stream.gc_pop(), None);
        assert_eq!(owner.borrowed_word(), word);
    }
}
