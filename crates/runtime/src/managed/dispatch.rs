//! Dispatch the operation codes emitted by the compiler.
use super::*;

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

pub(super) unsafe fn execute(operation: Operation, args: &[Word], pending: *mut Word) -> Result<Word, i32> {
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
                    collections::equal(a, b)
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
            Object::NativeStream(stream) => stream.is_closed(),
            Object::File(file) => file.is_none(),
            Object::FileLines(lines) => lines.is_closed(),
            value @ Object::ThreadResource(_) => value
                .thread_ref::<standard::TcpConnection>()
                .map(standard::TcpConnection::closed)
                .or_else(|| value.thread_ref::<standard::UdpEndpoint>().map(standard::UdpEndpoint::closed))
                .or_else(|| value.thread_ref::<standard::TcpListenerResource>().map(standard::TcpListenerResource::closed))
                .ok_or(VALUE_ERROR)?,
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
                Object::Bytes(bytes) => text_bytes::read_byte(bytes, args[1]),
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
            Object::Bytes(bytes) => text_bytes::write_byte(bytes, args[2], args[1]).map(|()| false),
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
        | Operation::ArrayReverse => collections::reorder(receiver, operation),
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
        Operation::Len => collections::collection_len(&receiver.borrow()),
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

pub(super) unsafe fn print_value(out: &mut impl Write, tag: Word, word: Word) -> Result<(), i32> {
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
