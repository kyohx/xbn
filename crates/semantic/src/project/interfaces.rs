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
                ns.contracts.contains_key(name.text.as_str())
                    || (name.text == closeable::NAME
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
        let (contract, ordinal) = self.signature_keys[method.id.0];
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
        if let Some(w) = slots
            .contract_wrappers
            .iter()
            .find(|w| w.signature == method.id.0 && w.target == target && w.arity == arity)
        {
            return Ok(w.id);
        }
        let id = FunctionId(slots.next);
        slots.next += 1;
        slots.contract_wrappers.push(generics::ContractWrapper {
            id,
            target,
            signature: method.id.0,
            owner: Type::Struct(owner.clone()),
            arity,
        });
        Ok(id)
    }

    pub(super) fn lower_contract_wrapper(
        &self,
        w: &generics::ContractWrapper,
    ) -> (ModuleId, Result<HirFunction, Diagnostic>) {
        let sig = &self.signatures[w.signature];
        let wrapper = DeclaredFunction {
            ast: Cow::Borrowed(sig.ast.as_ref()),
            id: w.target,
            required: sig.required,
            module: sig.module,
            first_default: 0,
            applied: Vec::new(),
            yields: false,
            kind: FunctionKind::ContractDefault(w.owner.clone()),
        };
        (sig.module, self.with_defaults(&wrapper, w.arity))
    }

    pub(super) fn validate_contracts(&self) -> Result<(), ProjectDiagnostic> {
        if self.signatures.is_empty() && self.contracts.bounds.is_empty() {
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

    fn check_contract_templates(&self) -> Result<(), ProjectDiagnostic> {
        // Validate all signatures, even for an interface with no implementers.
        for sig in &self.signatures {
            let validate = || {
                let mut analyzer = Analyzer::new(self, sig.module, Type::Void);
                analyzer.unavailable_fields.insert("self".into());
                for p in &sig.ast.params {
                    if p.name.text == "self" {
                        return Err(Diagnostic::new(
                            p.name.span,
                            "契約の仮引数に `self` を指定できません".into(),
                        ));
                    }
                    if let Some(default) = &p.default {
                        analyzer.typed(default, p.ty.clone())?;
                    }
                    analyzer.declare_local(&p.name, p.ty.clone(), true)?;
                }
                Ok(())
            };
            validate().map_err(|diagnostic| ProjectDiagnostic {
                module: sig.module,
                diagnostic,
            })?;
        }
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
                if !self.contracts.bounds.is_empty() {
                    self.abstract_bounds.replace(Some(Vec::new()));
                    crate::contract_forward::check(self, f.module, &f.ast, &f.kind)
                        .map_err(|diagnostic| ProjectDiagnostic { module: f.module, diagnostic })?;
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
