//! Contracts are declaration-time evidence. Only a concrete method (or its
//! ordinary default-argument wrapper) can reach executable HIR.
use super::*;

impl<'a> World<'a> {
    pub(crate) fn contract_named(
        &self,
        caller: ModuleId,
        qualifier: Option<&Name>,
        name: &Name,
    ) -> bool {
        let ns = &self.modules[caller.0];
        match qualifier {
            None => {
                self.selected_module(caller, name)
                    .and_then(|id| self.modules.get(id.0))
                    .and_then(|ns| ns.contracts.get(name.text.as_str()))
                    .copied()
                    .unwrap_or(false)
                    || ns.contracts.contains_key(name.text.as_str())
                    || (matches!(name.text.as_str(), closeable::NAME | context_manager::NAME)
                        && !ns.types.contains_key(name.text.as_str())
                        && !ns.symbols.contains_key(name.text.as_str()))
            }
            Some(q) => ns
                .imports
                .get(&q.text)
                .and_then(|id| self.modules.get(id.0))
                .and_then(|ns| ns.contracts.get(name.text.as_str()))
                .copied()
                .unwrap_or(false),
        }
    }

    pub(crate) fn contract_methods<'m>(
        &'m self,
        contract: types::DeclId,
        name: &Name,
    ) -> Option<impl Iterator<Item = &'m DeclaredFunction<'a>> + Clone + use<'m, 'a>> {
        self.contract_groups
            .get(&contract)?
            .get(name.text.as_str())
            .map(|indices| indices.iter().map(|&i| &self.signatures[i]))
    }

    pub(crate) fn check_function_args(
        &self,
        f: &DeclaredFunction<'_>,
        args: &[Type],
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.contracts.bounds.is_empty()
            && let Some(&owner) = self
                .template_owners
                .get(&(f.module.0, f.ast.name.span.start))
        {
            self.contracts.check_arguments(
                owner,
                args,
                self.abstract_bounds.borrow().as_deref().unwrap_or(&[]),
                span,
            )?;
        }
        Ok(())
    }

    pub(crate) fn contract_method_id(
        &self,
        method: &DeclaredFunction<'_>,
        contract: &types::Contract,
        owner: Option<&Nominal>,
        arity: usize,
        span: Span,
    ) -> Result<FunctionId, Diagnostic> {
        if self.abstract_bounds.borrow().is_some() {
            return Ok(FunctionId(usize::MAX));
        }
        let owner = owner
            .ok_or_else(|| Diagnostic::new(span, "契約メソッドの具体型を決定できません".into()))?;
        let key = (owner.module, owner.item);
        let (_, ordinal) = self.signature_keys[method.id.0];
        let index = self
            .contracts
            .method_impl(key, contract, ordinal)
            .ok_or_else(|| {
                Diagnostic::new(
                    span,
                    format!("構造体 `{}` は要求された契約を実装していません", owner.name),
                )
            })?;
        let target = self.functions[self.structs[&key].first_method + index].id;
        if arity == method.ast.params.len() {
            return Ok(target);
        }
        let mut slots = self.instances.borrow_mut();
        if let Some(w) = slots.contract_wrappers.iter().find(|w| {
            w.signature == method.id.0
                && w.target == target
                && w.arity == arity
                && w.arguments == contract.arguments
        }) {
            return Ok(w.id);
        }
        let id = FunctionId(slots.next);
        slots.next += 1;
        slots.contract_wrappers.push(generics::ContractWrapper {
            id,
            target,
            signature: method.id.0,
            arguments: contract.arguments.clone(),
            owner: Type::Struct(owner.clone()),
            arity,
        });
        Ok(id)
    }

    /// Render nominal arguments in the caller's import namespace. Formatting
    /// is diagnostic-only: normalized declaration IDs still decide equality.
    pub(crate) fn describe_candidate(
        &self,
        caller: ModuleId,
        contract: &types::Contract,
    ) -> String {
        fn qualify(world: &World<'_>, caller: ModuleId, ty: &Type) -> Type {
            let mut copy = type_walk::map_children(ty, |t| {
                Ok::<_, std::convert::Infallible>(qualify(world, caller, t))
            })
            .unwrap();
            if let Type::Struct(n) | Type::Enum(n) | Type::NativeReference(n) = &mut copy
                && n.module != caller.0
            {
                let qualifier = world.modules[caller.0]
                    .imports
                    .iter()
                    .filter(|(_, id)| id.0 == n.module)
                    .map(|(alias, _)| alias)
                    .min();
                n.name = match qualifier {
                    Some(alias) => format!("{alias}.{}", n.name),
                    None => format!("module#{}.{}", n.module, n.name),
                };
            }
            copy
        }
        self.contracts.describe(&types::Contract {
            decl: contract.decl,
            arguments: contract
                .arguments
                .iter()
                .map(|t| qualify(self, caller, t))
                .collect(),
        })
    }

    pub(super) fn lower_contract_wrapper(
        &self,
        w: &generics::ContractWrapper,
    ) -> (ModuleId, Result<HirFunction, Diagnostic>) {
        let sig = &self.signatures[w.signature];
        let ast = if w.arguments.is_empty() {
            Cow::Borrowed(sig.ast.as_ref())
        } else {
            let mut ast = sig.ast.as_ref().clone();
            for param in &mut ast.params {
                param.ty = generics::substitute(&param.ty, &w.arguments);
            }
            ast.result = ast
                .result
                .as_ref()
                .map(|ty| generics::substitute(ty, &w.arguments));
            Cow::Owned(ast)
        };
        let wrapper = DeclaredFunction {
            ast,
            id: w.target,
            required: sig.required,
            module: sig.module,
            first_default: 0,
            applied: w.arguments.clone(),
            yields: false,
            kind: FunctionKind::ContractDefault(w.owner.clone()),
        };
        (sig.module, self.with_defaults(&wrapper, w.arity))
    }

    pub(super) fn validate_contracts(&self) -> Result<(), ProjectDiagnostic> {
        if self.signatures.is_empty()
            && self.contracts.bounds.is_empty()
            && !self.functions.iter().any(|f| {
                !f.ast.type_params.is_empty() && context_manager::contains_with(&f.ast.statements)
            })
        {
            return Ok(());
        }
        // Discard validation-only HIR and codec requests. Overload choices at
        // contract call sites are reused on specialization; no runtime trait object.
        let saved = std::mem::take(&mut *self.instances.borrow_mut());
        self.abstract_bounds.replace(Some(Vec::new()));
        let result = self.check_contract_templates();
        self.abstract_bounds.replace(None);
        self.instances.replace(saved);
        result
    }

    fn check_signature_defaults(&self) -> Result<(), ProjectDiagnostic> {
        // Validate generic defaults after substitution, even when a caller
        // explicitly supplies all arguments or never invokes the method.
        // A concrete bound with no implementing struct is still a use.
        let mut seen = HashSet::new();
        let mut specializations: HashMap<_, Vec<&[Type]>> = HashMap::new();
        if self
            .signatures
            .iter()
            .any(|s| !s.ast.type_params.is_empty() && s.required < s.ast.params.len())
        {
            let mut owners: Vec<_> = self
                .contracts
                .implements
                .keys()
                .chain(self.contracts.bounds.keys())
                .collect();
            owners.sort_unstable();
            owners.dedup();
            for owner in owners {
                for bound in self
                    .contracts
                    .implements
                    .get(owner)
                    .into_iter()
                    .flatten()
                    .chain(
                        self.contracts
                            .bounds
                            .get(owner)
                            .into_iter()
                            .flatten()
                            .flatten(),
                    )
                {
                    if !bound.arguments.is_empty()
                        && !bound.arguments.iter().any(generics::has_param)
                        && seen.insert(bound)
                    {
                        specializations
                            .entry(bound.decl)
                            .or_default()
                            .push(&bound.arguments);
                    }
                }
            }
        }
        for sig in &self.signatures {
            let report = |diagnostic| ProjectDiagnostic {
                module: sig.module,
                diagnostic,
            };
            let mut names = HashSet::new();
            for p in &sig.ast.params {
                if p.name.text == "self" || !names.insert(&p.name.text) {
                    return Err(report(Diagnostic::new(
                        p.name.span,
                        format!("契約の仮引数名 `{}` は使えません", p.name.text),
                    )));
                }
            }
            if sig.required == sig.ast.params.len() {
                continue;
            }
            let check = |arguments: &[Type]| -> Result<(), Diagnostic> {
                let mut analyzer = Analyzer::new(self, sig.module, Type::Void);
                analyzer.applied = arguments;
                analyzer.type_arguments = sig
                    .ast
                    .type_params
                    .iter()
                    .zip(arguments)
                    .map(|(n, t)| (n.text.clone(), t.clone()))
                    .collect();
                analyzer.unavailable_fields.insert("self".into());
                for p in &sig.ast.params {
                    let ty = generics::substitute(&p.ty, arguments);
                    if let Some(default) = &p.default {
                        analyzer.typed(default, ty.clone())?;
                    }
                    analyzer.declare_local(&p.name, ty, true)?;
                }
                Ok(())
            };
            if sig.ast.type_params.is_empty() {
                check(&[]).map_err(report)?;
            } else {
                // The interface's own type parameters are unconstrained: a
                // concrete implementer must not grant guarantees to defaults.
                let mut symbolic = Analyzer::new(self, sig.module, Type::Void);
                symbolic.type_arguments = sig
                    .ast
                    .type_params
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.text.clone(), Type::Param(i)))
                    .collect();
                symbolic.unavailable_fields.insert("self".into());
                for p in &sig.ast.params {
                    if let Some(e) = &p.default {
                        crate::contract_forward::scan_expr(&symbolic, e).map_err(report)?;
                    }
                    symbolic
                        .declare_local(&p.name, p.ty.clone(), true)
                        .map_err(report)?;
                }
                if let Some(groups) = specializations.get(&self.signature_keys[sig.id.0].0) {
                    for args in groups {
                        check(args).map_err(report)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn check_contract_templates(&self) -> Result<(), ProjectDiagnostic> {
        self.check_signature_defaults()?;
        for f in self
            .functions
            .iter()
            .filter(|f| !f.ast.type_params.is_empty())
        {
            let Some(bounds) = self
                .template_owners
                .get(&(f.module.0, f.ast.name.span.start))
                .and_then(|id| self.contracts.bounds.get(id))
            else {
                if !self.contracts.bounds.is_empty()
                    || context_manager::contains_with(&f.ast.statements)
                {
                    self.abstract_bounds.replace(Some(Vec::new()));
                    crate::contract_forward::check(self, f.module, &f.ast, &f.kind).map_err(
                        |diagnostic| ProjectDiagnostic {
                            module: f.module,
                            diagnostic,
                        },
                    )?;
                }
                continue;
            };
            self.abstract_bounds.replace(Some(bounds.clone()));
            let args: Vec<_> = (0..f.ast.type_params.len()).map(Type::Param).collect();
            let abstract_function = DeclaredFunction {
                ast: Cow::Borrowed(f.ast.as_ref()),
                id: FunctionId(usize::MAX),
                required: f.required,
                module: f.module,
                first_default: 0,
                applied: args,
                yields: f.yields,
                kind: f.kind.clone(),
            };
            let report = |diagnostic| ProjectDiagnostic {
                module: f.module,
                diagnostic,
            };
            self.function(&abstract_function).map_err(report)?;
            for arity in abstract_function.wrapper_arities() {
                self.with_defaults(&abstract_function, arity)
                    .map_err(report)?;
            }
        }
        Ok(())
    }
}
