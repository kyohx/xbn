use crate::limits::{self, Limit, MAX_IDENTIFIER_CHARS, MAX_NESTING};
use crate::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Func,
    Struct,
    EndStruct,
    Enum,
    EndEnum,
    Alias,
    Import,
    Pub,
    Return,
    Yield,
    Try,
    Catch,
    Finally,
    EndTry,
    With,
    EndWith,
    Throw,
    Dot,
    Arrow,
    EndFunc,
    Let,
    Const,
    Int,
    Bool,
    Float,
    Str,
    Byte,
    Bytes,
    TextLiteral,
    InterpolatedLiteral,
    BytesLiteral,
    Print,
    True,
    False,
    Null,
    Question,
    Coalesce,
    Not,
    And,
    Or,
    If,
    Then,
    Else,
    ElseIf,
    EndIf,
    While,
    EndWhile,
    For,
    To,
    Step,
    Next,
    Break,
    Continue,
    Switch,
    Case,
    EndSwitch,
    Ident,
    Integer,
    Decimal,
    LeftBrace,
    RightBrace,
    Dict,
    Set,
    Stream,
    LeftBracket,
    RightBracket,
    In,
    LeftParen,
    RightParen,
    Colon,
    Comma,
    Equal,
    PlusEqual,
    MinusEqual,
    StarEqual,
    SlashEqual,
    Plus,
    Minus,
    Star,
    Power,
    Slash,
    IntegerDivide,
    Remainder,
    BitNot,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
    EqualEqual,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    LineComment,
    BlockComment,
    Newline,
    Eof,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Token {
    pub kind: Kind,
    pub span: Span,
}

pub(crate) fn lex(source: &str) -> Result<Vec<Token>, Diagnostic> {
    lex_with_nesting(source, 0)
}

pub(crate) fn lex_with_nesting(source: &str, nesting: usize) -> Result<Vec<Token>, Diagnostic> {
    tokenize(source, false, nesting)
}

pub(crate) fn lex_for_format(source: &str) -> Result<Vec<Token>, Diagnostic> {
    tokenize(source, true, 0)
}

fn tokenize(
    source: &str,
    preserve_comments: bool,
    nesting: usize,
) -> Result<Vec<Token>, Diagnostic> {
    limits::check_source(source)?;
    if nesting > MAX_NESTING {
        return Err(Limit::Nesting.diagnostic(Span { start: 0, end: 0 }));
    }
    let mut chars = source.char_indices().peekable();
    let mut tokens = Vec::new();
    let mut depth: usize = 0;
    while let Some((start, ch)) = chars.next() {
        let kind = match ch {
            '\n' if depth == 0 && !preserve_comments => Kind::Newline,
            ch if ch.is_ascii_whitespace() => continue,
            '\'' => {
                while chars.next_if(|(_, ch)| *ch != '\n').is_some() {}
                if !preserve_comments {
                    continue;
                }
                let mut end = chars.peek().map_or(source.len(), |(offset, _)| *offset);
                if end < source.len() && source.as_bytes()[end - 1] == b'\r' {
                    end -= 1;
                }
                tokens.push(Token {
                    kind: Kind::LineComment,
                    span: Span { start, end },
                });
                continue;
            }
            '/' if chars.next_if(|(_, ch)| *ch == '*').is_some() => {
                loop {
                    match chars.next() {
                        Some((_, '*')) if chars.next_if(|(_, ch)| *ch == '/').is_some() => break,
                        Some((start, '\n')) if depth == 0 && !preserve_comments => {
                            tokens.push(Token {
                                kind: Kind::Newline,
                                span: Span {
                                    start,
                                    end: start + 1,
                                },
                            })
                        }
                        Some(_) => {}
                        None => {
                            return Err(Diagnostic::new(
                                Span {
                                    start,
                                    end: start + 2,
                                },
                                "ブロックコメントを `*/` で閉じてください".into(),
                            )
                            .with_hint(
                                "コメントの開始記号 `/*` に対応する `*/` を追加してください",
                            ));
                        }
                    }
                }
                if !preserve_comments {
                    continue;
                }
                Kind::BlockComment
            }
            '/' if chars.next_if(|(_, ch)| *ch == '/').is_some() => Kind::IntegerDivide,
            '/' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::SlashEqual,
            '/' => Kind::Slash,
            '*' if chars.next_if(|(_, ch)| *ch == '*').is_some() => Kind::Power,
            '*' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::StarEqual,
            '*' => Kind::Star,
            '%' => Kind::Remainder,
            '~' => Kind::BitNot,
            '&' => Kind::BitAnd,
            '|' => Kind::BitOr,
            '^' => Kind::BitXor,
            '"' => {
                scan_string(source, start, &mut chars, true)?;
                Kind::TextLiteral
            }
            'f' if chars.next_if(|(_, ch)| *ch == '"').is_some() => {
                let end = interpolation_end(source, start + 2, false, nesting + depth)?;
                while chars.next_if(|(index, _)| *index <= end).is_some() {}
                Kind::InterpolatedLiteral
            }
            'b' if chars.next_if(|(_, ch)| *ch == '"').is_some() => {
                scan_string(source, start + 1, &mut chars, false)?;
                Kind::BytesLiteral
            }
            '{' => {
                if nesting + depth == MAX_NESTING {
                    return Err(Limit::Nesting.diagnostic(Span {
                        start,
                        end: start + 1,
                    }));
                }
                depth += 1;
                Kind::LeftBrace
            }
            '}' => {
                depth = depth.saturating_sub(1);
                Kind::RightBrace
            }
            '[' => {
                if nesting + depth == MAX_NESTING {
                    return Err(Limit::Nesting.diagnostic(Span {
                        start,
                        end: start + 1,
                    }));
                }
                depth += 1;
                Kind::LeftBracket
            }
            ']' => {
                depth = depth.saturating_sub(1);
                Kind::RightBracket
            }
            '(' => {
                if nesting + depth == MAX_NESTING {
                    return Err(Limit::Nesting.diagnostic(Span {
                        start,
                        end: start + 1,
                    }));
                }
                depth += 1;
                Kind::LeftParen
            }
            ')' => {
                depth = depth.saturating_sub(1);
                Kind::RightParen
            }
            ':' => Kind::Colon,
            ',' => Kind::Comma,
            '?' if chars.next_if(|(_, ch)| *ch == '?').is_some() => Kind::Coalesce,
            '?' => Kind::Question,
            '=' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::EqualEqual,
            '=' => Kind::Equal,
            '!' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::NotEqual,
            '<' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::LessEqual,
            '<' if chars.next_if(|(_, ch)| *ch == '<').is_some() => Kind::ShiftLeft,
            '<' => Kind::Less,
            '>' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::GreaterEqual,
            '>' if chars.next_if(|(_, ch)| *ch == '>').is_some() => Kind::ShiftRight,
            '>' => Kind::Greater,
            '+' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::PlusEqual,
            '+' => Kind::Plus,
            '.' => Kind::Dot,
            '-' if chars.next_if(|(_, ch)| *ch == '>').is_some() => Kind::Arrow,
            '-' if chars.next_if(|(_, ch)| *ch == '=').is_some() => Kind::MinusEqual,
            '-' => Kind::Minus,
            '0'..='9' => {
                while chars.next_if(|(_, ch)| ch.is_ascii_digit()).is_some() {}
                let mut kind = Kind::Integer;
                if chars.peek().is_some_and(|(index, ch)| {
                    *ch == '.'
                        && source
                            .as_bytes()
                            .get(index + 1)
                            .is_some_and(u8::is_ascii_digit)
                }) {
                    chars.next();
                    while chars.next_if(|(_, ch)| ch.is_ascii_digit()).is_some() {}
                    kind = Kind::Decimal;
                }
                if chars.next_if(|(_, ch)| matches!(ch, 'e' | 'E')).is_some() {
                    chars.next_if(|(_, ch)| matches!(ch, '+' | '-'));
                    while chars.next_if(|(_, ch)| ch.is_ascii_digit()).is_some() {}
                    kind = Kind::Decimal;
                }
                kind
            }
            'a'..='z' | 'A'..='Z' | '_' => {
                while chars
                    .next_if(|(_, ch)| ch.is_ascii_alphanumeric() || *ch == '_')
                    .is_some()
                {
                    let end = chars.peek().map_or(source.len(), |(offset, _)| *offset);
                    if end - start > MAX_IDENTIFIER_CHARS {
                        return Err(Limit::IdentifierChars.diagnostic(Span { start, end }));
                    }
                }
                let end = chars.peek().map_or(source.len(), |(offset, _)| *offset);
                keyword(&source[start..end])
            }
            _ => {
                return Err(Diagnostic::new(
                    Span {
                        start,
                        end: start + ch.len_utf8(),
                    },
                    format!("使用できない文字です: {ch:?}"),
                ).with_hint("記号や識別子のつづりを確認してください。文字として使う場合は二重引用符で囲んでください"));
            }
        };
        let end = chars.peek().map_or(source.len(), |(offset, _)| *offset);
        tokens.push(Token {
            kind,
            span: Span { start, end },
        });
    }
    tokens.push(Token {
        kind: Kind::Eof,
        span: Span {
            start: source.len(),
            end: source.len(),
        },
    });
    Ok(tokens)
}

fn scan_string(
    source: &str,
    quote: usize,
    chars: &mut std::iter::Peekable<impl Iterator<Item = (usize, char)>>,
    multiline: bool,
) -> Result<(), Diagnostic> {
    let triple = multiline && source[quote..].starts_with("\"\"\"");
    if triple {
        chars.next();
        chars.next();
    }
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' if !triple => return Ok(()),
            '"' if source[index..].starts_with("\"\"\"") => {
                chars.next();
                chars.next();
                return Ok(());
            }
            '\n' | '\r' if !triple => break,
            '\\' if !triple => {
                if chars
                    .next_if(|(_, next)| !matches!(*next, '\n' | '\r'))
                    .is_none()
                {
                    break;
                }
            }
            _ => {}
        }
    }
    Err(Diagnostic::new(
        Span {
            start: quote,
            end: quote + 1,
        },
        "文字列リテラルを閉じてください".into(),
    ).with_hint(if triple { "複数行文字列の開始記号に対応する三重の二重引用符を追加してください" } else { "通常の文字列は同じ行の二重引用符で閉じてください。複数行には三重の二重引用符を使ってください" }))
}

/// An identifier in a declaration or package API, excluding reserved keywords.
pub fn is_identifier(word: &str) -> bool {
    let mut bytes = word.bytes();
    word.len() <= MAX_IDENTIFIER_CHARS
        && bytes
            .next()
            .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
        && bytes.all(|c| c == b'_' || c.is_ascii_alphanumeric())
        && keyword(word) == Kind::Ident
}

fn keyword(word: &str) -> Kind {
    match word {
        "func" => Kind::Func,
        "struct" => Kind::Struct,
        "endstruct" => Kind::EndStruct,
        "enum" => Kind::Enum,
        "endenum" => Kind::EndEnum,
        "alias" => Kind::Alias,
        "import" => Kind::Import,
        "pub" => Kind::Pub,
        "return" => Kind::Return,
        "yield" => Kind::Yield,
        "try" => Kind::Try,
        "catch" => Kind::Catch,
        "finally" => Kind::Finally,
        "endtry" => Kind::EndTry,
        "with" => Kind::With,
        "endwith" => Kind::EndWith,
        "throw" => Kind::Throw,
        "endfunc" => Kind::EndFunc,
        "let" => Kind::Let,
        "const" => Kind::Const,
        "int" => Kind::Int,
        "dict" => Kind::Dict,
        "set" => Kind::Set,
        "stream" => Kind::Stream,
        "bool" => Kind::Bool,
        "float" => Kind::Float,
        "byte" => Kind::Byte,
        "str" => Kind::Str,
        "bytes" => Kind::Bytes,
        "print" => Kind::Print,
        "true" => Kind::True,
        "false" => Kind::False,
        "null" => Kind::Null,
        "not" => Kind::Not,
        "and" => Kind::And,
        "or" => Kind::Or,
        "if" => Kind::If,
        "then" => Kind::Then,
        "else" => Kind::Else,
        "elseif" => Kind::ElseIf,
        "endif" => Kind::EndIf,
        "while" => Kind::While,
        "endwhile" => Kind::EndWhile,
        "for" => Kind::For,
        "to" => Kind::To,
        "in" => Kind::In,
        "step" => Kind::Step,
        "next" => Kind::Next,
        "break" => Kind::Break,
        "continue" => Kind::Continue,
        "switch" => Kind::Switch,
        "case" => Kind::Case,
        "endswitch" => Kind::EndSwitch,
        _ => Kind::Ident,
    }
}

/// Finds either the closing quote of an f-string or the closing brace of a field.
pub(crate) fn interpolation_end(
    source: &str,
    start: usize,
    field: bool,
    mut nesting: usize,
) -> Result<usize, Diagnostic> {
    let error = || {
        Diagnostic::new(
            Span { start, end: start },
            "補間文字列の引用符または波括弧を閉じてください".into(),
        )
    };
    // Strings and fields use separate frames, but only fields add nesting.
    // Carry the caller's depth; at most 2 * MAX_NESTING + 1 frames can coexist.
    if nesting > MAX_NESTING || (field && nesting == MAX_NESTING) {
        return Err(Limit::Nesting.diagnostic(Span { start, end: start }));
    }
    nesting += usize::from(field);
    let mut frames = vec![(field, 0usize)];
    let mut chars = source[start..]
        .char_indices()
        .map(|(index, ch)| (start + index, ch))
        .peekable();
    while let Some((index, ch)) = chars.next() {
        if matches!(ch, '\n' | '\r') {
            return Err(error());
        }
        let (field, braces) = frames.last_mut().unwrap();
        if !*field {
            match ch {
                '"' => {
                    frames.pop();
                    if frames.is_empty() {
                        return Ok(index);
                    }
                }
                '\\' => {
                    if chars.next().is_some_and(|(_, ch)| ch == 'u')
                        && chars.next_if(|(_, ch)| *ch == '{').is_some()
                    {
                        while chars
                            .next_if(|(_, ch)| !matches!(ch, '}' | '\r' | '\n'))
                            .is_some()
                        {}
                        if chars.next_if(|(_, ch)| *ch == '}').is_none() {
                            return Err(error());
                        }
                    }
                }
                '{' if chars.next_if(|(_, ch)| *ch == '{').is_none() => {
                    if nesting == MAX_NESTING {
                        return Err(Limit::Nesting.diagnostic(Span {
                            start: index,
                            end: index + 1,
                        }));
                    }
                    nesting += 1;
                    frames.push((true, 0));
                }
                '}' => {
                    chars.next_if(|(_, ch)| *ch == '}');
                }
                _ => {}
            }
        } else {
            match ch {
                'f' if source[..index]
                    .chars()
                    .next_back()
                    .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
                    && chars.next_if(|(_, ch)| *ch == '"').is_some() =>
                {
                    frames.push((false, 0))
                }
                '"' => scan_string(source, index, &mut chars, true)?,
                '/' if chars.next_if(|(_, ch)| *ch == '*').is_some() => {
                    let end = source[index + 2..].find("*/").ok_or_else(error)? + index + 4;
                    while chars.next_if(|(offset, _)| *offset < end).is_some() {}
                }
                '{' => *braces += 1,
                '}' if *braces == 0 => {
                    nesting -= 1;
                    frames.pop();
                    if frames.is_empty() {
                        return Ok(index);
                    }
                }
                '}' => *braces -= 1,
                _ => {}
            }
        }
    }
    Err(error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{format_source, parse};

    fn nested_fields(depth: usize, leaf: &str) -> String {
        format!(
            "let x = {}{leaf}{}\n",
            "f\"{".repeat(depth),
            "}\"".repeat(depth)
        )
    }

    #[test]
    fn interpolation_lexing_obeys_field_depth_not_frame_count() {
        for depth in [127, 128, 129] {
            for leaf in ["1", "f\"text\""] {
                let source = nested_fields(depth, leaf);
                for result in [lex(&source), lex_for_format(&source)] {
                    if depth <= MAX_NESTING {
                        result.unwrap();
                    } else {
                        assert_eq!(result.unwrap_err().limit, Some(Limit::Nesting));
                    }
                }
                if depth <= MAX_NESTING {
                    parse(&source).unwrap();
                    format_source(&source).unwrap();
                }
            }
        }
    }

    #[test]
    fn incomplete_interpolation_is_rejected_early_within_the_file_limit() {
        let source = "f\"{".repeat(limits::MAX_SOURCE_BYTES / 3);
        assert!(source.len() <= limits::MAX_SOURCE_BYTES);
        let error = lex(&source).unwrap_err();
        assert_eq!(error.limit, Some(Limit::Nesting));
    }

    #[test]
    fn nested_lexing_preserves_the_callers_budget() {
        for base in [0, 1, 64, 128] {
            let source = nested_fields(MAX_NESTING - base, "f\"text\"");
            lex_with_nesting(&source, base).unwrap();
            let source = nested_fields(MAX_NESTING - base + 1, "1");
            let error = lex_with_nesting(&source, base).unwrap_err();
            assert_eq!(error.limit, Some(Limit::Nesting));
        }
    }

    #[test]
    fn parser_shares_nesting_between_blocks_parentheses_and_interpolation() {
        for depth in [127, 128, 129] {
            for source in [
                format!(
                    "func main()\nreturn {}1{}\nendfunc\n",
                    "f\"{".repeat(depth - 1),
                    "}\"".repeat(depth - 1)
                ),
                format!(
                    "let x = {}{}1{}{}\n",
                    "(".repeat(64),
                    "f\"{".repeat(depth - 64),
                    "}\"".repeat(depth - 64),
                    ")".repeat(64)
                ),
                format!(
                    "let x = f\"{{{}{}1{}{}}}\"\n",
                    "(".repeat(64),
                    "f\"{".repeat(depth - 65),
                    "}\"".repeat(depth - 65),
                    ")".repeat(64)
                ),
            ] {
                if depth <= MAX_NESTING {
                    parse(&source).unwrap();
                    format_source(&source).unwrap();
                } else {
                    assert_eq!(parse(&source).unwrap_err().limit, Some(Limit::Nesting));
                    assert_eq!(
                        format_source(&source).unwrap_err().limit,
                        Some(Limit::Nesting)
                    );
                }
            }
        }
    }

    #[test]
    fn escaped_braces_and_sibling_fields_do_not_accumulate_depth() {
        let source = format!("let x = f\"{}\"\n", "{{}}".repeat(25_000));
        lex(&source).unwrap();
        lex_for_format(&source).unwrap();
        assert_eq!(format_source(&source).unwrap(), source);
        let source = format!("let x = f\"{}\"\n", "{1}".repeat(1000));
        lex(&source).unwrap();
        lex_for_format(&source).unwrap();
        parse(&source).unwrap();
    }
}
