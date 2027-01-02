//! Identify the call head without typing operands or selecting an overload.
use super::*;
use xb_abi::standard::Module as StandardModule;

pub(super) enum CallTarget<'s, 'a> {
    Nested {
        name: &'s Name,
        keys: &'a [usize],
        indexed: bool,
    },
    Named(NamedCall<'s>),
    // Includes receiver methods, function-valued fields and indexed callbacks.
    Value,
}

impl<'s> CallTarget<'s, '_> {
    pub(super) fn named(self) -> Option<NamedCall<'s>> {
        match self {
            Self::Named(n) => Some(n),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct NamedCall<'s> {
    pub(super) module: Option<&'s Name>,
    pub(super) name: &'s Name,
    pub(super) type_args: TypeArgs<'s>,
}

#[derive(Clone, Copy)]
pub(super) enum TypeArgs<'s> {
    None,
    Explicit(&'s [Type]),
    Invalid,
}

impl<'s> TypeArgs<'s> {
    // Forward proofs inspect only written types; ordinary checking diagnoses invalid brackets.
    pub(super) fn written(self) -> Option<&'s [Type]> {
        if let Self::Explicit(types) = self {
            Some(types)
        } else {
            None
        }
    }
    pub(super) fn resolve(
        self,
        a: &Analyzer<'_, '_>,
        span: Span,
    ) -> Result<Option<Vec<Type>>, Diagnostic> {
        if matches!(self, Self::Invalid) {
            return Err(Diagnostic::new(span, "角括弧には型引数が必要です".into()));
        }
        self.written()
            .map(|types| a.resolve_call_types(types, span))
            .transpose()
    }
}

pub(super) enum Dispatch {
    Standard(StandardModule),
    Exception(ExceptionKind),
    Contract,
    Record(xb_syntax::Nominal),
    NativeReference,
    // An unqualified name with no source function: try builtins before reporting unknown.
    BuiltinFallback,
    Function,
}

#[derive(Clone, Copy)]
pub(super) enum Check {
    Concrete,
    Forward,
}

impl NamedCall<'_> {
    pub(super) fn dispatch(self, a: &Analyzer<'_, '_>, check: Check) -> Dispatch {
        if let Some(module) = self.standard(a) {
            return Dispatch::Standard(module);
        }
        if self.module.is_none()
            && let Some(kind) = ExceptionKind::named(&self.name.text)
        {
            // A forward proof considers declared record types and explicit generic
            // candidates before claiming an exception result. Concrete calls do not.
            if matches!(check, Check::Forward)
                && let Some(id) = self.record(a)
            {
                return Dispatch::Record(id);
            }
            if matches!(check, Check::Concrete) || self.type_args.written().is_none() {
                return Dispatch::Exception(kind);
            }
        }
        if a.world.contract_named(a.module, self.module, self.name) {
            return Dispatch::Contract;
        }
        match a.world.type_named(a.module, self.module, self.name) {
            Some(Type::Struct(id)) => return Dispatch::Record(id),
            Some(Type::NativeReference(_)) => return Dispatch::NativeReference,
            _ => {}
        }
        if self.module.is_none() && !a.world.has_function(a.module, self.name) {
            Dispatch::BuiltinFallback
        } else {
            Dispatch::Function
        }
    }

    pub(super) fn is_json_codec(self, module: StandardModule) -> bool {
        module == StandardModule::Json && matches!(self.name.text.as_str(), "decode" | "encode")
    }
    pub(super) fn standard(self, a: &Analyzer<'_, '_>) -> Option<StandardModule> {
        match self.module {
            Some(q) => a.world.standard_module(a.module, q),
            None => a.world.selected_module(a.module, self.name).and_then(ModuleId::standard),
        }
    }
    pub(super) fn record(self, a: &Analyzer<'_, '_>) -> Option<xb_syntax::Nominal> {
        match a.world.type_named(a.module, self.module, self.name) {
            Some(Type::Struct(id)) => Some(id),
            _ => None,
        }
    }
}

impl Analyzer<'_, '_> {
    pub(super) fn resolve_call_types(
        &self,
        types: &[Type],
        span: Span,
    ) -> Result<Vec<Type>, Diagnostic> {
        types
            .iter()
            .map(|ty| {
                self.world
                    .type_argument(self.module, ty, &self.type_arguments, span)
            })
            .collect()
    }

    fn call_name<'s>(&self, e: &'s Expr) -> Result<Option<NamedCall<'s>>, Diagnostic> {
        let (module, name) = match &e.kind {
            ExprKind::Name(n) if self.resolve(n)?.is_none() => (None, n),
            ExprKind::Member { target, name } => match &target.kind {
                ExprKind::Name(q)
                    if self.resolve(q)?.is_none() && self.world.is_import(self.module, q) =>
                {
                    (Some(q), name)
                }
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        Ok(Some(NamedCall {
            module,
            name,
            type_args: TypeArgs::None,
        }))
    }

    pub(super) fn call_target<'s>(&self, e: &'s Expr) -> Result<CallTarget<'s, '_>, Diagnostic> {
        let (base, brackets) = match &e.kind {
            ExprKind::Index {
                target, type_args, ..
            } => (target.as_ref(), Some(type_args.as_deref())),
            _ => (e, None),
        };
        if let ExprKind::Name(name) = &base.kind
            && let Some(keys) = self
                .nested
                .as_ref()
                .and_then(|s| s.plan.calls.get(&name.span.start))
        {
            return Ok(CallTarget::Nested {
                name,
                keys,
                indexed: brackets.is_some(),
            });
        }
        let Some(mut named) = self.call_name(base)? else {
            return Ok(CallTarget::Value);
        };
        if let Some(types) = brackets {
            if !self.accepts_type_args(named) {
                return Ok(CallTarget::Value);
            }
            named.type_args = types.map_or(TypeArgs::Invalid, TypeArgs::Explicit);
        }
        Ok(CallTarget::Named(named))
    }

    // Capture planning has its own lexical scope, before a nested Plan exists.
    pub(super) fn is_generic_target(&self, target: &Expr) -> Result<bool, Diagnostic> {
        Ok(self
            .call_name(target)?
            .is_some_and(|n| self.accepts_type_args(n)))
    }

    fn accepts_type_args(&self, named: NamedCall<'_>) -> bool {
        let NamedCall {
            module: qualifier,
            name,
            ..
        } = named;
        match named.standard(self) {
            Some(module) if named.is_json_codec(module) => {
                return true;
            }
            Some(StandardModule::Thread) => { return name.text == "channel"; }
            Some(StandardModule::Test) => {
                return matches!(
                    name.text.as_str(),
                    "assert" | "assert_equal" | "assert_throws"
                );
            }
            _ => (),
        }
        named
            .record(self)
            .is_some_and(|id| self.world.struct_arity(&id) != 0)
            || self
                .world
                .candidates(self.module, qualifier, name)
                .ok()
                .is_some_and(|mut group| group.any(|function| !function.ast.type_params.is_empty()))
    }
}
