use super::*;

#[derive(Debug, Clone, Copy)]
pub enum Assertion {
    Condition,
    Equal {
        comparison: AssertionComparison,
        actual_tag: i64,
        expected_tag: i64,
    },
    Throws(ExceptionKind),
}

#[derive(Debug, Clone, Copy)]
pub enum AssertionComparison {
    Word,
    Text,
    Float {
        convert_left: bool,
        convert_right: bool,
    },
    Optional {
        float: bool,
    },
}

impl Analyzer<'_, '_> {
    pub(super) fn test_call(
        &self,
        name: &Name,
        args: &[Expr],
        type_args: Option<&[Type]>,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        let wrong_arity =
            || Diagnostic::new(span, format!("test.{} の引数の個数が不正です", name.text));
        if name.text != "assert_throws" && type_args.is_some() {
            return Err(Diagnostic::new(
                span,
                format!("test.{} に型引数は指定できません", name.text),
            ));
        }
        let (assertion, mut args, message) = match name.text.as_str() {
            "assert" => {
                let [condition, message @ ..] = args else {
                    return Err(wrong_arity());
                };
                (
                    Assertion::Condition,
                    vec![self.typed(condition, Type::Bool)?],
                    message,
                )
            }
            "assert_equal" => {
                let [actual, expected, message @ ..] = args else {
                    return Err(wrong_arity());
                };
                let (actual, expected) = self.equality_operands(actual, expected, false)?;
                let invalid = || {
                    Diagnostic::new(
                        span,
                        format!(
                            "test.assert_equal では {} と {} を比較できません",
                            actual.ty, expected.ty
                        ),
                    )
                };
                let actual_tag = collections::print_tag(&actual.ty).ok_or_else(invalid)?;
                let expected_tag = collections::print_tag(&expected.ty).ok_or_else(invalid)?;
                let comparison = comparison(&actual.ty, &expected.ty).ok_or_else(invalid)?;
                (
                    Assertion::Equal {
                        comparison,
                        actual_tag,
                        expected_tag,
                    },
                    vec![actual, expected],
                    message,
                )
            }
            "assert_throws" => {
                let Some([Type::Exception(kind)]) = type_args else {
                    return Err(Diagnostic::new(
                        span,
                        "test.assert_throws には標準例外型を1つ指定してください".into(),
                    ));
                };
                let [action, message @ ..] = args else {
                    return Err(wrong_arity());
                };
                let action = self.typed(action, Type::Function(Vec::new(), None))?;
                (Assertion::Throws(*kind), vec![action], message)
            }
            _ => return Err(unknown(name)),
        };
        let message_ty = Type::Optional(Box::new(Type::String));
        args.push(match message {
            [] => HirExpr {
                span,
                ty: message_ty,
                kind: HirExprKind::Int(0),
            },
            [message] => self.typed(message, message_ty)?,
            _ => return Err(wrong_arity()),
        });
        Ok(HirExpr {
            span,
            ty: Type::Void,
            kind: HirExprKind::Call {
                callee: Callee::Assert(assertion),
                args,
            },
        })
    }
}

fn comparison(left: &Type, right: &Type) -> Option<AssertionComparison> {
    use AssertionComparison::*;
    if let Some(float) = optional::optional_equality(left, right) {
        return Some(Optional { float });
    }
    let numeric = |ty: &Type| matches!(ty, Type::Int | Type::Byte | Type::Float);
    match (left, right) {
        (Type::Bool, Type::Bool) => Some(Word),
        (Type::String, Type::String) => Some(Text),
        (left, right) if numeric(left) && numeric(right) => {
            if *left == Type::Float || *right == Type::Float {
                Some(Float {
                    convert_left: *left != Type::Float,
                    convert_right: *right != Type::Float,
                })
            } else {
                Some(Word)
            }
        }
        _ => None,
    }
}
