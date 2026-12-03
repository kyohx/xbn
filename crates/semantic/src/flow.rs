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

pub(super) fn can_fall_through(body: &[HirStmt]) -> bool {
    sequence(body).falls_through
}

fn sequence(body: &[HirStmt]) -> Flow {
    let mut flow = Flow {
        falls_through: true,
        breaks: false,
        continues: false,
    };
    for statement in body {
        if !flow.falls_through {
            break;
        }
        let next = statement_flow(statement);
        flow.falls_through = next.falls_through;
        flow.breaks |= next.breaks;
        flow.continues |= next.continues;
    }
    flow
}

fn statement_flow(statement: &HirStmt) -> Flow {
    let ordinary = || Flow {
        falls_through: true,
        breaks: false,
        continues: false,
    };
    match statement {
        HirStmt::Block(body) => sequence(body),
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
            let flow = catches.iter().fold(sequence(body), |flow, catch| {
                merge(flow, sequence(&catch.body))
            });
            if finally
                .as_ref()
                .is_some_and(|body| !sequence(body).falls_through)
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
        } => branches
            .iter()
            .rev()
            .fold(sequence(else_body), |tail, branch| {
                match known_bool(&branch.condition) {
                    Some(true) => sequence(&branch.body),
                    Some(false) => tail,
                    None => merge(sequence(&branch.body), tail),
                }
            }),
        HirStmt::While { condition, body } => Flow {
            falls_through: known_bool(condition) != Some(true) || sequence(body).breaks,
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
            if let (Some(start), Some(end), Some(step)) =
                (known_int(start), known_int(end), known_int(step))
            {
                if step == 0 {
                    return Flow::default();
                }
                if (step > 0 && start <= end) || (step < 0 && start >= end) {
                    let inner = sequence(body);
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
                known_int(target).map(ConstantValue::Word)
            };
            if let Some(value) = value {
                return sequence(
                    cases
                        .iter()
                        .find(|case| case.candidates.contains(&value))
                        .map_or(fallback.as_slice(), |case| case.body.as_slice()),
                );
            }
            let mut seen = HashSet::new();
            cases.iter().fold(sequence(fallback), |flow, case| {
                let mut can_match = false;
                for value in &case.candidates {
                    can_match |= seen.insert(value);
                }
                if can_match {
                    merge(flow, sequence(&case.body))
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

pub(super) fn known_int(expr: &HirExpr) -> Option<i64> {
    if !matches!(expr.ty, Type::Int | Type::Byte | Type::Enum(_)) {
        return None;
    }
    match &expr.kind {
        HirExprKind::Int(value) => Some(*value),
        HirExprKind::Unary(UnaryOp::Negate, operand) => known_int(operand)?.checked_neg(),
        HirExprKind::Binary(BinaryOp::Add, lhs, rhs) => {
            known_int(lhs)?.checked_add(known_int(rhs)?)
        }
        _ => None,
    }
}

pub(super) fn known_bool(expr: &HirExpr) -> Option<bool> {
    match &expr.kind {
        HirExprKind::Bool(value) => Some(*value),
        HirExprKind::Int(value) if expr.ty == Type::Bool => Some(*value != 0),
        HirExprKind::Unary(UnaryOp::Not, operand) => Some(!known_bool(operand)?),
        HirExprKind::Binary(BinaryOp::And, lhs, rhs) => Some(known_bool(lhs)? && known_bool(rhs)?),
        HirExprKind::Binary(BinaryOp::Or, lhs, rhs) => Some(known_bool(lhs)? || known_bool(rhs)?),
        HirExprKind::Binary(BinaryOp::Compare(cmp), lhs, rhs) => {
            let (lhs, rhs) = if lhs.ty == Type::Bool {
                (i64::from(known_bool(lhs)?), i64::from(known_bool(rhs)?))
            } else {
                (known_int(lhs)?, known_int(rhs)?)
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
