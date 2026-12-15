use super::{Handle, Object, Value, Word, object, object_at, ownership};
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
    element_kind: Word,
    frame: Option<Frame>,
    active: bool,
}

impl Stream {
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
    element_kind: Word,
) -> Word {
    let managed_slots = unsafe { std::slice::from_raw_parts(managed_slots, managed_count) };
    let args = unsafe { std::slice::from_raw_parts(args, argc) };
    let mut words = vec![0; frame_size];
    words[1..1 + argc].copy_from_slice(args);
    for &slot in managed_slots.iter().filter(|&&slot| slot < argc) {
        unsafe { ownership::retain(words[slot + 1]) };
    }
    object(Object::Stream(Stream {
        resume,
        element_kind,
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
        let resume = stream.resume;
        let kind = stream.element_kind;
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
            if operation == Operation::StreamPoll as Word {
                // The consumer takes the owned word, including a yielded null.
                unsafe { result.write(yielded) };
                return STREAM_YIELDED;
            }
            // Older objects still expect the outer Optional from StreamNext.
            let value = match kind {
                0 => Value::Word(yielded),
                1 => Value::Ref(unsafe { Handle::from_owned_word(yielded) }.unwrap()),
                2 => Value::Record(unsafe { Handle::from_owned_word(yielded) }.unwrap()),
                3 => Value::Nullable(unsafe { Handle::from_owned_word(yielded) }),
                _ => unreachable!("invalid stream element storage kind"),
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
