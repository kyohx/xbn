use super::*;
use xb_syntax::ThreadType as K;

impl World<'_> {
    pub(crate) fn thread_transferable(
        &self,
        ty: &Type,
        endpoints: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn check(
            world: &World<'_>,
            ty: &Type,
            endpoints: bool,
            visited: &mut HashSet<(Type, bool)>,
            budget: &mut usize,
        ) -> bool {
            use xb_abi::standard::PublicType as P;
            match ty {
                Type::Int
                | Type::Float
                | Type::Bool
                | Type::Byte
                | Type::String
                | Type::Bytes
                | Type::Enum(_)
                | Type::Exception(_)
                | Type::Param(_) => true,
                Type::Array(t, _) | Type::Set(t) | Type::Optional(t) | Type::SharedStruct(t) => {
                    check(world, t, endpoints, visited, budget)
                }
                Type::Dict(k, v) => {
                    check(world, k, endpoints, visited, budget)
                        && check(world, v, endpoints, visited, budget)
                }
                Type::Struct(id) => {
                    if !visited.insert((ty.clone(), endpoints)) {
                        return true;
                    }
                    if *budget == 0 {
                        return false;
                    }
                    *budget -= 1;
                    world.field_declarations(id).iter().all(|f| {
                        check(
                            world,
                            &generics::substitute(&f.ty, &id.arguments),
                            endpoints,
                            visited,
                            budget,
                        )
                    })
                }
                Type::Thread(K::Sender | K::Receiver, t) if endpoints => {
                    check(world, t, false, visited, budget)
                }
                Type::Standard(P::TcpStream | P::TcpListener | P::UdpSocket) => endpoints,
                Type::Standard(p) => matches!(
                    p,
                    P::ProcessResult
                        | P::Datagram
                        | P::Json
                        | P::Date
                        | P::Time
                        | P::DateTime
                        | P::Zone
                        | P::Duration
                        | P::Options
                        | P::Response
                        | P::Regex
                        | P::Url
                        | P::ThreadState
                ),
                _ => false,
            }
        }
        if check(self, ty, endpoints, &mut HashSet::new(), &mut 1024) {
            Ok(())
        } else {
            Err(Diagnostic::new(
                span,
                format!("型 `{ty}` はスレッド間で受け渡せません"),
            ))
        }
    }

    pub(crate) fn create_thread_spawn(
        &self,
        id: FunctionId,
        values: Vec<HirExpr>,
        result: Type,
        module: ModuleId,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        // Resolve the selected ordinary definition, not the omitted-argument
        // wrapper (which must run on the spawning thread).
        let reject = || {
            Diagnostic::new(
                span,
                "thread.spawn は0または1引数のトップレベル関数だけを開始できます".into(),
            )
        };
        let mut found = None;
        for f in &self.functions {
            if f.ast.type_params.is_empty()
                && (f.id == id || f.wrapper_arities().any(|arity| f.call_id(arity) == id))
            {
                if !matches!(f.kind, FunctionKind::Ordinary) || f.ast.params.len() > 1 {
                    return Err(reject());
                }
                found = Some((
                    f.id,
                    f.module,
                    f.ast.params.clone(),
                    f.ast.type_params.clone(),
                    f.applied.clone(),
                ));
                break;
            }
        }
        if found.is_none() {
            for f in &self.instances.borrow().items {
                if f.id == id
                    || (f.required..f.ast.params.len())
                        .any(|n| FunctionId(f.id.0 + 1 + n - f.required) == id)
                {
                    if !matches!(f.kind, FunctionKind::Ordinary) || f.ast.params.len() > 1 {
                        return Err(reject());
                    }
                    found = Some((
                        f.id,
                        f.module,
                        f.ast.params.clone(),
                        f.ast.type_params.clone(),
                        f.args.clone(),
                    ));
                    break;
                }
            }
        }
        let (target, owner, params, type_params, applied) = found.ok_or_else(reject)?;
        let arg_ty = params.first().map_or(Type::Int, |p| p.ty.clone());
        if !params.is_empty() {
            self.thread_transferable(&arg_ty, true, span)?;
        }
        // A recursive default may itself start this function. Reserve parent
        // helpers by concrete target and source site before lowering their body.
        let default_key = (target.0, module.0, span.start);
        if values.is_empty() && !params.is_empty() {
            if let Some(helper) = self
                .instances
                .borrow()
                .thread_default_ids
                .get(&default_key)
                .copied()
            {
                return Ok(direct_call(
                    helper,
                    vec![],
                    Type::Thread(K::Thread, Box::new(result)),
                    span,
                ));
            }
        }
        let wrapper = FunctionId(self.instances.borrow().next);
        self.instances.borrow_mut().next += 1;
        self.instances.borrow_mut().uses_threads = true;
        let arg = HirExpr {
            span,
            ty: arg_ty.clone(),
            kind: HirExprKind::Local(LocalId(0)),
        };
        let call = direct_call(
            target,
            if params.is_empty() { vec![] } else { vec![arg] },
            result.clone(),
            span,
        );
        let complete = |value: HirExpr| {
            collections::builtin(
                Operation::ThreadComplete,
                vec![
                    collections::integer(self.collection_storage_kind(&value.ty).word(), span),
                    value,
                ],
                Type::Void,
                span,
            )
        };
        let statements = if result == Type::Void {
            vec![
                HirStmt::Call(call),
                HirStmt::Call(complete(collections::integer(0, span))),
            ]
        } else {
            vec![HirStmt::Call(complete(call))]
        };
        let worker = HirFunction {
            constructor: None,
            share_signal_cleanup: false,
            statements,
            local_count: 1,
            parameter_count: 1,
            managed_parameters: if arg_ty.is_managed() {
                vec![LocalId(0)]
            } else {
                vec![]
            },
            returns_value: false,
            stream_kind: None,
            module,
        };
        self.instances.borrow_mut().nested.insert(wrapper.0, worker);
        let wrapper_ref = HirExpr {
            span,
            ty: Type::Function(vec![arg_ty.clone()], None),
            kind: HirExprKind::Function(wrapper),
        };
        let make = |arg: HirExpr, op_span: Span| {
            collections::builtin(
                Operation::ThreadSpawn,
                vec![
                    HirExpr {
                        span: op_span,
                        ..wrapper_ref.clone()
                    },
                    collections::integer(self.collection_storage_kind(&arg_ty).word(), op_span),
                    arg,
                ],
                Type::Thread(K::Thread, Box::new(result.clone())),
                op_span,
            )
        };
        if let Some(value) = values.into_iter().next() {
            return Ok(make(value, span));
        }
        if params.is_empty() {
            return Ok(make(collections::integer(0, span), span));
        }
        // Defer default analysis until the ordinary pending-instance loop.
        // Reentrant references see the reserved helper instead of recursing in
        // the compiler. Its body executes on the caller, not on the worker.
        let default = params[0].default.as_ref().ok_or_else(reject)?.clone();
        let helper = FunctionId(self.instances.borrow().next);
        let mut instances = self.instances.borrow_mut();
        instances.next += 1;
        instances.thread_default_ids.insert(default_key, helper);
        instances.thread_defaults.insert(
            helper.0,
            generics::ThreadDefault {
                module: owner,
                result: Type::Thread(K::Thread, Box::new(result.clone())),
                argument: arg_ty,
                default,
                type_params,
                applied,
                wrapper: wrapper_ref,
            },
        );
        Ok(direct_call(
            helper,
            vec![],
            Type::Thread(K::Thread, Box::new(result)),
            span,
        ))
    }

    pub(super) fn lower_thread_default(
        &self,
        pending: generics::ThreadDefault,
    ) -> Result<HirFunction, Diagnostic> {
        let mut analyzer = Analyzer::new(self, pending.module, pending.result.clone());
        analyzer.applied = &pending.applied;
        analyzer.type_arguments = pending
            .type_params
            .iter()
            .zip(&pending.applied)
            .map(|(n, t)| (n.text.clone(), t.clone()))
            .collect();
        let value = analyzer.typed(&pending.default, pending.argument.clone())?;
        let span = value.span;
        let spawn = collections::builtin(
            Operation::ThreadSpawn,
            vec![
                HirExpr {
                    span,
                    ..pending.wrapper
                },
                collections::integer(self.collection_storage_kind(&pending.argument).word(), span),
                value,
            ],
            pending.result,
            span,
        );
        Ok(analyzer.function(vec![HirStmt::Return(Some(spawn))], 0))
    }
}
