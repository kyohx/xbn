use std::fmt::Write;
use std::path::Path;

use unicode_width::UnicodeWidthStr;
use xb_syntax::{Diagnostic, Span};

pub(crate) fn render(path: &Path, source: &str, error: &Diagnostic) -> String {
    let mut output = String::new();
    let (line, column) = position(source, error.span.start);
    write!(
        output,
        "{}:{line}:{column}: エラー: {}",
        path.display(),
        error.message
    )
    .unwrap();
    if error.limit.is_some() {
        return output;
    }
    excerpt(&mut output, source, error.span);
    if let Some(span) = error.related {
        let (line, column) = position(source, span.start);
        write!(output, "\n開始位置: {}:{line}:{column}", path.display()).unwrap();
        excerpt(&mut output, source, span);
    }
    if let Some(hint) = &error.hint {
        write!(output, "\nヒント: {hint}").unwrap();
    }
    if let Some(xb_syntax::ArgumentNameError::Indirect(example)) = &error.argument_name {
        let (call, prefixes) = example.as_ref();
        let mut start = call.start;
        output.push_str("。例: `");
        for prefix in prefixes {
            output.push_str(&source[start..prefix.start]);
            start = prefix.end;
        }
        output.push_str(&source[start..call.end]);
        output.push('`');
    }
    output
}

fn position(source: &str, offset: usize) -> (usize, usize) {
    let prefix = &source[..offset];
    let column_prefix = prefix.rsplit('\n').next().unwrap();
    let column_prefix = if source.as_bytes().get(offset) == Some(&b'\n') {
        column_prefix.strip_suffix('\r').unwrap_or(column_prefix)
    } else {
        column_prefix
    };
    (
        prefix.bytes().filter(|&byte| byte == b'\n').count() + 1,
        column_prefix.chars().count() + 1,
    )
}

fn excerpt(output: &mut String, source: &str, span: Span) {
    let (line, _) = position(source, span.start);
    let start = source[..span.start]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let end = source[start..]
        .find('\n')
        .map_or(source.len(), |index| start + index);
    let text = &source[start..end];
    let text = if end < source.len() {
        text.strip_suffix('\r').unwrap_or(text)
    } else {
        text
    };
    let content_end = start + text.len();
    let prefix = display(&source[start..span.start.min(content_end)]);
    let marked = display(&source[start..span.end.min(content_end)]);
    let indent = prefix.width();
    let width = marked.width().saturating_sub(indent).max(1);
    let gutter = line.to_string().len();
    write!(
        output,
        "\n  {line} | {}\n  {:gutter$} | {}{}",
        display(text),
        "",
        " ".repeat(indent),
        "^".repeat(width)
    )
    .unwrap();
    if span.end > end.saturating_add(1) {
        output.push_str(" この行以降に続きます");
    }
}

fn display(text: &str) -> String {
    let mut output = String::new();
    for ch in text.chars() {
        if ch == '\t' {
            output.extend(std::iter::repeat_n(' ', 4 - output.width() % 4));
        } else if ch.is_control() {
            output.extend(ch.escape_default());
        } else {
            output.push(ch);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_range_and_hint_follow_the_location() {
        let source = "func main()\n    let value: str = 123\nendfunc\n";
        let start = source.find("123").unwrap();
        let error = Diagnostic::new(
            Span {
                start,
                end: start + 3,
            },
            "型が一致しません".into(),
        )
        .with_hint("代入する値を確認してください");
        assert_eq!(
            render(Path::new("sample.xbn"), source, &error),
            "sample.xbn:2:22: エラー: 型が一致しません\n  2 |     let value: str = 123\n    |                      ^^^\nヒント: 代入する値を確認してください"
        );
    }

    #[test]
    fn japanese_tabs_combining_characters_and_crlf_keep_the_marker_aligned() {
        let source = "\tprint(\"日本語\") @\r\n";
        let start = source.find('@').unwrap();
        let error = Diagnostic::new(
            Span {
                start,
                end: start + 1,
            },
            "使用できない文字です".into(),
        );
        assert_eq!(
            render(Path::new("日本語.xbn"), source, &error),
            "日本語.xbn:1:15: エラー: 使用できない文字です\n  1 |     print(\"日本語\") @\n    |                     ^"
        );
        let source = "print(\"e\u{301}😀\") @";
        let start = source.find('@').unwrap();
        let error = Diagnostic::new(
            Span {
                start,
                end: start + 1,
            },
            "文字を確認してください".into(),
        );
        assert!(render(Path::new("text.xbn"), source, &error).ends_with("\n    |              ^"));
    }

    #[test]
    fn end_of_file_has_a_visible_marker_with_or_without_a_final_newline() {
        for (source, expected) in [
            (
                "func main()\n",
                "eof.xbn:2:1: エラー: endfunc が必要です\n  2 | \n    | ^",
            ),
            (
                "func main()",
                "eof.xbn:1:12: エラー: endfunc が必要です\n  1 | func main()\n    |            ^",
            ),
            (
                "",
                "eof.xbn:1:1: エラー: endfunc が必要です\n  1 | \n    | ^",
            ),
        ] {
            let error = Diagnostic::new(
                Span {
                    start: source.len(),
                    end: source.len(),
                },
                "endfunc が必要です".into(),
            );
            assert_eq!(render(Path::new("eof.xbn"), source, &error), expected);
        }
    }

    #[test]
    fn related_opening_and_multiline_ranges_are_visible() {
        let source = "func main()\n    print(1,\n2)\n";
        let start = source.find("print").unwrap();
        let error = Diagnostic::new(
            Span {
                start,
                end: source.len(),
            },
            "endfunc が必要です".into(),
        )
        .with_related(Some(Span { start: 0, end: 4 }));
        let output = render(Path::new("range.xbn"), source, &error);
        assert!(output.contains("    |     ^^^^^^^^ この行以降に続きます"));
        assert!(output.contains("開始位置: range.xbn:1:1\n  1 | func main()\n    | ^^^^"));
    }

    #[test]
    fn full_width_ranges_and_crlf_newlines_have_logical_columns() {
        let error = Diagnostic::new(Span { start: 0, end: 3 }, "使用できない文字です".into());
        assert_eq!(
            render(Path::new("text.xbn"), "あ\n", &error),
            "text.xbn:1:1: エラー: 使用できない文字です\n  1 | あ\n    | ^^"
        );
        let error = Diagnostic::new(Span { start: 2, end: 3 }, "値が必要です".into());
        assert_eq!(
            render(Path::new("text.xbn"), "x\r\n", &error),
            "text.xbn:1:2: エラー: 値が必要です\n  1 | x\n    |  ^"
        );
        let error = Diagnostic::new(Span { start: 2, end: 3 }, "使用できない文字です".into());
        assert_eq!(
            render(Path::new("text.xbn"), "x\r@", &error),
            "text.xbn:1:3: エラー: 使用できない文字です\n  1 | x\\r@\n    |    ^"
        );
    }
}
