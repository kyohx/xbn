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

// The detached child leaves a vacant slot in its parent. Store the previous
// parent in that slot; no stack, recursion, or new allocation is needed. Only
// unreachable native JSON trees ever temporarily take this representation.
pub(in crate::collections) struct JsonDrain {
    current: Json,
    parent: Json,
}

impl JsonDrain {
    pub(in crate::collections) fn new(current: Json) -> Self {
        Self {
            current,
            parent: Json::Null,
        }
    }

    pub(in crate::collections) fn step(&mut self) -> bool {
        use std::mem::replace;
        let child = match &mut self.current {
            Json::Array(items) => items.last_mut(),
            Json::Object(entries) => entries.last_entry().map(|e| e.into_mut()),
            _ => None,
        };
        if let Some(child) = child {
            let next = replace(child, replace(&mut self.parent, Json::Null));
            self.parent = replace(&mut self.current, next);
            return true;
        }
        let previous = match &mut self.parent {
            Json::Array(items) => items.pop().expect("the parent's last slot is a link"),
            Json::Object(entries) => {
                entries
                    .pop_last()
                    .expect("the parent's last slot is a link")
                    .1
            }
            Json::Null => return false,
            _ => unreachable!("a parent is a container"),
        };
        self.current = replace(&mut self.parent, previous);
        true
    }
}

impl Json {
    pub(in crate::collections) fn has_children(&self) -> bool {
        matches!(self, Self::Array(a) if !a.is_empty())
            || matches!(self, Self::Object(o) if !o.is_empty())
    }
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
            let value = {
                let target = args.get(if op == JsonAppend { 1 } else { 2 });
                let Object::Json(value) = &*target else {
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
        (JsonKindOf, value) => {
            use xb_abi::JsonKind as K;
            Ok(match value {
                Json::Null => K::Null,
                Json::Bool(_) => K::Bool,
                Json::Int(_) => K::Int,
                Json::Float(_) => K::Float,
                Json::Text(_) => K::Text,
                Json::Array(_) => K::Array,
                Json::Object(_) => K::Object,
            } as Word)
        }
        (JsonArrayLen, Json::Array(items)) => Ok(items.len() as Word),
        (JsonFieldOrNull, Json::Object(entries)) => Ok(json(
            entries.get(&*args.text(1)).cloned().unwrap_or(Json::Null),
        )),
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

use xb_abi::JSON_MAX_DEPTH as MAX_DEPTH;

impl Json {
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
        if self.next() != Some(b'"') {
            return Err(VALUE_ERROR);
        }
        // Read one string, leaving the surrounding array/object to this parser.
        // byte_offset counts the original UTF-8 bytes, including any escapes.
        let mut strings =
            serde_json::Deserializer::from_str(&self.input[self.offset..]).into_iter::<String>();
        let value = strings
            .next()
            .ok_or(VALUE_ERROR)?
            .map_err(|_| VALUE_ERROR)?;
        self.offset += strings.byte_offset();
        Ok(value)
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
mod string_tests {
    use super::*;

    #[test]
    fn gc_drains_nested_native_trees_one_descent_or_ascent_at_a_time() {
        let mut value = Json::Text("leaf".into());
        let depth = 4096;
        // Each level has a sibling on both sides. Losing the saved parent or
        // draining a branch in one step changes the exact traversal length.
        for i in 0..depth {
            value = if i % 2 == 0 {
                Json::Array(vec![Json::Null, value, Json::Bool(false)])
            } else {
                Json::Object(BTreeMap::from([
                    ("a".into(), Json::Int(1)),
                    ("b".into(), value),
                    ("c".into(), Json::Null),
                ]))
            };
        }
        let mut object = Object::Json(value);
        let mut work = 0;
        while let Some(edge) = object.gc_pop() {
            assert_eq!(edge, 0); // Native JSON never produces a raw XBN word.
            work += 1;
        }
        assert_eq!(work, 1 + 2 * 3 * depth);
        assert_eq!(object.gc_pop(), None);
    }

    #[test]
    fn strings_advance_over_source_bytes_not_decoded_characters() {
        let Json::Object(fields) =
            Parser::parse(r#"{"日本語":["","😀","a\"b\\c","\uD83D\uDE00"],"end":1}"#).unwrap()
        else {
            panic!();
        };
        let Json::Array(items) = &fields["日本語"] else {
            panic!();
        };
        assert_eq!(items.len(), 4);
        for (item, expected) in items.iter().zip(["", "😀", "a\"b\\c", "😀"]) {
            assert!(matches!(item, Json::Text(text) if text == expected));
        }
        assert!(matches!(fields["end"], Json::Int(1)));
    }

    #[test]
    fn invalid_strings_duplicate_keys_and_extra_tokens_still_fail() {
        for input in [
            "\"a\nb\"",
            "\"\0\"",
            "\"abc",
            r#""\q""#,
            r#""\uD800""#,
            r#"{"a":1,"\u0061":2}"#,
            r#"{0:"v"}"#,
            r#"["a" "b"]"#,
            r#""a"0"#,
        ] {
            assert!(
                matches!(Parser::parse(input), Err(VALUE_ERROR)),
                "{input:?}"
            );
        }
        for depth in [MAX_DEPTH, MAX_DEPTH + 1] {
            let input = format!("{}\"a\"{}", "[".repeat(depth), "]".repeat(depth));
            assert_eq!(Parser::parse(&input).is_ok(), depth == MAX_DEPTH);
        }
    }
}
