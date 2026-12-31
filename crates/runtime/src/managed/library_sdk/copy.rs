//! Typed SDK copies. Values are owned by one runtime; wire bytes carry
//! neither handles nor a borrowed Rust/XBN allocation across the boundary.
use super::super::{
    Array, Dict, ElementStorage, Handle, Object, StorageKind, Value, Word, object_at,
};
use std::ffi::c_void;
use xb_abi::library::copy::{
    CYCLE, INVALID, LIMIT, MAX_COPY_BYTES, MAX_COPY_NODES, MAX_DEPTH, OK, Reader, Schema, Type,
    Writer, element_count,
};

type CopyResult<T> = Result<T, i32>;

// Use only the local type's storage kind to validate an existing container:
// the compiler's GC leaf proofs are optional hints, not part of the wire ABI.
fn valid_word(ty: &Type, bits: u64) -> bool {
    match ty {
        Type::Bool => bits <= 1,
        Type::Byte => bits <= 255,
        Type::Int | Type::Float => true,
        _ => false,
    }
}

// Bounded even for an empty record (which occupies no bytes on the wire).
fn charge(remaining: &mut usize, n: usize) -> CopyResult<()> {
    *remaining = remaining.checked_sub(n).ok_or(LIMIT)?;
    Ok(())
}

struct Encode<'a> {
    schema: &'a Schema,
    wire: Writer,
    active: [Word; MAX_DEPTH],
    remaining: usize,
}

impl Encode<'_> {
    fn value(&mut self, ty: &Type, value: &Value, depth: usize) -> CopyResult<()> {
        if value.kind() != ty.storage() {
            return Err(INVALID);
        }
        // The parent borrow keeps the child alive. No borrow escapes the
        // traversal and there are no calls into publisher code during it.
        unsafe { self.word(ty, value.borrowed_word(), depth) }
    }

    /// # Safety
    /// A nonzero managed word is borrowed from the caller's live allocation.
    /// Immediate bits are supplied instead for an immediate root.
    unsafe fn word(&mut self, ty: &Type, word: Word, depth: usize) -> CopyResult<()> {
        if depth >= MAX_DEPTH {
            return Err(LIMIT);
        }
        charge(&mut self.remaining, 1)?;
        if ty.storage() == StorageKind::Immediate {
            return if valid_word(ty, word as u64) {
                self.wire.word(word as u64)
            } else {
                Err(INVALID)
            };
        }
        if word == 0 {
            return if matches!(ty, Type::Optional(_)) {
                self.wire.flag(0)
            } else {
                Err(INVALID)
            };
        }
        // Only ancestors are active. An alias in a different branch is a
        // separate copy, unlike an edge back to a current ancestor.
        if self.active[..depth].contains(&word) {
            return Err(CYCLE);
        }
        self.active[depth] = word;
        let object = unsafe { object_at(&word) }
            .try_borrow()
            .map_err(|_| INVALID)?;
        self.object(ty, &object, depth + 1)
    }

    fn object(&mut self, ty: &Type, object: &Object, depth: usize) -> CopyResult<()> {
        match (ty, object) {
            (Type::Text, Object::Text(s)) => self.wire.buffer(s.as_bytes()),
            (Type::Bytes, Object::Bytes(b)) => self.wire.buffer(b),
            (Type::Optional(inner), Object::Optional(value)) => {
                self.wire.flag(1)?;
                self.value(inner, value, depth)
            }
            (Type::Record(id), Object::Record(fields)) => {
                let layout = self.schema.records.get(*id).ok_or(INVALID)?;
                if fields.len() != layout.len() {
                    return Err(INVALID);
                }
                if fields.len() > self.remaining {
                    return Err(LIMIT);
                }
                for (ty, value) in layout.iter().zip(fields) {
                    self.value(ty, value, depth)?;
                }
                Ok(())
            }
            (Type::Array(inner, rank), Object::Array(array)) => {
                if *rank == 0
                    || array.shape.len() != *rank
                    || array.element_storage.kind() != inner.storage()
                {
                    return Err(INVALID);
                }
                // Rank-one arrays are resizable, so shape[0] may be stale.
                if *rank == 1 {
                    self.wire.len(array.elements.len())?;
                } else {
                    if element_count(&array.shape)? != array.elements.len() {
                        return Err(INVALID);
                    }
                    for &dim in &array.shape {
                        self.wire.len(dim)?;
                    }
                }
                if array.elements.len() > self.remaining {
                    return Err(LIMIT);
                }
                for value in &array.elements {
                    self.value(inner, value, depth)?;
                }
                Ok(())
            }
            (Type::Dict(key, value), Object::Dict(dict)) => {
                let (ks, vs) = dict.copy_storage();
                if !key.dict_key() || ks.kind() != key.storage() || vs.kind() != value.storage() {
                    return Err(INVALID);
                }
                let count = dict.len();
                if count > self.remaining / 2 {
                    return Err(LIMIT);
                }
                self.wire.len(count)?;
                let mut seen = 0;
                // The associative store can contain removed physical slots.
                for (k, v) in dict.iter() {
                    self.value(key, k, depth)?;
                    self.value(value, v, depth)?;
                    seen += 1;
                }
                if seen != count {
                    return Err(INVALID);
                }
                Ok(())
            }
            _ => Err(INVALID),
        }
    }
}

// Record returns are handled by the existing v1 record ABI. Only primitive
// leaves and their collection/optional combinations can be returned here.
fn copy_result_type(ty: &Type) -> bool {
    match ty {
        Type::Record(_) => false,
        Type::Array(e, _) | Type::Optional(e) => copy_result_type(e),
        Type::Dict(k, v) => k.dict_key() && copy_result_type(v),
        _ => true,
    }
}

fn result_storage(ty: &Type) -> ElementStorage {
    // The return subset contains no record, hence no recursive type. All its
    // children are strictly smaller types; typed mutation cannot add a cycle.
    ty.storage().element().as_leaf()
}

// Record returns are excluded, so every value has a positive lower bound
// on its wire size even if its contained collections are empty.
fn minimum_size(ty: &Type) -> usize {
    match ty {
        Type::Optional(_) => 1,
        Type::Array(_, rank) => rank * 8,
        _ => 8,
    }
}

struct Decode<'a> {
    wire: Reader<'a>,
    remaining: usize,
}

impl Decode<'_> {
    fn value(&mut self, ty: &Type, depth: usize) -> CopyResult<Value> {
        if depth >= MAX_DEPTH {
            return Err(LIMIT);
        }
        charge(&mut self.remaining, 1)?;
        let value = match ty {
            Type::Int | Type::Float | Type::Bool | Type::Byte => {
                let bits = self.wire.word()?;
                if !valid_word(ty, bits) {
                    return Err(INVALID);
                }
                Value::Word(bits as Word)
            }
            Type::Text | Type::Bytes => {
                let input = self.wire.buffer()?;
                let mut data = Vec::new();
                data.try_reserve_exact(input.len()).map_err(|_| LIMIT)?;
                data.extend_from_slice(input);
                let object = if matches!(ty, Type::Text) {
                    Object::Text(String::from_utf8(data).map_err(|_| INVALID)?.into())
                } else {
                    Object::Bytes(data)
                };
                Value::Ref(Handle::new(object))
            }
            Type::Array(inner, rank) => {
                if *rank == 0 || *rank > self.wire.remaining() / 8 {
                    return Err(INVALID);
                }
                let mut shape = Vec::new();
                shape.try_reserve_exact(*rank).map_err(|_| LIMIT)?;
                for _ in 0..*rank {
                    shape.push(self.wire.len()?);
                }
                let count = element_count(&shape)?;
                // At least one byte per element in this record-free subset.
                if count > self.remaining {
                    return Err(LIMIT);
                }
                if count > self.wire.remaining() / minimum_size(inner) {
                    return Err(INVALID);
                }
                let mut elements = Vec::new();
                elements.try_reserve_exact(count).map_err(|_| LIMIT)?;
                for _ in 0..count {
                    elements.push(self.value(inner, depth + 1)?);
                }
                Value::Ref(Handle::new(Object::Array(Array {
                    elements,
                    shape,
                    element_storage: result_storage(inner),
                })))
            }
            Type::Dict(key, value) => {
                if !key.dict_key() {
                    return Err(INVALID);
                }
                let count = self.wire.len()?;
                if count > self.remaining / 2 {
                    return Err(LIMIT);
                }
                // Every supported key needs at least eight bytes.
                if count > self.wire.remaining() / (minimum_size(key) + minimum_size(value)) {
                    return Err(INVALID);
                }
                let mut dict = Dict::empty_copy(result_storage(key), result_storage(value));
                for _ in 0..count {
                    let k = self.value(key, depth + 1)?;
                    let v = self.value(value, depth + 1)?;
                    dict.insert_copy(k, v).map_err(|status| {
                        if status == xb_abi::SIZE_OVERFLOW {
                            LIMIT
                        } else {
                            INVALID
                        }
                    })?;
                }
                Value::Ref(Handle::new(Object::Dict(dict)))
            }
            Type::Optional(inner) => match self.wire.flag()? {
                0 => Value::Nullable(None),
                1 => {
                    let inner = self.value(inner, depth + 1)?;
                    Value::Nullable(Some(Handle::new(Object::Optional(inner))))
                }
                _ => return Err(INVALID),
            },
            Type::Record(_) => return Err(INVALID),
        };
        Ok(value)
    }
}

/// # Safety
/// A nonempty input points to readable bytes for its supplied length.
unsafe fn input<'a>(ptr: *const u8, len: usize) -> CopyResult<&'a [u8]> {
    if len > MAX_COPY_BYTES || len > isize::MAX as usize {
        return Err(LIMIT);
    }
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(INVALID);
    }
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// # Safety
/// The root schema must describe the caller's word storage: nonzero managed
/// words point to live objects owned by this thread; immediate words are bits.
/// All schema bytes are readable. The receiving callback copies the entire
/// buffer before returning, does not unwind, and owns its context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_read_copy(
    word: Word,
    schema: *const u8,
    schema_len: usize,
    receive: unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i32,
    ctx: *mut c_void,
) -> i32 {
    let result = (|| {
        let schema = Schema::decode(unsafe { input(schema, schema_len) }?).map_err(|_| INVALID)?;
        if !schema.root.storage().is_managed() {
            return Err(INVALID);
        }
        let mut encode = Encode {
            schema: &schema,
            wire: Writer::default(),
            active: [0; MAX_DEPTH],
            remaining: MAX_COPY_NODES,
        };
        unsafe { encode.word(&schema.root, word, 0) }?;
        // No borrow of a runtime object is alive when invoking the receiver.
        let bytes = encode.wire.as_bytes();
        let status = unsafe { receive(ctx, bytes.as_ptr(), bytes.len()) };
        if status == OK { Ok(()) } else { Err(status) }
    })();
    result.map_or_else(|status| status, |()| OK)
}

/// # Safety
/// All input bytes are readable. The result points to a writable, disjoint
/// word. Success transfers ownership of a new managed value (or a null
/// optional); on error the output is untouched and all local owners drop.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xbn_sdk_v1_new_copy(
    schema: *const u8,
    schema_len: usize,
    data: *const u8,
    data_len: usize,
    out: *mut Word,
) -> i32 {
    let result = (|| {
        if out.is_null() {
            return Err(INVALID);
        }
        let schema = Schema::decode(unsafe { input(schema, schema_len) }?).map_err(|_| INVALID)?;
        if !schema.root.storage().is_managed() || !copy_result_type(&schema.root) {
            return Err(INVALID);
        }
        let mut decode = Decode {
            wire: Reader::new(unsafe { input(data, data_len) }?),
            remaining: MAX_COPY_NODES,
        };
        let value = decode.value(&schema.root, 0)?;
        if decode.wire.remaining() != 0 {
            return Err(INVALID);
        }
        unsafe { out.write(value.into_word()) };
        Ok(())
    })();
    result.map_or_else(|status| status, |()| OK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::ownership::{xb_check_allocations, xb_release};

    fn schema(root: Type) -> Schema {
        Schema {
            records: Vec::new(),
            root,
        }
    }

    fn array(inner: Type, rank: usize) -> Type {
        Type::Array(Box::new(inner), rank)
    }

    fn dict(key: Type, value: Type) -> Type {
        Type::Dict(Box::new(key), Box::new(value))
    }

    fn optional(inner: Type) -> Type {
        Type::Optional(Box::new(inner))
    }

    unsafe extern "C" fn receive(ctx: *mut c_void, p: *const u8, len: usize) -> i32 {
        let target = unsafe { &mut *ctx.cast::<Vec<u8>>() };
        let bytes = unsafe { std::slice::from_raw_parts(p, len) };
        target.extend_from_slice(bytes);
        OK
    }

    fn encode(schema: &Schema, word: Word) -> (i32, Vec<u8>) {
        let schema = schema.encode().unwrap();
        let mut output = Vec::<u8>::new();
        let status = unsafe {
            xbn_sdk_v1_read_copy(
                word,
                schema.as_ptr(),
                schema.len(),
                receive,
                (&mut output as *mut Vec<u8>).cast(),
            )
        };
        (status, output)
    }

    fn decode(schema: &Schema, data: &[u8]) -> (i32, Word) {
        let schema = schema.encode().unwrap();
        let mut out = -1;
        let status = unsafe {
            xbn_sdk_v1_new_copy(
                schema.as_ptr(),
                schema.len(),
                data.as_ptr(),
                data.len(),
                &mut out,
            )
        };
        (status, out)
    }

    fn roundtrip(schema: &Schema, data: &[u8]) -> Word {
        let (status, word) = decode(schema, data);
        assert_eq!(status, OK);
        assert_eq!(encode(schema, word), (OK, data.to_vec()));
        word
    }

    fn failed(schema: &Schema, bytes: &[u8], status: i32) {
        assert_eq!(decode(schema, bytes), (status, -1));
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn optional_null_empty_and_rectangular_nested_values() {
        let s = schema(array(optional(dict(Type::Text, array(Type::Bytes, 1))), 2));
        let mut w = Writer::default();
        w.len(2).unwrap();
        w.len(2).unwrap();
        w.flag(1).unwrap(); // Some dictionary with two keys
        w.len(2).unwrap();
        w.buffer("雪".as_bytes()).unwrap();
        w.len(2).unwrap(); // two independently owned byte buffers
        w.buffer(b"").unwrap();
        w.buffer(b"\0\xff").unwrap();
        w.buffer(b"empty").unwrap();
        w.len(0).unwrap();
        w.flag(0).unwrap();
        w.flag(1).unwrap();
        w.len(0).unwrap(); // Some(empty dict)
        w.flag(0).unwrap();
        let word = roundtrip(&s, w.as_bytes());
        unsafe { xb_release(word) };
        let null = schema(optional(array(Type::Int, 1)));
        assert_eq!(roundtrip(&null, &[0]), 0);
        let mut some_empty = Writer::default();
        some_empty.flag(1).unwrap();
        some_empty.len(0).unwrap();
        let word = roundtrip(&null, some_empty.as_bytes());
        assert_ne!(word, 0);
        unsafe { xb_release(word) };

        // A zero dimension is valid even if preceding nonzero dimensions
        // would overflow a multiplication.
        let empty = schema(array(Type::Bool, 3));
        let mut w = Writer::default();
        w.word(i64::MAX as u64).unwrap();
        w.len(3).unwrap();
        w.len(0).unwrap();
        let word = roundtrip(&empty, w.as_bytes());
        unsafe { xb_release(word) };
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn resizable_array_aliases_are_copied_independently() {
        let s = schema(array(Type::Bytes, 1));
        let shared = Handle::new(Object::Bytes(b"ABC".to_vec()));
        let original = Handle::new(Object::Array(Array {
            elements: vec![Value::Ref(shared.clone()), Value::Ref(shared.clone())],
            shape: vec![1], // rank-one append did not update shape[0]
            element_storage: result_storage(&Type::Bytes),
        }));
        let (status, bytes) = encode(&s, original.borrowed_word());
        assert_eq!(status, OK);
        let result = roundtrip(&s, &bytes);
        let copied = unsafe { Handle::from_owned_word(result) }.unwrap();
        let copied_object = copied.borrow();
        let Object::Array(copied_array) = &*copied_object else {
            panic!("array")
        };
        assert_eq!(copied_array.shape, [2]);
        let [Value::Ref(first), Value::Ref(second)] = copied_array.elements.as_slice() else {
            panic!("elements")
        };
        assert_ne!(first.borrowed_word(), second.borrowed_word());
        assert_ne!(first.borrowed_word(), shared.borrowed_word());
        let mut changed = first.borrow_mut();
        let Object::Bytes(data) = &mut *changed else {
            panic!("bytes")
        };
        data[0] = b'Z';
        assert!(matches!(&*second.borrow(), Object::Bytes(b) if b == b"ABC"));
        assert!(matches!(&*shared.borrow(), Object::Bytes(b) if b == b"ABC"));
        drop(changed);
        drop(copied_object);
        drop(copied);
        drop(original);
        drop(shared);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn dictionary_copy_skips_removed_slots_and_preserves_order() {
        let s = schema(dict(Type::Int, Type::Text));
        let mut original =
            Dict::empty_copy(result_storage(&Type::Int), result_storage(&Type::Text));
        for i in 0..180 {
            original
                .insert_copy(
                    Value::Word(i),
                    Value::Ref(Handle::new(Object::Text(i.to_string().into()))),
                )
                .unwrap();
        }
        for i in [0, 127, 179] {
            assert!(unsafe { original.remove(i) }); // still indexed, with holes
        }
        let original = Handle::new(Object::Dict(original));
        let (status, data) = encode(&s, original.borrowed_word());
        assert_eq!(status, OK);
        let mut reader = Reader::new(&data);
        assert_eq!(reader.len(), Ok(177));
        for i in (0..180).filter(|i| ![0, 127, 179].contains(i)) {
            assert_eq!(reader.word(), Ok(i));
            assert_eq!(reader.buffer(), Ok(i.to_string().as_bytes()));
        }
        assert_eq!(reader.remaining(), 0);
        let word = roundtrip(&s, &data);
        unsafe { xb_release(word) };
        drop(original);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn recursive_record_input_rejects_only_active_ancestors() {
        let s = Schema {
            root: Type::Record(0),
            records: vec![vec![Type::Text, optional(Type::Record(0))]],
        };
        let text = Handle::new(Object::Text("leaf".into()));
        let record = Handle::new_classified(
            Object::Record(vec![Value::Ref(text.clone()), Value::Nullable(None)]),
            true,
        );
        let (status, data) = encode(&s, record.borrowed_word());
        assert_eq!(status, OK);
        let mut r = Reader::new(&data);
        assert_eq!(r.buffer(), Ok(b"leaf".as_slice()));
        assert_eq!(r.flag(), Ok(0));

        // The XBN runtime can contain cycles through managed fields; this
        // test creates one without using arbitrary pointers and then unlinks it.
        {
            let child = Handle::new(Object::Optional(Value::Record(record.clone())));
            let mut obj = record.borrow_mut();
            let Object::Record(fields) = &mut *obj else {
                panic!("record")
            };
            fields[1] = Value::Nullable(Some(child));
        }
        assert_eq!(encode(&s, record.borrowed_word()), (CYCLE, vec![]));
        {
            let mut obj = record.borrow_mut();
            let Object::Record(fields) = &mut *obj else {
                panic!("record")
            };
            fields[1] = Value::Nullable(None);
        }
        drop(record);
        drop(text);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn bad_layout_type_storage_and_partial_payload_are_rejected() {
        let s = schema(dict(Type::Text, optional(array(Type::Text, 1))));
        let mut w = Writer::default();
        w.len(2).unwrap();
        for _ in 0..2 {
            w.buffer(b"same key").unwrap();
            w.flag(1).unwrap();
            w.len(1).unwrap();
            w.buffer(b"owned payload").unwrap();
        }
        // Even allocations made before encountering a duplicate must drop.
        failed(&s, w.as_bytes(), INVALID);
        for n in 0..w.as_bytes().len() {
            failed(&s, &w.as_bytes()[..n], INVALID);
        }
        let optional_text = schema(optional(Type::Text));
        failed(&optional_text, &[2], INVALID);
        let mut w = Writer::default();
        w.flag(1).unwrap();
        w.buffer(b"\xff").unwrap();
        failed(&optional_text, w.as_bytes(), INVALID);
        failed(&optional_text, &[0, 1], INVALID);

        let boolean = schema(array(Type::Bool, 1));
        let mut w = Writer::default();
        w.len(1).unwrap();
        w.word(2).unwrap();
        failed(&boolean, w.as_bytes(), INVALID);

        let bad = Handle::new(Object::Array(Array {
            elements: vec![Value::Word(0)],
            shape: vec![1],
            element_storage: StorageKind::Reference.element(),
        }));
        assert_eq!(
            encode(&schema(array(Type::Bytes, 1)), bad.borrowed_word()),
            (INVALID, vec![])
        );
        assert_eq!(
            encode(&schema(array(Type::Int, 1)), bad.borrowed_word()),
            (INVALID, vec![])
        );
        assert_eq!(
            encode(&schema(Type::Text), bad.borrowed_word()),
            (INVALID, vec![])
        );
        drop(bad);
        let record = Schema {
            records: vec![vec![Type::Int, Type::Bool]],
            root: Type::Record(0),
        };
        let short = Handle::new(Object::Record(vec![Value::Word(1)]));
        assert_eq!(encode(&record, short.borrowed_word()), (INVALID, vec![]));
        drop(short);
        failed(&record, &[], INVALID);

        let mut w = Writer::default();
        w.len(MAX_COPY_NODES + 1).unwrap();
        failed(&boolean, w.as_bytes(), LIMIT);
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn recursive_record_depth_boundary_and_decoder_limit() {
        let s = Schema {
            records: vec![vec![optional(Type::Record(0))]],
            root: Type::Record(0),
        };
        let mut record = Handle::new_classified(Object::Record(vec![Value::Nullable(None)]), true);
        for _ in 1..MAX_DEPTH / 2 {
            let wrapped = Handle::new(Object::Optional(Value::Record(record)));
            record =
                Handle::new_classified(Object::Record(vec![Value::Nullable(Some(wrapped))]), true);
        }
        let mut flags = vec![1; MAX_DEPTH / 2 - 1];
        flags.push(0);
        // Each record/optional pair consumes two levels, including the final
        // null optional. A recursive schema is finite even for this value.
        assert_eq!(encode(&s, record.borrowed_word()), (OK, flags));
        let over = Handle::new(Object::Optional(Value::Record(record)));
        let s = Schema {
            root: optional(s.root),
            records: s.records,
        };
        assert_eq!(encode(&s, over.borrowed_word()), (LIMIT, vec![]));
        drop(over);
        assert_eq!(xb_check_allocations(), 0);

        // A nonrecursive return schema at depth 128 is supported; a schema
        // one level deeper is not. The decoder itself has the same guard.
        let mut ty = Type::Text;
        let mut wire = Writer::default();
        for _ in 1..MAX_DEPTH {
            ty = array(ty, 1);
            wire.len(1).unwrap();
        }
        wire.buffer(b"leaf").unwrap();
        let s = schema(ty.clone());
        let word = roundtrip(&s, wire.as_bytes());
        unsafe { xb_release(word) };
        let over = array(ty, 1);
        assert!(schema(over.clone()).encode().is_err());
        let mut w = Writer::default();
        w.len(1).unwrap();
        w.put(wire.as_bytes()).unwrap();
        let mut decode = Decode {
            wire: Reader::new(w.as_bytes()),
            remaining: MAX_COPY_NODES,
        };
        assert_eq!(decode.value(&over, 0).err(), Some(LIMIT));
        assert_eq!(xb_check_allocations(), 0);
    }

    #[test]
    fn bounded_dag_expansion_and_partial_tree_cleanup() {
        // Ten actual objects expand to 1,023 copied value nodes. Use a
        // small budget to exercise the same limit without huge allocations.
        let mut value = Handle::new(Object::Bytes(b"leaf".to_vec()));
        let mut ty = Type::Bytes;
        let mut nodes = 1;
        for _ in 0..9 {
            value = Handle::new(Object::Array(Array {
                elements: vec![Value::Ref(value.clone()), Value::Ref(value)],
                shape: vec![2],
                element_storage: result_storage(&ty),
            }));
            ty = array(ty, 1);
            nodes = 1 + 2 * nodes;
        }
        assert_eq!(nodes, 1023);
        let s = schema(ty);
        let mut successful = Vec::new();
        for budget in [nodes - 1, nodes, nodes + 1] {
            let mut encode = Encode {
                schema: &s,
                wire: Writer::default(),
                active: [0; MAX_DEPTH],
                remaining: budget,
            };
            let result = unsafe { encode.word(&s.root, value.borrowed_word(), 0) };
            if budget < nodes {
                // Sharing is not a cycle, but expanding the copies exceeded
                // the node budget. A partial producer packet remains private.
                assert_eq!(result, Err(LIMIT));
                assert!(!encode.wire.as_bytes().is_empty());
            } else {
                assert_eq!(result, Ok(()));
                assert_eq!(encode.remaining, budget - nodes);
                if successful.is_empty() {
                    successful.extend_from_slice(encode.wire.as_bytes());
                } else {
                    assert_eq!(encode.wire.as_bytes(), successful);
                }
            }
        }
        drop(value);
        assert_eq!(xb_check_allocations(), 0);
        for budget in [nodes - 1, nodes, nodes + 1] {
            let mut decode = Decode {
                wire: Reader::new(&successful),
                remaining: budget,
            };
            let result = decode.value(&s.root, 0);
            if budget < nodes {
                // The late failure leaves already materialized siblings
                // owned by the staged Vec, which must drop them all.
                assert_eq!(result.err(), Some(LIMIT));
                assert!(decode.wire.remaining() < successful.len() / 2);
            } else {
                let value = result.ok().expect("within budget");
                assert_eq!(decode.remaining, budget - nodes);
                assert_eq!(decode.wire.remaining(), 0);
                drop(value);
            }
            assert_eq!(xb_check_allocations(), 0);
        }
    }

    #[test]
    fn length_limits_reject_headers_before_allocating() {
        // The raw slice guard rejects null even at the admitted limit and
        // rejects larger lengths first. No large input buffer is needed.
        for len in [MAX_COPY_BYTES - 1, MAX_COPY_BYTES, MAX_COPY_BYTES + 1] {
            let status = if len > MAX_COPY_BYTES { LIMIT } else { INVALID };
            assert_eq!(unsafe { input(std::ptr::null(), len) }, Err(status));
        }
        let s = schema(Type::Bytes);
        for len in [MAX_COPY_BYTES as u64, MAX_COPY_BYTES as u64 + 1, u64::MAX] {
            let mut w = Writer::default();
            w.word(len).unwrap();
            // The header claims bytes that aren't in the packet.
            failed(
                &s,
                w.as_bytes(),
                if len == u64::MAX { LIMIT } else { INVALID },
            );
        }

        let s = schema(array(Type::Bool, 1));
        for count in [MAX_COPY_NODES - 1, MAX_COPY_NODES, MAX_COPY_NODES + 1] {
            let mut w = Writer::default();
            w.len(count).unwrap();
            // Root costs one node. The first count fits that budget but
            // is still an incomplete packet; the other two exceed it.
            failed(
                &s,
                w.as_bytes(),
                if count < MAX_COPY_NODES {
                    INVALID
                } else {
                    LIMIT
                },
            );
        }

        let rectangular = schema(array(Type::Int, 2));
        let mut w = Writer::default();
        w.word(i64::MAX as u64).unwrap();
        w.len(2).unwrap();
        failed(&rectangular, w.as_bytes(), LIMIT);

        let pairs = schema(dict(Type::Int, Type::Bytes));
        let mut w = Writer::default();
        w.len(MAX_COPY_NODES / 2 + 1).unwrap();
        failed(&pairs, w.as_bytes(), LIMIT);
    }
}
