//! Versioned SDK value-copy wire format. The schema and value bytes carry
//! no pointers, ownership, native layouts or process-local type identities.
pub const OK: i32 = 0;
pub const INVALID: i32 = 1;
pub const CYCLE: i32 = 2;
pub const LIMIT: i32 = 3;
pub const MAX_DEPTH: usize = 128;
pub const MAX_COPY_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_COPY_NODES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Int,
    Float,
    Bool,
    Byte,
    Text,
    Bytes,
    Record(usize),
    Array(Box<Type>, usize),
    Dict(Box<Type>, Box<Type>),
    Optional(Box<Type>),
}

impl Type {
    pub fn storage(&self) -> crate::storage::StorageKind {
        use crate::storage::StorageKind::*;
        match self {
            Self::Int | Self::Float | Self::Bool | Self::Byte => Immediate,
            Self::Record(_) => Record,
            Self::Optional(_) => Optional,
            _ => Reference,
        }
    }

    pub fn dict_key(&self) -> bool {
        matches!(self, Self::Int | Self::Bool | Self::Byte | Self::Text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schema {
    pub records: Vec<Vec<Type>>,
    pub root: Type,
}

impl Schema {
    /// Table of record layouts (u32 count, u32 field count + types), then
    /// the root type. Record references are indexes into this local table.
    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        fn number(out: &mut Vec<u8>, n: usize) -> Result<(), &'static str> {
            let n = u32::try_from(n).map_err(|_| "SDK schema exceeds size limit")?;
            out.extend_from_slice(&n.to_le_bytes());
            Ok(())
        }
        fn ty(out: &mut Vec<u8>, t: &Type, depth: usize) -> Result<(), &'static str> {
            if depth >= MAX_DEPTH {
                return Err("SDK type nesting exceeds limit");
            }
            out.push(match t {
                Type::Int => 0,
                Type::Float => 1,
                Type::Bool => 2,
                Type::Byte => 3,
                Type::Text => 4,
                Type::Bytes => 5,
                Type::Record(_) => 6,
                Type::Array(_, _) => 7,
                Type::Dict(_, _) => 8,
                Type::Optional(_) => 9,
            });
            match t {
                Type::Record(n) => number(out, *n)?,
                Type::Array(e, n) => {
                    number(out, *n)?;
                    ty(out, e, depth + 1)?;
                }
                Type::Dict(k, v) => {
                    ty(out, k, depth + 1)?;
                    ty(out, v, depth + 1)?;
                }
                Type::Optional(e) => ty(out, e, depth + 1)?,
                _ => {}
            }
            Ok(())
        }

        let mut out = Vec::new();
        number(&mut out, self.records.len())?;
        for fields in &self.records {
            number(&mut out, fields.len())?;
            for f in fields {
                ty(&mut out, f, 0)?;
            }
        }
        ty(&mut out, &self.root, 0)?;
        Ok(out)
    }

    pub fn decode(data: &[u8]) -> Result<Self, &'static str> {
        fn count(r: &mut Reader<'_>) -> Result<usize, &'static str> {
            Ok(u32::from_le_bytes(
                r.take(4)
                    .map_err(|_| "truncated SDK schema")?
                    .try_into()
                    .unwrap(),
            ) as usize)
        }
        fn ty(r: &mut Reader<'_>, n: usize, depth: usize) -> Result<Type, &'static str> {
            if depth >= MAX_DEPTH {
                return Err("SDK type nesting exceeds limit");
            }
            Ok(match r.flag().map_err(|_| "truncated SDK schema")? {
                0 => Type::Int,
                1 => Type::Float,
                2 => Type::Bool,
                3 => Type::Byte,
                4 => Type::Text,
                5 => Type::Bytes,
                6 => {
                    let id = count(r)?;
                    if id >= n {
                        return Err("invalid SDK record schema index");
                    }
                    Type::Record(id)
                }
                7 => {
                    let rank = count(r)?;
                    if !(1..=MAX_DEPTH).contains(&rank) {
                        return Err("invalid SDK array rank");
                    }
                    Type::Array(Box::new(ty(r, n, depth + 1)?), rank)
                }
                8 => {
                    let key = ty(r, n, depth + 1)?;
                    if !key.dict_key() {
                        return Err("invalid SDK dictionary key");
                    }
                    Type::Dict(Box::new(key), Box::new(ty(r, n, depth + 1)?))
                }
                9 => {
                    let e = ty(r, n, depth + 1)?;
                    if matches!(e, Type::Optional(_)) {
                        return Err("nested SDK optional");
                    }
                    Type::Optional(Box::new(e))
                }
                _ => return Err("unknown SDK copy type"),
            })
        }

        let mut r = Reader::new(data);
        let n = count(&mut r)?;
        if n > r.remaining() / 4 {
            return Err("truncated SDK record table");
        }
        let mut records = Vec::new();
        records
            .try_reserve_exact(n)
            .map_err(|_| "SDK record table too large")?;
        for _ in 0..n {
            let m = count(&mut r)?;
            if m > r.remaining() {
                return Err("truncated SDK fields");
            }
            let mut fields = Vec::new();
            fields
                .try_reserve_exact(m)
                .map_err(|_| "SDK schema too large")?;
            for _ in 0..m {
                fields.push(ty(&mut r, n, 0)?);
            }
            records.push(fields);
        }
        let root = ty(&mut r, n, 0)?;
        if r.remaining() != 0 {
            return Err("trailing SDK schema bytes");
        }
        Ok(Self { records, root })
    }
}

/// Values follow the schema in preorder. Integers/floats/boolean/bytes as
/// individual scalar elements are u64 words; text and byte buffers are length
/// followed by bytes. Arrays carry one length per dimension, dictionaries a
/// pair count, and optionals a single byte 0 or 1. Records have no extra fields.
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    pub fn remaining(&self) -> usize {
        self.data.len()
    }

    pub fn take(&mut self, len: usize) -> Result<&'a [u8], i32> {
        let (front, rest) = self.data.split_at_checked(len).ok_or(INVALID)?;
        self.data = rest;
        Ok(front)
    }

    pub fn word(&mut self) -> Result<u64, i32> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    pub fn len(&mut self) -> Result<usize, i32> {
        let n = usize::try_from(self.word()?).map_err(|_| LIMIT)?;
        if n > i64::MAX as usize {
            return Err(LIMIT);
        }
        Ok(n)
    }

    pub fn flag(&mut self) -> Result<u8, i32> {
        Ok(self.take(1)?[0])
    }

    pub fn buffer(&mut self) -> Result<&'a [u8], i32> {
        let len = self.len()?;
        self.take(len)
    }
}

#[derive(Default)]
pub struct Writer {
    data: Vec<u8>,
}

impl Writer {
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn put(&mut self, data: &[u8]) -> Result<(), i32> {
        if data.len() > MAX_COPY_BYTES - self.data.len() {
            return Err(LIMIT);
        }
        self.data.try_reserve(data.len()).map_err(|_| LIMIT)?;
        self.data.extend_from_slice(data);
        Ok(())
    }

    pub fn word(&mut self, word: u64) -> Result<(), i32> {
        self.put(&word.to_le_bytes())
    }

    pub fn len(&mut self, count: usize) -> Result<(), i32> {
        if count > i64::MAX as usize {
            return Err(LIMIT);
        }
        self.word(count as u64)
    }

    pub fn flag(&mut self, flag: u8) -> Result<(), i32> {
        self.put(&[flag])
    }

    pub fn buffer(&mut self, data: &[u8]) -> Result<(), i32> {
        self.len(data.len())?;
        self.put(data)
    }
}

/// Checked row-major element count. A zero dimension has no elements,
/// even if multiplying the other dimensions would overflow.
pub fn element_count(shape: &[usize]) -> Result<usize, i32> {
    if shape.contains(&0) {
        return Ok(0);
    }
    shape.iter().try_fold(1usize, |n, &d| {
        n.checked_mul(d)
            .filter(|&n| n <= i64::MAX as usize)
            .ok_or(LIMIT)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_schemas_have_finite_indexes() {
        let s = Schema {
            records: vec![vec![
                Type::Optional(Box::new(Type::Record(0))),
                Type::Array(Box::new(Type::Record(0)), 2),
            ]],
            root: Type::Record(0),
        };
        let mut bytes = s.encode().unwrap();
        assert_eq!(Schema::decode(&bytes).unwrap(), s);
        for cut in 0..bytes.len() {
            assert!(Schema::decode(&bytes[..cut]).is_err());
        }
        bytes.push(0);
        assert!(Schema::decode(&bytes).is_err());
    }

    #[test]
    fn shape_and_packet_lengths_never_wrap() {
        assert_eq!(element_count(&[2, 3]), Ok(6));
        assert_eq!(element_count(&[usize::MAX, 2]), Err(LIMIT));
        assert_eq!(element_count(&[usize::MAX, 2, 0]), Ok(0));
        let mut w = Writer::default();
        w.buffer(b"\0e\xff").unwrap();
        w.word(u64::MAX).unwrap();
        let mut r = Reader::new(w.as_bytes());
        assert_eq!(r.buffer().unwrap(), b"\0e\xff");
        assert!(r.len().is_err());
        assert!(r.flag().is_err());
    }
}
