use super::*;
use hashbrown::HashTable;
use std::hash::{BuildHasher, RandomState};
use xb_abi::KEY_ERROR;

// Keep small containers allocation-free apart from their ordered storage.
const LINEAR_LIMIT: usize = 128;

#[derive(Clone)]
struct Index {
    hashes: RandomState,
    positions: HashTable<usize>,
}

#[derive(Clone)]
pub(in crate::managed) struct Dict {
    entries: Vec<(Value, Value)>,
    index: Option<Box<Index>>,
    key_storage: ElementStorage,
    value_storage: ElementStorage,
}

#[derive(Clone)]
pub(in crate::managed) struct Set {
    pub(in crate::managed) items: Vec<Value>,
    index: Option<Box<Index>>,
    key_storage: ElementStorage,
}

// Keys are either immediate words or immutable text. Borrow the caller's
// reference for the duration of the operation, including collision checks.
#[derive(Clone, Copy)]
enum Key<'a> {
    Word(Word),
    Text(&'a RefCell<Object>),
}

// Only immediate words and text can be inserted as keys.
unsafe fn own_key(word: Word, kind: ElementStorage) -> Value {
    if !kind.is_managed() {
        Value::Word(word)
    } else {
        Value::Ref(unsafe { Handle::acquire(word) }.expect("a key is nonnull"))
    }
}

impl<'a> Key<'a> {
    unsafe fn from_arg(word: &'a Word, kind: ElementStorage) -> Self {
        if !kind.is_managed() {
            Self::Word(*word)
        } else {
            Self::Text(unsafe { object_at(word) })
        }
    }

    fn hash(self, hashes: &RandomState) -> u64 {
        match self {
            Self::Word(word) => hashes.hash_one(word),
            Self::Text(text) => {
                let text = text.borrow();
                let Object::Text(text) = &*text else {
                    unreachable!()
                };
                hashes.hash_one(text.as_str())
            }
        }
    }

    fn matches(self, other: &Value) -> bool {
        match (self, other) {
            (Self::Word(a), Value::Word(b)) => a == *b,
            (Self::Text(a), Value::Ref(b)) => {
                matches!((&*a.borrow(), &*b.borrow()), (Object::Text(a), Object::Text(b)) if a.as_str() == b.as_str())
            }
            _ => false,
        }
    }
}

fn key(value: &Value) -> Key<'_> {
    match value {
        Value::Word(word) => Key::Word(*word),
        Value::Ref(text) => Key::Text(text),
        _ => unreachable!("only words and strings can be keys"),
    }
}

pub(in crate::managed) fn equal(lhs: &Value, rhs: &Value) -> bool {
    match lhs {
        Value::Word(_) | Value::Ref(_) => key(lhs).matches(rhs),
        _ => false,
    }
}

trait Entry {
    fn stored_key(&self) -> &Value;
    fn key(&self) -> Key<'_> {
        key(self.stored_key())
    }
}
impl Entry for Value {
    fn stored_key(&self) -> &Value {
        self
    }
}
impl Entry for (Value, Value) {
    fn stored_key(&self) -> &Value {
        &self.0
    }
}

#[inline]
fn find(entries: &[impl Entry], index: Option<&Index>, needle: Key<'_>) -> Option<usize> {
    let matches = |i: usize| needle.matches(entries[i].stored_key());
    if let Some(index) = index {
        // A hit at the front needs neither hashing nor a table probe.
        if !entries.is_empty() && matches(0) {
            return Some(0);
        }
        return index
            .positions
            .find(needle.hash(&index.hashes), |&i| matches(i))
            .copied();
    }
    match needle {
        Key::Word(n) => entries
            .iter()
            .position(|e| matches!(e.stored_key(), Value::Word(v) if *v == n)),
        Key::Text(_) => entries.iter().position(|e| needle.matches(e.stored_key())),
    }
}

impl Index {
    // The slice is dense both at promotion and after compaction.
    fn rebuild(&mut self, entries: &[impl Entry]) {
        self.positions.clear();
        for (i, entry) in entries.iter().enumerate() {
            self.positions
                .insert_unique(entry.key().hash(&self.hashes), i, |&j| {
                    entries[j].key().hash(&self.hashes)
                });
        }
    }

    fn build(entries: &[impl Entry]) -> Result<Box<Self>, i32> {
        let mut index = Box::new(Self {
            hashes: RandomState::new(),
            positions: HashTable::new(),
        });
        index
            .positions
            .try_reserve(entries.len(), |_| unreachable!())
            .map_err(|_| SIZE_OVERFLOW)?;
        index.rebuild(entries);
        Ok(index)
    }
}

// Reserve before publishing the position so an allocation error leaves the
// ordered storage and the index consistent.
#[inline]
fn push<T: Entry>(
    entries: &mut Vec<T>,
    index: &mut Option<Box<Index>>,
    item: T,
) -> Result<(), i32> {
    entries.try_reserve(1).map_err(|_| SIZE_OVERFLOW)?;
    if entries.len() >= LINEAR_LIMIT || index.is_some() {
        index_item(entries, index, &item)?;
    }
    entries.push(item);
    Ok(())
}

// Keep hashing and rehashing off the small-container insertion path.
#[inline(never)]
fn index_item<T: Entry>(
    entries: &[T],
    index: &mut Option<Box<Index>>,
    item: &T,
) -> Result<(), i32> {
    if index.is_none() {
        *index = Some(Index::build(entries)?);
    }
    if let Some(index) = index {
        let rehash = |&i: &usize| entries[i].key().hash(&index.hashes);
        index
            .positions
            .try_reserve(1, rehash)
            .map_err(|_| SIZE_OVERFLOW)?;
        index
            .positions
            .insert_unique(item.key().hash(&index.hashes), entries.len(), rehash);
    }
    Ok(())
}

// Limit speculative capacity when a literal repeats the same key.
fn literal<T>(count: usize) -> Result<Vec<T>, i32> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    items
        .try_reserve_exact(count.min(64))
        .map_err(|_| SIZE_OVERFLOW)?;
    Ok(items)
}

impl Dict {
    pub(in crate::managed) fn strings(entries: Vec<(Value, Value)>) -> Self {
        let index = if entries.len() > LINEAR_LIMIT {
            Index::build(&entries).ok()
        } else {
            None
        };
        Self {
            entries,
            index,
            key_storage: StorageKind::Reference.element(),
            value_storage: StorageKind::Reference.element().as_leaf(),
        }
    }

    pub(in crate::managed) fn len(&self) -> usize {
        self.index
            .as_ref()
            .map_or(self.entries.len(), |index| index.positions.len())
    }

    pub(in crate::managed) fn iter(&self) -> impl Iterator<Item = &(Value, Value)> {
        self.entries
            .iter()
            .filter(|(k, _)| !matches!(k, Value::Nullable(None)))
    }

    pub(in crate::managed) fn slot(&self, index: usize) -> Option<&Value> {
        self.entries
            .get(index / 2)
            .map(|(key, value)| if index % 2 == 0 { key } else { value })
    }

    pub(in crate::managed) fn has_managed_slots(&self) -> bool {
        self.key_storage.is_managed() || self.value_storage.is_managed()
    }

    pub(in crate::managed) fn gc_candidate(&self) -> bool {
        // Managed keys are strings, so only the value can complete a cycle.
        self.value_storage.can_hold_cycle()
    }

    pub(in crate::managed) fn gc_pop(&mut self) -> Option<Word> {
        let (_, value) = self.entries.last_mut()?;
        if value.owned_handle().is_some() {
            return Some(std::mem::replace(value, Value::Word(0)).into_edge());
        }
        // The index stores only integer positions. Nothing consults it after
        // commit, so no hash lookup or index rebuild is necessary on this path.
        self.entries.pop().map(|(key, _)| key.into_edge())
    }

    #[inline]
    unsafe fn find(&self, word: Word) -> Option<usize> {
        find(&self.entries, self.index.as_deref(), unsafe {
            Key::from_arg(&word, self.key_storage)
        })
    }

    pub(in crate::managed) unsafe fn create(args: &[Word]) -> Result<Word, i32> {
        let mut dict = Self {
            entries: literal((args.len() - 2) / 2)?,
            index: None,
            key_storage: ElementStorage::from_word(args[0]),
            value_storage: ElementStorage::from_word(args[1]),
        };
        for pair in args[2..].chunks_exact(2) {
            unsafe { dict.set(pair[0], pair[1]) }?;
        }
        Ok(object(Object::Dict(dict)))
    }

    pub(in crate::managed) unsafe fn get(&self, key: Word, alias: bool) -> Result<Word, i32> {
        let index = unsafe { self.find(key) }.ok_or(KEY_ERROR)?;
        let value = &self.entries[index].1;
        Ok(if alias { value.alias() } else { value.clone() }.into_word())
    }

    pub(in crate::managed) unsafe fn get_optional(&self, key: Word) -> Word {
        let Some(index) = (unsafe { self.find(key) }) else {
            return 0;
        };
        let value = self.entries[index].1.clone();
        if self.value_storage.is_optional() {
            value.into_word()
        } else {
            object(Object::Optional(value))
        }
    }

    #[inline]
    pub(in crate::managed) unsafe fn set(&mut self, key: Word, value: Word) -> Result<bool, i32> {
        let value = unsafe { Value::copy_from(value, self.value_storage) };
        if let Some(index) = unsafe { self.find(key) } {
            self.entries[index].1 = value;
            Ok(self.value_storage.is_managed())
        } else {
            let key = unsafe { own_key(key, self.key_storage) };
            push(&mut self.entries, &mut self.index, (key, value))?;
            Ok(self.has_managed_slots())
        }
    }

    pub(in crate::managed) unsafe fn contains(&self, key: Word) -> Word {
        Word::from(unsafe { self.find(key) }.is_some())
    }

    pub(in crate::managed) unsafe fn remove(&mut self, word: Word) -> bool {
        let needle = unsafe { Key::from_arg(&word, self.key_storage) };
        let Some(index) = &mut self.index else {
            if let Some(i) = find(&self.entries, None, needle) {
                self.entries.remove(i);
                return self.has_managed_slots();
            }
            return false;
        };
        let Ok(entry) = index
            .positions
            .find_entry(needle.hash(&index.hashes), |&i| {
                needle.matches(self.entries[i].stored_key())
            })
        else {
            return false;
        };
        let (i, _) = entry.remove();
        // Nullable keys are impossible. Clear both slots immediately to release
        // their owners and keep physical slot traversal valid across holes.
        self.entries[i] = (Value::Nullable(None), Value::Word(0));
        if index.positions.len() <= self.entries.len() / 2 {
            self.entries
                .retain(|(k, _)| !matches!(k, Value::Nullable(None)));
            if self.entries.len() <= LINEAR_LIMIT {
                self.index = None;
            } else {
                index.rebuild(&self.entries);
            }
        }
        self.has_managed_slots()
    }

    pub(in crate::managed) fn snapshot(&self, keys: bool) -> Word {
        let mut selected = Vec::with_capacity(self.len());
        selected.extend(
            self.iter()
                .map(|(key, value)| if keys { key } else { value })
                .cloned(),
        );
        Array::from_elements(
            selected,
            vec![self.len()],
            if keys {
                self.key_storage.as_leaf()
            } else {
                self.value_storage
            },
        )
    }
}

// The SDK materializer already owns every member of the typed copy.
impl Dict {
    pub(in crate::managed) fn copy_storage(&self) -> (ElementStorage, ElementStorage) {
        (self.key_storage, self.value_storage)
    }

    pub(in crate::managed) fn empty_copy(
        key_storage: ElementStorage,
        value_storage: ElementStorage,
    ) -> Self {
        Self {
            entries: Vec::new(),
            index: None,
            key_storage,
            value_storage,
        }
    }

    // The caller validated every key/value against the schema before moving
    // the owners here; unlike assignment, a repeated key is malformed wire.
    pub(in crate::managed) fn insert_copy(&mut self, key: Value, value: Value) -> Result<(), i32> {
        if find(&self.entries, self.index.as_deref(), self::key(&key)).is_some() {
            return Err(VALUE_ERROR);
        }
        push(&mut self.entries, &mut self.index, (key, value))
    }
}

// Read-only SDK views use the physical slots and existing dictionary hash
// index. Keep borrowed Rust keys off the regular XBN lookup path.
impl Dict {
    pub(in crate::managed) fn view_entry(&self, index: usize) -> Option<Option<&(Value, Value)>> {
        self.entries
            .get(index)
            .map(|entry| (!matches!(entry.0, Value::Nullable(None))).then_some(entry))
    }

    pub(in crate::managed) fn view_lookup_word(&self, word: Word) -> Option<&Value> {
        find(&self.entries, self.index.as_deref(), Key::Word(word)).map(|i| &self.entries[i].1)
    }

    pub(in crate::managed) fn view_lookup_text(&self, needle: &str) -> Option<&Value> {
        let matches = |i: usize| {
            let Value::Ref(handle) = &self.entries[i].0 else {
                return false;
            };
            let Ok(object) = handle.try_borrow() else {
                return false;
            };
            matches!(&*object, Object::Text(s) if s.as_str() == needle)
        };
        let pos = if let Some(index) = &self.index {
            if !self.entries.is_empty() && matches(0) {
                Some(0)
            } else {
                index
                    .positions
                    .find(index.hashes.hash_one(needle), |&i| matches(i))
                    .copied()
            }
        } else {
            (0..self.entries.len()).find(|&i| matches(i))
        };
        pos.map(|i| &self.entries[i].1)
    }
}

impl Set {
    pub(in crate::managed) fn copy_storage(&self) -> ElementStorage {
        self.key_storage
    }

    pub(in crate::managed) fn empty_copy(storage: ElementStorage) -> Self {
        Self {
            items: Vec::new(),
            index: None,
            key_storage: storage,
        }
    }
    pub(in crate::managed) fn insert_copy(&mut self, value: Value) -> Result<(), i32> {
        push(&mut self.items, &mut self.index, value)
    }
    pub(in crate::managed) fn has_managed_slots(&self) -> bool {
        self.key_storage.is_managed()
    }

    pub(in crate::managed) unsafe fn create(args: &[Word]) -> Result<Word, i32> {
        let mut set = Self {
            items: literal(args.len() - 1)?,
            index: None,
            key_storage: ElementStorage::from_word(args[0]),
        };
        for &value in &args[1..] {
            unsafe { set.add(value) }?;
        }
        Ok(object(Object::Set(set)))
    }

    #[inline]
    fn has(&self, needle: Key<'_>) -> bool {
        find(&self.items, self.index.as_deref(), needle).is_some()
    }

    #[inline]
    pub(in crate::managed) unsafe fn add(&mut self, value: Word) -> Result<bool, i32> {
        if !self.has(unsafe { Key::from_arg(&value, self.key_storage) }) {
            let item = unsafe { own_key(value, self.key_storage) };
            push(&mut self.items, &mut self.index, item)?;
            return Ok(self.has_managed_slots());
        }
        Ok(false)
    }

    pub(in crate::managed) unsafe fn contains(&self, value: Word) -> Word {
        Word::from(self.has(unsafe { Key::from_arg(&value, self.key_storage) }))
    }

    pub(in crate::managed) fn combine(&self, other: &Self, union: bool) -> Result<Word, i32> {
        let mut result = if union {
            self.clone()
        } else {
            Self {
                items: Vec::new(),
                index: None,
                key_storage: self.key_storage,
            }
        };
        if union {
            for item in &other.items {
                if !result.has(item.key()) {
                    push(&mut result.items, &mut result.index, item.clone())?;
                }
            }
        } else {
            for item in &self.items {
                if other.has(item.key()) {
                    push(&mut result.items, &mut result.index, item.clone())?;
                }
            }
        }
        Ok(object(Object::Set(result)))
    }

    pub(in crate::managed) fn snapshot(&self) -> Word {
        Array::from_elements(
            self.items.clone(),
            vec![self.items.len()],
            self.key_storage.as_leaf(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_hash_still_requires_an_equal_key() {
        let items = [Value::Word(1), Value::Word(2), Value::Word(3)];
        let mut index = Index::build(&items).unwrap();
        let hash = Key::Word(4).hash(&index.hashes);
        index.positions.clear();
        for i in 0..items.len() {
            index.positions.insert_unique(hash, i, |_| hash);
        }
        assert_eq!(find(&items, Some(&index), Key::Word(4)), None);
    }

    #[test]
    fn repeated_removal_and_reinsertion_match_ordered_linear_storage() {
        let mut dict = Dict {
            entries: Vec::new(),
            index: None,
            key_storage: StorageKind::Immediate.element(),
            value_storage: StorageKind::Immediate.element(),
        };
        let mut model = Vec::new();
        let mut seed = 42_u32;
        for step in 0..4096 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let k = Word::from((seed >> 16) % 397);
            if seed & 1 == 0 {
                unsafe { dict.remove(k) };
                model.retain(|&(n, _)| n != k);
            } else {
                unsafe { dict.set(k, step) }.unwrap();
                if let Some((_, v)) = model.iter_mut().find(|(n, _)| *n == k) {
                    *v = step;
                } else {
                    model.push((k, step));
                }
            }
            assert_eq!(dict.len(), model.len());
            assert!(
                dict.iter()
                    .map(|(k, v)| (k.borrowed_word(), v.borrowed_word()))
                    .eq(model.iter().copied())
            );
            for &(key, value) in &model {
                assert_eq!(unsafe { dict.get(key, false) }, Ok(value));
            }
        }
    }
}
