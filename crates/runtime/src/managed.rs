//! Runtime-managed values and the operations that share their ownership rules.
mod collections;
mod dispatch;
mod exceptions;
mod gc;
mod library_sdk;
mod ownership;
mod standard;
mod streams;
mod text_bytes;
mod threads;
mod thread_transfer;

use text_bytes::{Text, byte};

use collections::{Array, Dict, Set};
use dispatch::print_value;
use ownership::{Handle, object_at};
use std::{
    cell::RefCell,
    io::{self, Write},
};

use xb_abi::storage::{ElementStorage, StorageKind};
use xb_abi::{
    INDEX_ERROR, Operation, PRINT_BOOL, PRINT_INT, PRINT_NULL, PRINT_OPTIONAL, PRINT_TEXT,
    SIZE_OVERFLOW, VALUE_ERROR,
};

type Word = i64;

enum Object {
    Array(Array),
    Text(Text),
    Bytes(Vec<u8>),
    Dict(Dict),
    Set(Set),
    Record(Vec<Value>),
    Optional(Value),
    Stream(streams::Stream),
    FileLines(Box<standard::FileLines>),
    Exception(exceptions::Exception),
    Exit(u8),
    File(Option<standard::OpenFile>),
    Json(standard::Json),
    DrainingJson(standard::JsonDrain),
    Regex(regex::Regex),
    DateTime(chrono::DateTime<chrono::Utc>),
    Duration(chrono::TimeDelta),
    TcpStream(Option<std::net::TcpStream>),
    TcpListener(Option<std::net::TcpListener>),
    UdpSocket(Option<std::net::UdpSocket>),
    OpaqueNative(library_sdk::OpaqueNative),
    NativeStream(library_sdk::NativeStream),
    // These leaf payloads use typed vtables so the ordinary allocation drop
    // path does not keep the unused thread runtime alive at link time.
    ThreadResource(threads::Resource),
}

fn object(value: Object) -> Word {
    Handle::new(value).into_word()
}

impl Object {
    // Published containers change their owned slots through this boundary. Literal
    // builders fill their slots before creating the object.
    #[inline]
    fn edit_container(
        cell: &ownership::Allocation,
        edit: impl FnOnce(&mut Self) -> Result<bool, i32>,
    ) -> Result<Word, i32> {
        // Numeric writes need no barrier, even in a record with managed siblings.
        if edit(&mut cell.borrow_mut())? {
            cell.changed();
        }
        Ok(0)
    }

    /// Eligibility depends on storage, not on the current number of children.
    fn gc_candidate(&self) -> bool {
        match self {
            Self::Array(a) => a.element_storage.can_hold_cycle(),
            Self::Dict(d) => d.gc_candidate(),
            // Set keys can only be immediate words or immutable strings.
            Self::Set(_) => false,
            Self::Record(fields) => fields.iter().any(|v| !matches!(v, Value::Word(_))),
            Self::Optional(v) => v.owned_handle().is_some_and(|h| h.tracked),
            Self::Stream(s) => s.frame_may_cycle,
            _ => false,
        }
    }

    // Some(0) consumes a physical slot but is not an owned edge. Even a
    // noncandidate can own leaves, which the collector must dispose of in slices.
    fn gc_slot(&self, index: usize) -> Option<Word> {
        match self {
            Self::Stream(s) => return s.gc_slot(index),
            Self::Array(a) if !a.element_storage.is_managed() => return None,
            Self::Set(s) if !s.has_managed_slots() => return None,
            Self::Dict(d) if !d.has_managed_slots() => return None,
            _ => {}
        }
        self.value_at(index)
            .map(|v| v.owned_handle().map_or(0, Handle::borrowed_word))
    }

    // Only called for an unreachable payload. Move a single owner out before
    // releasing it; decrements must run after the payload borrow is closed.
    fn gc_pop(&mut self) -> Option<Word> {
        match self {
            Self::Array(a) => a.elements.pop().map(Value::into_edge),
            Self::Record(f) => f.pop().map(Value::into_edge),
            Self::Optional(v) if v.owned_handle().is_some() => {
                Some(std::mem::replace(v, Value::Word(0)).into_edge())
            }
            Self::Dict(d) => d.gc_pop(),
            Self::Set(s) => s.items.pop().map(Value::into_edge),
            Self::Stream(s) => s.gc_pop(),
            Self::Exception(e) => e.gc_pop(),
            Self::Json(v) if v.has_children() => {
                let root = std::mem::replace(v, standard::Json::Null);
                *self = Self::DrainingJson(standard::JsonDrain::new(root));
                Some(0)
            }
            Self::DrainingJson(d) => d.step().then_some(0),
            _ => None,
        }
    }

    // Positional access permits traversing a large container from a saved index.
    // This borrows each physical slot, without copying values or retaining handles.
    fn value_at(&self, index: usize) -> Option<&Value> {
        match self {
            Self::Array(array) => array.elements.get(index),
            Self::Dict(dict) => dict.slot(index),
            Self::Set(set) => set.items.get(index),
            Self::Record(fields) => fields.get(index),
            Self::Optional(value) if index == 0 => Some(value),
            _ => None,
        }
    }
}

enum Value {
    Word(Word),
    Ref(Handle),
    Record(Handle),
    Nullable(Option<Handle>),
}

impl Clone for Value {
    fn clone(&self) -> Self {
        match self {
            Self::Word(value) => Self::Word(*value),
            Self::Ref(value) => Self::Ref(value.clone()),
            Self::Record(value) => Self::Record(copy_record(value)),
            Self::Nullable(value) => Self::Nullable(value.clone()),
        }
    }
}

fn copy_record(value: &ownership::Allocation) -> Handle {
    let record = value.borrow();
    let Object::Record(fields) = &*record else {
        unreachable!("the compiler supplies a record pointer")
    };
    Handle::new_classified(Object::Record(fields.clone()), value.tracked)
}

impl Value {
    // The compiler supplies the storage kind of the element.
    unsafe fn copy_from(value: Word, storage: ElementStorage) -> Self {
        match storage.kind() {
            StorageKind::Immediate => Self::Word(value),
            StorageKind::Reference => Self::Ref(unsafe { Handle::acquire(value) }.expect("a reference is nonnull")),
            StorageKind::Record => Self::Record(copy_record(unsafe { object_at(&value) })),
            StorageKind::Optional => Self::Nullable(unsafe { Handle::acquire(value) }),
        }
    }

    fn kind(&self) -> StorageKind {
        match self {
            Self::Word(_) => StorageKind::Immediate,
            Self::Ref(_) => StorageKind::Reference,
            Self::Record(_) => StorageKind::Record,
            Self::Nullable(_) => StorageKind::Optional,
        }
    }

    fn alias(&self) -> Self {
        match self {
            Self::Record(value) => Self::Record(value.clone()),
            _ => self.clone(),
        }
    }

    fn owned_handle(&self) -> Option<&Handle> {
        match self {
            Self::Ref(handle) | Self::Record(handle) | Self::Nullable(Some(handle)) => Some(handle),
            Self::Word(_) | Self::Nullable(None) => None,
        }
    }

    fn borrowed_word(&self) -> Word {
        match self {
            Self::Word(word) => *word,
            value => value.owned_handle().map_or(0, Handle::borrowed_word),
        }
    }

    fn into_edge(self) -> Word {
        match self {
            Self::Word(_) => 0,
            v => v.into_word(),
        }
    }

    fn into_word(self) -> Word {
        match self {
            Self::Word(value) => value,
            Self::Ref(value) | Self::Record(value) | Self::Nullable(Some(value)) => {
                value.into_word()
            }
            Self::Nullable(None) => 0,
        }
    }
}

fn checked_index(index: Word, length: usize) -> Result<usize, i32> {
    usize::try_from(index)
        .ok()
        .filter(|&index| index < length)
        .ok_or(INDEX_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn references(object: &Object) -> Vec<Word> {
        std::iter::from_fn({
            let mut index = 0;
            move || {
                let value = object.value_at(index)?;
                index += 1;
                Some(value)
            }
        })
        .filter_map(Value::owned_handle)
        .map(Handle::borrowed_word)
        .collect()
    }

    #[test]
    fn leaf_storage_and_typed_record_copy_do_not_become_candidates() {
        let text = Handle::new(Object::Text("name".into()));
        let kind = StorageKind::Reference.element().as_leaf().word();
        let mut pending = 0;
        let make = |op, args: &[Word], pending: &mut Word| unsafe {
            Handle::from_owned_word(dispatch::execute(op, args, pending).unwrap()).unwrap()
        };
        let rec = make(
            Operation::StructLiteral,
            &[kind, text.borrowed_word()],
            &mut pending,
        );
        assert!(!rec.tracked);
        assert_eq!(rec.borrow().gc_slot(0), Some(text.borrowed_word()));
        let copy = make(Operation::CopyStruct, &[rec.borrowed_word()], &mut pending);
        assert!(!copy.tracked);
        let a = make(Operation::ArrayLiteral, &[kind], &mut pending);
        assert!(!a.tracked);
        let dict = make(Operation::DictLiteral, &[1, kind], &mut pending);
        assert!(!dict.tracked);
        let uncertain = make(Operation::ArrayLiteral, &[1], &mut pending);
        assert!(uncertain.tracked);
    }

    #[test]
    fn physical_slots_expose_every_owned_share_without_copying() {
        let text = Handle::new(Object::Text("value".into()));
        let text_word = text.borrowed_word();
        let record = Handle::new(Object::Record(vec![
            Value::Word(text_word),
            Value::Ref(text.clone()),
            Value::Nullable(None),
            Value::Nullable(Some(text.clone())),
        ]));
        assert_eq!(references(&record.borrow()), [text_word, text_word]);

        let dict = Handle::new(Object::Dict(Dict::strings(vec![
            (Value::Ref(text.clone()), Value::Ref(text.clone())),
            (Value::Word(7), Value::Ref(text.clone())),
        ])));
        assert_eq!(
            references(&dict.borrow()),
            [text_word, text_word, text_word]
        );

        let stored_record = Handle::new(Object::Record(vec![Value::Ref(text.clone())]));
        let record_word = stored_record.borrowed_word();
        let array = Handle::new(Object::Array(Array {
            elements: vec![Value::Record(stored_record)],
            shape: vec![1],
            element_storage: StorageKind::Record.element(),
        }));
        assert_eq!(references(&array.borrow()), [record_word]);
        let optional = Handle::new(Object::Optional(Value::Ref(text.clone())));
        assert_eq!(references(&optional.borrow()), [text_word]);

        let set = unsafe { Set::create(&[1, text_word]) }.unwrap();
        let set = unsafe { Handle::from_owned_word(set) }.unwrap();
        assert_eq!(references(&set.borrow()), [text_word]);
        assert!(references(&text.borrow()).is_empty());
    }
}
