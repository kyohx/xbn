//! Argument and field names check a positional call. They never reorder values or affect overload selection.
use super::*;
use xb_syntax::ArgumentNameError;

#[derive(Clone, Copy)]
pub(super) enum Position {
    Argument,
    Field,
}

impl Position {
    fn noun(self) -> &'static str {
        match self {
            Self::Argument => "引数",
            Self::Field => "フィールド",
        }
    }
}

pub(super) fn check(
    actual: &CallArguments,
    fixed: &[&str],
    rest: Option<&str>,
) -> Result<(), Diagnostic> {
    check_positions(
        actual,
        Position::Argument,
        fixed.len() + usize::from(rest.is_some()),
        |i| fixed.get(i).copied().or(rest),
    )
}

pub(super) fn check_positions<'a>(
    actual: &CallArguments,
    position: Position,
    count: usize,
    formal: impl Fn(usize) -> Option<&'a str>,
) -> Result<(), Diagnostic> {
    let noun = position.noun();
    for supplied in &actual.names {
        let index = supplied.index;
        let name = &supplied.name;
        let declared_position = || {
            (0..count)
                .find(|&i| formal(i) == Some(name.text.as_str()))
                .map(|i| i + 1)
        };
        let Some(expected) = formal(index) else {
            let (message, hint) = match position {
                Position::Argument => (
                    format!("{} 番目の引数には名前を指定できません", index + 1),
                    "引数名を外し、位置順に値を渡してください".to_owned(),
                ),
                Position::Field => (
                    format!(
                        "{} 番目のフィールドはありません（指定: `{}`）",
                        index + 1,
                        name.text
                    ),
                    match declared_position() {
                        Some(other) => format!(
                            "`{}` は {other} 番目のフィールドです。余分な値を取り除いてください",
                            name.text
                        ),
                        None => {
                            format!("フィールドは {count} 個です。余分な値を取り除いてください")
                        }
                    },
                ),
            };
            return Err(Diagnostic::new(name.span, message)
                .with_argument_name_error(ArgumentNameError::Mismatch)
                .with_hint(hint));
        };
        if name.text == expected {
            continue;
        }
        let message = format!(
            "{} 番目の{noun}名は `{expected}` です（指定: `{}`）",
            index + 1,
            name.text
        );
        let hint = if let Some(other) = declared_position() {
            format!(
                "`{}` は {other} 番目の{noun}です。{noun}名の指定で順番は変更できません",
                name.text
            )
        } else {
            format!("この位置には `{expected}=` を指定するか、{noun}名を省いてください")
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
/// its second parameter is key for dictionaries and value for sets and arrays.
pub(super) fn builtin(name: &str) -> Option<(&'static [&'static str], Option<&'static str>)> {
    let fixed: &'static [&'static str] = match name {
        "int" | "float" | "bool" | "str" | "byte" | "is_closed" | "copy" => &["value"],
        "input" => &["prompt"],
        "len" => &["value", "dimension"],
        "format" => return Some((&["pattern"], Some("value"))),
        "array" => &["initial", "first"],
        "append" | "add" => &["target", "value"],
        "sort" | "reverse" => &["target"],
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
