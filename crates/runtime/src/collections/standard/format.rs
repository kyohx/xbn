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
        let display = match style {
            Style::Default => {
                render(&mut out)?;
                continue;
            }
            Style::Align { width, right } => {
                let mut display = Vec::new();
                render(&mut display)?;
                let display = String::from_utf8(display).map_err(|_| VALUE_ERROR)?;
                let padding = " ".repeat(width.saturating_sub(display.chars().count()));
                if right {
                    padding + &display
                } else {
                    display + &padding
                }
            }
            Style::Decimal(width) => format!("{value:0width$}"),
            Style::Hex(false) => magnitude(value, |word| format!("{word:x}")),
            Style::Hex(true) => magnitude(value, |word| format!("{word:X}")),
            Style::Binary => magnitude(value, |word| format!("{word:b}")),
            Style::Fixed(precision) => format!("{:.*}", precision, f64::from_bits(value as u64)),
            Style::Scientific(precision) => {
                format!("{:.*e}", precision, f64::from_bits(value as u64))
            }
            Style::Grouped => {
                let number = if tag == xb_abi::PRINT_INT {
                    value.to_string()
                } else {
                    display_float(f64::from_bits(value as u64))
                };
                group(&number)
            }
        };
        out.extend_from_slice(display.as_bytes());
    }
    Ok(text(String::from_utf8(out).map_err(|_| VALUE_ERROR)?))
}

fn magnitude(value: Word, format: impl FnOnce(u64) -> String) -> String {
    let unsigned = format(value.unsigned_abs());
    if value < 0 {
        "-".to_owned() + &unsigned
    } else {
        unsigned
    }
}

fn group(number: &str) -> String {
    let (sign, unsigned) = number
        .strip_prefix('-')
        .map_or(("", number), |body| ("-", body));
    let (whole, fraction) = unsigned
        .split_once('.')
        .map_or((unsigned, None), |(whole, fraction)| {
            (whole, Some(fraction))
        });
    if !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return number.to_owned();
    }
    let mut grouped = sign.to_owned();
    for (index, digit) in whole.chars().enumerate() {
        if index != 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if let Some(fraction) = fraction {
        grouped.push('.');
        grouped.push_str(fraction);
    }
    grouped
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
                for (index, ((name, layout), item)) in fields.iter().zip(record).enumerate() {
                    if index > 0 {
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
