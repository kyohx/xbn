use std::collections::HashSet;

use crate::collections::{builtin, integer};

use super::*;

pub(super) type Facts = HashSet<LocalId>;

impl Analyzer<'_, '_> {
    pub(super) fn resolved_value(
        &self,
        binding: Binding,
        span: Span,
        expected: Option<&Type>,
    ) -> HirExpr {
        let value = HirExpr {
            span,
            kind: binding.expression(),
            ty: binding.ty,
        };
        if let (BindingValue::Local { id, .. }, Type::Optional(inner)) = (binding.value, &value.ty)
            && self.facts.borrow().contains(&id)
            && !matches!(expected, Some(Type::Optional(_) | Type::Null))
        {
            let ty = inner.as_ref().clone();
            return builtin(Operation::OptionalValue, vec![value], ty, span);
        }
        value
    }

    pub(super) fn binary_expr(
        &self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
        constant: bool,
    ) -> Result<HirExpr, Diagnostic> {
        if op == BinaryOp::Coalesce {
            if constant {
                return Err(non_constant(span));
            }
            let lhs = self.expression(lhs, false, Some(&Type::Null))?;
            let Type::Optional(inner) = &lhs.ty else {
                return Err(Diagnostic {
                    span: lhs.span,
                    message: "`??` の左辺に Optional 型が必要です".into(),
                });
            };
            let ty = inner.as_ref().clone();
            let rhs = self.typed(rhs, ty.clone())?;
            return Ok(HirExpr {
                span,
                ty,
                kind: HirExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
            });
        }

        if matches!(
            op,
            BinaryOp::Compare(Comparison::Equal | Comparison::NotEqual)
        ) {
            let (left, right) = self.equality_operands(lhs, rhs, constant)?;
            if let Some(float) = optional_equality(&left.ty, &right.ty) {
                let operation = if op == BinaryOp::Compare(Comparison::Equal) {
                    Operation::OptionalEqual
                } else {
                    Operation::OptionalNotEqual
                };
                return Ok(builtin(
                    operation,
                    vec![left, right, integer(float.into(), span)],
                    Type::Bool,
                    span,
                ));
            }
            return binary(op, left, right, span);
        }

        let left = self.expression(lhs, constant, None)?;
        let right = if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let (yes, no) = self.condition_facts(lhs)?;
            let old = self
                .facts
                .replace(if op == BinaryOp::And { yes } else { no });
            let value = self.expression(rhs, constant, None);
            self.facts.replace(old);
            value?
        } else {
            self.expression(rhs, constant, None)?
        };
        binary(op, left, right, span)
    }

    pub(super) fn equality_operands(
        &self,
        left: &Expr,
        right: &Expr,
        constant: bool,
    ) -> Result<(HirExpr, HirExpr), Diagnostic> {
        let raw_left = self.expression(left, constant, Some(&Type::Null))?;
        let raw_right = self.expression(right, constant, Some(&Type::Null))?;
        if matches!(left.kind, ExprKind::Null)
            || matches!(right.kind, ExprKind::Null)
            || (matches!(raw_left.ty, Type::Optional(_))
                && matches!(raw_right.ty, Type::Optional(_)))
        {
            return Ok((raw_left, raw_right));
        }
        let left = if matches!(raw_left.ty, Type::Optional(_)) {
            self.expression(left, constant, None)?
        } else {
            raw_left
        };
        let right = if matches!(raw_right.ty, Type::Optional(_)) {
            self.expression(right, constant, None)?
        } else {
            raw_right
        };
        Ok((left, right))
    }

    pub(super) fn condition_facts(&self, expr: &Expr) -> Result<(Facts, Facts), Diagnostic> {
        let input = self.facts.borrow().clone();
        self.refined(expr, input)
    }

    fn refined(&self, expr: &Expr, input: Facts) -> Result<(Facts, Facts), Diagnostic> {
        let op = match &expr.kind {
            ExprKind::Unary(UnaryOp::Not, value) => {
                let (yes, no) = self.refined(value, input)?;
                return Ok((no, yes));
            }
            ExprKind::Binary(op, lhs, rhs) => match op {
                BinaryOp::And => {
                    let (ly, ln) = self.refined(lhs, input)?;
                    let (ry, rn) = self.refined(rhs, ly)?;
                    return Ok((ry, intersect(ln, &rn)));
                }
                BinaryOp::Or => {
                    let (ly, ln) = self.refined(lhs, input)?;
                    let (ry, rn) = self.refined(rhs, ln)?;
                    return Ok((intersect(ly, &ry), rn));
                }
                BinaryOp::Compare(Comparison::Equal | Comparison::NotEqual) => {
                    match (&lhs.kind, &rhs.kind) {
                        (ExprKind::Name(name), ExprKind::Null)
                        | (ExprKind::Null, ExprKind::Name(name)) => {
                            if let Some(Binding {
                                ty: Type::Optional(_),
                                value: BindingValue::Local { id, .. },
                            }) = self.resolve(name)?
                            {
                                Some((id, *op == BinaryOp::Compare(Comparison::NotEqual)))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        };
        let mut yes = input.clone();
        let mut no = input;
        if let Some((id, non_null)) = op {
            if non_null {
                yes.insert(id);
                no.remove(&id);
            } else {
                no.insert(id);
                yes.remove(&id);
            }
        }
        Ok((yes, no))
    }

    pub(super) fn invalidate_writes(&self, body: &[Stmt]) {
        let mut names = HashSet::new();
        written_names(body, &mut names);
        let mut facts = self.facts.borrow_mut();
        for scope in &self.scopes {
            for name in &names {
                if let Some(Binding {
                    value: BindingValue::Local { id, .. },
                    ..
                }) = scope.get(*name)
                {
                    facts.remove(id);
                }
            }
        }
    }
}

pub(super) fn intersect(mut a: Facts, b: &Facts) -> Facts {
    a.retain(|id| b.contains(id));
    a
}

/// The result distinguishes IEEE float payload equality from other optional equality.
pub(super) fn optional_equality(left: &Type, right: &Type) -> Option<bool> {
    match (left, right) {
        (Type::Optional(_), Type::Null) | (Type::Null, Type::Optional(_)) => Some(false),
        (Type::Optional(inner), Type::Optional(_)) if left == right => match **inner {
            Type::Float => Some(true),
            Type::Bool | Type::Int | Type::Byte | Type::String | Type::Enum(_) => Some(false),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn promote_optional(value: &mut HirExpr, inner: &Type) {
    let span = value.span;
    let optional = Type::Optional(Box::new(inner.clone()));
    if value.ty == Type::Null {
        value.ty = optional;
        return;
    }
    promote(value, inner);
    if value.ty == *inner {
        let payload = std::mem::replace(value, integer(0, span));
        *value = builtin(
            Operation::OptionalSome,
            vec![integer(inner.storage_kind(), span), payload],
            optional,
            span,
        );
    }
}

fn written_names<'a>(body: &'a [Stmt], names: &mut HashSet<&'a str>) {
    for statement in body {
        match &statement.kind {
            StmtKind::Assign { target, .. } => {
                if let ExprKind::Name(name) = &target.kind {
                    names.insert(&name.text);
                }
            }
            StmtKind::If {
                then_body,
                else_body,
                ..
            } => {
                written_names(then_body, names);
                written_names(else_body, names);
            }
            StmtKind::While { body, .. }
            | StmtKind::For { body, .. }
            | StmtKind::ForIn { body, .. }
            | StmtKind::With { body, .. } => written_names(body, names),
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                written_names(body, names);
                for catch in catches {
                    written_names(&catch.body, names);
                }
                if let Some(finally) = finally {
                    written_names(finally, names);
                }
            }
            StmtKind::Switch {
                cases, fallback, ..
            } => {
                for case in cases {
                    written_names(&case.body, names);
                }
                written_names(fallback, names);
            }
            _ => {}
        }
    }
}
