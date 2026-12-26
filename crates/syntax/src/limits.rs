//! Source limits shared by every syntax entry point.
use crate::{Diagnostic, ExprKind, InterpolationPart, Span, Type};

pub const MAX_SOURCE_BYTES: usize = 1_048_576;
pub const MAX_IDENTIFIER_CHARS: usize = 255;
pub const MAX_NESTING: usize = 128;
pub const MAX_AST_DEPTH: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    SourceBytes,
    IdentifierChars,
    Nesting,
    AstDepth,
    FormattedBytes,
}

impl Limit {
    pub fn diagnostic(self, span: Span) -> Diagnostic {
        let message = match self {
            Self::SourceBytes => "ソースファイルのサイズが上限の1 MiBを超えています",
            Self::IdentifierChars => "キーワード・識別子の長さが上限の255文字を超えています",
            Self::Nesting => "構文の入れ子の深さが上限の128を超えています",
            Self::AstDepth => "構文木の深さが上限の256を超えています",
            Self::FormattedBytes => "整形後のサイズが上限の1 MiBを超えています",
        };
        let mut diagnostic = Diagnostic::new(span, message.into());
        diagnostic.limit = Some(self);
        diagnostic
    }
}

pub(crate) fn check_source(source: &str) -> Result<(), Diagnostic> {
    if source.len() > MAX_SOURCE_BYTES {
        let mut start = MAX_SOURCE_BYTES;
        while !source.is_char_boundary(start) {
            start -= 1;
        }
        return Err(Limit::SourceBytes.diagnostic(Span { start, end: start }));
    }
    Ok(())
}

// Iterative inspection also works on the deepest accepted tree on small stacks.
// Enum wrappers, boxes, vectors, names and interpolation text are not AST nodes.
enum Node<'a> {
    Expr(&'a ExprKind),
    Type(&'a Type),
}

pub(crate) fn check_expr(kind: &ExprKind, base: usize, span: Span) -> Result<(), Diagnostic> {
    check(Node::Expr(kind), base + 1, span)
}

pub(crate) fn check_type(ty: &Type, base: usize, span: Span) -> Result<(), Diagnostic> {
    check(Node::Type(ty), base + 1, span)
}

fn check<'a>(root: Node<'a>, depth: usize, span: Span) -> Result<(), Diagnostic> {
    let mut pending = vec![(root, depth)];
    while let Some((node, depth)) = pending.pop() {
        if depth > MAX_AST_DEPTH {
            return Err(Limit::AstDepth.diagnostic(span));
        }
        let mut expr = |value: &'a crate::Expr| pending.push((Node::Expr(&value.kind), depth + 1));
        match node {
            Node::Expr(kind) => match kind {
                ExprKind::Unary(_, value) | ExprKind::Member { target: value, .. } => expr(value),
                ExprKind::Binary(_, left, right) => {
                    expr(left);
                    expr(right);
                }
                ExprKind::Array(values) => {
                    for value in values {
                        expr(value);
                    }
                }
                ExprKind::Braces(values) => {
                    for (key, value) in values {
                        expr(key);
                        if let Some(value) = value {
                            expr(value);
                        }
                    }
                }
                ExprKind::Call { target, args } => {
                    expr(target);
                    for value in &args.values {
                        expr(value);
                    }
                }
                ExprKind::Index {
                    target,
                    indices,
                    type_args,
                } => {
                    expr(target);
                    for value in indices {
                        expr(value);
                    }
                    for ty in type_args.iter().flatten() {
                        pending.push((Node::Type(ty), depth + 1));
                    }
                }
                ExprKind::Interpolated(parts) => {
                    for part in parts {
                        if let InterpolationPart::Value { expr: value, .. } = part {
                            expr(value);
                        }
                    }
                }
                _ => {}
            },
            Node::Type(ty) => match ty {
                Type::Optional(ty) | Type::Array(ty, _) | Type::Set(ty) | Type::Stream(ty) => {
                    pending.push((Node::Type(ty), depth + 1))
                }
                Type::Dict(key, value) => {
                    pending.push((Node::Type(key), depth + 1));
                    pending.push((Node::Type(value), depth + 1));
                }
                Type::Named { arguments, .. } => {
                    for ty in arguments {
                        pending.push((Node::Type(ty), depth + 1));
                    }
                }
                Type::Function(params, result) => {
                    for ty in params {
                        pending.push((Node::Type(ty), depth + 1));
                    }
                    if let Some(ty) = result {
                        pending.push((Node::Type(ty), depth + 1));
                    }
                }
                _ => {}
            },
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{format_source, parse};

    fn limit(source: &str, expected: Limit) {
        for error in [
            parse(source).unwrap_err(),
            format_source(source).unwrap_err(),
        ] {
            assert_eq!(error.limit, Some(expected), "{error:?}");
            assert!(error.span.start <= error.span.end && error.span.end <= source.len());
            assert!(source.is_char_boundary(error.span.start));
            assert!(source.is_char_boundary(error.span.end));
        }
    }

    #[test]
    fn generated_boundaries_and_cleanup_on_a_one_mib_stack() {
        // Windows' default executable stack is 1 MiB. Reserve that same budget
        // below; the test runner treats any abort as a failing process.
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(boundaries)
            .unwrap()
            .join()
            .unwrap();
    }

    fn boundaries() {
        for length in [254, 255, 256] {
            for template in [
                "let NAME = 0\n",
                "func NAME()\nendfunc\n",
                "alias NAME = int\n",
                "struct S implements m.NAME\nendstruct\n",
                "interface Sink[NAME]\nendinterface\n",
                "struct S implements m.Sink[NAME]\nendstruct\n",
                "func f[T: Sink[NAME]]()\nendfunc\n",
                "func f[T: NAME]()\nendfunc\n",
                "let x = a.NAME.c\n",
            ] {
                let source = template.replace("NAME", &"a".repeat(length));
                if length <= 255 {
                    parse(&source).unwrap();
                } else {
                    limit(&source, Limit::IdentifierChars);
                }
            }
        }
        // Top-level expression starts at nesting zero; parentheses add one.
        for depth in [127, 128, 129] {
            let source = format!("let a = {}1{}\n", "(".repeat(depth), ")".repeat(depth));
            if depth <= 128 {
                let formatted = format_source(&source).unwrap();
                parse(&formatted).unwrap();
            } else {
                limit(&source, Limit::Nesting);
            }
        }
        for depth in [127, 128, 129] {
            for source in [
                format!(
                    "alias A = {}int{}\n",
                    "set[".repeat(depth),
                    "]".repeat(depth)
                ),
                format!("alias A = {}int\n", "func() -> ".repeat(depth)),
                format!("let x = {}1\n", "not ".repeat(depth)),
                format!("let x = {}1\n", "1**".repeat(depth)),
                format!("let x = {}1{}\n", "f\"{".repeat(depth), "}\"".repeat(depth)),
                format!(
                    "func main()\n{}return 1\n{}endfunc\n",
                    "if true then\n".repeat(depth - 1),
                    "endif\n".repeat(depth - 1)
                ),
            ] {
                if depth <= 128 {
                    let output = format_source(&source).unwrap();
                    assert_eq!(format_source(&output).unwrap(), output);
                } else {
                    limit(&source, Limit::Nesting);
                }
            }
        }
        // The contract's type argument list adds a nesting level.
        for depth in [126, 127, 128] {
            let source = format!(
                "struct S implements Sink[{}int{}]\nendstruct\n",
                "set[".repeat(depth),
                "]".repeat(depth),
            );
            if depth <= 127 {
                let output = format_source(&source).unwrap();
                assert_eq!(format_source(&output).unwrap(), output);
            } else {
                limit(&source, Limit::Nesting);
            }
        }
        // Program=1, Item=2, leaf=3; each member/binary/type wrapper adds one.
        for depth in [255, 256, 257] {
            for source in [
                format!("let x = a{}\n", ".a".repeat(depth - 3)),
                format!("let x = 1{}\n", "+1".repeat(depth - 3)),
                format!("alias A = int{}\n", "[]".repeat(depth - 3)),
                // Contract type arguments are children of a contract reference.
                format!(
                    "struct S implements Sink[int{}]\nendstruct\n",
                    "[]".repeat(depth - 4)
                ),
                // A contract signature adds one AST node under the declaration.
                format!(
                    "interface I\nfunc f(x: int{})\nendinterface\n",
                    "[]".repeat(depth - 4)
                ),
                format!(
                    "interface I\nfunc f(x: int = 1{})\nendinterface\n",
                    "+1".repeat(depth - 4)
                ),
            ] {
                if depth <= 256 {
                    let output = format_source(&source).unwrap();
                    assert_eq!(format_source(&output).unwrap(), output);
                } else {
                    limit(&source, Limit::AstDepth);
                }
            }
        }
        let source = format!(
            "func f()\n{}let a: int[] = a\n{}endfunc\n",
            "if true then\n".repeat(127),
            "endif\n".repeat(127)
        );
        limit(&source, Limit::Nesting);
        // Statement ancestors also count toward the AST root-to-leaf path.
        for depth in [255, 256, 257] {
            let source = format!(
                "func main()\n{}return a{}\n{}endfunc\n",
                "if true then\n".repeat(127),
                ".a".repeat(depth - 131),
                "endif\n".repeat(127)
            );
            if depth <= 256 {
                parse(&source).unwrap();
            } else {
                limit(&source, Limit::AstDepth);
            }
        }
        for size in [MAX_SOURCE_BYTES - 1, MAX_SOURCE_BYTES, MAX_SOURCE_BYTES + 1] {
            let prefix = "'日本語\r\n";
            let source = format!("{prefix}{}", " ".repeat(size - prefix.len()));
            assert_eq!(source.len(), size);
            if size <= MAX_SOURCE_BYTES {
                parse(&source).unwrap();
                format_source(&source).unwrap();
            } else {
                limit(&source, Limit::SourceBytes);
            }
        }
        for source in [
            format!("let {} = 0", "a".repeat(100_000)),
            format!("let x = f\"{{{}}}\"", "a".repeat(100_000)),
        ] {
            limit(&source, Limit::IdentifierChars);
        }
        limit(&" ".repeat(MAX_SOURCE_BYTES * 4), Limit::SourceBytes);
        for source in [
            format!("let x = {}1{}", "(".repeat(10_000), ")".repeat(10_000)),
            format!(
                "alias T = {}int{}",
                "set[".repeat(10_000),
                "]".repeat(10_000)
            ),
            format!("let x = {}1", "not ".repeat(10_000)),
            format!("let x = {}1", "1**".repeat(10_000)),
            format!("let x = {}1{}", "f\"{".repeat(10_000), "}\"".repeat(10_000)),
            format!(
                "func main()\n{}print(1)\n{}endfunc\n",
                "if true then\n".repeat(1000),
                "endif\n".repeat(1000)
            ),
            // Outer parentheses and inner interpolation must share a budget.
            format!(
                "let x = {}f\"{{{}1{}}}\"{}",
                "(".repeat(70),
                "(".repeat(70),
                ")".repeat(70),
                ")".repeat(70)
            ),
        ] {
            limit(&source, Limit::Nesting);
        }
        limit(
            &format!("let x = 1{}", "+1".repeat(10_000)),
            Limit::AstDepth,
        );
        limit(
            &format!("alias T = int{}", "[]".repeat(10_000)),
            Limit::AstDepth,
        );
    }

    #[test]
    fn elseif_width_does_not_consume_nesting_or_ast_depth() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                for count in [127, 128, 129, 255, 256, 257, 10_000] {
                    let source = format!(
                        "func main()\nif false then\n{}endif\nendfunc\n",
                        "elseif false then\n".repeat(count)
                    );
                    let formatted = format_source(&source).unwrap();
                    parse(&formatted).unwrap();
                    assert_eq!(format_source(&formatted).unwrap(), formatted);
                    let incomplete = source.trim_end_matches("endif\nendfunc\n");
                    let error = parse(incomplete).unwrap_err();
                    assert_eq!(error.limit, None);
                    assert_eq!(error.span.start, incomplete.len());
                    assert!(error.message.contains("`endif`"));
                }
                for enclosing in [126, 127] {
                    let source = format!(
                        "func main()\n{}if false then\n{}endif\n{}endfunc\n",
                        "if true then\n".repeat(enclosing),
                        "elseif false then\n".repeat(300),
                        "endif\n".repeat(enclosing)
                    );
                    if enclosing == 126 {
                        format_source(&source).unwrap();
                    } else {
                        limit(&source, Limit::Nesting);
                    }
                }
                for depth in [255, 256, 257] {
                    let source = format!(
                        "func main()\nif false then\n{}elseif true then\nreturn a{}\nendif\nendfunc\n",
                        "elseif false then\n".repeat(300),
                        ".a".repeat(depth - 5)
                    );
                    if depth <= MAX_AST_DEPTH {
                        parse(&source).unwrap();
                    } else {
                        limit(&source, Limit::AstDepth);
                    }
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn continue_preserves_the_existing_block_nesting_limit() {
        for depth in [126, 127, 128, 1000] {
            let source = format!(
                "func main()\n{}continue\n{}endfunc\n",
                "while true\n".repeat(depth),
                "endwhile\n".repeat(depth)
            );
            if depth < MAX_NESTING {
                let formatted = format_source(&source).unwrap();
                assert_eq!(format_source(&formatted).unwrap(), formatted);
            } else {
                limit(&source, Limit::Nesting);
            }
        }
    }

    #[test]
    fn formatted_size_is_checked_before_returning_output() {
        let source = format!("func main()\n{}endfunc\n", "print(1)\n".repeat(90_000));
        assert!(source.len() < MAX_SOURCE_BYTES);
        let error = format_source(&source).unwrap_err();
        assert_eq!(error.limit, Some(Limit::FormattedBytes));
    }
}
