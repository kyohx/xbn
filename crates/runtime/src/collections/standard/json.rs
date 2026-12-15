use super::*;

use std::collections::BTreeMap;

#[derive(Clone)]
pub(in crate::collections) enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

fn json(value: Json) -> Word {
    object(Object::Json(value))
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    match op {
        JsonParse => return Parser::parse(&args.text(0)).map(json),
        JsonNull => return Ok(json(Json::Null)),
        JsonBool => return Ok(json(Json::Bool(args.word(0) != 0))),
        JsonInt => return Ok(json(Json::Int(args.word(0)))),
        JsonFloat => {
            let number = f64::from_bits(args.word(0) as u64);
            return if number.is_finite() {
                Ok(json(Json::Float(number)))
            } else {
                Err(VALUE_ERROR)
            };
        }
        JsonString => return Ok(json(Json::Text(args.text(0).to_string()))),
        JsonArray => return Ok(json(Json::Array(Vec::new()))),
        JsonObject => return Ok(json(Json::Object(BTreeMap::new()))),
        JsonSetIndex | JsonSetKey | JsonAppend => {
            let index = if op == JsonAppend { 1 } else { 2 };
            // An optional trailing 1 identifies a fresh temporary. Without
            // that proof (including older callers), preserve the snapshot.
            let value = if args.0.get(index + 1) == Some(&1) && args.word(0) != args.word(index) {
                let mut source = args.get_mut(index);
                let Object::Json(value) = &mut *source else {
                    unreachable!()
                };
                value.compact_arrays();
                std::mem::replace(value, Json::Null)
            } else {
                let source = args.get(index);
                let Object::Json(value) = &*source else {
                    unreachable!()
                };
                value.clone()
            };
            // A value may be inserted into itself as a snapshot.
            let mut target = args.get_mut(0);
            let Object::Json(target) = &mut *target else {
                unreachable!()
            };
            return match (op, target) {
                (JsonAppend, Json::Array(items)) => {
                    items.push(value);
                    Ok(0)
                }
                (JsonSetIndex, Json::Array(items)) => {
                    let index = checked_index(args.word(1), items.len())?;
                    items[index] = value;
                    Ok(0)
                }
                (JsonSetKey, Json::Object(entries)) => {
                    entries.insert(args.text(1).to_string(), value);
                    Ok(0)
                }
                _ => Err(VALUE_ERROR),
            };
        }
        _ => {}
    }
    let target = args.get(0);
    let Object::Json(value) = &*target else {
        unreachable!()
    };
    match (op, value) {
        (JsonStringify, value) => {
            let mut out = String::new();
            value.write(&mut out, 0)?;
            Ok(text(out))
        }
        (JsonAsInt, Json::Int(value)) => Ok(*value),
        (JsonAsFloat, Json::Int(value)) => Ok((*value as f64).to_bits() as Word),
        (JsonAsFloat, Json::Float(value)) => Ok(value.to_bits() as Word),
        (JsonAsString, Json::Text(value)) => Ok(text(value.clone())),
        (JsonAsBool, Json::Bool(value)) => Ok(Word::from(*value)),
        (JsonGetIndex, Json::Array(items)) => Ok(json(
            items[checked_index(args.word(1), items.len())?].clone(),
        )),
        (JsonGetKey, Json::Object(entries)) => entries
            .get(&*args.text(1))
            .cloned()
            .map(json)
            .ok_or(xb_abi::KEY_ERROR),
        _ => Err(VALUE_ERROR),
    }
}

const MAX_DEPTH: usize = 128;

impl Json {
    // A moved parse result keeps nested buffers that a snapshot would have
    // sized to their lengths. Move only the elements, never clone their trees.
    fn compact_arrays(&mut self) {
        match self {
            Self::Array(values) => {
                if values.len() < values.capacity() {
                    let mut exact = Vec::with_capacity(values.len());
                    exact.append(values);
                    *values = exact;
                }
                for value in values {
                    if matches!(value, Self::Array(_) | Self::Object(_)) {
                        value.compact_arrays();
                    }
                }
            }
            Self::Object(entries) => entries.values_mut().for_each(Self::compact_arrays),
            _ => {}
        }
    }

    fn write(&self, out: &mut String, depth: usize) -> Result<(), i32> {
        if depth > MAX_DEPTH {
            return Err(VALUE_ERROR);
        }
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Self::Int(value) => out.push_str(&value.to_string()),
            Self::Float(value) => {
                out.push_str(&serde_json::to_string(value).map_err(|_| VALUE_ERROR)?)
            }
            Self::Text(value) => {
                out.push_str(&serde_json::to_string(value).map_err(|_| VALUE_ERROR)?)
            }
            Self::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        out.push(',');
                    }
                    item.write(out, depth + 1)?;
                }
                out.push(']');
            }
            Self::Object(entries) => {
                out.push('{');
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index != 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(key).map_err(|_| VALUE_ERROR)?);
                    out.push(':');
                    value.write(out, depth + 1)?;
                }
                out.push('}');
            }
        }
        Ok(())
    }
}

struct Parser<'a> {
    input: &'a str,
    offset: usize,
}

impl<'a> Parser<'a> {
    fn parse(input: &'a str) -> Result<Json, i32> {
        let mut parser = Self { input, offset: 0 };
        let value = parser.value(0)?;
        parser.space();
        if parser.offset != input.len() {
            return Err(VALUE_ERROR);
        }
        Ok(value)
    }

    fn next(&self) -> Option<u8> {
        self.input.as_bytes().get(self.offset).copied()
    }

    fn space(&mut self) {
        while matches!(self.next(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.offset += 1;
        }
    }

    fn take(&mut self, byte: u8) -> bool {
        if self.next() == Some(byte) {
            self.offset += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, i32> {
        if depth > MAX_DEPTH {
            return Err(VALUE_ERROR);
        }
        self.space();
        match self.next() {
            Some(b'"') => self.string().map(Json::Text),
            Some(b'[') => self.array(depth).map(Json::Array),
            Some(b'{') => self.object(depth).map(Json::Object),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.keyword("true", Json::Bool(true)),
            Some(b'f') => self.keyword("false", Json::Bool(false)),
            Some(b'n') => self.keyword("null", Json::Null),
            _ => Err(VALUE_ERROR),
        }
    }

    fn keyword(&mut self, spelling: &str, value: Json) -> Result<Json, i32> {
        if !self.input[self.offset..].starts_with(spelling) {
            return Err(VALUE_ERROR);
        }
        self.offset += spelling.len();
        Ok(value)
    }

    fn string(&mut self) -> Result<String, i32> {
        let start = self.offset;
        if !self.take(b'"') {
            return Err(VALUE_ERROR);
        }
        while let Some(byte) = self.next() {
            self.offset += 1;
            match byte {
                b'"' => {
                    return serde_json::from_str(&self.input[start..self.offset])
                        .map_err(|_| VALUE_ERROR);
                }
                b'\\' if self.next().is_some() => self.offset += 1,
                _ => {}
            }
        }
        Err(VALUE_ERROR)
    }

    fn number(&mut self) -> Result<Json, i32> {
        let start = self.offset;
        self.take(b'-');
        if !self.take(b'0') {
            self.digits()?;
        }
        let mut decimal = self.take(b'.');
        if decimal {
            self.digits()?;
        }
        if self.take(b'e') || self.take(b'E') {
            decimal = true;
            if !self.take(b'+') {
                self.take(b'-');
            }
            self.digits()?;
        }
        let number = &self.input[start..self.offset];
        if decimal {
            number
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(Json::Float)
                .ok_or(VALUE_ERROR)
        } else {
            number.parse().map(Json::Int).map_err(|_| VALUE_ERROR)
        }
    }

    fn digits(&mut self) -> Result<(), i32> {
        let start = self.offset;
        while self.next().is_some_and(|byte| byte.is_ascii_digit()) {
            self.offset += 1;
        }
        if self.offset == start {
            Err(VALUE_ERROR)
        } else {
            Ok(())
        }
    }

    fn array(&mut self, depth: usize) -> Result<Vec<Json>, i32> {
        self.offset += 1;
        let mut values = Vec::new();
        self.space();
        if self.take(b']') {
            return Ok(values);
        }
        loop {
            values.push(self.value(depth + 1)?);
            self.space();
            if self.take(b']') {
                return Ok(values);
            }
            if !self.take(b',') {
                return Err(VALUE_ERROR);
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<BTreeMap<String, Json>, i32> {
        self.offset += 1;
        let mut values = BTreeMap::new();
        self.space();
        if self.take(b'}') {
            return Ok(values);
        }
        loop {
            self.space();
            let key = self.string()?;
            self.space();
            if !self.take(b':') {
                return Err(VALUE_ERROR);
            }
            if values.insert(key, self.value(depth + 1)?).is_some() {
                return Err(VALUE_ERROR);
            }
            self.space();
            if self.take(b'}') {
                return Ok(values);
            }
            if !self.take(b',') {
                return Err(VALUE_ERROR);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_parse_result_does_not_retain_nested_array_slack() {
        let input = r#"{"a":[[1],[2,3],[4,5,6,7,8]]}"#;
        let source = Handle::new(Object::Json(Parser::parse(input).unwrap()));
        let dest = Handle::new(Object::Json(Json::Array(Vec::new())));
        dispatch(
            Operation::JsonAppend,
            Arguments(&[dest.borrowed_word(), source.borrowed_word(), 1]),
        )
        .unwrap();
        assert!(matches!(&*source.borrow(), Object::Json(Json::Null)));
        let target = dest.borrow();
        let Object::Json(Json::Array(values)) = &*target else {
            unreachable!()
        };
        let Json::Object(obj) = &values[0] else {
            unreachable!()
        };
        let Json::Array(rows) = &obj["a"] else {
            unreachable!()
        };
        assert_eq!(rows.capacity(), rows.len());
        for row in rows {
            let Json::Array(items) = row else {
                unreachable!()
            };
            assert_eq!(items.capacity(), items.len());
        }
        let mut out = String::new();
        values[0].write(&mut out, 0).unwrap();
        assert_eq!(out, input);
    }
}
