mod array_order;
mod associative;
mod exceptions;
mod gc;
mod library_sdk;
mod ownership;
mod standard;
mod streams;
mod text_bytes;

use text_bytes::{Text, byte};

use associative::{Dict, Set};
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
}

fn object(value: Object) -> Word {
    Handle::new(value).into_word()
}

impl Object {
    // Published containers change their owned slots through this boundary. Literal
    // builders fill their slots before creating the object.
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

#[derive(Clone)]
struct Array {
    elements: Vec<Value>,
    shape: Vec<usize>,
    element_storage: ElementStorage,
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

impl Array {
    fn from_elements(
        elements: Vec<Value>,
        shape: Vec<usize>,
        element_storage: ElementStorage,
    ) -> Word {
        object(Object::Array(Self {
            elements,
            shape,
            element_storage,
        }))
    }

    // The value must have the storage kind of this array's elements.
    unsafe fn set(&mut self, index: usize, value: Word) {
        self.elements[index] = unsafe { Value::copy_from(value, self.element_storage) };
    }

    fn index(&self, indices: &[Word]) -> Result<usize, i32> {
        if self.shape.len() == 1 {
            let [index] = indices else {
                return Err(INDEX_ERROR);
            };
            return checked_index(*index, self.elements.len());
        }
        if indices.len() != self.shape.len() || self.elements.is_empty() {
            return Err(INDEX_ERROR);
        }
        let mut offset = 0;
        for (&index, &length) in indices.iter().zip(&self.shape) {
            offset = offset * length + checked_index(index, length)?;
        }
        Ok(offset)
    }
}

fn checked_index(index: Word, length: usize) -> Result<usize, i32> {
    usize::try_from(index)
        .ok()
        .filter(|&index| index < length)
        .ok_or(INDEX_ERROR)
}

/// The pointer must be null or an already owned live reference of the generated program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_retain(value: Word) {
    unsafe { ownership::retain(value) };
}

/// The pointer must be null or an owned live reference. Consumes one ownership share.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_release(value: Word) {
    unsafe { ownership::release(value) };
}

fn read_byte(bytes: &[u8], index: Word) -> Result<Word, i32> {
    let index = checked_index(index, bytes.len())?;
    Ok(Word::from(bytes[index]))
}

fn write_byte(bytes: &mut [u8], index: Word, value: Word) -> Result<(), i32> {
    let index = checked_index(index, bytes.len())?;
    bytes[index] = byte(value)?;
    Ok(())
}

/// The receiver must be an owned live reference. The result slot must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_bytes_get(receiver: Word, index: Word, result: *mut Word) -> i32 {
    if receiver == 0 {
        return VALUE_ERROR;
    }
    let receiver = unsafe { object_at(&receiver) }.borrow();
    let Object::Bytes(bytes) = &*receiver else {
        return VALUE_ERROR;
    };
    match read_byte(bytes, index) {
        Ok(value) => {
            unsafe { result.write(value) };
            0
        }
        Err(status) => status,
    }
}

/// The receiver must be an owned live reference.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_bytes_set(receiver: Word, value: Word, index: Word) -> i32 {
    if receiver == 0 {
        return VALUE_ERROR;
    }
    let receiver = unsafe { object_at(&receiver) };
    match Object::edit_container(receiver, |object| {
        let Object::Bytes(bytes) = object else {
            return Err(VALUE_ERROR);
        };
        write_byte(bytes, index, value).map(|()| false)
    }) {
        Ok(_) => 0,
        Err(status) => status,
    }
}

/// The compiler supplies a live one-dimensional array and a writable result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_array_get(receiver: Word, index: Word, result: *mut Word) -> i32 {
    let receiver = unsafe { object_at(&receiver) }.borrow();
    let Object::Array(array) = &*receiver else {
        return VALUE_ERROR;
    };
    let Ok(index) = usize::try_from(index) else {
        return INDEX_ERROR;
    };
    let Some(element) = array.elements.get(index) else {
        return INDEX_ERROR;
    };
    unsafe { result.write(element.clone().into_word()) };
    0
}

/// The compiler supplies a live one-dimensional array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_array_check_index(receiver: Word, index: Word) -> i32 {
    let receiver = unsafe { object_at(&receiver) }.borrow();
    let Object::Array(array) = &*receiver else {
        return VALUE_ERROR;
    };
    match checked_index(index, array.elements.len()) {
        Ok(_) => 0,
        Err(status) => status,
    }
}

/// The compiler supplies a live one-dimensional array and a value of its element type.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_array_set(receiver: Word, value: Word, index: Word) -> i32 {
    let receiver = unsafe { object_at(&receiver) };
    match Object::edit_container(receiver, |object| {
        let Object::Array(array) = object else {
            return Err(VALUE_ERROR);
        };
        let index = checked_index(index, array.elements.len())?;
        unsafe { array.set(index, value) };
        Ok(array.element_storage.is_managed())
    }) {
        Ok(_) => 0,
        Err(status) => status,
    }
}

fn collection_len(receiver: &Object) -> Result<Word, i32> {
    Ok(match receiver {
        Object::Array(array) => array.elements.len(),
        Object::Bytes(bytes) => bytes.len(),
        Object::Text(text) => text.len(),
        Object::Dict(dict) => dict.len(),
        Object::Set(set) => set.items.len(),
        _ => return Err(VALUE_ERROR),
    } as Word)
}

/// The compiler supplies a live collection and a writable result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_collection_len(receiver: Word, result: *mut Word) -> i32 {
    if receiver == 0 {
        return VALUE_ERROR;
    }
    let receiver = unsafe { object_at(&receiver) }.borrow();
    match collection_len(&receiver) {
        Ok(len) => {
            unsafe { result.write(len) };
            0
        }
        Err(status) => status,
    }
}

/// The compiler supplies a live rank-one array and a type-checked compound assignment.
/// No user code runs while the element is borrowed. Failed operations leave it unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_array_update(
    receiver: Word,
    rhs: Word,
    index: Word,
    operator: Word,
    float: Word,
) -> i32 {
    use xb_abi::numeric::Binary;

    let receiver = unsafe { object_at(&receiver) };
    match Object::edit_container(receiver, |object| {
        let Object::Array(array) = object else {
            return Err(VALUE_ERROR);
        };
        let index = usize::try_from(index).map_err(|_| INDEX_ERROR)?;
        let element = array.elements.get_mut(index).ok_or(INDEX_ERROR)?;
        let op = Binary::from_word(operator).ok_or(VALUE_ERROR)?;
        match element {
            Value::Word(lhs) => {
                *lhs = if op == Binary::Add && float == 0 {
                    // Integer addition has a more specific diagnostic than other operators.
                    lhs.checked_add(rhs).ok_or(xb_abi::ADD_OVERFLOW)?
                } else {
                    op.evaluate(float != 0, *lhs, rhs)?
                };
            }
            Value::Ref(lhs) if op == Binary::Add => {
                // Only strings support compound assignment on references.
                let args = [lhs.borrowed_word(), rhs];
                let result = unsafe { text_bytes::execute(Operation::Concat, &args) }?;
                *lhs = unsafe { Handle::from_owned_word(result) }.expect("concat returns text");
                return Ok(true);
            }
            _ => return Err(VALUE_ERROR),
        }
        Ok(false)
    }) {
        Ok(_) => 0,
        Err(status) => status,
    }
}

/// Called only by compiled code with type-checked argument words and a result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xb_collection_op(
    operation: Word,
    args: *const Word,
    len: usize,
    result: *mut Word,
    pending: *mut Word,
) -> i32 {
    let args = unsafe { std::slice::from_raw_parts(args, len) };
    let Some(operation) = Operation::from_word(operation) else {
        return VALUE_ERROR;
    };
    match unsafe { execute(operation, args, pending) } {
        Ok(value) => {
            unsafe { result.write(value) };
            0
        }
        Err(status) => status,
    }
}

unsafe fn execute(operation: Operation, args: &[Word], pending: *mut Word) -> Result<Word, i32> {
    if operation == Operation::ArrayLiteral {
        let storage = ElementStorage::from_word(args[0]);
        let elements = args[1..]
            .iter()
            .map(|&v| unsafe { Value::copy_from(v, storage) })
            .collect();
        return Ok(Array::from_elements(elements, vec![args.len() - 1], storage));
    }
    if operation == Operation::ArrayFill {
        let storage = ElementStorage::from_word(args[0]);
        let shape = args[2..]
            .iter()
            .map(|&v| usize::try_from(v).map_err(|_| VALUE_ERROR))
            .collect::<Result<Vec<_>, _>>()?;
        let count = if shape.contains(&0) {
            0
        } else {
            shape.iter().try_fold(1usize, |product, &n| {
                product.checked_mul(n).ok_or(SIZE_OVERFLOW)
            })?
        };
        i64::try_from(count).map_err(|_| SIZE_OVERFLOW)?;
        let mut elements = Vec::new();
        elements
            .try_reserve_exact(count)
            .map_err(|_| SIZE_OVERFLOW)?;
        elements.resize(count, unsafe { Value::copy_from(args[1], storage) });
        return Ok(Array::from_elements(elements, shape, storage));
    }

    match operation {
        Operation::TextLiteral
        | Operation::BytesLiteral
        | Operation::Concat
        | Operation::TextEqual
        | Operation::TextNotEqual
        | Operation::TextLen
        | Operation::CharAt
        | Operation::Substr
        | Operation::Encode
        | Operation::Decode
        | Operation::Slice => return unsafe { text_bytes::execute(operation, args) },
        Operation::DictLiteral => return unsafe { Dict::create(args) },
        Operation::SetLiteral => return unsafe { Set::create(args) },
        Operation::StructLiteral => {
            let fields = args
                .chunks_exact(2)
                .map(|pair| unsafe {
                    Value::copy_from(pair[1], ElementStorage::from_word(pair[0]))
                })
                .collect();
            let tracked = args
                .chunks_exact(2)
                .any(|pair| ElementStorage::from_word(pair[0]).can_hold_cycle());
            return Ok(Handle::new_classified(Object::Record(fields), tracked).into_word());
        }
        Operation::CopyStruct => {
            return Ok(copy_record(unsafe { object_at(&args[0]) }).into_word());
        }
        Operation::OptionalSome => {
            let value = unsafe { Value::copy_from(args[1], ElementStorage::from_word(args[0])) };
            return Ok(object(Object::Optional(value)));
        }
        Operation::OptionalEqual | Operation::OptionalNotEqual => {
            let equal = if args[0] == 0 || args[1] == 0 {
                args[0] == args[1]
            } else {
                let a = unsafe { object_at(&args[0]) }.borrow();
                let b = unsafe { object_at(&args[1]) }.borrow();
                let (Object::Optional(a), Object::Optional(b)) = (&*a, &*b) else {
                    return Err(VALUE_ERROR);
                };
                if args.get(2) == Some(&1) {
                    let (Value::Word(a), Value::Word(b)) = (a, b) else {
                        return Err(VALUE_ERROR);
                    };
                    f64::from_bits(*a as u64) == f64::from_bits(*b as u64)
                } else {
                    associative::equal(a, b)
                }
            };
            return Ok(Word::from(equal == (operation == Operation::OptionalEqual)));
        }
        Operation::ExceptionNew => return unsafe { exceptions::construct(args) },
        Operation::SystemExit => {
            return unsafe {
                exceptions::request_exit(args[0], args.get(1).is_some_and(|&v| v != 0), pending)
            };
        }
        Operation::ByteCast => return byte(args[0]).map(Word::from),
        Operation::PrintValues => return unsafe { print_values(args) },
        _ => {}
    }

    if args[0] == 0 {
        return Err(VALUE_ERROR);
    }
    let receiver = unsafe { object_at(&args[0]) };
    match operation {
        Operation::Copy => {
            let copied = match &*receiver.borrow() {
                Object::Array(array) => Object::Array(array.clone()),
                Object::Bytes(bytes) => Object::Bytes(bytes.clone()),
                Object::Dict(dict) => Object::Dict(dict.clone()),
                Object::Set(set) => Object::Set(set.clone()),
                _ => return Err(VALUE_ERROR),
            };
            Ok(object(copied))
        }
        Operation::IsClosed => Ok(Word::from(match &*receiver.borrow() {
            Object::Stream(stream) => stream.is_closed(),
            Object::File(file) => file.is_none(),
            Object::FileLines(lines) => lines.is_closed(),
            Object::TcpStream(socket) => socket.is_none(),
            Object::TcpListener(socket) => socket.is_none(),
            Object::UdpSocket(socket) => socket.is_none(),
            _ => return Err(VALUE_ERROR),
        })),
        Operation::OptionalValue => {
            let receiver = receiver.borrow();
            if !matches!(*receiver, Object::Optional(_)) {
                return Err(VALUE_ERROR);
            }
            Ok(receiver.value_at(0).unwrap().clone().into_word())
        }
        Operation::DictGet => {
            let receiver = receiver.borrow();
            let Object::Dict(dict) = &*receiver else {
                return Err(VALUE_ERROR);
            };
            Ok(unsafe { dict.get_optional(args[1]) })
        }
        Operation::Get | Operation::BorrowElement => {
            let receiver = receiver.borrow();
            match &*receiver {
                Object::Dict(dict) => unsafe {
                    dict.get(args[1], operation == Operation::BorrowElement)
                },
                Object::Array(array) => {
                    let element = receiver
                        .value_at(array.index(&args[1..])?)
                        .ok_or(INDEX_ERROR)?;
                    Ok(if operation == Operation::BorrowElement {
                        element.alias()
                    } else {
                        element.clone()
                    }
                    .into_word())
                }
                Object::Bytes(bytes) => read_byte(bytes, args[1]),
                _ => Err(VALUE_ERROR),
            }
        }
        Operation::GetField | Operation::BorrowField => {
            let record = receiver.borrow();
            let Object::Record(fields) = &*record else {
                return Err(VALUE_ERROR);
            };
            let field = record
                .value_at(checked_index(args[1], fields.len())?)
                .ok_or(INDEX_ERROR)?;
            Ok(if operation == Operation::BorrowField {
                field.alias()
            } else {
                field.clone()
            }
            .into_word())
        }
        Operation::SetField => Object::edit_container(receiver, |record| {
            let Object::Record(fields) = record else {
                return Err(VALUE_ERROR);
            };
            let index = checked_index(args[1], fields.len())?;
            let kind = fields[index].kind();
            fields[index] = unsafe { Value::copy_from(args[2], kind.element()) };
            Ok(kind.is_managed())
        }),
        Operation::CheckIndex => match &*receiver.borrow() {
            Object::Array(array) => array.index(&args[1..]).map(|_| 0),
            Object::Bytes(bytes) => checked_index(args[1], bytes.len()).map(|_| 0),
            _ => Err(VALUE_ERROR),
        },
        Operation::Set => Object::edit_container(receiver, |object| match object {
            Object::Dict(dict) => unsafe { dict.set(args[2], args[1]) },
            Object::Array(array) => {
                let index = array.index(&args[2..])?;
                unsafe { array.set(index, args[1]) };
                Ok(array.element_storage.is_managed())
            }
            Object::Bytes(bytes) => write_byte(bytes, args[2], args[1]).map(|()| false),
            _ => Err(VALUE_ERROR),
        }),
        Operation::Append => Object::edit_container(receiver, |object| match object {
            Object::Array(array) => {
                array.elements.try_reserve(1).map_err(|_| SIZE_OVERFLOW)?;
                array
                    .elements
                    .push(unsafe { Value::copy_from(args[1], array.element_storage) });
                Ok(array.element_storage.is_managed())
            }
            Object::Bytes(bytes) => {
                let value = byte(args[1])?;
                bytes.try_reserve(1).map_err(|_| SIZE_OVERFLOW)?;
                bytes.push(value);
                Ok(false)
            }
            _ => Err(VALUE_ERROR),
        }),
        Operation::ArraySortWord
        | Operation::ArraySortFloat
        | Operation::ArraySortText
        | Operation::ArrayReverse => array_order::reorder(receiver, operation),
        Operation::ArrayContainsWord
        | Operation::ArrayContainsFloat
        | Operation::ArrayContainsWordAsFloat
        | Operation::ArrayContainsText
        | Operation::ArrayContainsOptional
        | Operation::ArrayContainsOptionalFloat => {
            let receiver = receiver.borrow();
            let Object::Array(array) = &*receiver else {
                return Err(VALUE_ERROR);
            };
            // Generated code supplies a borrowed word with the element storage kind,
            // except numeric promotions, whose representation is still Immediate.
            let needle = unsafe { Value::copy_from(args[1], array.element_storage) };
            Ok(Word::from(array.contains_value(operation, &needle)))
        }
        Operation::Remove => Object::edit_container(receiver, |object| {
            let Object::Array(array) = object else {
                return Err(VALUE_ERROR);
            };
            let index = checked_index(args[1], array.elements.len())?;
            array.elements.remove(index);
            Ok(array.element_storage.is_managed())
        }),
        Operation::Len => collection_len(&receiver.borrow()),
        Operation::Dimension => {
            if let Object::Array(array) = &*receiver.borrow() {
                let dim = checked_index(args[1], array.shape.len())?;
                Ok(if array.shape.len() == 1 {
                    array.elements.len()
                } else {
                    array.shape[dim]
                } as Word)
            } else {
                Err(VALUE_ERROR)
            }
        }
        Operation::Snapshot => match &*receiver.borrow() {
            Object::Set(set) => Ok(set.snapshot()),
            Object::Array(array) => Ok(Array::from_elements(
                array.elements.clone(),
                vec![array.elements.len()],
                array.element_storage,
            )),
            Object::Bytes(bytes) => Ok(object(Object::Bytes(bytes.clone()))),
            _ => Err(VALUE_ERROR),
        },
        Operation::Contains => match &*receiver.borrow() {
            Object::Dict(dict) => Ok(unsafe { dict.contains(args[1]) }),
            Object::Set(set) => Ok(unsafe { set.contains(args[1]) }),
            _ => Err(VALUE_ERROR),
        },
        Operation::DictRemove => Object::edit_container(receiver, |object| {
            let Object::Dict(dict) = object else {
                return Err(VALUE_ERROR);
            };
            Ok(unsafe { dict.remove(args[1]) })
        }),
        Operation::Keys | Operation::Values => {
            let receiver = receiver.borrow();
            let Object::Dict(dict) = &*receiver else {
                return Err(VALUE_ERROR);
            };
            Ok(dict.snapshot(operation == Operation::Keys))
        }
        Operation::SetAdd => Object::edit_container(receiver, |object| {
            let Object::Set(set) = object else {
                return Err(VALUE_ERROR);
            };
            unsafe { set.add(args[1]) }
        }),
        Operation::Union | Operation::Intersection => {
            let receiver = receiver.borrow();
            let other = unsafe { object_at(&args[1]) }.borrow();
            let (Object::Set(receiver), Object::Set(other)) = (&*receiver, &*other) else {
                return Err(VALUE_ERROR);
            };
            receiver.combine(other, operation == Operation::Union)
        }
        _ => Err(VALUE_ERROR),
    }
}

unsafe fn print_values(args: &[Word]) -> Result<Word, i32> {
    let mut out = io::stdout().lock();
    for (index, pair) in args.chunks_exact(2).enumerate() {
        if index != 0 {
            out.write_all(b" ").map_err(|_| VALUE_ERROR)?;
        }
        unsafe { print_value(&mut out, pair[0], pair[1]) }?;
    }
    out.write_all(b"\n").map_err(|_| VALUE_ERROR)?;
    Ok(0)
}

unsafe fn print_value(out: &mut impl Write, tag: Word, word: Word) -> Result<(), i32> {
    let result = match tag {
        PRINT_INT => write!(out, "{word}"),
        PRINT_BOOL => write!(out, "{}", word != 0),
        PRINT_TEXT => {
            let data = unsafe { object_at(&word) }.borrow();
            let Object::Text(text) = &*data else {
                return Err(VALUE_ERROR);
            };
            out.write_all(text.as_bytes())
        }
        xb_abi::PRINT_FLOAT => {
            out.write_all(standard::display_float(f64::from_bits(word as u64)).as_bytes())
        }
        PRINT_NULL => out.write_all(b"null"),
        tag if tag >= PRINT_OPTIONAL => {
            if word == 0 {
                out.write_all(b"null")
            } else {
                let data = unsafe { object_at(&word) }.borrow();
                let Object::Optional(value) = &*data else {
                    return Err(VALUE_ERROR);
                };
                if !matches!(value, Value::Word(_) | Value::Ref(_)) {
                    return Err(VALUE_ERROR);
                }
                return unsafe { print_value(out, tag - PRINT_OPTIONAL, value.borrowed_word()) };
            }
        }
        _ => return Err(VALUE_ERROR),
    };
    result.map_err(|_| VALUE_ERROR)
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
            Handle::from_owned_word(execute(op, args, pending).unwrap()).unwrap()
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
