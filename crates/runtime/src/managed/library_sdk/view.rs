//! Borrowed, read-only access to values rooted by one synchronous native
//! call. None of these entry points transfers an owner or calls user code.
use super::super::{Array, Object, StorageKind, Value, Word, object_at};
use xb_abi::library::{
    copy::{INVALID, MAX_DEPTH, OK, element_count},
    record::{self, Field},
    view::{ABSENT, ARRAY, BYTES, DICT, END, Info, OPTIONAL, RECORD, Slot},
};

type ViewResult<T> = Result<T, i32>;

fn storage(kind: StorageKind) -> u32 {
    kind as u32
}

fn slot(value: &Value) -> Slot {
    Slot {
        word: value.borrowed_word(),
        storage: storage(value.kind()),
    }
}

fn stored_slot(value: &Value, kind: StorageKind) -> ViewResult<Slot> {
    if value.kind() != kind {
        return Err(INVALID);
    }
    Ok(slot(value))
}

fn immediate(word: Word) -> Slot {
    Slot {
        word,
        storage: storage(StorageKind::Immediate),
    }
}

fn info(count: usize, rank: usize, first_storage: u32, second_storage: u32) -> Info {
    Info {
        count,
        rank,
        first_storage,
        second_storage,
    }
}

// A valid shape need not inspect a single element. Rank-one shapes can be
// stale after append/remove. Multidimensional arrays have a fixed shape.
fn check_shape(array: &Array) -> ViewResult<()> {
    if !(1..=MAX_DEPTH).contains(&array.shape.len()) {
        return Err(INVALID);
    }
    if array.shape.len() > 1
        && (array.shape.iter().any(|&n| n > i64::MAX as usize)
            || element_count(&array.shape)? != array.elements.len())
    {
        return Err(INVALID);
    }
    Ok(())
}

/// The root and all slots remain owned by the caller for the entire call.
/// The temporary borrow is closed before returning a word to the SDK.
///
/// # Safety
/// A nonzero word is a live managed allocation on the current thread.
unsafe fn with_object<T>(word: Word, f: impl FnOnce(&Object) -> ViewResult<T>) -> ViewResult<T> {
    if word == 0 {
        return Err(INVALID);
    }
    let object = unsafe { object_at(&word) }
        .try_borrow()
        .map_err(|_| INVALID)?;
    f(&object)
}

/// # Safety
/// A nonzero output is a writable slot disjoint from borrowed runtime values.
unsafe fn output<T>(out: *mut T, result: ViewResult<T>) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    match result {
        Ok(value) => {
            unsafe { out.write(value) };
            OK
        }
        Err(status) => status,
    }
}

/// # Safety
/// Nonzero word is a live managed allocation for this call; output is writable.
/// As with the rest of the view ABI, the publisher must neither mutate the
/// XBN objects nor re-enter XBN while it uses a borrowed word.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_view_info(word: Word, kind: u32, out: *mut Info) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    let result = if word == 0 && kind == OPTIONAL {
        Ok(info(0, 0, 0, 0))
    } else {
        unsafe {
            with_object(word, |object| match (kind, object) {
                (ARRAY, Object::Array(array)) => {
                    check_shape(array)?;
                    Ok(info(
                        array.elements.len(),
                        array.shape.len(),
                        storage(array.element_storage.kind()),
                        0,
                    ))
                }
                (DICT, Object::Dict(dict)) => {
                    let (key, value) = dict.copy_storage();
                    Ok(info(
                        dict.len(),
                        0,
                        storage(key.kind()),
                        storage(value.kind()),
                    ))
                }
                (RECORD, Object::Record(fields)) => Ok(info(fields.len(), 0, 0, 0)),
                (OPTIONAL, Object::Optional(value)) => Ok(info(1, 0, storage(value.kind()), 0)),
                (BYTES, Object::Bytes(bytes)) => Ok(info(bytes.len(), 0, 0, 0)),
                _ => Err(INVALID),
            })
        }
    };
    unsafe { output(out, result) }
}

/// # Safety
/// Same borrowed-word and output contract as view_info. The index into an
/// array is a flat row-major index; no element is cloned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_view_at(
    word: Word,
    kind: u32,
    index: usize,
    out: *mut Slot,
) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    let result = if word == 0 && kind == OPTIONAL {
        Err(ABSENT)
    } else {
        unsafe {
            with_object(word, |object| match (kind, object) {
                (ARRAY, Object::Array(array)) => {
                    check_shape(array)?;
                    stored_slot(
                        array.elements.get(index).ok_or(ABSENT)?,
                        array.element_storage.kind(),
                    )
                }
                (RECORD, Object::Record(fields)) => Ok(slot(fields.get(index).ok_or(ABSENT)?)),
                (OPTIONAL, Object::Optional(value)) if index == 0 => Ok(slot(value)),
                (OPTIONAL, Object::Optional(_)) => Err(ABSENT),
                (BYTES, Object::Bytes(bytes)) => {
                    Ok(immediate(Word::from(*bytes.get(index).ok_or(ABSENT)?)))
                }
                _ => Err(INVALID),
            })
        }
    };
    unsafe { output(out, result) }
}

/// # Safety
/// Same contract as view_info. Dimension numbering is zero-based.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_view_dim(word: Word, index: usize, out: *mut usize) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    let result = unsafe {
        with_object(word, |object| {
            let Object::Array(array) = object else {
                return Err(INVALID);
            };
            check_shape(array)?;
            let dim = array.shape.get(index).ok_or(INVALID)?;
            Ok(if array.shape.len() == 1 {
                array.elements.len()
            } else {
                *dim
            })
        })
    };
    unsafe { output(out, result) }
}

/// # Safety
/// Live borrowed dictionary; writable, disjoint output slots. A removed
/// physical slot is ABSENT, the end is END; neither result changes outputs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_view_entry(
    word: Word,
    index: usize,
    key: *mut Slot,
    value: *mut Slot,
) -> i32 {
    if key.is_null() || value.is_null() || key == value {
        return INVALID;
    }
    let result = unsafe {
        with_object(word, |object| {
            let Object::Dict(dict) = object else {
                return Err(INVALID);
            };
            let entry = dict.view_entry(index).ok_or(END)?.ok_or(ABSENT)?;
            let (ks, vs) = dict.copy_storage();
            Ok((
                stored_slot(&entry.0, ks.kind())?,
                stored_slot(&entry.1, vs.kind())?,
            ))
        })
    };
    match result {
        Ok((k, v)) => {
            unsafe {
                key.write(k);
                value.write(v);
            }
            OK
        }
        Err(status) => status,
    }
}

/// # Safety
/// Same borrowed-word/output contract as view_info. Non-null key points to a
/// readable descriptor; for a nonempty text key its pointer is readable for
/// the declared length. Only borrowed text bytes are inspected, never retained.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_view_lookup(
    word: Word,
    key: *const Field<'_>,
    value: *mut Slot,
) -> i32 {
    if key.is_null() || value.is_null() {
        return INVALID;
    }
    let key = unsafe { &*key };
    let result = unsafe {
        with_object(word, |object| {
            let Object::Dict(dict) = object else {
                return Err(INVALID);
            };
            let (ks, vs) = dict.copy_storage();
            let bits = key.bits();
            let found = match (ks.kind(), key.kind()) {
                (StorageKind::Immediate, record::INT) => dict.view_lookup_word(bits as Word),
                (StorageKind::Immediate, record::BOOL) if bits <= 1 => {
                    dict.view_lookup_word(bits as Word)
                }
                (StorageKind::Immediate, record::BYTE) if bits <= 255 => {
                    dict.view_lookup_word(bits as Word)
                }
                (StorageKind::Reference, record::TEXT) => {
                    let len = usize::try_from(bits).map_err(|_| INVALID)?;
                    if len > isize::MAX as usize || (len != 0 && key.ptr().is_null()) {
                        return Err(INVALID);
                    }
                    let bytes = if len == 0 {
                        &[][..]
                    } else {
                        std::slice::from_raw_parts(key.ptr(), len)
                    };
                    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
                    dict.view_lookup_text(text)
                }
                _ => return Err(INVALID),
            };
            stored_slot(found.ok_or(ABSENT)?, vs.kind())
        })
    };
    unsafe { output(value, result) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::{
        Dict, Handle, gc,
        ownership::{observe, xb_check_allocations},
    };
    use std::rc::Rc;

    const SENTINEL: Slot = Slot {
        word: -17,
        storage: 99,
    };
    const INFO_SENTINEL: Info = Info {
        count: 99,
        rank: 99,
        first_storage: 99,
        second_storage: 99,
    };

    fn managed_count(word: Word) -> usize {
        // No ownership change. The test's local Handle keeps the value alive.
        let rc = unsafe { observe(word) };
        Rc::strong_count(&rc)
    }

    fn inspect(word: Word, kind: u32) -> (i32, Info) {
        let mut out = INFO_SENTINEL;
        let status = unsafe { xbn_sdk_v1_view_info(word, kind, &mut out) };
        (status, out)
    }

    fn at(word: Word, kind: u32, index: usize) -> (i32, Slot) {
        let mut out = SENTINEL;
        let status = unsafe { xbn_sdk_v1_view_at(word, kind, index, &mut out) };
        (status, out)
    }

    fn dim(word: Word, index: usize) -> (i32, usize) {
        let mut out = usize::MAX;
        let status = unsafe { xbn_sdk_v1_view_dim(word, index, &mut out) };
        (status, out)
    }

    fn entry(word: Word, index: usize) -> (i32, Slot, Slot) {
        let (mut k, mut v) = (SENTINEL, SENTINEL);
        let status = unsafe { xbn_sdk_v1_view_entry(word, index, &mut k, &mut v) };
        (status, k, v)
    }

    fn lookup(word: Word, key: Field<'_>) -> (i32, Slot) {
        let mut out = SENTINEL;
        let status = unsafe { xbn_sdk_v1_view_lookup(word, &key, &mut out) };
        (status, out)
    }

    #[test]
    fn view_borrows_repeated_aliases_without_acquiring_or_copying() {
        let bytes = Handle::new(Object::Bytes(vec![0, 255, 7]));
        let nested = Handle::new(Object::Record(vec![Value::Ref(bytes.clone())]));
        let optional = Handle::new(Object::Optional(Value::Record(nested.clone())));
        let record = Handle::new(Object::Record(vec![
            Value::Ref(bytes.clone()),
            Value::Ref(bytes.clone()),
            Value::Nullable(Some(optional.clone())),
        ]));
        let word = record.borrowed_word();
        let before = [
            managed_count(word),
            managed_count(bytes.borrowed_word()),
            managed_count(nested.borrowed_word()),
            managed_count(optional.borrowed_word()),
        ];
        let alias = Slot {
            word: bytes.borrowed_word(),
            storage: 1,
        };
        assert_eq!(inspect(word, RECORD), (OK, info(3, 0, 0, 0)));
        assert_eq!(at(word, RECORD, 0), (OK, alias));
        assert_eq!(at(word, RECORD, 1), (OK, alias));
        assert_eq!(
            at(word, RECORD, 2),
            (
                OK,
                Slot {
                    word: optional.borrowed_word(),
                    storage: 3
                }
            )
        );
        assert_eq!(inspect(alias.word, BYTES), (OK, info(3, 0, 0, 0)));
        assert_eq!(at(alias.word, BYTES, 1), (OK, immediate(255)));
        assert_eq!(at(alias.word, BYTES, 3), (ABSENT, SENTINEL));
        assert_eq!(
            inspect(optional.borrowed_word(), OPTIONAL),
            (OK, info(1, 0, 2, 0))
        );
        assert_eq!(
            at(optional.borrowed_word(), OPTIONAL, 0),
            (
                OK,
                Slot {
                    word: nested.borrowed_word(),
                    storage: 2
                }
            )
        );
        assert_eq!(at(nested.borrowed_word(), RECORD, 0), (OK, alias));
        assert_eq!(at(word, RECORD, 3), (ABSENT, SENTINEL));
        assert_eq!(inspect(0, OPTIONAL), (OK, info(0, 0, 0, 0)));
        assert_eq!(at(0, OPTIONAL, 0), (ABSENT, SENTINEL));
        assert_eq!(inspect(0, ARRAY), (INVALID, INFO_SENTINEL));
        assert_eq!(inspect(word, BYTES), (INVALID, INFO_SENTINEL));
        assert_eq!(at(word, ARRAY, 0), (INVALID, SENTINEL));
        assert_eq!(
            [
                managed_count(word),
                managed_count(bytes.borrowed_word()),
                managed_count(nested.borrowed_word()),
                managed_count(optional.borrowed_word())
            ],
            before
        );
        drop(record);
        drop(optional);
        drop(nested);
        drop(bytes);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn large_array_open_and_element_access_do_not_walk_other_elements() {
        let mut elements = Vec::new();
        elements.resize_with(65_536, || Value::Word(7));
        // The artificial invalid last slot demonstrates lazy slot validation:
        // opening a view and reading its first element do not inspect it.
        elements[65_535] = Value::Ref(Handle::new(Object::Text("bad".into())));
        let array = Handle::new(Object::Array(Array {
            elements,
            shape: vec![1], // resized rank-one shape
            element_storage: StorageKind::Immediate.element(),
        }));
        let word = array.borrowed_word();
        assert_eq!(inspect(word, ARRAY), (OK, info(65_536, 1, 0, 0)));
        assert_eq!(dim(word, 0), (OK, 65_536));
        assert_eq!(at(word, ARRAY, 0), (OK, immediate(7)));
        assert_eq!(at(word, ARRAY, 65_534), (OK, immediate(7)));
        assert_eq!(at(word, ARRAY, 65_535), (INVALID, SENTINEL));
        assert_eq!(at(word, ARRAY, 65_536), (ABSENT, SENTINEL));
        assert_eq!(dim(word, 1), (INVALID, usize::MAX));
        drop(array);

        let rect = Handle::new(Object::Array(Array {
            elements: (0..6).map(Value::Word).collect(),
            shape: vec![2, 3],
            element_storage: StorageKind::Immediate.element(),
        }));
        let word = rect.borrowed_word();
        assert_eq!(inspect(word, ARRAY), (OK, info(6, 2, 0, 0)));
        assert_eq!(dim(word, 0), (OK, 2));
        assert_eq!(dim(word, 1), (OK, 3));
        assert_eq!(at(word, ARRAY, 4), (OK, immediate(4)));
        drop(rect);

        let empty = Handle::new(Object::Array(Array {
            elements: vec![],
            shape: vec![i64::MAX as usize, 2, 0],
            element_storage: StorageKind::Immediate.element(),
        }));
        let word = empty.borrowed_word();
        assert_eq!(inspect(word, ARRAY), (OK, info(0, 3, 0, 0)));
        assert_eq!(dim(word, 2), (OK, 0));
        assert_eq!(at(word, ARRAY, 0), (ABSENT, SENTINEL));
        drop(empty);

        for shape in [vec![], vec![2, 2], vec![1; MAX_DEPTH + 1]] {
            let bad = Handle::new(Object::Array(Array {
                elements: vec![Value::Word(5)],
                shape,
                element_storage: StorageKind::Immediate.element(),
            }));
            let word = bad.borrowed_word();
            assert_eq!(inspect(word, ARRAY), (INVALID, INFO_SENTINEL));
            assert_eq!(at(word, ARRAY, 0), (INVALID, SENTINEL));
            assert_eq!(dim(word, 0), (INVALID, usize::MAX));
        }
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn dictionary_lookup_uses_borrowed_typed_keys_and_physical_order() {
        let mut words = Dict::empty_copy(
            StorageKind::Reference.element().as_leaf(),
            StorageKind::Reference.element().as_leaf(),
        );
        let shared = Handle::new(Object::Bytes(vec![7]));
        let expected = Slot {
            word: shared.borrowed_word(),
            storage: 1,
        };
        for n in 0..180 {
            words
                .insert_copy(
                    Value::Ref(Handle::new(Object::Text(format!("雪{n}").into()))),
                    Value::Ref(shared.clone()),
                )
                .unwrap();
        }
        for n in [0, 127, 179] {
            let key = Handle::new(Object::Text(format!("雪{n}").into()));
            assert!(unsafe { words.remove(key.borrowed_word()) });
        }
        let words = Handle::new(Object::Dict(words));
        let word = words.borrowed_word();
        let before = managed_count(shared.borrowed_word());
        assert_eq!(inspect(word, DICT), (OK, info(177, 0, 1, 1)));
        for n in 0..180 {
            let key = format!("雪{n}");
            if [0, 127, 179].contains(&n) {
                assert_eq!(lookup(word, Field::text(&key)), (ABSENT, SENTINEL));
                assert_eq!(entry(word, n), (ABSENT, SENTINEL, SENTINEL));
            } else {
                assert_eq!(lookup(word, Field::text(&key)), (OK, expected));
                let (status, k, v) = entry(word, n);
                assert_eq!((status, k.storage, v), (OK, 1, expected));
                let text = unsafe { object_at(&k.word) }.borrow();
                assert!(matches!(&*text, Object::Text(s) if s.as_str() == key));
            }
        }
        assert_eq!(entry(word, 180), (END, SENTINEL, SENTINEL));
        assert_eq!(lookup(word, Field::text("")), (ABSENT, SENTINEL));
        assert_eq!(lookup(word, Field::int(1)), (INVALID, SENTINEL));
        assert_eq!(
            lookup(word, Field::scalar(record::TEXT, 2)),
            (INVALID, SENTINEL)
        );
        assert_eq!(
            lookup(word, Field::scalar(record::TEXT, u64::MAX)),
            (INVALID, SENTINEL)
        );
        assert_eq!(
            lookup(word, Field::bytes("雪1".as_bytes())),
            (INVALID, SENTINEL)
        );
        assert_eq!(managed_count(shared.borrowed_word()), before);
        drop(words);
        drop(shared);

        // Small text dictionaries use the same borrowed-key comparison
        // without allocating an index; include empty and non-ASCII keys.
        let mut small = Dict::empty_copy(
            StorageKind::Reference.element().as_leaf(),
            StorageKind::Immediate.element(),
        );
        for (s, n) in [("", 1), ("雪", 2)] {
            small
                .insert_copy(
                    Value::Ref(Handle::new(Object::Text(s.into()))),
                    Value::Word(n),
                )
                .unwrap();
        }
        let small = Handle::new(Object::Dict(small));
        let word = small.borrowed_word();
        assert_eq!(lookup(word, Field::text("")), (OK, immediate(1)));
        assert_eq!(lookup(word, Field::text("雪")), (OK, immediate(2)));
        assert_eq!(lookup(word, Field::text("missing")), (ABSENT, SENTINEL));
        drop(small);

        // A small immediate-key dictionary follows the linear path. Invalid
        // bool/byte encodings must not become lookups of valid integer words.
        let mut ints = Dict::empty_copy(
            StorageKind::Immediate.element(),
            StorageKind::Immediate.element(),
        );
        for i in [2, 255, 256] {
            ints.insert_copy(Value::Word(i), Value::Word(i + 10))
                .unwrap();
        }
        let ints = Handle::new(Object::Dict(ints));
        let word = ints.borrowed_word();
        assert_eq!(lookup(word, Field::int(2)), (OK, immediate(12)));
        assert_eq!(lookup(word, Field::byte(255)), (OK, immediate(265)));
        assert_eq!(
            lookup(word, Field::scalar(record::BOOL, 2)),
            (INVALID, SENTINEL)
        );
        assert_eq!(
            lookup(word, Field::scalar(record::BYTE, 256)),
            (INVALID, SENTINEL)
        );
        assert_eq!(lookup(word, Field::text("2")), (INVALID, SENTINEL));
        let mut out = SENTINEL;
        assert_eq!(
            unsafe { xbn_sdk_v1_view_entry(word, 0, &mut out, std::ptr::null_mut()) },
            INVALID
        );
        assert_eq!(out, SENTINEL);
        drop(ints);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn finite_cycle_reads_preserve_gc_ownership() {
        let root = Handle::new_classified(Object::Record(vec![Value::Nullable(None)]), true);
        {
            let optional = Handle::new(Object::Optional(Value::Record(root.clone())));
            let mut object = root.borrow_mut();
            let Object::Record(fields) = &mut *object else {
                panic!("record")
            };
            fields[0] = Value::Nullable(Some(optional));
        }
        let root_word = root.borrowed_word();
        let (status, child) = at(root_word, RECORD, 0);
        assert_eq!((status, child.storage), (OK, 3));
        let before = [managed_count(root_word), managed_count(child.word)];
        for _ in 0..128 {
            assert_eq!(
                at(child.word, OPTIONAL, 0),
                (
                    OK,
                    Slot {
                        word: root_word,
                        storage: 2
                    }
                )
            );
            assert_eq!(at(root_word, RECORD, 0), (OK, child));
        }
        assert_eq!(
            [managed_count(root_word), managed_count(child.word)],
            before
        );
        // A finite view can step around a cycle, but explicit snapshot
        // traversal must reject it before invoking the receiver.
        use xb_abi::library::copy::{CYCLE, Schema, Type};
        let schema = Schema {
            records: vec![vec![Type::Optional(Box::new(Type::Record(0)))]],
            root: Type::Record(0),
        }
        .encode()
        .unwrap();
        unsafe extern "C" fn unexpected_receive(
            _ctx: *mut std::ffi::c_void,
            _bytes: *const u8,
            _len: usize,
        ) -> i32 {
            INVALID
        }
        assert_eq!(
            unsafe {
                super::super::copy::xbn_sdk_v1_read_copy(
                    root_word,
                    schema.as_ptr(),
                    schema.len(),
                    unexpected_receive,
                    std::ptr::null_mut(),
                )
            },
            CYCLE
        );
        // Active root ownership retains the cycle through collection.
        gc::collect().unwrap();
        assert_eq!(
            at(child.word, OPTIONAL, 0),
            (
                OK,
                Slot {
                    word: root_word,
                    storage: 2
                }
            )
        );
        drop(root);
        gc::collect().unwrap();
        assert_eq!(xb_check_allocations(), 0);
    }
}
