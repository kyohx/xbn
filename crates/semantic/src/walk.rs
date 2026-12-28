//! Shared traversal of statement bodies. Expressions are handled by each analysis.
use std::ops::ControlFlow;

use xb_syntax::Catch;

use super::{Stmt, StmtKind};

pub(super) trait Visit<'ast> {
    type Break;

    fn statement(&mut self, stmt: &'ast Stmt) -> ControlFlow<Self::Break> {
        statement(self, stmt)
    }
}

pub(super) fn statements<'ast, V: Visit<'ast> + ?Sized>(
    visitor: &mut V,
    body: &'ast [Stmt],
) -> ControlFlow<V::Break> {
    for stmt in body {
        visitor.statement(stmt)?;
    }
    ControlFlow::Continue(())
}

pub(super) fn statement<'ast, V: Visit<'ast> + ?Sized>(
    visitor: &mut V,
    stmt: &'ast Stmt,
) -> ControlFlow<V::Break> {
    match &stmt.kind {
        StmtKind::If {
            branches,
            else_body,
            ..
        } => {
            for branch in branches {
                statements(visitor, &branch.body)?;
            }
            statements(visitor, else_body)?;
        }
        StmtKind::While { body, .. }
        | StmtKind::For { body, .. }
        | StmtKind::ForIn { body, .. }
        | StmtKind::With { body, .. } => statements(visitor, body)?,
        StmtKind::Try {
            body,
            catches,
            finally,
        } => {
            statements(visitor, body)?;
            for catch in catches {
                statements(visitor, &catch.body)?;
            }
            if let Some(finally) = finally {
                statements(visitor, finally)?;
            }
        }
        StmtKind::Switch {
            cases, fallback, ..
        } => {
            for case in cases {
                statements(visitor, &case.body)?;
            }
            statements(visitor, fallback)?;
        }
        StmtKind::NestedFunction(_)
        | StmtKind::Declare(_)
        | StmtKind::Assign { .. }
        | StmtKind::Call(_)
        | StmtKind::Return(_)
        | StmtKind::Yield(_)
        | StmtKind::Throw(_)
        | StmtKind::Print(_)
        | StmtKind::Break
        | StmtKind::Continue => {}
    }
    ControlFlow::Continue(())
}

pub(super) trait VisitMut {
    type Error;

    fn statement(&mut self, stmt: &mut Stmt) -> Result<(), Self::Error> {
        statement_mut(self, stmt)
    }

    fn catch(&mut self, catch: &mut Catch) -> Result<(), Self::Error> {
        statements_mut(self, &mut catch.body)
    }
}

pub(super) fn statements_mut<V: VisitMut + ?Sized>(
    visitor: &mut V,
    body: &mut [Stmt],
) -> Result<(), V::Error> {
    for stmt in body {
        visitor.statement(stmt)?;
    }
    Ok(())
}

pub(super) fn statement_mut<V: VisitMut + ?Sized>(
    visitor: &mut V,
    stmt: &mut Stmt,
) -> Result<(), V::Error> {
    match &mut stmt.kind {
        StmtKind::If {
            branches,
            else_body,
            ..
        } => {
            for branch in branches {
                statements_mut(visitor, &mut branch.body)?;
            }
            statements_mut(visitor, else_body)?;
        }
        StmtKind::While { body, .. }
        | StmtKind::For { body, .. }
        | StmtKind::ForIn { body, .. }
        | StmtKind::With { body, .. } => statements_mut(visitor, body)?,
        StmtKind::Try {
            body,
            catches,
            finally,
        } => {
            statements_mut(visitor, body)?;
            for catch in catches {
                visitor.catch(catch)?;
            }
            if let Some(finally) = finally {
                statements_mut(visitor, finally)?;
            }
        }
        StmtKind::Switch {
            cases, fallback, ..
        } => {
            for case in cases {
                statements_mut(visitor, &mut case.body)?;
            }
            statements_mut(visitor, fallback)?;
        }
        StmtKind::NestedFunction(_)
        | StmtKind::Declare(_)
        | StmtKind::Assign { .. }
        | StmtKind::Call(_)
        | StmtKind::Return(_)
        | StmtKind::Yield(_)
        | StmtKind::Throw(_)
        | StmtKind::Print(_)
        | StmtKind::Break
        | StmtKind::Continue => {}
    }
    Ok(())
}
