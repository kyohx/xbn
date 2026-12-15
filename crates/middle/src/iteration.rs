//! A snapshot freezes the iteration order and the values in the outer container.
//! Reject any operation that might mutate it, even through an unrelated alias.
use super::*;

fn read_only(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::Unary(_, value) => read_only(value),
        HirExprKind::Binary(_, lhs, rhs) => read_only(lhs) && read_only(rhs),
        HirExprKind::Call {
            callee:
                Callee::Builtin(
                    Operation::Get
                    | Operation::GetField
                    | Operation::Len
                    | Operation::Dimension
                    | Operation::Numeric
                    | Operation::TextLen
                    | Operation::IntCast
                    | Operation::ByteCast
                    | Operation::IntToFloat
                    | Operation::Concat,
                ),
            args,
        } => args.iter().all(read_only),
        _ => is_infallible_value(expr),
    }
}

pub(super) fn read_only_body(body: &[HirStmt]) -> bool {
    body.iter().all(|stmt| match stmt {
        // Rebinding a local cannot change the retained source of the iteration.
        HirStmt::Store { value, .. } | HirStmt::Print(value) => read_only(value),
        HirStmt::Return(value) => value.as_ref().is_none_or(read_only),
        HirStmt::Block(body) => read_only_body(body),
        HirStmt::If {
            branches,
            else_body,
        } => {
            branches
                .iter()
                .all(|branch| read_only(&branch.condition) && read_only_body(&branch.body))
                && read_only_body(else_body)
        }
        HirStmt::Break | HirStmt::Continue => true,
        // Includes writes, unknown calls, nested loops and suspension via yield.
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshots(iterable: &str, body: &str) -> usize {
        let source = format!(
            "func main()\nlet a = [2, 3]\nlet b = a\nlet sum = 0\n\
             for item in {iterable}\n{body}\nnext\nendfunc\n\
             func change(a: int[]) -> int\nremove_at(a, 0)\nreturn 0\nendfunc"
        );
        let ast = xb_syntax::parse(&source).unwrap();
        let mir = lower(&xb_semantic::analyze(&ast).unwrap());
        mir.functions[0]
            .blocks
            .iter()
            .filter(|block| {
                matches!(
                    block.terminator,
                    Some(Terminator::Call {
                        target: CallTarget::Runtime(Operation::Snapshot),
                        ..
                    })
                )
            })
            .count()
    }

    #[test]
    fn iteration_requires_stable_contents_and_flat_indexing() {
        assert_eq!(snapshots("a", "sum += item"), 0);
        assert_eq!(snapshots("b\"AB\"", "if item == 65 then\nbreak\nendif"), 0);
        assert_eq!(snapshots("array(1, 2, 3)", "sum += item"), 1);
        for body in [
            "b[0] = item",
            "append(b, item)",
            "remove_at(b, 0)",
            "sum += change(b)",
            "if item == 2 then\nb[1] = 0\nendif",
            "if change(b) == 0 then\ncontinue\nendif",
        ] {
            assert_eq!(snapshots("a", body), 1, "{body}");
        }
    }
}
