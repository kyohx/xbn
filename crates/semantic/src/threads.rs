use super::*;
use xb_syntax::ThreadType as K;

pub(super) fn is_void_spelling(ty: &Type) -> bool {
    matches!(ty, Type::Named { module: None, name, arguments } if name.text == "void" && arguments.is_empty())
}

fn invalid(span: Span, text: &str) -> Diagnostic {
    Diagnostic::new(span, text.into())
}

impl Analyzer<'_, '_> {
    // A nominal layout may be recursive through owning references. Validate all
    // fields, including private ones, and visit each concrete layout only once.
    pub(super) fn transferable(
        &self,
        ty: &Type,
        endpoints: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.world.thread_transferable(ty, endpoints, span)
    }

    pub(super) fn thread_call(
        &self,
        name: &Name,
        actual: &CallArguments,
        explicit: Option<Vec<Type>>,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        let args = &actual.values;
        match name.text.as_str() {
            "count" if explicit.is_none() && args.is_empty() => Ok(collections::builtin(
                Operation::ThreadCount,
                vec![],
                Type::Int,
                span,
            )),
            "channel" => {
                let Some(types) = explicit else {
                    return Err(invalid(span, "thread.channel には要素の型引数が必要です"));
                };
                let [ty] = types.as_slice() else {
                    return Err(invalid(span, "thread.channel の型引数は1つです"));
                };
                let [capacity] = args.as_slice() else {
                    return Err(invalid(span, "thread.channel には容量が1つ必要です"));
                };
                argument_names::check(actual, &["capacity"], None)?;
                self.transferable(ty, false, span)?;
                let capacity = self.typed(capacity, Type::Int)?;
                Ok(collections::builtin(
                    Operation::ThreadChannel,
                    vec![capacity],
                    Type::Thread(K::Channel, Box::new(ty.clone())),
                    span,
                ))
            }
            "spawn" => {
                if self.world.exporting {
                    return Err(invalid(
                        span,
                        "XBN 製外部ライブラリ内では thread.spawn を使用できません",
                    ));
                }
                if explicit.is_some() || args.is_empty() || args.len() > 2 {
                    return Err(invalid(
                        span,
                        "thread.spawn には関数名と、必要なら引数を1つ指定します",
                    ));
                }
                argument_names::check(actual, &["function", "value"], None)?;
                let CallTarget::Named(named) = self.call_target(&args[0])? else {
                    return Err(invalid(
                        args[0].span,
                        "thread.spawn の開始先はトップレベルの名前付き関数です",
                    ));
                };
                if !matches!(named.dispatch(self, Check::Concrete), Dispatch::Function) {
                    return Err(invalid(
                        args[0].span,
                        "thread.spawn の開始先はトップレベルの名前付き関数です",
                    ));
                }
                let supplied = CallArguments {
                    values: args[1..].to_vec(),
                    names: vec![],
                };
                let call = self.call(&args[0], &supplied, span, None, true)?;
                let HirExprKind::Call {
                    callee: Callee::Direct(id),
                    args: values,
                } = call.kind
                else {
                    return Err(invalid(span, "thread.spawn の開始先を静的に解決できません"));
                };
                if call.ty != Type::Void {
                    self.transferable(&call.ty, false, span)?;
                }
                for value in &values {
                    self.transferable(&value.ty, true, span)?;
                }
                let result = Type::Thread(K::Thread, Box::new(call.ty.clone()));
                if id.0 == usize::MAX || self.world.abstract_bounds.borrow().is_some() {
                    // The concrete analysis rebuilds the call and its entry wrapper.
                    return Ok(collections::builtin(
                        Operation::ThreadSpawn,
                        vec![],
                        result,
                        span,
                    ));
                }
                self.world
                    .create_thread_spawn(id, values, call.ty, self.module, span)
            }
            _ => Err(invalid(
                name.span,
                "未知のスレッド関数、または引数の個数・型引数が不正です",
            )),
        }
    }

    pub(super) fn thread_method(
        &self,
        receiver: &HirExpr,
        name: &Name,
        actual: &CallArguments,
        span: Span,
    ) -> Result<Option<HirExpr>, Diagnostic> {
        let Type::Thread(kind, inner) = &receiver.ty else {
            return Ok(None);
        };
        let args = &actual.values;
        let (op, ty, names, arity, timeout) = match (kind, name.text.as_str()) {
            (K::Channel, "take_sender") => (
                Operation::ThreadTakeSender,
                Type::Thread(K::Sender, inner.clone()),
                &[][..],
                0,
                false,
            ),
            (K::Channel, "take_receiver") => (
                Operation::ThreadTakeReceiver,
                Type::Thread(K::Receiver, inner.clone()),
                &[][..],
                0,
                false,
            ),
            (K::Sender, "send") => (
                Operation::ThreadSend,
                Type::Void,
                &["value", "timeout"][..],
                1,
                true,
            ),
            (K::Receiver, "receive") => (
                Operation::ThreadReceive,
                *inner.clone(),
                &["timeout"][..],
                0,
                true,
            ),
            (K::Sender | K::Receiver, "close") => {
                (Operation::ThreadClose, Type::Void, &[][..], 0, false)
            }
            (K::Thread, "join") => (
                Operation::ThreadJoin,
                *inner.clone(),
                &["timeout"][..],
                0,
                true,
            ),
            (K::Thread, "state") => (
                Operation::ThreadState,
                standard::public_type(xb_abi::standard::PublicType::ThreadState),
                &[][..],
                0,
                false,
            ),
            _ => {
                return Err(invalid(
                    name.span,
                    "このスレッド型には指定したメソッドがありません",
                ));
            }
        };
        if args.len() < arity || args.len() > arity + usize::from(timeout) {
            return Err(invalid(span, "スレッドメソッドの引数の個数が不正です"));
        }
        argument_names::check(actual, names, None)?;
        let mut values = vec![receiver.clone()];
        if op == Operation::ThreadSend {
            self.transferable(inner, false, span)?;
            values.push(collections::integer(
                self.world.collection_storage_kind(inner).word(),
                span,
            ));
            values.push(self.typed(&args[0], *inner.clone())?);
        }
        if args.len() > arity {
            values.push(self.typed(&args[arity], Type::Float)?);
        }
        Ok(Some(collections::builtin(op, values, ty, span)))
    }
}

/// Analyze concrete HIR after all wrappers and specializations have been built.
/// Traversal includes compiler-generated direct calls, methods, default wrappers,
/// cleanup and both branches of every conditional. Unknown indirect calls fail closed.
pub(super) fn validate_workers(
    functions: &[HirFunction],
    linkage: &LibraryLinkage,
    plan: &LibraryPlan,
) -> Result<(), ProjectDiagnostic> {
    struct Calls {
        edges: Vec<FunctionId>,
        roots: Vec<FunctionId>,
        errors: Vec<(Span, &'static str)>,
    }
    impl Calls {
        fn expr(&mut self, x: &HirExpr) {
            match &x.kind {
                HirExprKind::Global(_) => self
                    .errors
                    .push((x.span, "ワーカーは変更可能なモジュール変数を参照できません")),
                HirExprKind::Unary(_, a) => self.expr(a),
                HirExprKind::Binary(_, a, b) => {
                    self.expr(a);
                    self.expr(b)
                }
                HirExprKind::Call { callee, args } => {
                    match callee {
                        Callee::Direct(id) | Callee::Method(id) => self.edges.push(*id),
                        Callee::Builtin(Operation::ThreadSpawn) => {
                            self.errors
                                .push((x.span, "ワーカーから thread.spawn は呼べません"));
                            if let Some(HirExpr {
                                kind: HirExprKind::Function(id),
                                ..
                            }) = args.first()
                            {
                                self.roots.push(*id)
                            }
                        }
                        Callee::Builtin(op) if !worker_operation(*op) => self
                            .errors
                            .push((x.span, "ワーカーから使用できない標準 API です")),
                        Callee::Indirect(target) => {
                            if let HirExprKind::Function(id) = target.kind {
                                self.edges.push(id)
                            } else {
                                self.errors.push((
                                    x.span,
                                    "ワーカーの関数値の呼び出し先を静的に確認できません",
                                ))
                            }
                            self.expr(target);
                        }
                        Callee::Assert(Assertion::Throws(_)) => {
                            if let Some(HirExpr {
                                kind: HirExprKind::Function(id),
                                ..
                            }) = args.first()
                            {
                                self.edges.push(*id)
                            } else {
                                self.errors.push((
                                    x.span,
                                    "ワーカーの assert_throws の呼び出し先を静的に確認できません",
                                ))
                            }
                        }
                        Callee::Builtin(_)
                        | Callee::Assert(Assertion::Condition | Assertion::Equal { .. }) => {}
                    }
                    for a in args {
                        self.expr(a)
                    }
                }
                HirExprKind::Int(_)
                | HirExprKind::Bool(_)
                | HirExprKind::Data(_)
                | HirExprKind::Local(_)
                | HirExprKind::Function(_) => {}
            }
        }
        fn body(&mut self, body: &[HirStmt]) {
            for s in body {
                match s {
                    HirStmt::Block(st) => self.body(st),
                    HirStmt::Pin { value, .. }
                    | HirStmt::Store { value, .. }
                    | HirStmt::Print(value)
                    | HirStmt::Call(value)
                    | HirStmt::Yield(value)
                    | HirStmt::Throw(value) => self.expr(value),
                    HirStmt::StoreGlobal { value, .. } => {
                        self.errors
                            .push((value.span, "ワーカーはモジュール変数を更新できません"));
                        self.expr(value)
                    }
                    HirStmt::SetField { target, value, .. } => {
                        self.expr(target);
                        self.expr(value)
                    }
                    HirStmt::SetIndex {
                        target,
                        indices,
                        value,
                        ..
                    } => {
                        self.expr(target);
                        for x in indices {
                            self.expr(x)
                        }
                        self.expr(value)
                    }
                    HirStmt::ForIn { iterable, body, .. } => {
                        self.expr(iterable);
                        self.body(body)
                    }
                    HirStmt::Return(x) => {
                        if let Some(x) = x {
                            self.expr(x)
                        }
                    }
                    HirStmt::Try {
                        body,
                        catches,
                        finally,
                    } => {
                        self.body(body);
                        for c in catches {
                            self.body(&c.body)
                        }
                        if let Some(f) = finally {
                            self.body(f)
                        }
                    }
                    HirStmt::If {
                        branches,
                        else_body,
                    } => {
                        for br in branches {
                            self.expr(&br.condition);
                            self.body(&br.body)
                        }
                        self.body(else_body)
                    }
                    HirStmt::While { condition, body } => {
                        self.expr(condition);
                        self.body(body)
                    }
                    HirStmt::For {
                        start,
                        end,
                        step,
                        body,
                        ..
                    } => {
                        self.expr(start);
                        self.expr(end);
                        self.expr(step);
                        self.body(body)
                    }
                    HirStmt::Switch {
                        target,
                        cases,
                        fallback,
                    } => {
                        self.expr(target);
                        for c in cases {
                            self.body(&c.body)
                        }
                        self.body(fallback)
                    }
                    HirStmt::Break | HirStmt::Continue => {}
                }
            }
        }
    }
    let infos: Vec<_> = functions
        .iter()
        .map(|f| {
            let mut c = Calls {
                edges: vec![],
                roots: vec![],
                errors: vec![],
            };
            c.body(&f.statements);
            c
        })
        .collect();
    let mut work: Vec<_> = infos.iter().flat_map(|c| c.roots.iter().copied()).collect();
    if work.is_empty() {
        return Ok(());
    }
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = work.pop() {
        if !visited.insert(id.0) {
            continue;
        }
        let f = &functions[id.0];
        let err = |span, message| ProjectDiagnostic {
            module: f.module,
            diagnostic: Diagnostic::new(span, message),
        };
        if let Some(symbol) = linkage.imports.get(&id.0) {
            if !plan.thread_safe_symbols.contains(symbol) {
                return Err(err(
                    Span { start: 0, end: 0 },
                    "ワーカーから安全性が確認されていない外部 API を呼び出せません".into(),
                ));
            }
            continue;
        }
        let c = &infos[id.0];
        if let Some((span, msg)) = c.errors.first() {
            return Err(err(*span, (*msg).into()));
        }
        work.extend(c.edges.iter().copied());
    }
    Ok(())
}

pub(super) fn worker_operation(op: Operation) -> bool {
    if let Some(allowed) = xb_abi::standard::thread_allowed_operation(op) {
        return allowed;
    }
    use Operation::*;
    match op {
        ArrayLiteral
        | ArrayFill
        | Get
        | CheckIndex
        | Set
        | Append
        | Remove
        | Len
        | Dimension
        | Snapshot
        | TextLiteral
        | BytesLiteral
        | Concat
        | TextEqual
        | TextNotEqual
        | TextLen
        | CharAt
        | Substr
        | Encode
        | Decode
        | Slice
        | ByteCast
        | PrintValues
        | DictLiteral
        | SetLiteral
        | Contains
        | DictRemove
        | Keys
        | Values
        | SetAdd
        | Union
        | Intersection
        | StructLiteral
        | CopyStruct
        | GetField
        | BorrowField
        | SetField
        | BorrowElement
        | OptionalSome
        | OptionalValue
        | OptionalEqual
        | OptionalNotEqual
        | DictGet
        | ExceptionNew
        | SystemOs
        | SystemMonotonic
        | SystemRun
        | EnvGet
        | EnvSet
        | EnvUnset
        | EnvArgs
        | PathJoin
        | PathBasename
        | PathDirname
        | PathExtension
        | PathIsAbsolute
        | FilesReadText
        | FilesWriteText
        | FilesReadBytes
        | FilesWriteBytes
        | FilesOpen
        | FilesClose
        | FilesRead
        | FilesWrite
        | FilesExists
        | FilesIsDir
        | FilesListDir
        | FilesCreateDir
        | TcpConnect
        | TcpShare
        | TcpSharedRead
        | TcpSharedWrite
        | TcpSharedClose
        | TcpSharedIsClosed
        | TcpRead
        | TcpWrite
        | TcpClose
        | TcpListen
        | TcpAccept
        | TcpAcceptTimeout
        | TcpLocalPort
        | UdpBind
        | UdpLocalPort
        | UdpSend
        | UdpRecv
        | UdpClose
        | IntToFloat
        | Numeric
        | FloatNegate
        | BitNot
        | IntCast
        | FloatCast
        | BoolCast
        | StrCast
        | MathFloor
        | MathCeil
        | MathRound
        | MathAbsInt
        | MathAbsFloat
        | MathSqrt
        | MathSin
        | MathCos
        | MathTan
        | RandomSeed
        | RandomInt
        | RandomFloat
        | RegexIsMatch
        | RegexFind
        | JsonParse
        | JsonStringify
        | JsonNull
        | JsonBool
        | JsonInt
        | JsonFloat
        | JsonString
        | JsonArray
        | JsonObject
        | JsonAsInt
        | JsonAsFloat
        | JsonAsString
        | JsonAsBool
        | JsonGetIndex
        | JsonGetKey
        | JsonSetIndex
        | JsonSetKey
        | JsonAppend
        | DateToday
        | DateNow
        | DateConstruct
        | TimeConstruct
        | DateTimeLocal
        | DateTimeUtc
        | DateFormat
        | DateFormatUtc
        | DurationDays
        | DurationHours
        | DurationSeconds
        | DurationTotal
        | DateAddDuration
        | DateSubtractDuration
        | DateDifference
        | DurationAdd
        | DurationSubtract
        | HttpOptions
        | HttpGet
        | HttpDelete
        | HttpPost
        | HttpPut
        | HttpPatch
        | Format
        | AssertFailure
        | AssertEqualFailure
        | AssertThrowsFailure
        | StreamBegin
        | StreamNext
        | StreamClose
        | IsClosed
        | Copy
        | BytesGet
        | BytesSet
        | ArrayGet
        | ArrayCheckIndex
        | ArraySet
        | RegexCompile
        | ArrayUpdate
        | StreamPoll
        | DateFromInstant
        | DateTimeInZone
        | DateFormatInZone
        | JsonKindOf
        | JsonArrayLen
        | JsonFieldOrNull
        | DateParseRfc3339
        | DateFormatRfc3339
        | GcCollect
        | GcPending
        | TextSplit
        | TextJoin
        | TextTrim
        | TextReplace
        | TextFind
        | TextStartsWith
        | TextEndsWith
        | TextUpper
        | TextLower
        | FilesReadLine
        | FilesLines
        | FilesSize
        | FilesCopy
        | FilesRename
        | FilesRemove
        | ArraySortWord
        | ArraySortFloat
        | ArraySortText
        | ArrayReverse
        | ArrayContainsWord
        | ArrayContainsFloat
        | ArrayContainsWordAsFloat
        | ArrayContainsText
        | ArrayContainsOptional
        | ArrayContainsOptionalFloat
        | MathLog
        | MathLog10
        | MathExp
        | MathPow
        | MathAtan2
        | MathMinInt
        | MathMinFloat
        | MathMaxInt
        | MathMaxFloat
        | MathClampInt
        | MathClampFloat
        | RegexFindAll
        | RegexReplace
        | RegexSplit
        | SystemSleep
        | Base64Encode
        | Base64Decode
        | UrlParse
        | UrlEscape
        | UrlUnescape
        | ThreadComplete
        | ThreadJoin
        | ThreadChannel
        | ThreadTakeSender
        | ThreadTakeReceiver
        | ThreadSend
        | ThreadReceive
        | ThreadClose
        | ThreadCount
        | ThreadState
        | Input
        | ReadLine => true,
        SystemExit | ThreadSpawn => false,
    }
}
