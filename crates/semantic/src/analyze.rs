//! Program and statement analysis from the syntax tree to HIR.

use super::*;

pub fn analyze(program: &Program) -> Result<HirProgram, Diagnostic> {
    analyze_project(
        &[Module {
            selected_imports: Vec::new(),
            program,
            imports: HashMap::new(),
        }],
        &[ModuleId(0)],
    )
    .map_err(|error| error.diagnostic)
}

impl<'world, 'source> Analyzer<'world, 'source> {
    pub(super) fn new(world: &'world World<'source>, module: ModuleId, result: Type) -> Self {
        Self {
            world,
            nested: None,
            module,
            result,
            receiver: None,
            initializing_receiver: false,
            member_owner: None,
            yield_type: None,
            stream_frame_may_cycle: Default::default(),
            scopes: vec![HashMap::new()],
            local_count: 0,
            managed_locals: Vec::new(),
            known_shapes: HashMap::new(),
            shape_check: Default::default(),
            loop_depth: 0,
            facts: Default::default(),
            loop_exits: Vec::new(),
            finally_loops: Vec::new(),
            type_arguments: HashMap::new(),
            applied: &[],
            unavailable_fields: std::collections::HashSet::new(),
        }
    }

    pub(super) fn function(self, statements: Vec<HirStmt>, parameter_count: usize) -> HirFunction {
        HirFunction {
            constructor: None,
            share_signal_cleanup: false,
            statements,
            local_count: self.local_count,
            parameter_count,
            managed_parameters: self
                .managed_locals
                .into_iter()
                .take_while(|id| (id.0 as usize) < parameter_count)
                .collect(),
            returns_value: self.result != Type::Void && self.yield_type.is_none(),
            stream_kind: self.yield_type.map(|ty| {
                StreamStorage::new(ty.storage_kind(), self.stream_frame_may_cycle.get())
            }),
            module: self.module,
        }
    }

    pub(super) fn statements(&mut self, body: &[Stmt]) -> Result<Vec<HirStmt>, Diagnostic> {
        let mut statements = Vec::with_capacity(body.len());
        for stmt in body {
            use collections::ShapeCheck;
            let initial = match stmt.kind {
                StmtKind::Declare(_)
                | StmtKind::Assign { .. }
                | StmtKind::Print(_)
                | StmtKind::Return(_) => ShapeCheck::Track,
                _ => {
                    self.known_shapes.clear();
                    ShapeCheck::Discard
                }
            };
            let enclosing = self.shape_check.replace(initial);
            let item = self.statement(stmt)?;
            match self.shape_check.replace(enclosing) {
                ShapeCheck::Track => {}
                ShapeCheck::OutOfBounds(span) => return Err(collections::out_of_bounds(span)),
                ShapeCheck::Discard => self.known_shapes.clear(),
            }
            if let Some(HirStmt::Store { local, value, .. }) = &item {
                if let Some(shape) = self.known_shape(value) {
                    self.known_shapes.insert(*local, shape);
                } else {
                    self.known_shapes.remove(local);
                }
            }
            statements.extend(item);
        }
        Ok(statements)
    }

    pub(super) fn block(&mut self, body: &[Stmt]) -> Result<Vec<HirStmt>, Diagnostic> {
        self.scopes.push(HashMap::new());
        let result = self.statements(body);
        self.scopes.pop();
        result
    }

    fn statement(&mut self, stmt: &Stmt) -> Result<Option<HirStmt>, Diagnostic> {
        let statement = match &stmt.kind {
            StmtKind::NestedFunction(f) => {
                self.declare_nested(f)?;
                return Ok(None);
            }
            StmtKind::Declare(declaration) => {
                let value = self.initializer(declaration)?;
                if declaration.constant {
                    let constant = evaluate_constant(&value)?;
                    self.declare(
                        &declaration.name,
                        Binding {
                            ty: value.ty,
                            value: BindingValue::Constant(constant),
                        },
                    )?;
                    return Ok(None);
                }
                let local = self.declare_local(&declaration.name, value.ty.clone(), true)?;
                if matches!(
                    value.kind,
                    HirExprKind::Call {
                        callee: Callee::Builtin(Operation::OptionalSome),
                        ..
                    }
                ) {
                    self.facts.get_mut().insert(local);
                }
                HirStmt::Store {
                    local,
                    value,
                    initialize: true,
                }
            }
            StmtKind::Assign {
                target,
                value,
                operator,
            } => {
                if let ExprKind::Index {
                    target, indices, ..
                } = &target.kind
                {
                    let (target, indices, ty) = self.index(target, indices)?;
                    let compound = compound_operator(*operator, &ty, stmt.span)?;
                    if target.ty == Type::Standard(xb_abi::standard::PublicType::Json) {
                        let mut args = indices;
                        let op = if args[0].ty == Type::Int {
                            Operation::JsonSetIndex
                        } else {
                            Operation::JsonSetKey
                        };
                        args.insert(0, target);
                        args.push(self.typed(value, ty)?);
                        return Ok(Some(HirStmt::Call(collections::builtin(
                            op,
                            args,
                            Type::Void,
                            stmt.span,
                        ))));
                    }
                    let value = if target.ty == Type::Bytes {
                        self.byte_value(value)?
                    } else {
                        self.typed(value, ty)?
                    };
                    return Ok(Some(HirStmt::SetIndex {
                        target,
                        indices,
                        value,
                        operator: compound,
                    }));
                }
                if let ExprKind::Member { target, name } = &target.kind {
                    let (target, field, ty) = self.writable_field(target, name)?;
                    let compound = compound_operator(*operator, &ty, stmt.span)?;
                    let value = self.typed(value, ty)?;
                    return Ok(Some(HirStmt::SetField {
                        target,
                        field,
                        value,
                        operator: compound,
                    }));
                }
                let ExprKind::Name(name) = &target.kind else {
                    return Err(Diagnostic::new(target.span, "代入先が不正です".into()));
                };
                if self.is_self_name(name) {
                    return Err(Diagnostic::new(
                        name.span,
                        "`self` 全体には代入できません。フィールドに代入してください".into(),
                    ));
                }
                let binding = self.resolve(name)?.ok_or_else(|| unknown(name))?;
                if matches!(
                    binding.value,
                    BindingValue::Constant(_)
                        | BindingValue::Local {
                            writable: false,
                            ..
                        }
                ) {
                    return Err(Diagnostic::new(
                        name.span,
                        format!("読み取り専用の名前には代入できません: {}", name.text),
                    ));
                }
                let mut value = self
                    .typed(value, binding.ty.clone())
                    .map_err(|error| error.in_context(format!("変数 `{}` への代入", name.text)))?;
                if let Some(operator) = *operator {
                    compound_operator(Some(operator), &binding.ty, stmt.span)?;
                    let lhs = HirExpr {
                        span: name.span,
                        kind: binding.expression(),
                        ty: binding.ty,
                    };
                    value = binary(operator, lhs, value, stmt.span)?;
                }
                if let BindingValue::Local { id, .. } = binding.value {
                    self.facts.get_mut().remove(&id);
                }
                match binding.value {
                    BindingValue::Local {
                        id: local,
                        writable: true,
                    } => HirStmt::Store {
                        local,
                        value,
                        initialize: false,
                    },
                    BindingValue::Global(global) => HirStmt::StoreGlobal {
                        global,
                        value,
                        initialize: false,
                    },
                    _ => unreachable!(),
                }
            }
            StmtKind::Call(expr) => {
                let value = self.expression(expr, false, None)?;
                if matches!(expr.kind, ExprKind::Member { .. })
                    && !matches!(
                        value.kind,
                        HirExprKind::Call {
                            callee: Callee::Method(_),
                            ..
                        }
                    )
                {
                    return Err(Diagnostic::new(
                        expr.span,
                        "代入または呼び出し文が必要です".into(),
                    ));
                }
                HirStmt::Call(value)
            }
            StmtKind::Throw(expr) => {
                let value = self.expression(expr, false, None)?;
                if !matches!(value.ty, Type::Exception(_)) {
                    return Err(Diagnostic::new(
                        expr.span,
                        "`throw` には例外値が必要です".into(),
                    ));
                }
                HirStmt::Throw(value)
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                self.invalidate_writes(body);
                for catch in catches {
                    self.invalidate_writes(&catch.body);
                }
                if let Some(finally) = finally {
                    self.invalidate_writes(finally);
                }
                let facts = self.facts.borrow().clone();
                let body = self.block(body)?;
                let mut seen = Vec::new();
                let mut hir_catches = Vec::new();
                for catch in catches {
                    let kind = match catch.ty.as_ref() {
                        None => ExceptionKind::Error,
                        Some(Type::Exception(kind)) => *kind,
                        _ => {
                            return Err(Diagnostic::new(
                                catch.name.span,
                                "`catch` には標準例外型が必要です".into(),
                            ));
                        }
                    };
                    if seen.contains(&kind) || seen.contains(&ExceptionKind::Error) {
                        return Err(Diagnostic::new(
                            catch.name.span,
                            "重複する catch、またはすべてを捕捉する catch の後に節があります"
                                .into(),
                        ));
                    }
                    seen.push(kind);
                    self.facts.replace(facts.clone());
                    self.scopes.push(HashMap::new());
                    let local = self.declare_local(&catch.name, Type::Exception(kind), true)?;
                    let body = self.statements(&catch.body)?;
                    self.scopes.pop();
                    hir_catches.push(HirCatch { kind, local, body });
                }
                self.facts.replace(facts.clone());
                let finally = if let Some(body) = finally {
                    self.finally_loops.push(self.loop_depth);
                    let body = self.block(body)?;
                    self.finally_loops.pop();
                    Some(body)
                } else {
                    None
                };
                self.facts.replace(facts);
                HirStmt::Try {
                    body,
                    catches: hir_catches,
                    finally,
                }
            }
            StmtKind::With {
                name,
                resource,
                body,
            } => self.with_resource(name, resource, body)?,
            StmtKind::Yield(value) => {
                if !self.finally_loops.is_empty() {
                    return Err(Diagnostic::new(
                        stmt.span,
                        "`finally` の中で `yield` は使えません".into(),
                    ));
                }
                let ty = self.yield_type.clone().expect("function contains yield");
                HirStmt::Yield(self.typed(value, ty)?)
            }
            StmtKind::Return(value) => {
                if self.initializing_receiver && value.is_some() {
                    return Err(Diagnostic::new(
                        stmt.span,
                        "コンストラクターの `return` には値を指定できません".into(),
                    ));
                }
                if !self.finally_loops.is_empty() {
                    return Err(Diagnostic::new(
                        stmt.span,
                        "`finally` の中で `return` は使えません".into(),
                    ));
                }
                if self.yield_type.is_some() {
                    if value.is_some() {
                        return Err(Diagnostic::new(
                            stmt.span,
                            "`yield` を含む関数では値を付けて `return` できません".into(),
                        ));
                    }
                    return Ok(Some(HirStmt::Return(None)));
                }
                let value = match (value, &self.result) {
                    (None, Type::Void) => None,
                    (Some(value), ty) if *ty != Type::Void => Some(
                        self.typed(value, ty.clone())
                            .map_err(|error| error.in_context("戻り値"))?,
                    ),
                    _ => {
                        return Err(Diagnostic::new(
                            stmt.span,
                            "`return` の値が関数の戻り値宣言と一致しません".into(),
                        ));
                    }
                };
                HirStmt::Return(value)
            }
            StmtKind::Print(args) => {
                argument_names::check(args, &[], Some("value"))?;
                self.print(&args.values, stmt.span)?
            }
            StmtKind::If {
                branches,
                else_body,
            } => self.if_statement(branches, else_body)?,
            StmtKind::While { condition, body } => {
                self.invalidate_writes(body);
                let test = self.typed(condition, Type::Bool)?;
                let (yes, no) = self.condition_facts(condition)?;
                self.facts.replace(yes);
                self.loop_exits.push(Vec::new());
                self.loop_depth += 1;
                let body = self.block(body)?;
                self.loop_depth -= 1;
                let mut exits = self.loop_exits.pop().unwrap();
                if !matches!(test.kind, HirExprKind::Bool(true)) {
                    exits.push(no);
                }
                let facts = exits
                    .into_iter()
                    .reduce(|a, b| optional::intersect(a, &b))
                    .unwrap_or_default();
                self.facts.replace(facts);
                HirStmt::While {
                    condition: test,
                    body,
                }
            }
            StmtKind::For {
                name,
                start,
                end,
                step,
                body,
            } => {
                let start = self.typed(start, Type::Int)?;
                let end = self.typed(end, Type::Int)?;
                let step = step
                    .as_ref()
                    .map(|step| self.typed(step, Type::Int))
                    .transpose()?
                    .unwrap_or(HirExpr {
                        span: stmt.span,
                        ty: Type::Int,
                        kind: HirExprKind::Int(1),
                    });
                self.scopes.push(HashMap::new());
                let local = self.declare_local(name, Type::Int, false)?;
                self.invalidate_writes(body);
                let facts = self.facts.borrow().clone();
                self.loop_exits.push(Vec::new());
                self.loop_depth += 1;
                let body = self.statements(body)?;
                self.loop_depth -= 1;
                self.loop_exits.pop();
                self.facts.replace(facts);
                self.scopes.pop();
                HirStmt::For {
                    local,
                    start,
                    end,
                    step,
                    body,
                }
            }
            StmtKind::ForIn {
                name,
                iterable,
                body,
            } => {
                let iterable = self.expression(iterable, false, None)?;
                let element_type = match &iterable.ty {
                    Type::Array(element, _) | Type::Set(element) | Type::Stream(element) => {
                        element.as_ref().clone()
                    }
                    Type::Bytes => Type::Byte,
                    _ => {
                        return Err(Diagnostic::new(
                            iterable.span,
                            "反復可能な値が必要です".into(),
                        ));
                    }
                };
                self.scopes.push(HashMap::new());
                let local = self.declare_local(name, element_type.clone(), false)?;
                self.invalidate_writes(body);
                let facts = self.facts.borrow().clone();
                self.loop_exits.push(Vec::new());
                self.loop_depth += 1;
                let body = self.statements(body)?;
                self.loop_depth -= 1;
                self.loop_exits.pop();
                self.facts.replace(facts);
                self.scopes.pop();
                if matches!(iterable.ty, Type::Stream(_)) {
                    self.stream_loop(local, element_type, iterable, body)?
                } else {
                    HirStmt::ForIn {
                        local,
                        element_type,
                        iterable,
                        body,
                    }
                }
            }
            StmtKind::Break | StmtKind::Continue => {
                let is_break = matches!(stmt.kind, StmtKind::Break);
                let keyword = if is_break { "break" } else { "continue" };
                if self.loop_depth == 0 {
                    return Err(Diagnostic::new(
                        stmt.span,
                        format!("`{keyword}` はループ内でのみ使えます"),
                    ));
                }
                if self
                    .finally_loops
                    .last()
                    .is_some_and(|&depth| self.loop_depth <= depth)
                {
                    return Err(Diagnostic::new(
                        stmt.span,
                        format!("`finally` の外へ `{keyword}` できません"),
                    ));
                }
                if is_break {
                    self.loop_exits
                        .last_mut()
                        .unwrap()
                        .push(self.facts.borrow().clone());
                    HirStmt::Break
                } else {
                    HirStmt::Continue
                }
            }
            StmtKind::Switch {
                target,
                cases,
                fallback,
            } => {
                let target = self.expression(target, false, None)?;
                if !matches!(
                    target.ty,
                    Type::Int
                        | Type::Byte
                        | Type::Enum(_)
                        | Type::String
                        | Type::Bool
                        | Type::Float
                ) {
                    return Err(Diagnostic::new(
                        target.span,
                        "`switch` に対応する型が必要です".into(),
                    ));
                }
                for case in cases {
                    self.invalidate_writes(&case.body);
                }
                self.invalidate_writes(fallback);
                let facts = self.facts.borrow().clone();
                let mut resolved = Vec::with_capacity(cases.len());
                for case in cases {
                    let mut candidates = Vec::with_capacity(case.candidates.len());
                    for candidate in &case.candidates {
                        let expr = self.expression(candidate, true, None)?;
                        let mut expr = expr;
                        promote(&mut expr, &target.ty);
                        require_type(&expr, &target.ty)?;
                        candidates.push(evaluate_constant(&expr)?);
                    }
                    resolved.push(HirCase {
                        candidates,
                        body: self.block(&case.body)?,
                    });
                    self.facts.replace(facts.clone());
                }
                let fallback = self.block(fallback)?;
                self.facts.replace(facts);
                HirStmt::Switch {
                    target,
                    cases: resolved,
                    fallback,
                }
            }
        };
        Ok(Some(statement))
    }

    fn stream_loop(
        &mut self,
        local: LocalId,
        element_type: Type,
        iterable: HirExpr,
        body: Vec<HirStmt>,
    ) -> Result<HirStmt, Diagnostic> {
        let span = iterable.span;
        let stream = self.allocate_local(&iterable.ty, span)?;
        let stream_ref = || HirExpr {
            span,
            ty: iterable.ty.clone(),
            kind: HirExprKind::Local(stream),
        };
        let begin =
            collections::builtin(Operation::StreamBegin, vec![stream_ref()], Type::Void, span);
        let close =
            collections::builtin(Operation::StreamClose, vec![stream_ref()], Type::Void, span);
        let iterate = HirStmt::ForIn {
            local,
            element_type,
            iterable: stream_ref(),
            body,
        };
        Ok(HirStmt::Block(vec![
            HirStmt::Store {
                local: stream,
                value: iterable,
                initialize: true,
            },
            HirStmt::Call(begin),
            HirStmt::Try {
                body: vec![iterate],
                catches: Vec::new(),
                finally: Some(vec![HirStmt::Call(close)]),
            },
        ]))
    }
}
