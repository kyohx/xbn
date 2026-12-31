use super::*;
use xb_abi::format::Style;

pub(super) fn dispatch(_op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let mut out = Vec::new();
    for index in (0..args.0.len()).step_by(4) {
        let format = args.text(index);
        let tag = args.word(index + 1);
        let value = args.word(index + 2);
        let style = Style::parse(&format).ok_or(VALUE_ERROR)?;
        let render = |out: &mut Vec<u8>| -> Result<(), i32> {
            if tag == xb_abi::PRINT_DEBUG {
                let layout = args.text(index + 3);
                let (layout, rest) = Layout::parse(&layout).ok_or(VALUE_ERROR)?;
                if !rest.is_empty() {
                    return Err(VALUE_ERROR);
                }
                layout.render(out, value)
            } else {
                // The compiler supplies tags for live scalar values.
                unsafe { print_value(out, tag, value) }
            }
        };
        match style {
            Style::Default => render(&mut out)?,
            Style::Align { width, right } => {
                let start = out.len();
                render(&mut out)?;
                align(&mut out, start, width, right)?;
            }
            Style::Decimal(width) => write!(out, "{value:0width$}").map_err(|_| VALUE_ERROR)?,
            Style::Hex(_) | Style::Binary => {
                if value < 0 {
                    out.push(b'-');
                }
                let word = value.unsigned_abs();
                match style {
                    Style::Hex(false) => write!(out, "{word:x}"),
                    Style::Hex(true) => write!(out, "{word:X}"),
                    _ => write!(out, "{word:b}"),
                }
                .map_err(|_| VALUE_ERROR)?;
            }
            Style::Fixed(precision) => {
                write!(out, "{:.*}", precision, f64::from_bits(value as u64))
                    .map_err(|_| VALUE_ERROR)?;
            }
            Style::Scientific(precision) => {
                write!(out, "{:.*e}", precision, f64::from_bits(value as u64))
                    .map_err(|_| VALUE_ERROR)?;
            }
            Style::Grouped => {
                let start = out.len();
                if tag == xb_abi::PRINT_INT {
                    write!(out, "{value}").map_err(|_| VALUE_ERROR)?;
                } else {
                    out.extend_from_slice(display_float(f64::from_bits(value as u64)).as_bytes());
                }
                group(&mut out, start);
            }
        }
    }
    Ok(text(String::from_utf8(out).map_err(|_| VALUE_ERROR)?))
}

fn align(out: &mut Vec<u8>, start: usize, width: usize, right: bool) -> Result<(), i32> {
    let display = std::str::from_utf8(&out[start..]).map_err(|_| VALUE_ERROR)?;
    let padding = width.saturating_sub(display.chars().count());
    if padding != 0 {
        let end = out.len();
        out.resize(end + padding, b' ');
        if right {
            out.copy_within(start..end, start + padding);
            out[start..start + padding].fill(b' ');
        }
    }
    Ok(())
}

// Make room once, then move the fractional part and each group from right to left.
fn group(out: &mut Vec<u8>, start: usize) {
    let first = start + usize::from(out.get(start) == Some(&b'-'));
    let digits = out[first..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let commas = digits.saturating_sub(1) / 3;
    if commas == 0 {
        return;
    }
    let mut end = first + digits;
    let len = out.len();
    out.resize(len + commas, 0);
    out.copy_within(end..len, end + commas);
    for offset in (1..=commas).rev() {
        let begin = end - 3;
        out.copy_within(begin..end, begin + offset);
        out[begin + offset - 1] = b',';
        end = begin;
    }
}

enum Layout<'a> {
    Scalar(i64),
    Optional(Box<Self>),
    Array(Box<Self>),
    Record(&'a str, Vec<(&'a str, Self)>),
    Opaque,
}

impl<'a> Layout<'a> {
    fn parse(input: &'a str) -> Option<(Self, &'a str)> {
        let (kind, rest) = input.split_at_checked(1)?;
        let tag = match kind {
            "i" => xb_abi::PRINT_INT,
            "f" => xb_abi::PRINT_FLOAT,
            "s" => xb_abi::PRINT_TEXT,
            "b" => xb_abi::PRINT_BOOL,
            "_" => return Some((Self::Opaque, rest)),
            "?" | "[" => {
                let (inner, rest) = Self::parse(rest)?;
                return if kind == "?" {
                    Some((Self::Optional(Box::new(inner)), rest))
                } else {
                    Some((Self::Array(Box::new(inner)), rest.strip_prefix(']')?))
                };
            }
            "{" => {
                let (name, mut rest) = rest.split_once(':')?;
                let mut fields = Vec::new();
                while !rest.starts_with('}') {
                    let (key, tail) = rest.split_once(':')?;
                    let (layout, tail) = Self::parse(tail)?;
                    fields.push((key, layout));
                    rest = tail.strip_prefix(',').unwrap_or(tail);
                }
                return Some((Self::Record(name, fields), rest.strip_prefix('}')?));
            }
            _ => return None,
        };
        Some((Self::Scalar(tag), rest))
    }

    fn render(&self, out: &mut Vec<u8>, word: Word) -> Result<(), i32> {
        match self {
            Self::Opaque => out.extend_from_slice(b"..."),
            Self::Scalar(xb_abi::PRINT_TEXT) => {
                let data = unsafe { object_at(&word) }.borrow();
                let Object::Text(text) = &*data else {
                    return Err(VALUE_ERROR);
                };
                write!(out, "{:?}", text.as_str()).map_err(|_| VALUE_ERROR)?;
            }
            Self::Scalar(tag) => unsafe { print_value(out, *tag, word)? },
            Self::Optional(_) if word == 0 => out.extend_from_slice(b"null"),
            Self::Optional(inner) => {
                let data = unsafe { object_at(&word) }.borrow();
                let Object::Optional(value) = &*data else {
                    return Err(VALUE_ERROR);
                };
                inner.render(out, value.borrowed_word())?;
            }
            Self::Array(inner) => {
                let data = unsafe { object_at(&word) }.borrow();
                let Object::Array(array) = &*data else {
                    return Err(VALUE_ERROR);
                };
                out.push(b'[');
                for (index, item) in array.elements.iter().enumerate() {
                    if index > 0 {
                        out.extend_from_slice(b", ");
                    }
                    inner.render(out, item.borrowed_word())?;
                }
                out.push(b']');
            }
            Self::Record(name, fields) => {
                let data = unsafe { object_at(&word) }.borrow();
                let Object::Record(record) = &*data else {
                    return Err(VALUE_ERROR);
                };
                out.extend_from_slice(name.as_bytes());
                out.extend_from_slice(b" {");
                let start = out.len();
                for ((name, layout), item) in fields.iter().zip(record) {
                    if name.is_empty() {
                        continue;
                    }
                    if out.len() != start {
                        out.extend_from_slice(b", ");
                    }
                    out.extend_from_slice(name.as_bytes());
                    out.extend_from_slice(b": ");
                    layout.render(out, item.borrowed_word())?;
                }
                out.push(b'}');
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;

    #[test]
    fn alignment_only_pads_the_last_field_and_counts_code_points() {
        for (width, right, expected) in [
            (1, true, "先:日😀"),
            (4, true, "先:  日😀"),
            (4, false, "先:日😀  "),
        ] {
            let mut out = "先:日😀".as_bytes().to_vec();
            align(&mut out, "先:".len(), width, right).unwrap();
            assert_eq!(out, expected.as_bytes());
        }
        let mut out = b"prefix:".to_vec();
        align(&mut out, 7, 3, true).unwrap();
        assert_eq!(out, b"prefix:   ");
    }

    #[test]
    fn grouping_leaves_the_sign_fraction_and_preceding_fields_untouched() {
        for (input, expected) in [
            ("123", "123"),
            ("-1234.5", "-1,234.5"),
            ("123456", "123,456"),
            ("1234567.00", "1,234,567.00"),
            ("-9223372036854775808", "-9,223,372,036,854,775,808"),
            ("-0.0", "-0.0"),
            ("-inf", "-inf"),
            ("NaN", "NaN"),
        ] {
            let mut out = format!("12:{input}").into_bytes();
            group(&mut out, 3);
            assert_eq!(out, format!("12:{expected}").as_bytes());
        }
    }

    #[test]
    fn numeric_output_preserves_magnitude_rounding_and_negative_zero() {
        let float = |value: f64| value.to_bits() as Word;
        for (spec, tag, value, expected) in [
            ("04d", PRINT_INT, -7, "-007"),
            ("x", PRINT_INT, Word::MIN, "-8000000000000000"),
            ("X", PRINT_INT, -255, "-FF"),
            ("b", PRINT_INT, -5, "-101"),
            (".2f", xb_abi::PRINT_FLOAT, float(1.125), "1.12"),
            (".2f", xb_abi::PRINT_FLOAT, float(1.375), "1.38"),
            (".2f", xb_abi::PRINT_FLOAT, float(-0.0), "-0.00"),
            (".2e", xb_abi::PRINT_FLOAT, float(-0.0), "-0.00e0"),
            (",", xb_abi::PRINT_FLOAT, float(-0.0), "-0.0"),
        ] {
            let style = Handle::new(Object::Text(spec.into()));
            let args = [style.borrowed_word(), tag, value, 0];
            let word = dispatch(Operation::Format, Arguments(&args)).unwrap();
            // A successful Format call transfers one owned string to the caller.
            let text = unsafe { Handle::from_owned_word(word) }.unwrap();
            let object = text.borrow();
            let Object::Text(formatted) = &*object else {
                panic!()
            };
            assert_eq!(formatted.as_str(), expected);
        }
    }
}
