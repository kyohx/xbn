use super::*;
use xb_abi::KEY_ERROR;

#[derive(Clone)]
pub(super) struct Dict {
    pub(super) entries: Vec<(Value, Value)>,
    key_ref: Word,
    value_ref: Word,
}

#[derive(Clone)]
pub(super) struct Set {
    pub(super) items: Vec<Value>,
    key_ref: Word,
}

pub(super) fn equal(lhs: &Value, rhs: &Value) -> bool {
    match (lhs, rhs) {
        (Value::Word(a), Value::Word(b)) => a == b,
        (Value::Ref(a), Value::Ref(b)) => {
            let a = a.borrow();
            let b = b.borrow();
            matches!((&*a, &*b), (Object::Text(a), Object::Text(b)) if a == b)
        }
        _ => false,
    }
}

impl Dict {
    pub(super) fn strings(entries: Vec<(Value, Value)>) -> Self {
        Self {
            entries,
            key_ref: 1,
            value_ref: 1,
        }
    }

    fn find(&self, key: &Value) -> Option<usize> {
        self.entries
            .iter()
            .position(|(candidate, _)| equal(candidate, key))
    }

    pub(super) unsafe fn create(args: &[Word]) -> Result<Word, i32> {
        let mut dict = Self {
            entries: Vec::new(),
            key_ref: args[0],
            value_ref: args[1],
        };
        for pair in args[2..].chunks_exact(2) {
            unsafe { dict.set(pair[0], pair[1]) }?;
        }
        Ok(object(Object::Dict(dict)))
    }

    pub(super) unsafe fn get(&self, key: Word, alias: bool) -> Result<Word, i32> {
        let key = unsafe { Value::copy_from(key, self.key_ref) };
        let index = self.find(&key).ok_or(KEY_ERROR)?;
        let value = &self.entries[index].1;
        Ok(if alias { value.alias() } else { value.clone() }.into_word())
    }

    pub(super) unsafe fn get_optional(&self, key: Word) -> Word {
        let key = unsafe { Value::copy_from(key, self.key_ref) };
        let Some(index) = self.find(&key) else {
            return 0;
        };
        let value = self.entries[index].1.clone();
        if self.value_ref == 3 {
            value.into_word()
        } else {
            object(Object::Optional(value))
        }
    }

    pub(super) unsafe fn set(&mut self, key: Word, value: Word) -> Result<(), i32> {
        let key = unsafe { Value::copy_from(key, self.key_ref) };
        let value = unsafe { Value::copy_from(value, self.value_ref) };
        if let Some(index) = self.find(&key) {
            self.entries[index].1 = value;
        } else {
            self.entries.try_reserve(1).map_err(|_| SIZE_OVERFLOW)?;
            self.entries.push((key, value));
        }
        Ok(())
    }

    pub(super) unsafe fn contains(&self, key: Word) -> Word {
        let key = unsafe { Value::copy_from(key, self.key_ref) };
        Word::from(self.find(&key).is_some())
    }

    pub(super) unsafe fn remove(&mut self, key: Word) {
        let key = unsafe { Value::copy_from(key, self.key_ref) };
        if let Some(index) = self.find(&key) {
            self.entries.remove(index);
        }
    }

    pub(super) fn snapshot(&self, keys: bool) -> Word {
        let selected = self
            .entries
            .iter()
            .map(|(key, value)| if keys { key } else { value })
            .cloned()
            .collect();
        Array::from_elements(
            selected,
            vec![self.entries.len()],
            if keys { self.key_ref } else { self.value_ref },
        )
    }
}

impl Set {
    fn insert(&mut self, value: Value) -> Result<(), i32> {
        if !self.items.iter().any(|item| equal(item, &value)) {
            self.items.try_reserve(1).map_err(|_| SIZE_OVERFLOW)?;
            self.items.push(value);
        }
        Ok(())
    }

    pub(super) unsafe fn create(args: &[Word]) -> Result<Word, i32> {
        let mut set = Self {
            items: Vec::new(),
            key_ref: args[0],
        };
        for &value in &args[1..] {
            unsafe { set.add(value) }?;
        }
        Ok(object(Object::Set(set)))
    }

    pub(super) unsafe fn add(&mut self, value: Word) -> Result<(), i32> {
        self.insert(unsafe { Value::copy_from(value, self.key_ref) })
    }

    pub(super) unsafe fn contains(&self, value: Word) -> Word {
        let value = unsafe { Value::copy_from(value, self.key_ref) };
        Word::from(self.items.iter().any(|item| equal(item, &value)))
    }

    pub(super) fn combine(&self, other: &Self, union: bool) -> Result<Word, i32> {
        let items = if union {
            self.items.clone()
        } else {
            self.items
                .iter()
                .filter(|value| other.items.iter().any(|item| equal(item, value)))
                .cloned()
                .collect()
        };
        let mut result = Self {
            items,
            key_ref: self.key_ref,
        };
        if union {
            for other in &other.items {
                result.insert(other.clone())?;
            }
        }
        Ok(object(Object::Set(result)))
    }

    pub(super) fn snapshot(&self) -> Word {
        Array::from_elements(self.items.clone(), vec![self.items.len()], self.key_ref)
    }
}
