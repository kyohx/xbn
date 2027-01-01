//! Methods live in the nominal type's namespace. Only the implicit receiver is borrowed.
use super::*;

impl<'w, 's> Analyzer<'w, 's> {
    pub(super) fn check_member_access(
        &self,
        owner: &xb_syntax::Nominal,
        name: &Name,
        private: bool,
    ) -> Result<(), Diagnostic> {
        if private && self.member_owner != Some((owner.module, owner.item)) {
            return Err(Diagnostic::new(
                name.span,
                format!(
                    "非公開メンバー `{}` を使えるのは構造体 `{}` のメンバー内だけです",
                    name.text, owner.name
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn lookup_methods<'m>(
        &'m self,
        owner: &xb_syntax::Nominal,
        name: &Name,
    ) -> Result<
        Option<impl Iterator<Item = &'m project::DeclaredFunction<'s>> + Clone + use<'m, 's, 'w>>,
        Diagnostic,
    > {
        let Some(all) = self.world.methods(self.module, owner, name)? else {
            return Ok(None);
        };
        let inside = self.member_owner == Some((owner.module, owner.item));
        let visible = all.filter(move |m| inside || !m.ast.private);
        if visible.clone().next().is_none() {
            self.check_member_access(owner, name, true)?;
        }
        Ok(Some(visible))
    }

    /// A specialized call retains the contract chosen when the generic body
    /// was checked. Concrete calls at other source sites use the struct's own
    /// method names, overloads and defaults, even for the exact same type.
    pub(super) fn receiver_contract(
        &self,
        receiver: &Type,
        name: &Name,
    ) -> Result<Option<types::Contract>, Diagnostic> {
        if let Type::Param(index) = receiver {
            return self
                .world
                .abstract_bounds
                .borrow()
                .as_ref()
                .and_then(|bounds| bounds.get(*index))
                .cloned()
                .flatten()
                .map(Some)
                .ok_or_else(|| {
                    Diagnostic::new(
                        name.span,
                        format!(
                            "型パラメータのメソッド `{}` にはインターフェース制約が必要です",
                            name.text
                        ),
                    )
                });
        }
        if self.applied.is_empty() {
            return Ok(None);
        }
        Ok(self
            .world
            .contract_sites
            .borrow()
            .get(&(self.module.0, name.span.start))
            .map(|(contract, _)| contract.substituted(self.applied)))
    }

    pub(super) fn is_self_name(&self, name: &Name) -> bool {
        self.receiver.is_some() && name.text == "self"
    }

    pub(super) fn receiver_value(&self, source: &Expr) -> Result<HirExpr, Diagnostic> {
        if let ExprKind::Name(name) = &source.kind
            && self.is_self_name(name)
        {
            let binding = self.resolve(name)?.expect("declared implicit receiver");
            return Ok(self.resolved_value(binding, source.span, None));
        }
        self.expression(source, false, None)
    }

    pub(super) fn prepare_method_receiver(
        &self,
        source: &Expr,
        receiver: &mut HirExpr,
        method: &str,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.initializing_receiver
            && let ExprKind::Name(n) = &source.kind
            && self.is_self_name(n)
        {
            return Err(Diagnostic::new(
                span,
                format!(
                    "初期化中の `self` でメソッド `{}` は呼び出せません",
                    method
                ),
            ));
        }
        // A shared structure or opaque native reference is already a shared handle. An ordinary
        // field, index or Optional read retains it. No record borrowing or
        // copying is necessary, including for a temporary receiver.
        if matches!(
            receiver.ty,
            Type::NativeReference(_) | Type::SharedStruct(_)
        ) {
            return Ok(());
        }
        // A narrowed Optional contains a *copy* of its payload on ordinary reads.
        // Do not silently mutate that copy as though it were a stored receiver.
        let mut base = source;
        let mut projection = &*receiver;
        while let ExprKind::Member { target, .. } = &base.kind {
            if let HirExprKind::Call {
                callee: Callee::Builtin(Operation::GetField),
                args,
            } = &projection.kind
            {
                projection = &args[0];
                if matches!(projection.ty, Type::SharedStruct(_)) {
                    // An Optional shared handle still aliases its object. A nested
                    // record field is a place inside that object.
                    return Self::borrow_record(source, receiver, false);
                }
            }
            base = target;
        }
        if let ExprKind::Name(n) = &base.kind
            && matches!(
                self.resolve(n)?,
                Some(Binding {
                    ty: Type::Optional(_),
                    ..
                })
            )
        {
            return Err(Diagnostic::new(base.span, "Optional 型の変数から取り出した構造体は、別の変数に代入してからメソッドを呼び出してください".into()));
        }
        Self::borrow_record(source, receiver, false)
    }

    pub(super) fn method_call<'m, 'a: 'm>(
        &self,
        source: &Expr,
        mut receiver: HirExpr,
        name: &Name,
        methods: impl Iterator<Item = &'m project::DeclaredFunction<'a>> + Clone,
        contract: Option<types::Contract>,
        actual: &CallArguments,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        self.prepare_method_receiver(source, &mut receiver, &name.text, name.span)?;
        let owner = receiver.ty.member_nominal();
        debug_assert!(
            owner.is_some() || matches!(receiver.ty, Type::Param(_)) && contract.is_some()
        );
        // Substitute the contract's type arguments, never the implementer's.
        let type_args = if let Some(bound) = &contract {
            bound.arguments.as_slice()
        } else {
            owner.expect("concrete method").arguments.as_slice()
        };
        let n = actual.values.len();
        // Once checked against an abstract contract, the same source call uses
        // the selected signature even if a concrete type enables more overloads.
        let selected = contract.as_ref().and_then(|_| {
            self.world
                .contract_sites
                .borrow()
                .get(&(self.module.0, name.span.start))
                .map(|(_, id)| *id)
        });
        let methods = methods.filter(|method| selected.is_none_or(|id| id == method.id));
        let mut candidates = methods
            .clone()
            .filter(|m| (m.required..=m.ast.params.len()).contains(&n));
        let Some(first) = candidates.next() else {
            return Err(argument_count(
                span,
                &name.text,
                n,
                methods.map(|m| (m.required, m.ast.params.len())),
            ));
        };
        let names = |method: &project::DeclaredFunction<'_>| {
            let params = &method.ast.params;
            argument_names::check_positions(
                actual,
                argument_names::Position::Argument,
                params.len(),
                |i| params.get(i).map(|p| p.name.text.as_str()),
            )
        };
        if !actual.names.is_empty() && candidates.clone().next().is_none() {
            names(first)?;
        }
        let mut member_calls = if candidates.clone().next().is_some()
            && actual.values.iter().any(overload::member_call_argument)
        {
            vec![None; n]
        } else {
            Vec::new()
        };
        let resolved = overload::resolve(
            std::iter::once(first).chain(candidates),
            |method| {
                let params = &method.ast.params;
                Ok(overload::Match {
                    candidate: method,
                    arity: params.len(),
                    arguments: self
                        .check_overload_arguments(
                            &actual.values,
                            params
                                .iter()
                                .map(|p| generics::substitute(&p.ty, type_args)),
                            &mut member_calls,
                            overload::member_call_argument,
                        )
                        .map_err(|e| e.in_context(format!("メソッド `{}`", name.text)))?,
                })
            },
            || {
                Diagnostic::new(
                    span,
                    format!(
                        "メソッド `{}` の引数の型に一致する定義がありません",
                        name.text
                    ),
                )
            },
            name.span,
        )?;
        let method = resolved.candidate;
        names(method)?;
        let arguments = resolved.arguments;
        let result = generics::substitute(&method.result(), type_args);
        generics::validate(&result, span)?;
        let id = if let Some(contract) = contract {
            let id = self
                .world
                .contract_method_id(method, &contract, owner, n, span)?;
            if owner.is_none() {
                self.world
                    .contract_sites
                    .borrow_mut()
                    .insert((self.module.0, name.span.start), (contract, method.id));
            }
            id
        } else {
            self.world
                .member_call_id(method, owner.expect("concrete method"), n, span)?
        };
        let mut args = vec![receiver];
        args.extend(arguments.values);
        Ok(HirExpr {
            span,
            ty: result,
            kind: HirExprKind::Call {
                callee: Callee::Method(id),
                args,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejected(source: &str, expected: &str) {
        let error = xb_syntax::parse(source)
            .and_then(|p| analyze(&p))
            .unwrap_err();
        assert!(error.message.contains(expected), "{source}: {error:?}");
        assert!(error.span.start < error.span.end);
    }

    #[test]
    fn method_declarations_and_receiver_borrows_are_checked() {
        let src =
            |method: &str| format!("struct S\nx: int\n{method}\nendstruct\nfunc main()\nendfunc");
        for (member, expected) in [
            ("func x()\nendfunc", "重複"),
            ("func m(x: int)\nendfunc\nfunc m(y: int)\nendfunc", "重複"),
            ("func m(self: int)\nendfunc", "再宣言"),
            (
                "func m()\nif true then\nlet self = 1\nendif\nendfunc",
                "再宣言",
            ),
            ("func m()\nself = S(1)\nendfunc", "全体"),
            ("func m() -> S\nreturn self\nendfunc", "持ち出せません"),
            ("func m() -> stream[int]\nyield self.x\nendfunc", "yield"),
            ("pub func m()\nendfunc", "pub"),
            ("pub x2: int", "pub"),
            ("static func m()\nendfunc", "static"),
            ("func m[T](a: T)\nendfunc", "型パラメータ"),
            ("func m(a: int = 1, b: int)\nendfunc", "末尾"),
            ("func m()\nendfunc\ny: int", "フィールドは"),
        ] {
            rejected(&src(member), expected);
        }
    }

    #[test]
    fn method_calls_reject_unsupported_forms_and_keep_function_field_calls() {
        let src = |body: &str| {
            format!(
                "struct S\nx: int\nfunc m(n: int)\nendfunc\nendstruct\nlet g = S(0)\nfunc main()\nlet s = S(1)\n{body}\nendfunc"
            )
        };
        for (stmt, expected) in [
            ("let fnref = s.m", "関数値"),
            ("s.m(true)", "メソッド"),
            ("s.m(wrong=1)", "引数名"),
            ("s.m()", "引数"),
            ("for item in [s]\nitem = s\nnext", "読み取り専用"),
            (
                "let opt: S? = s\nif opt != null then\nopt.m(0)\nendif",
                "別の変数",
            ),
        ] {
            rejected(&src(stmt), expected);
        }
        let callable = "struct Holder\nf: func(int) -> int\nendstruct\nfunc inc(n: int) -> int\nreturn n+1\nendfunc\nfunc main()\nlet item = Holder(inc)\nprint(item.f(2))\nendfunc";
        analyze(&xb_syntax::parse(callable).unwrap()).unwrap();
    }

    #[test]
    fn properties_require_a_unique_name_no_parameters_and_a_value_on_normal_exit() {
        for (member, expected) in [
            (
                "property func p(n: int) -> int\nreturn n\nendfunc",
                "明示引数",
            ),
            ("property func p()\nendfunc", "戻り値の型"),
            (
                "property func p() -> int\nif self.n == 1 then\nreturn 1\nendif\nendfunc",
                "末尾",
            ),
            ("property func p() -> int\nreturn\nendfunc", "戻り値"),
            ("property func n() -> int\nreturn 1\nendfunc", "重複"),
            (
                "property func p() -> int\nreturn 1\nendfunc\nfunc p()\nendfunc",
                "重複",
            ),
        ] {
            rejected(
                &format!("struct S\nn: int\n{member}\nendstruct\nfunc main()\nendfunc"),
                expected,
            );
        }
        let src = |stmt: &str| {
            format!(
                "struct S\nn: int\nproperty func copy() -> S\nreturn S(self.n)\nendfunc\nendstruct\nfunc main()\nlet s = S(9)\n{stmt}\nendfunc"
            )
        };
        for (stmt, expected) in [
            ("s.copy = s", "プロパティ"),
            ("s.copy += s", "プロパティ"),
            ("s.copy.n = 4", "プロパティ"),
            ("s.copy(4)", "引数"),
            ("s.n", "呼び出し文"),
        ] {
            rejected(&src(stmt), expected);
        }
    }

    #[test]
    fn overloads_check_types_before_names_and_respect_the_receiver_scope() {
        let make = |decl: &str, call: &str| {
            format!(
                "struct S\nx: int\n{decl}\nendstruct\nfunc main()\nlet s = S(0)\n{call}\nendfunc"
            )
        };
        let f = |params: &str| format!("func f({params})\nendfunc");
        let pair = |a: &str, b: &str| format!("{}\n{}", f(a), f(b));
        for (declarations, stmt, expected) in [
            (
                pair("i: int, amount: float", "n: float, value: int"),
                "s.f(i=1, amount=2)",
                "曖昧",
            ),
            (pair("i: int", "n: float"), "s.f(n=1)", "引数名"),
            (pair("i: int", "n: int = 0"), "", "重複"),
            (
                format!("{}\nfunc f(i: int) -> int\nreturn 1\nendfunc", f("j: int")),
                "",
                "重複",
            ),
            (
                format!(
                    "{}\nproperty func f() -> int\nreturn 1\nendfunc",
                    f("n: int")
                ),
                "",
                "重複",
            ),
            (f("a: int = b, b: int = 1"), "", "b"),
            (f("v: int = self.x"), "", "self"),
            (
                format!("private {}\n{}", f("i: int"), f("w: str")),
                "s.f(1)",
                "メソッド",
            ),
        ] {
            rejected(&make(&declarations, stmt), expected);
        }
        let code = "struct G[T]\nx: T\nfunc f(i: T)\nendfunc\nfunc f(j: int)\nendfunc\nendstruct\nalias GI = G[int]\nfunc main()\nlet g = GI(0)\ng.f(i=1)\nendfunc";
        rejected(code, "曖昧");
        let code = "struct S\nx: int\ninit()\nself.fill()\nendinit\nfunc fill(n: int = 1)\nself.x = n\nendfunc\nendstruct\nfunc main()\nendfunc";
        rejected(code, "初期化中");
    }

    #[test]
    fn accessor_calls_discard_aliased_array_bounds_but_fields_and_enum_members_do_not() {
        let header = "struct Box\nitems: int[]\nproperty func grow() -> int\nappend(self.items, 8)\nreturn 1\nendfunc\nendstruct\nstruct Plain\ngrow: int\nendstruct\nenum E\ngrow\nendenum\nfunc main()\nlet box = Box([0])\nlet plain = Plain(1)\nlet items = [7]\nbox.items = items\n";
        for getter in ["box.grow", "box.grow()"] {
            for body in [
                format!("let n = 2 * {getter}\nprint(items[1])"),
                format!("print({getter}, items[1])"),
                // A later call discards the statement-level fact, just as an explicit call did.
                format!("print(items[1], {getter})"),
                format!("let b = false and ({getter} == 1)\nprint(items[1])"),
            ] {
                let source = format!("{header}{body}\nendfunc");
                analyze(&xb_syntax::parse(&source).unwrap()).unwrap();
            }
            for body in [
                format!("print({getter}, items[-1])"),
                format!("print({getter}, [7][1])"),
            ] {
                rejected(&format!("{header}{body}\nendfunc"), "添字が範囲外");
            }
        }
        for member in ["plain.grow", "E.grow"] {
            rejected(
                &format!("{header}let n = {member}\nprint(items[1])\nendfunc"),
                "添字が範囲外",
            );
        }
    }

    #[test]
    fn nonpublic_nominal_types_do_not_export_methods_via_inference() {
        let lib = xb_syntax::parse("struct Hidden\nx: int\nfunc read() -> int\nreturn self.x\nendfunc\nendstruct\npub func expose() -> Hidden\nreturn Hidden(1)\nendfunc").unwrap();
        let main = xb_syntax::parse(
            "import .lib\nfunc main()\nlet x = lib.expose()\nprint(x.read())\nendfunc",
        )
        .unwrap();
        let modules = [
            Module {
                selected_imports: Vec::new(),
                program: &main,
                imports: HashMap::from([("lib".into(), ModuleId(1))]),
            },
            Module {
                selected_imports: Vec::new(),
                program: &lib,
                imports: HashMap::new(),
            },
        ];
        let err = analyze_project(&modules, &[ModuleId(1), ModuleId(0)]).unwrap_err();
        assert!(err.diagnostic.message.contains("非公開"), "{err:?}");
    }
}
