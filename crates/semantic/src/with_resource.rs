//! Lower a context to ordinary statically dispatched methods and existing finally edges.
use super::*;

impl Analyzer<'_, '_> {
    pub(super) fn with_resource(
        &mut self,
        name: &Name,
        resource: &Expr,
        body: &[Stmt],
    ) -> Result<HirStmt, Diagnostic> {
        let span = resource.span;
        let mut receiver = self.receiver_value(resource)?;
        // Native enter is the identity and binding a handle cannot fail. Keep the
        // original single-owner path; never close a second, independently opened handle.
        if let Some(close) = closeable::close_op(&receiver.ty) {
            let (binding, body) = self.with_body(name, &receiver.ty, body)?;
            let exit = collections::builtin(
                close,
                vec![local(binding, &receiver.ty, name.span)],
                Type::Void,
                name.span,
            );
            return Ok(HirStmt::Block(vec![
                HirStmt::Store {
                    local: binding,
                    value: receiver,
                    initialize: true,
                },
                guarded(body, exit),
            ]));
        }

        if self
            .world
            .native_only_with
            .borrow()
            .contains(&(self.module.0, span.start))
        {
            return Err(Diagnostic::new(
                span,
                "`with` で標準ハンドル以外を使うには、型引数に組み込みの ContextManager[T] 制約が必要です".into(),
            ));
        }
        let bounds = self.world.abstract_bounds.borrow();
        let contract = self
            .world
            .contracts
            .context_manager(&receiver.ty, bounds.as_deref().unwrap_or(&[]))
            .ok_or_else(|| {
                Diagnostic::new(
                    span,
                    format!(
                        "`with` には組み込みの `ContextManager[T]` を実装した値が必要です。式の型は `{}` です",
                        receiver.ty
                    ),
                )
            })?;
        drop(bounds);
        self.prepare_method_receiver(resource, &mut receiver, "enter", span)?;
        let result = &contract.arguments[0];
        let manager = self.allocate_local(&receiver.ty, span)?;
        let saved = local(manager, &receiver.ty, span);
        let enter = self.context_call(&contract, &saved, "enter", result.clone())?;
        let exit = self.context_call(&contract, &saved, "exit", Type::Void)?;
        let (binding, mut body) = self.with_body(name, result, body)?;
        let mut statements = vec![HirStmt::Pin {
            local: manager,
            value: receiver,
        }];
        // Only a value-record binding can require a fallible copy. Its source must
        // be rooted on the unguarded side of enter, and copied on the guarded side.
        if result.storage_kind() == xb_abi::storage::StorageKind::Record {
            let raw = self.allocate_local(result, span)?;
            statements.push(HirStmt::Pin {
                local: raw,
                value: enter,
            });
            body.insert(
                0,
                HirStmt::Store {
                    local: binding,
                    value: local(raw, result, span),
                    initialize: true,
                },
            );
        } else {
            statements.push(HirStmt::Pin {
                local: binding,
                value: enter,
            });
        }
        statements.push(guarded(body, exit));
        Ok(HirStmt::Block(statements))
    }

    fn with_body(
        &mut self,
        name: &Name,
        ty: &Type,
        body: &[Stmt],
    ) -> Result<(LocalId, Vec<HirStmt>), Diagnostic> {
        self.scopes.push(HashMap::new());
        let checked = self
            .declare_local(name, ty.clone(), false)
            .and_then(|id| Ok((id, self.statements(body)?)));
        self.scopes.pop();
        checked
    }

    fn context_call(
        &self,
        contract: &types::Contract,
        receiver: &HirExpr,
        method: &str,
        result: Type,
    ) -> Result<HirExpr, Diagnostic> {
        let span = receiver.span;
        let name = Name {
            text: method.into(),
            span,
        };
        let sig = self
            .world
            .contract_methods(contract.decl, &name)
            .and_then(|mut methods| methods.next())
            .expect("registered context method");
        let owner = if let Type::Struct(n) | Type::NativeReference(n) = &receiver.ty {
            Some(n)
        } else {
            None
        };
        let id = self
            .world
            .contract_method_id(sig, contract, owner, 0, span)?;
        Ok(HirExpr {
            span,
            ty: result,
            kind: HirExprKind::Call {
                callee: Callee::Method(id),
                args: vec![receiver.clone()],
            },
        })
    }
}

fn local(id: LocalId, ty: &Type, span: Span) -> HirExpr {
    HirExpr {
        span,
        ty: ty.clone(),
        kind: HirExprKind::Local(id),
    }
}

fn guarded(body: Vec<HirStmt>, exit: HirExpr) -> HirStmt {
    HirStmt::Try {
        body,
        catches: vec![],
        finally: Some(vec![HirStmt::Call(exit)]),
    }
}
