//! Analyze a declared function and its default-argument wrappers.
use super::*;

impl World<'_> {
    pub(super) fn function(&self, function: &DeclaredFunction<'_>) -> Result<HirFunction, Diagnostic> {
        if let FunctionKind::ExplicitConstructor = function.kind {
            let Some(Type::Struct(owner)) = &function.ast.result else {
                unreachable!()
            };
            return constructors::declaration(
                self,
                owner,
                self.field_declarations(owner),
                &function.ast,
            );
        }
        let mut analyzer = Analyzer::new(self, function.module, function.result());
        analyzer.prepare_nested(
            &function.ast,
            matches!(function.kind, FunctionKind::Method(_)),
        )?;
        if function.yields {
            let Type::Stream(element) = function.result() else {
                unreachable!("stream function signature was checked in World::new");
            };
            analyzer.yield_type = Some(*element);
        }
        analyzer.applied = &function.applied;
        analyzer.type_arguments = function
            .ast
            .type_params
            .iter()
            .zip(&function.applied)
            .map(|(name, ty)| (name.text.clone(), ty.clone()))
            .collect();
        if let FunctionKind::Method(ty) = &function.kind {
            let name = Name {
                text: "self".into(),
                span: function.ast.name.span,
            };
            let id = analyzer.declare_local(&name, ty.clone(), true)?;
            analyzer.receiver = Some(id);
            if let Type::Struct(nominal) = ty {
                analyzer.member_owner = Some((nominal.module, nominal.item));
            }
        }
        for parameter in &function.ast.params {
            analyzer.declare_local(&parameter.name, parameter.ty.clone(), true)?;
        }
        if matches!(function.kind, FunctionKind::DirectFields) {
            let span = function.ast.name.span;
            let mut fields = Vec::with_capacity(function.ast.params.len());
            for (index, parameter) in function.ast.params.iter().enumerate() {
                generics::validate(&parameter.ty, parameter.name.span)?;
                fields.push(HirExpr {
                    span: parameter.name.span,
                    ty: parameter.ty.clone(),
                    kind: HirExprKind::Local(LocalId(index as u32)),
                });
            }
            let value = self.construct_record(fields, function.result(), span);
            return Ok(analyzer.function(
                vec![HirStmt::Return(Some(value))],
                function.ast.params.len(),
            ));
        }
        let statements = analyzer.statements(&function.ast.statements)?;
        if function.ast.result.is_some() && !function.yields && flow::can_fall_through(&statements)
        {
            return Err(Diagnostic::new(
                function.ast.name.span,
                "値を返さずに関数の末尾に到達する経路があります".into(),
            ));
        }
        Ok(analyzer.function(
            statements,
            function.ast.params.len()
                + usize::from(matches!(function.kind, FunctionKind::Method(_))),
        ))
    }

    fn construct_record(&self, fields: Vec<HirExpr>, result: Type, span: Span) -> HirExpr {
        let mut args = Vec::with_capacity(fields.len() * 2);
        for field in fields {
            args.push(collections::integer(
                self.collection_storage_kind(&field.ty).word(),
                span,
            ));
            args.push(field);
        }
        collections::builtin(Operation::StructLiteral, args, result, span)
    }

    pub(super) fn with_defaults(
        &self,
        function: &DeclaredFunction<'_>,
        arity: usize,
    ) -> Result<HirFunction, Diagnostic> {
        let mut analyzer = Analyzer::new(self, function.module, function.result());
        analyzer.applied = &function.applied;
        analyzer.type_arguments = function
            .ast
            .type_params
            .iter()
            .zip(&function.applied)
            .map(|(name, ty)| (name.text.clone(), ty.clone()))
            .collect();
        let mut statements = Vec::new();
        let mut args = Vec::new();
        if matches!(function.kind, FunctionKind::DirectFields) {
            if let Type::Struct(owner) = function.result() {
                analyzer.member_owner = Some((owner.module, owner.item));
            }
            analyzer.unavailable_fields = function
                .ast
                .params
                .iter()
                .map(|field| field.name.text.clone())
                .collect();
        }
        // An omitted-argument method wrapper receives the already pinned receiver
        // in slot zero. Keep its slot out of the lexical scope of defaults.
        let receiver_slots =
            if let FunctionKind::Method(ty) | FunctionKind::ContractDefault(ty) = &function.kind {
                let span = function.ast.name.span;
                let local = analyzer.allocate_local(ty, span)?;
                if matches!(function.kind, FunctionKind::ContractDefault(_)) {
                    analyzer.unavailable_fields.insert("self".into());
                } else if let Type::Struct(owner) = ty {
                    analyzer.member_owner = Some((owner.module, owner.item));
                }
                args.push(HirExpr {
                    span,
                    ty: ty.clone(),
                    kind: HirExprKind::Local(local),
                });
                1
            } else {
                0
            };
        // Reserve the ABI prefix for caller-supplied fields. Field names stay
        // unavailable in defaults until their own declaration has been reached.
        for p in function
            .ast
            .params
            .iter()
            .filter(|p| !p.private || p.default.is_none())
            .take(arity)
        {
            analyzer.declare_local(&p.name, p.ty.clone(), true)?;
        }
        let mut incoming = (receiver_slots..receiver_slots + arity as u32).map(LocalId);
        for parameter in &function.ast.params {
            let ty = parameter.ty.clone();
            let supplied = if !parameter.private || parameter.default.is_none() {
                incoming.next()
            } else {
                None
            };
            let local = if let Some(local) = supplied {
                local
            } else {
                let value = analyzer
                    .typed(parameter.default.as_ref().unwrap(), ty.clone())
                    .map_err(|error| {
                        if matches!(function.kind, FunctionKind::DirectFields) {
                            error.in_context(format!(
                                "フィールド `{}` の初期値",
                                parameter.name.text
                            ))
                        } else {
                            error
                        }
                    })?;
                let local = analyzer.declare_local(&parameter.name, ty.clone(), true)?;
                statements.push(HirStmt::Store {
                    local,
                    value,
                    initialize: true,
                });
                local
            };
            analyzer.unavailable_fields.remove(&parameter.name.text);
            args.push(HirExpr {
                span: parameter.name.span,
                ty,
                kind: HirExprKind::Local(local),
            });
        }
        let span = function.ast.name.span;
        let call = if matches!(function.kind, FunctionKind::DirectFields)
            && function.ast.params.iter().any(|p| p.private)
        {
            // Defaults have already produced all physical fields. Avoid a second
            // generated call frame just to allocate the record.
            self.construct_record(args, function.result(), span)
        } else if receiver_slots != 0 {
            HirExpr {
                span,
                ty: function.result(),
                kind: HirExprKind::Call {
                    callee: Callee::Method(function.id),
                    args,
                },
            }
        } else {
            direct_call(function.id, args, function.result(), span)
        };
        statements.push(if call.ty == Type::Void {
            HirStmt::Call(call)
        } else {
            HirStmt::Return(Some(call))
        });
        Ok(analyzer.function(statements, arity + receiver_slots as usize))
    }
}
