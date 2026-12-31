//! Array, dictionary and set storage and specialized collection entry points.
use super::*;

mod array_order;
mod associative;
pub(super) use array_order::reorder;
pub(super) use associative::{Dict, Set, equal};

#[derive(Clone)]
pub(super) struct Array {
    pub(super) elements: Vec<Value>,
    pub(super) shape: Vec<usize>,
    pub(super) element_storage: ElementStorage,
}

impl Array {
    pub(super) fn from_elements(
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
    pub(super) unsafe fn set(&mut self, index: usize, value: Word) {
        self.elements[index] = unsafe { Value::copy_from(value, self.element_storage) };
    }

    pub(super) fn index(&self, indices: &[Word]) -> Result<usize, i32> {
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

pub(super) fn collection_len(receiver: &Object) -> Result<Word, i32> {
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
