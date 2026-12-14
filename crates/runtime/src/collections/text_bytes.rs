use super::*;
use std::{cell::Cell, ops::Deref};

pub(super) struct Text {
    value: String,
    character_count: Cell<usize>,
}

impl Text {
    // A string's length is bounded by isize::MAX bytes.
    const UNCOUNTED: usize = usize::MAX;

    pub(super) fn as_str(&self) -> &str {
        self.value.as_str()
    }

    fn character_count(&self) -> usize {
        let cached = self.character_count.get();
        if cached != Self::UNCOUNTED {
            return cached;
        }
        let count = self.value.chars().count();
        self.character_count.set(count);
        count
    }
}

impl From<String> for Text {
    fn from(value: String) -> Self {
        Self {
            value,
            character_count: Cell::new(Self::UNCOUNTED),
        }
    }
}

impl From<&str> for Text {
    fn from(value: &str) -> Self {
        value.to_owned().into()
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

// Argument handles and literal pointers come from type-checked generated code.
pub(super) unsafe fn execute(operation: Operation, args: &[Word]) -> Result<Word, i32> {
    match operation {
        Operation::TextLiteral | Operation::BytesLiteral => {
            let bytes =
                unsafe { std::slice::from_raw_parts(args[0] as *const u8, args[1] as usize) }
                    .to_vec();
            return if operation == Operation::BytesLiteral {
                Ok(object(Object::Bytes(bytes)))
            } else {
                let text = String::from_utf8(bytes).map_err(|_| VALUE_ERROR)?;
                Ok(object(Object::Text(text.into())))
            };
        }
        _ => {}
    }
    if args[0] == 0 {
        return Err(VALUE_ERROR);
    }
    let receiver = unsafe { object_at(&args[0]) };
    // Only a compiler-proven private temporary carries this extra flag.
    // Ordinary calls keep their copy semantics, including aliased receivers.
    match (operation, args) {
        (Operation::Encode, [_, 1]) => {
            let mut data = receiver.borrow_mut();
            let Object::Text(text) = &mut *data else {
                return Err(VALUE_ERROR);
            };
            let value: String = std::mem::take(&mut text.value).into();
            text.character_count.set(Text::UNCOUNTED);
            return Ok(object(Object::Bytes(value.into_bytes())));
        }
        (Operation::Decode, [_, 1]) => {
            let mut data = receiver.borrow_mut();
            let Object::Bytes(bytes) = &mut *data else {
                return Err(VALUE_ERROR);
            };
            let text = String::from_utf8(std::mem::take(bytes)).map_err(|_| VALUE_ERROR)?;
            return Ok(object(Object::Text(text.into())));
        }
        (Operation::Slice, [_, start, count, 1]) => {
            let mut data = receiver.borrow_mut();
            let Object::Bytes(bytes) = &mut *data else {
                return Err(VALUE_ERROR);
            };
            let range = range(*start, *count, bytes.len())?;
            // Do not keep an arbitrarily large allocation alive for a small slice.
            let result = if range.start == 0 && bytes.capacity() <= range.len().saturating_mul(2) {
                bytes.truncate(range.len());
                std::mem::take(bytes)
            } else {
                bytes[range].to_vec()
            };
            return Ok(object(Object::Bytes(result)));
        }
        _ => {}
    }
    match operation {
        Operation::Concat | Operation::TextEqual | Operation::TextNotEqual => {
            let right = unsafe { object_at(&args[1]) }.borrow();
            let left = receiver.borrow();
            let (Object::Text(left), Object::Text(right)) = (&*left, &*right) else {
                return Err(VALUE_ERROR);
            };
            match operation {
                Operation::Concat => {
                    let mut text = String::new();
                    let size = left.len().checked_add(right.len()).ok_or(SIZE_OVERFLOW)?;
                    text.try_reserve_exact(size).map_err(|_| SIZE_OVERFLOW)?;
                    text.push_str(left);
                    text.push_str(right);
                    Ok(object(Object::Text(text.into())))
                }
                Operation::TextEqual => Ok(Word::from(left.as_str() == right.as_str())),
                Operation::TextNotEqual => Ok(Word::from(left.as_str() != right.as_str())),
                _ => unreachable!(),
            }
        }
        Operation::TextLen | Operation::CharAt | Operation::Substr | Operation::Encode => {
            let data = receiver.borrow();
            let Object::Text(text) = &*data else {
                return Err(VALUE_ERROR);
            };
            match operation {
                Operation::TextLen => Ok(text.character_count() as Word),
                Operation::CharAt | Operation::Substr => {
                    let count = if operation == Operation::CharAt {
                        1
                    } else {
                        args[2]
                    };
                    Ok(object(Object::Text(
                        text_range(text, args[1], count)?.into(),
                    )))
                }
                Operation::Encode => Ok(object(Object::Bytes(text.as_bytes().to_vec()))),
                _ => unreachable!(),
            }
        }
        Operation::Decode | Operation::Slice => {
            let data = receiver.borrow();
            let Object::Bytes(bytes) = &*data else {
                return Err(VALUE_ERROR);
            };
            if operation == Operation::Decode {
                let text = std::str::from_utf8(bytes).map_err(|_| VALUE_ERROR)?;
                Ok(object(Object::Text(text.into())))
            } else {
                let range = range(args[1], args[2], bytes.len())?;
                Ok(object(Object::Bytes(bytes[range].to_vec())))
            }
        }
        _ => Err(VALUE_ERROR),
    }
}

fn text_range(text: &str, start: Word, count: Word) -> Result<&str, i32> {
    // The byte length is an upper bound on the number of code points.
    let indices = range(start, count, text.len())?;
    let mut chars = text.chars();
    // Consume exactly the requested number of code points at each step.
    // Exhaustion just after consuming the last code point is a valid boundary.
    skip_chars(&mut chars, indices.start)?;
    let suffix = chars.as_str();
    skip_chars(&mut chars, indices.len())?;
    Ok(&suffix[..suffix.len() - chars.as_str().len()])
}

fn skip_chars(chars: &mut std::str::Chars<'_>, count: usize) -> Result<(), i32> {
    // Chars::nth can skip whole blocks for long spans. For short spans,
    // consuming characters directly avoids its per-byte skip loop.
    if count <= 32 {
        for _ in 0..count {
            chars.next().ok_or(INDEX_ERROR)?;
        }
    } else {
        chars.nth(count - 1).ok_or(INDEX_ERROR)?;
    }
    Ok(())
}

fn range(start: Word, count: Word, len: usize) -> Result<std::ops::Range<usize>, i32> {
    let start = usize::try_from(start).map_err(|_| INDEX_ERROR)?;
    let count = usize::try_from(count).map_err(|_| INDEX_ERROR)?;
    let end = start
        .checked_add(count)
        .filter(|&end| end <= len)
        .ok_or(INDEX_ERROR)?;
    Ok(start..end)
}

pub(super) fn byte(value: Word) -> Result<u8, i32> {
    u8::try_from(value).map_err(|_| VALUE_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise the exported ABI as well as the extracted implementation. A failed
    // operation must not publish a result or replace the pending exception word.
    fn call(op: Operation, args: &[Word]) -> Result<Word, i32> {
        let mut result = -123;
        let mut pending = 0;
        let status = unsafe {
            xb_collection_op(
                op as Word,
                args.as_ptr(),
                args.len(),
                &mut result,
                &mut pending,
            )
        };
        assert_eq!(pending, 0);
        if status == 0 {
            Ok(result)
        } else {
            assert_eq!(result, -123);
            Err(status)
        }
    }

    fn owned(op: Operation, args: &[Word]) -> Handle {
        unsafe { Handle::from_owned_word(call(op, args).unwrap()) }.unwrap()
    }

    fn text_value(handle: &Handle) -> String {
        let value = handle.borrow();
        let Object::Text(text) = &*value else {
            panic!("expected text")
        };
        text.as_str().to_owned()
    }

    fn byte_value(handle: &Handle) -> Vec<u8> {
        let value = handle.borrow();
        let Object::Bytes(bytes) = &*value else {
            panic!("expected bytes")
        };
        bytes.clone()
    }

    #[test]
    fn text_len_is_lazy_and_shared_by_aliases() {
        for (input, characters) in [("", 0), ("日本😀e\u{301}", 5)] {
            let handle = Handle::new(Object::Text(input.into()));
            let alias = handle.clone();
            let equal = Handle::new(Object::Text(input.into()));
            let value = handle.borrow();
            let Object::Text(text) = &*value else {
                panic!("expected text")
            };
            assert_eq!(
                call(Operation::Len, &[handle.borrowed_word()]),
                Ok(input.len() as Word)
            );
            assert_eq!(text.character_count.get(), Text::UNCOUNTED);
            assert_eq!(
                call(Operation::TextLen, &[alias.borrowed_word()]),
                Ok(characters)
            );
            assert_eq!(text.character_count.get(), characters as usize);
            assert_eq!(
                call(Operation::TextLen, &[handle.borrowed_word()]),
                Ok(characters)
            );
            assert_eq!(
                call(
                    Operation::TextEqual,
                    &[handle.borrowed_word(), equal.borrowed_word()]
                ),
                Ok(1)
            );
        }
    }

    #[test]
    fn text_ranges_use_code_points_and_accept_an_empty_range_at_the_end() {
        let text = Handle::new(Object::Text("A😀éB".into()));
        let word = text.borrowed_word();
        assert_eq!(call(Operation::TextLen, &[word]), Ok(4));
        assert_eq!(call(Operation::Len, &[word]), Ok(8));
        assert_eq!(text_value(&owned(Operation::CharAt, &[word, 0])), "A");
        assert_eq!(text_value(&owned(Operation::CharAt, &[word, 1])), "😀");
        assert_eq!(text_value(&owned(Operation::CharAt, &[word, 3])), "B");
        assert_eq!(text_value(&owned(Operation::Substr, &[word, 1, 2])), "😀é");
        assert_eq!(text_value(&owned(Operation::Substr, &[word, 1, 3])), "😀éB");
        assert_eq!(text_value(&owned(Operation::Substr, &[word, 4, 0])), "");
        for args in [
            [word, -1, 0],
            [word, 0, -1],
            [word, 3, 2],
            [word, 5, 0],
            [word, 1, i64::MAX],
        ] {
            assert_eq!(call(Operation::Substr, &args), Err(INDEX_ERROR));
        }
        assert_eq!(call(Operation::CharAt, &[word, 4]), Err(INDEX_ERROR));
        assert_eq!(call(Operation::CharAt, &[word, -1]), Err(INDEX_ERROR));
        assert_eq!(call(Operation::TextLen, &[0]), Err(VALUE_ERROR));

        let empty = Handle::new(Object::Text("".into()));
        let word = empty.borrowed_word();
        assert_eq!(text_value(&owned(Operation::Substr, &[word, 0, 0])), "");
        assert_eq!(call(Operation::Substr, &[word, 1, 0]), Err(INDEX_ERROR));
        assert_eq!(call(Operation::Substr, &[word, 0, 1]), Err(INDEX_ERROR));
        assert_eq!(call(Operation::CharAt, &[word, 0]), Err(INDEX_ERROR));
    }

    #[test]
    fn longer_text_ranges_stop_at_the_same_utf8_boundaries() {
        for count in [32, 33] {
            let text = Handle::new(Object::Text(format!("{}😀", "日".repeat(count)).into()));
            let word = text.borrowed_word();
            let index = count as Word;
            assert_eq!(text_value(&owned(Operation::CharAt, &[word, index])), "😀");
            assert_eq!(
                text_value(&owned(Operation::Substr, &[word, 1, index])),
                format!("{}😀", "日".repeat(count - 1))
            );
            assert_eq!(
                call(Operation::Substr, &[word, 0, index + 2]),
                Err(INDEX_ERROR)
            );
        }
    }

    #[test]
    fn literals_copy_input_and_only_text_requires_utf8() {
        let mut input = b"a\0b".to_vec();
        let args = [input.as_ptr() as Word, input.len() as Word];
        let text = owned(Operation::TextLiteral, &args);
        let bytes = owned(Operation::BytesLiteral, &args);
        input.fill(b'x');
        assert_eq!(text_value(&text), "a\0b");
        assert_eq!(byte_value(&bytes), b"a\0b");
        let invalid = [0xffu8];
        let args = [invalid.as_ptr() as Word, invalid.len() as Word];
        assert_eq!(call(Operation::TextLiteral, &args), Err(VALUE_ERROR));
        assert_eq!(byte_value(&owned(Operation::BytesLiteral, &args)), invalid);
        let empty = [invalid.as_ptr() as Word, 0];
        assert_eq!(text_value(&owned(Operation::TextLiteral, &empty)), "");
        assert!(byte_value(&owned(Operation::BytesLiteral, &empty)).is_empty());
    }

    #[test]
    fn text_concatenation_and_comparison_preserve_the_inputs() {
        let first = Handle::new(Object::Text("é".into()));
        let second = Handle::new(Object::Text("😀".into()));
        let joined = owned(
            Operation::Concat,
            &[first.borrowed_word(), second.borrowed_word()],
        );
        let same = Handle::new(Object::Text("é😀".into()));
        assert_eq!(text_value(&joined), "é😀");
        assert_eq!(text_value(&first), "é");
        assert_eq!(text_value(&second), "😀");
        assert_eq!(
            call(
                Operation::TextEqual,
                &[joined.borrowed_word(), same.borrowed_word()]
            ),
            Ok(1)
        );
        assert_eq!(
            call(
                Operation::TextNotEqual,
                &[first.borrowed_word(), second.borrowed_word()]
            ),
            Ok(1)
        );
        assert_eq!(
            call(
                Operation::TextNotEqual,
                &[joined.borrowed_word(), same.borrowed_word()]
            ),
            Ok(0)
        );
    }

    #[test]
    fn private_conversion_chain_reuses_storage_and_validates_inputs() {
        let input = String::from("日本😀");
        let pointer = input.as_ptr();
        let source = Handle::new(Object::Text(input.into()));
        let bytes = owned(Operation::Encode, &[source.borrowed_word(), 1]);
        let result = owned(Operation::Slice, &[bytes.borrowed_word(), 0, 6, 1]);
        let decoded = owned(Operation::Decode, &[result.borrowed_word(), 1]);
        let value = decoded.borrow();
        let Object::Text(text) = &*value else {
            panic!()
        };
        assert_eq!(text.as_str(), "日本");
        assert_eq!(text.as_ptr(), pointer);
        let invalid = Handle::new(Object::Bytes(vec![0xff]));
        assert_eq!(
            call(Operation::Slice, &[invalid.borrowed_word(), -1, 1, 1]),
            Err(INDEX_ERROR)
        );
        assert_eq!(
            call(Operation::Decode, &[invalid.borrowed_word(), 1]),
            Err(VALUE_ERROR)
        );
    }

    #[test]
    fn byte_slices_are_copies_and_utf8_round_trips_without_losing_nuls() {
        let text = Handle::new(Object::Text("é\0😀".into()));
        let bytes = owned(Operation::Encode, &[text.borrowed_word()]);
        assert_eq!(byte_value(&bytes), "é\0😀".as_bytes());
        let decoded = owned(Operation::Decode, &[bytes.borrowed_word()]);
        assert_eq!(text_value(&decoded), "é\0😀");
        let slice = owned(Operation::Slice, &[bytes.borrowed_word(), 0, 2]);
        call(Operation::Set, &[slice.borrowed_word(), 0xff, 0]).unwrap();
        assert_eq!(
            call(Operation::Decode, &[slice.borrowed_word()]),
            Err(VALUE_ERROR)
        );
        assert_eq!(byte_value(&bytes), "é\0😀".as_bytes());
        call(Operation::Append, &[slice.borrowed_word(), 0]).unwrap();
        assert_eq!(call(Operation::Get, &[slice.borrowed_word(), 2]), Ok(0));
        assert_eq!(call(Operation::Len, &[slice.borrowed_word()]), Ok(3));
        assert!(byte_value(&owned(Operation::Slice, &[bytes.borrowed_word(), 7, 0])).is_empty());
        for args in [
            [bytes.borrowed_word(), -1, 0],
            [bytes.borrowed_word(), 6, 2],
            [bytes.borrowed_word(), 1, i64::MAX],
        ] {
            assert_eq!(call(Operation::Slice, &args), Err(INDEX_ERROR));
        }
        assert_eq!(call(Operation::ByteCast, &[0]), Ok(0));
        assert_eq!(call(Operation::ByteCast, &[255]), Ok(255));
        assert_eq!(call(Operation::ByteCast, &[-1]), Err(VALUE_ERROR));
        assert_eq!(call(Operation::ByteCast, &[256]), Err(VALUE_ERROR));
    }
}
