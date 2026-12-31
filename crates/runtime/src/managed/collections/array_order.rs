use super::*;
use std::cell::Ref;

fn word(value: &Value) -> Word {
    let Value::Word(n) = value else {
        unreachable!("typed scalar element")
    };
    *n
}

fn float(value: &Value) -> f64 {
    f64::from_bits(word(value) as u64)
}

fn text(value: &Value) -> Ref<'_, str> {
    let Value::Ref(handle) = value else {
        unreachable!("typed string element")
    };
    Ref::map(handle.borrow(), |o| {
        let Object::Text(s) = o else {
            unreachable!("typed string element")
        };
        s.as_str()
    })
}

pub(in crate::managed) fn reorder(receiver: &ownership::Allocation, operation: Operation) -> Result<Word, i32> {
    Object::edit_container(receiver, |object| {
        let Object::Array(array) = object else {
            return Err(VALUE_ERROR);
        };
        array.reorder(operation)?;
        // GC visits children by index across safe points. Even a pure
        // permutation can invalidate its cursor when elements can form cycles.
        Ok(array.elements.len() > 1 && array.element_storage.can_hold_cycle())
    })
}

impl Array {
    fn reorder(&mut self, operation: Operation) -> Result<(), i32> {
        use Operation::*;
        if operation == ArrayReverse {
            self.elements.reverse();
            return Ok(());
        }
        if operation == ArraySortFloat && self.elements.iter().any(|v| float(v).is_nan()) {
            return Err(VALUE_ERROR);
        }
        // One monomorphization for all element kinds; no scratch array.
        self.elements.sort_unstable_by(|a, b| match operation {
            ArraySortWord => word(a).cmp(&word(b)),
            ArraySortFloat => float(a)
                .partial_cmp(&float(b))
                .expect("NaN rejected before sorting"),
            // UTF-8 lexical order is Unicode scalar-value order.
            ArraySortText => text(a).cmp(&text(b)),
            _ => unreachable!(),
        });
        Ok(())
    }

    pub(in crate::managed) fn contains_value(&self, operation: Operation, needle: &Value) -> bool {
        use Operation::*;
        match operation {
            ArrayContainsWord => self.elements.iter().any(|v| word(v) == word(needle)),
            ArrayContainsFloat => self.elements.iter().any(|v| float(v) == float(needle)),
            ArrayContainsWordAsFloat => self
                .elements
                .iter()
                .any(|v| word(v) as f64 == float(needle)),
            ArrayContainsText => {
                let needle = text(needle);
                self.elements.iter().any(|v| *text(v) == *needle)
            }
            ArrayContainsOptional | ArrayContainsOptionalFloat => {
                let Value::Nullable(needle) = needle else {
                    unreachable!()
                };
                self.elements.iter().any(|v| {
                    let Value::Nullable(item) = v else {
                        unreachable!()
                    };
                    match (item, needle) {
                        (None, None) => true,
                        (Some(a), Some(b)) => {
                            let a = a.borrow();
                            let b = b.borrow();
                            let (Object::Optional(a), Object::Optional(b)) = (&*a, &*b) else {
                                unreachable!()
                            };
                            if operation == ArrayContainsOptionalFloat {
                                float(a) == float(b)
                            } else {
                                associative::equal(a, b)
                            }
                        }
                        _ => false,
                    }
                })
            }
            _ => unreachable!(),
        }
    }
}
