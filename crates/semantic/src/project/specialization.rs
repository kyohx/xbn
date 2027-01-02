//! Queue concrete instances and emit pending functions in assigned ID order.
use super::*;

impl World<'_> {
    pub(crate) fn member_call_id(
        &self,
        template: &DeclaredFunction<'_>,
        owner: &Nominal,
        arity: usize,
        span: Span,
    ) -> Result<FunctionId, Diagnostic> {
        if owner.arguments.is_empty() {
            Ok(template.call_id(arity))
        } else {
            self.instantiate(template, owner.arguments.clone(), arity, span)
        }
    }

    pub(crate) fn instantiate(
        &self,
        template: &DeclaredFunction<'_>,
        args: Vec<Type>,
        arity: usize,
        span: Span,
    ) -> Result<FunctionId, Diagnostic> {
        self.check_function_args(template, &args, span)?;
        // Abstract HIR is used only for validation. Never enqueue incomplete instances.
        if self.abstract_bounds.borrow().is_some() {
            return Ok(FunctionId(usize::MAX));
        }
        let mut instances = self.instances.borrow_mut();
        let key = (template.module, template.ast.name.span.start);
        let id = if let Some(item) = instances
            .items
            .iter()
            .find(|item| (item.module, item.ast.name.span.start) == key && item.args == args)
        {
            item.id
        } else {
            let mut lineage = instances.active.clone();
            if lineage.iter().filter(|&&ancestor| ancestor == key).count() >= 32 {
                return Err(Diagnostic::new(
                    span,
                    format!(
                        "ジェネリック関数 `{}` の再帰的な具体化が収束しません",
                        template.ast.name.text
                    ),
                ));
            }
            lineage.push(key);
            let id = FunctionId(instances.next);
            instances.next += 1 + template.wrapper_arities().len();
            let mut ast = template.ast.as_ref().clone();
            for param in &mut ast.params {
                param.ty = generics::substitute(&param.ty, &args);
            }
            ast.result = ast
                .result
                .as_ref()
                .map(|ty| generics::substitute(ty, &args));
            generics::specialize_body(&mut ast.statements, &args);
            instances.items.push(generics::Instance {
                id,
                module: template.module,
                ast,
                kind: template.kind.specialize(&args),
                args,
                required: template.required,
                lineage,
            });
            id
        };
        Ok(if arity == template.ast.params.len() {
            id
        } else {
            FunctionId(id.0 + 1 + arity - template.required)
        })
    }

    pub(super) fn lower_pending_instances(
        &self,
        functions: &mut Vec<HirFunction>,
    ) -> Result<(), ProjectDiagnostic> {
        let mut index = 0;
        let mut codec_index = 0;
        let mut wrapper_index = 0;
        loop {
            let thread_default = self.instances.borrow_mut().thread_defaults.remove(&functions.len());
            if let Some(default) = thread_default {
                let module = default.module;
                functions.push(self.lower_thread_default(default).map_err(|diagnostic| ProjectDiagnostic { module, diagnostic })?);
                continue;
            }
            if let Some(nested) = self.instances.borrow_mut().nested.remove(&functions.len()) {
                functions.push(nested);
                continue;
            }
            let wrapper = self
                .instances
                .borrow()
                .contract_wrappers
                .get(wrapper_index)
                .cloned();
            if let Some(wrapper) = wrapper
                && wrapper.id.0 == functions.len()
            {
                let (module, f) = self.lower_contract_wrapper(&wrapper);
                functions.push(f.map_err(|diagnostic| ProjectDiagnostic { module, diagnostic })?);
                wrapper_index += 1;
                continue;
            }
            let codec = self.instances.borrow().codecs.get(codec_index).cloned();
            if let Some(codec) = codec
                && codec.id.0 == functions.len()
            {
                functions.push(codec.generate(&self));
                codec_index += 1;
                continue;
            }
            let instance = self.instances.borrow().items.get(index).cloned();
            let Some(instance) = instance else { break };
            let diagnostic = |diagnostic| ProjectDiagnostic {
                module: instance.module,
                diagnostic,
            };
            self.instances.borrow_mut().active = instance.lineage;
            let concrete = DeclaredFunction {
                id: instance.id,
                module: instance.module,
                ast: Cow::Borrowed(&instance.ast),
                required: instance.required,
                first_default: instance.id.0 + 1,
                applied: instance.args,
                yields: flow::first_yield(&instance.ast.statements).is_some(),
                kind: instance.kind,
            };
            assert_eq!(functions.len(), concrete.id.0);
            functions.push(self.function(&concrete).map_err(diagnostic)?);
            for arity in concrete.wrapper_arities() {
                functions.push(self.with_defaults(&concrete, arity).map_err(diagnostic)?);
            }
            index += 1;
        }
        self.instances.borrow_mut().active.clear();
        Ok(())
    }
}
