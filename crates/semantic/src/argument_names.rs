//! Argument names check a positional call. They never reorder values or affect overload selection.
use super::*;
use xb_syntax::ArgumentNameError;

pub(super) fn check(
    actual: &CallArguments,
    fixed: &[&str],
    rest: Option<&str>,
) -> Result<(), Diagnostic> {
    check_positions(actual, fixed.len() + usize::from(rest.is_some()), |i| {
        fixed.get(i).copied().or(rest)
    })
}

pub(super) fn check_positions<'a>(
    actual: &CallArguments,
    count: usize,
    formal: impl Fn(usize) -> Option<&'a str>,
) -> Result<(), Diagnostic> {
    for supplied in &actual.names {
        let index = supplied.index;
        let name = &supplied.name;
        let Some(expected) = formal(index) else {
            return Err(Diagnostic::new(
                name.span,
                format!("{} 番目の引数には名前を指定できません", index + 1),
            )
            .with_argument_name_error(ArgumentNameError::Mismatch)
            .with_hint("引数名を外し、位置順に値を渡してください"));
        };
        if name.text == expected {
            continue;
        }
        let message = format!(
            "{} 番目の引数名は `{expected}` です（指定: `{}`）",
            index + 1,
            name.text
        );
        let hint = if let Some(other) = (0..count).find(|&i| formal(i) == Some(name.text.as_str()))
        {
            format!(
                "`{}` は {} 番目の引数です。引数名の指定で順番は変更できません",
                name.text,
                other + 1
            )
        } else {
            format!("この位置には `{expected}=` を指定するか、引数名を省いてください")
        };
        return Err(Diagnostic::new(name.span, message)
            .with_argument_name_error(ArgumentNameError::Mismatch)
            .with_hint(hint));
    }
    Ok(())
}

pub(super) fn require_positional(actual: &CallArguments, span: Span) -> Result<(), Diagnostic> {
    if let Some(first) = actual.names.first() {
        let error = Diagnostic::new(
            first.name.span,
            "関数値を呼び出すときは引数名を指定できません".into(),
        )
        .with_hint("引数名を外し、位置順に値を渡してください");
        let prefixes = actual
            .names
            .iter()
            .map(|n| Span {
                start: n.name.span.start,
                end: n.equal.end,
            })
            .collect();
        return Err(
            error.with_argument_name_error(ArgumentNameError::Indirect(Box::new((span, prefixes))))
        );
    }
    Ok(())
}

pub(super) fn test(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "assert" => &["condition", "fail_msg"],
        "assert_equal" => &["actual", "expected", "fail_msg"],
        "assert_throws" => &["action", "fail_msg"],
        _ => return None,
    })
}

/// The names in the built-in function reference. contains is resolved separately:
/// its second parameter is key for dictionaries and value for sets.
pub(super) fn builtin(name: &str) -> Option<(&'static [&'static str], Option<&'static str>)> {
    let fixed: &'static [&'static str] = match name {
        "int" | "float" | "bool" | "str" | "byte" | "is_closed" | "copy" => &["value"],
        "input" => &["prompt"],
        "len" => &["value", "dimension"],
        "format" => return Some((&["pattern"], Some("value"))),
        "array" => &["initial", "first"],
        "append" | "add" => &["target", "value"],
        "remove_at" => &["target", "index"],
        "encode" => &["text"],
        "decode" => &["data"],
        "slice" => &["data", "start", "count"],
        "get" | "remove" => &["target", "key"],
        "keys" | "values" => &["target"],
        "union" | "intersection" => &["left", "right"],
        _ => return None,
    };
    Some((fixed, None))
}
