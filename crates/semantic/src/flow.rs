use std::collections::HashSet;

use super::*;

#[derive(Default)]
struct Flow {
    falls_through: bool,
    breaks: bool,
    continues: bool,
}

pub(super) fn first_yield(body: &[Stmt]) -> Option<Span> {
    struct FirstYield;

    impl<'ast> walk::Visit<'ast> for FirstYield {
        type Break = Span;

        fn statement(&mut self, stmt: &'ast Stmt) -> std::ops::ControlFlow<Span> {
            if matches!(stmt.kind, StmtKind::Yield(_)) {
                std::ops::ControlFlow::Break(stmt.span)
            } else {
                walk::statement(self, stmt)
            }
        }
    }

    walk::statements(&mut FirstYield, body).break_value()
}

pub(super) fn can_fall_through(body: &[HirStmt], checks: OverflowChecks) -> bool {
    sequence(body, checks).falls_through
}

fn sequence(body: &[HirStmt], checks: OverflowChecks) -> Flow {
    let mut flow = Flow {
        falls_through: true,
        breaks: false,
        continues: false,
    };
    for statement in body {
        if !flow.falls_through {
            break;
        }
        let next = statement_flow(statement, checks);
        flow.falls_through = next.falls_through;
        flow.breaks |= next.breaks;
        flow.continues |= next.continues;
    }
    flow
}

fn statement_flow(statement: &HirStmt, checks: OverflowChecks) -> Flow {
    let ordinary = || Flow {
        falls_through: true,
        breaks: false,
        continues: false,
    };
    match statement {
        HirStmt::Block(body) => sequence(body, checks),
        HirStmt::Return(_) | HirStmt::Throw(_) => Flow::default(),
        HirStmt::Call(HirExpr {
            kind:
                HirExprKind::Call {
                    callee: Callee::Builtin(Operation::SystemExit),
                    ..
                },
            ..
        }) => Flow::default(),
        HirStmt::Try {
            body,
            catches,
            finally,
        } => {
            let flow = catches.iter().fold(sequence(body, checks), |flow, catch| {
                merge(flow, sequence(&catch.body, checks))
            });
            if finally
                .as_ref()
                .is_some_and(|body| !sequence(body, checks).falls_through)
            {
                Flow::default()
            } else {
                flow
            }
        }
        HirStmt::Break => Flow {
            falls_through: false,
            breaks: true,
            continues: false,
        },
        HirStmt::Continue => Flow {
            falls_through: false,
            breaks: false,
            continues: true,
        },
        HirStmt::If {
            branches,
            else_body,
        } => branches.iter().rev().fold(
            sequence(else_body, checks),
            |tail, branch| match known_bool(&branch.condition, checks) {
                Some(true) => sequence(&branch.body, checks),
                Some(false) => tail,
                None => merge(sequence(&branch.body, checks), tail),
            },
        ),
        HirStmt::While { condition, body } => Flow {
            falls_through: known_bool(condition, checks) != Some(true)
                || sequence(body, checks).breaks,
            breaks: false,
            continues: false,
        },
        HirStmt::For {
            start,
            end,
            step,
            body,
            ..
        } => {
            if let (Some(start), Some(end), Some(step)) = (
                known_int(start, checks),
                known_int(end, checks),
                known_int(step, checks),
            ) {
                if step == 0 {
                    return Flow::default();
                }
                if (step > 0 && start <= end) || (step < 0 && start >= end) {
                    let inner = sequence(body, checks);
                    return Flow {
                        falls_through: inner.falls_through || inner.breaks || inner.continues,
                        breaks: false,
                        continues: false,
                    };
                }
            }
            ordinary()
        }
        HirStmt::Switch {
            target,
            cases,
            fallback,
        } => {
            let value = if let HirExprKind::Data(bytes) = &target.kind {
                Some(ConstantValue::Text(bytes.clone()))
            } else {
                known_int(target, checks).map(ConstantValue::Word)
            };
            if let Some(value) = value {
                return sequence(
                    cases
                        .iter()
                        .find(|case| case.candidates.contains(&value))
                        .map_or(fallback.as_slice(), |case| case.body.as_slice()),
                    checks,
                );
            }
            let mut seen = HashSet::new();
            cases.iter().fold(sequence(fallback, checks), |flow, case| {
                let mut can_match = false;
                for value in &case.candidates {
                    can_match |= seen.insert(value);
                }
                if can_match {
                    merge(flow, sequence(&case.body, checks))
                } else {
                    flow
                }
            })
        }
        _ => ordinary(),
    }
}

fn merge(left: Flow, right: Flow) -> Flow {
    Flow {
        falls_through: left.falls_through || right.falls_through,
        breaks: left.breaks || right.breaks,
        continues: left.continues || right.continues,
    }
}

pub(super) fn known_int(expr: &HirExpr, checks: OverflowChecks) -> Option<i64> {
    if !matches!(expr.ty, Type::Int | Type::Byte | Type::Enum(_)) {
        return None;
    }
    if checks == OverflowChecks::Off {
        let ConstantValue::Word(word) = evaluate_expression(expr, checks).ok()? else {
            return None;
        };
        return Some(word);
    }
    match &expr.kind {
        HirExprKind::Int(value) => Some(*value),
        HirExprKind::Unary(UnaryOp::Negate, operand) => known_int(operand, checks)?.checked_neg(),
        HirExprKind::Binary(BinaryOp::Add, lhs, rhs) => {
            known_int(lhs, checks)?.checked_add(known_int(rhs, checks)?)
        }
        _ => None,
    }
}

pub(super) fn known_bool(expr: &HirExpr, checks: OverflowChecks) -> Option<bool> {
    match &expr.kind {
        HirExprKind::Bool(value) => Some(*value),
        HirExprKind::Int(value) if expr.ty == Type::Bool => Some(*value != 0),
        HirExprKind::Unary(UnaryOp::Not, operand) => Some(!known_bool(operand, checks)?),
        HirExprKind::Binary(BinaryOp::And, lhs, rhs) => {
            Some(known_bool(lhs, checks)? && known_bool(rhs, checks)?)
        }
        HirExprKind::Binary(BinaryOp::Or, lhs, rhs) => {
            Some(known_bool(lhs, checks)? || known_bool(rhs, checks)?)
        }
        HirExprKind::Binary(BinaryOp::Compare(cmp), lhs, rhs) => {
            let (lhs, rhs) = if lhs.ty == Type::Bool {
                (
                    i64::from(known_bool(lhs, checks)?),
                    i64::from(known_bool(rhs, checks)?),
                )
            } else {
                (known_int(lhs, checks)?, known_int(rhs, checks)?)
            };
            Some(match cmp {
                Comparison::Equal => lhs == rhs,
                Comparison::NotEqual => lhs != rhs,
                Comparison::Less => lhs < rhs,
                Comparison::LessEqual => lhs <= rhs,
                Comparison::Greater => lhs > rhs,
                Comparison::GreaterEqual => lhs >= rhs,
            })
        }
        _ => None,
    }
}
