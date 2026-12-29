//! Resolve enum constants once for type checking and exported declarations.
use crate::{BinaryOp, Diagnostic, Expr, ExprKind, Name, UnaryOp};
use std::collections::{HashMap, HashSet};

pub fn enum_members(members: &[(Name, Option<Expr>)]) -> Result<HashMap<String, i64>, Diagnostic> {
    let mut names = HashMap::new();
    let mut values = HashSet::new();
    let mut next = Some(0);
    for (name, expr) in members {
        let value = if let Some(expr) = expr {
            enum_number(expr, &names)?
        } else {
            next.ok_or_else(|| Diagnostic::new(name.span, "列挙値が int の範囲外です".into()))?
        };
        if !values.insert(value) || names.insert(name.text.clone(), value).is_some() {
            return Err(Diagnostic::new(
                name.span,
                "列挙値の名前または内部値が重複しています".into(),
            ));
        }
        next = value.checked_add(1);
    }
    Ok(names)
}

fn enum_number(expr: &Expr, names: &HashMap<String, i64>) -> Result<i64, Diagnostic> {
    let error = || Diagnostic::new(expr.span, "列挙値には範囲内の整数定数が必要です".into());
    match &expr.kind {
        ExprKind::Int(n) => Ok(*n),
        ExprKind::Name(name) => names.get(&name.text).copied().ok_or_else(error),
        ExprKind::Unary(UnaryOp::Negate, value) => {
            enum_number(value, names)?.checked_neg().ok_or_else(error)
        }
        ExprKind::Binary(BinaryOp::Add, lhs, rhs) => enum_number(lhs, names)?
            .checked_add(enum_number(rhs, names)?)
            .ok_or_else(error),
        _ => Err(error()),
    }
}
