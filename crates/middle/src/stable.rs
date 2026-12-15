//! Conservative proof that a local collection keeps its length for one loop.
//! An alias can resize the collection even if the local itself is never written.
//! Reject unknown calls, suspensions, nested loops and new HIR forms by default.
use super::*;

pub(super) fn length_local(expr: &HirExpr) -> Option<LocalId> {
    if let HirExprKind::Call {
        callee: Callee::Builtin(Operation::Len),
        args,
    } = &expr.kind
        && let [arg] = args.as_slice()
        && matches!(arg.ty, Type::Array(..) | Type::Bytes)
        && let HirExprKind::Local(local) = arg.kind
    {
        return Some(local);
    }
    None
}

fn preserves_length(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::Unary(_, operand) => preserves_length(operand),
        HirExprKind::Binary(_, lhs, rhs) => preserves_length(lhs) && preserves_length(rhs),
        HirExprKind::Call {
            callee:
                Callee::Builtin(
                    Operation::Len
                    | Operation::Dimension
                    | Operation::Get
                    | Operation::GetField
                    | Operation::ByteCast
                    | Operation::IntCast
                    | Operation::Numeric
                    | Operation::Copy
                    | Operation::CopyStruct
                    | Operation::TextLen,
                ),
            args,
        } => args.iter().all(preserves_length),
        _ => is_infallible_value(expr),
    }
}

pub(super) fn stable_length(body: &[HirStmt], receiver: LocalId) -> bool {
    body.iter().all(|stmt| match stmt {
        HirStmt::Store { local, value, .. } => *local != receiver && preserves_length(value),
        HirStmt::SetIndex {
            target,
            indices,
            value,
            ..
        } => {
            matches!(target.ty, Type::Array(..) | Type::Bytes)
                && preserves_length(target)
                && indices.iter().all(preserves_length)
                && preserves_length(value)
        }
        HirStmt::If {
            branches,
            else_body,
        } => {
            branches.iter().all(|branch| {
                preserves_length(&branch.condition) && stable_length(&branch.body, receiver)
            }) && stable_length(else_body, receiver)
        }
        HirStmt::Block(body) => stable_length(body, receiver),
        HirStmt::Break | HirStmt::Continue => true,
        _ => false,
    })
}
