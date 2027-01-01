use super::{Expr, ExprKind, InterpolationPart};
use std::convert::Infallible;

impl ExprKind {
    /// Visit direct expression children in source order, stopping at the first error.
    /// Includes the syntactic call target and indices, but not the alternative type
    /// arguments on an index. This describes syntax, not which children execute.
    pub fn try_for_each_child<'a, E>(
        &'a self,
        mut visit: impl FnMut(&'a Expr) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Int(_)
            | Self::Float(_)
            | Self::Bool(_)
            | Self::Null
            | Self::String(_)
            | Self::Bytes(_)
            | Self::Name(_) => {}
            Self::Interpolated(parts) => {
                for part in parts {
                    if let InterpolationPart::Value { expr, .. } = part {
                        visit(expr)?;
                    }
                }
            }
            Self::Array(elements) => {
                for element in elements {
                    visit(element)?;
                }
            }
            Self::Braces(entries) => {
                for (key, value) in entries {
                    visit(key)?;
                    if let Some(value) = value {
                        visit(value)?;
                    }
                }
            }
            Self::Index {
                target, indices, ..
            } => {
                visit(target)?;
                for index in indices {
                    visit(index)?;
                }
            }
            Self::Call { target, args } => {
                visit(target)?;
                for arg in &args.values {
                    visit(arg)?;
                }
            }
            Self::Member { target, .. } | Self::Unary(_, target) | Self::SharedStruct(target) => {
                visit(target)?
            }
            Self::Binary(_, left, right) => {
                visit(left)?;
                visit(right)?;
            }
        }
        Ok(())
    }

    pub fn for_each_child<'a>(&'a self, mut visit: impl FnMut(&'a Expr)) {
        let Ok(()) = self.try_for_each_child(|child| Ok::<_, Infallible>(visit(child)));
    }
}

#[cfg(test)]
mod tests {
    use crate::{Item, parse};

    #[test]
    fn visits_only_direct_expression_children_in_source_order() {
        for (input, expected) in [
            ("1", &[][..]),
            ("1.5", &[]),
            ("true", &[]),
            ("null", &[]),
            (r#""text""#, &[]),
            (r#"b"bytes""#, &[]),
            ("name", &[]),
            (r#"f"text {x} / {y + z}""#, &["x", "y + z"]),
            ("[a, b + c]", &["a", "b + c"]),
            ("{a: b, c: d}", &["a", "b", "c", "d"]),
            ("{a, b}", &["a", "b"]),
            ("a[i, j]", &["a", "i", "j"]),
            ("f[int[]]", &["f", "int[]"]),
            ("f[func() -> int]", &["f"]),
            ("a.b", &["a"]),
            ("f(a, count=b + c)", &["f", "a", "b + c"]),
            ("-a", &["a"]),
            ("a + b * c", &["a", "b * c"]),
        ] {
            let source = format!("let result = {input}\n");
            let program = parse(&source).unwrap();
            let Item::Declaration(d) = &program.items[0] else {
                panic!()
            };
            let mut seen = vec![];
            d.value
                .kind
                .for_each_child(|child| seen.push(&source[child.span.start..child.span.end]));
            assert_eq!(seen, expected, "{input}");
        }
    }

    #[test]
    fn an_error_stops_before_the_next_child() {
        let p = parse("let result = f(a, b)\n").unwrap();
        let Item::Declaration(d) = &p.items[0] else {
            panic!()
        };
        let mut count = 0;
        let result = d.value.kind.try_for_each_child(|_| {
            count += 1;
            if count == 2 { Err("stop") } else { Ok(()) }
        });
        assert_eq!(result, Err("stop"));
        assert_eq!(count, 2);
    }
}
