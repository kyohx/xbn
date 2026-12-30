use super::*;
use std::{borrow::Cow, cell::Cell};
use url::Url;

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let input = args.text(0);
    match op {
        Operation::UrlParse => parse(&input),
        Operation::UrlEscape => escape(&input).map(text),
        Operation::UrlUnescape => unescape(&input).map(|value| text(value.into_owned())),
        _ => Err(VALUE_ERROR),
    }
}

fn parse(input: &str) -> Result<Word, i32> {
    // Unlike a browser's address bar, this API must not silently repair input.
    let invalid = Cell::new(false);
    let parsed = Url::options()
        .syntax_violation_callback(Some(&|_| invalid.set(true)))
        .parse(input)
        .map_err(|_| VALUE_ERROR)?;
    if invalid.get() || !matches!(parsed.scheme(), "http" | "https") {
        return Err(VALUE_ERROR);
    }
    // Validate the original percent-encoded bytes, including discarded dot segments.
    // Never use the decoded spelling to split the URL or as its returned path/query.
    unescape(input)?;
    let host = parsed.host_str().ok_or(VALUE_ERROR)?;
    let (_, rest) = input.split_once("://").ok_or(VALUE_ERROR)?;
    let authority = rest.split(['/', '?', '#']).next().ok_or(VALUE_ERROR)?;
    if authority.is_empty() || authority.contains('@') {
        return Err(VALUE_ERROR);
    }
    // Url canonicalizes an explicitly written default port to None. Recover
    // it from the already validated authority; a bare IPv6 host ends in ']'.
    let port = if authority.ends_with(']') {
        None
    } else if let Some((_, digits)) = authority.rsplit_once(':') {
        Some(digits.parse::<u16>().map_err(|_| VALUE_ERROR)?)
    } else {
        None
    };
    let string = |s: &str| managed(Object::Text(s.into()));
    let nullable =
        |value: Option<Value>| Value::Nullable(value.map(|v| Handle::new(Object::Optional(v))));
    Ok(record(
        PublicType::Url,
        vec![
            string(parsed.scheme()),
            string(host),
            nullable(port.map(|v| Value::Word(Word::from(v)))),
            string(parsed.path()),
            nullable(parsed.query().map(string)),
            nullable(parsed.fragment().map(string)),
        ],
    ))
}

fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn escape(input: &str) -> Result<String, i32> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let escaped = input.bytes().filter(|&b| !unreserved(b)).count();
    let size = escaped
        .checked_mul(2)
        .and_then(|n| n.checked_add(input.len()))
        .ok_or(SIZE_OVERFLOW)?;
    let mut out = String::new();
    out.try_reserve_exact(size).map_err(|_| SIZE_OVERFLOW)?;
    for b in input.bytes() {
        if unreserved(b) {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
    Ok(out)
}

fn unescape(input: &str) -> Result<Cow<'_, str>, i32> {
    let Some(first) = input.find('%') else {
        return Ok(Cow::Borrowed(input));
    };
    let mut out = Vec::new();
    out.try_reserve_exact(input.len())
        .map_err(|_| SIZE_OVERFLOW)?;
    out.extend_from_slice(&input.as_bytes()[..first]);
    let mut bytes = input[first..].bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|c| char::from(c).to_digit(16))
                    .ok_or(VALUE_ERROR)
            };
            out.push((digit()? * 16 + digit()?) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out)
        .map(Cow::Owned)
        .map_err(|_| VALUE_ERROR)
}
