//! Declaration identity, type bounds, and exact signature matching; no runtime interface type.
use super::*;
use xb_syntax::Function;

pub(crate) type DeclId = (usize, usize);

#[derive(Default, Debug)]
pub(crate) struct InterfaceContracts {
    pub(crate) bounds: HashMap<DeclId, Vec<Option<DeclId>>>,
    pub(crate) implements: HashMap<DeclId, Vec<DeclId>>,
    names: HashMap<DeclId, String>,
    // Key: (concrete struct declaration, interface declaration). Entries are
    // struct-method ordinals in the order of the interface's declarations.
    methods: HashMap<(DeclId, DeclId), Vec<usize>>,
}

impl InterfaceContracts {
    pub(crate) fn implements_closeable(&self, owner: &Nominal) -> bool {
        self.method_impl((owner.module, owner.item), closeable::ID, 1)
            .is_some()
    }

    pub(crate) fn uses_closeable(&self) -> bool {
        self.names.contains_key(&closeable::ID)
    }

    pub(crate) fn method_impl(
        &self,
        owner: DeclId,
        contract: DeclId,
        ordinal: usize,
    ) -> Option<usize> {
        self.methods.get(&(owner, contract))?.get(ordinal).copied()
    }

    pub(crate) fn check_arguments(
        &self,
        owner: DeclId,
        args: &[Type],
        caller_bounds: &[Option<DeclId>],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(bounds) = self.bounds.get(&owner) else {
            return Ok(());
        };
        if bounds.len() != args.len() {
            return Err(Diagnostic::new(
                span,
                "型引数の個数が宣言と一致しません".into(),
            ));
        }
        for (bound, ty) in bounds.iter().zip(args) {
            let Some(bound) = bound else {
                continue;
            };
            let valid = match ty {
                Type::Param(slot) => caller_bounds.get(*slot) == Some(&Some(*bound)),
                Type::Struct(id) => self
                    .implements
                    .get(&(id.module, id.item))
                    .is_some_and(|ids| ids.contains(bound)),
                ty if *bound == closeable::ID => closeable::close_op(ty).is_some(),
                _ => false,
            };
            if !valid {
                return Err(Diagnostic::new(
                    span,
                    format!(
                        "型 `{ty}` は要求されたインターフェース `{}` を実装していません",
                        self.names[bound]
                    ),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn check_type(
        &self,
        ty: &Type,
        caller_bounds: &[Option<DeclId>],
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.bounds.is_empty() {
            return Ok(());
        }
        if let Type::Struct(id) = ty {
            self.check_arguments((id.module, id.item), &id.arguments, caller_bounds, span)?;
        }
        for child in type_walk::children(ty) {
            self.check_type(child, caller_bounds, span)?;
        }
        Ok(())
    }
}

pub(super) fn value_type(name: &Name) -> Diagnostic {
    Diagnostic::new(
        name.span,
        format!(
            "インターフェース `{}` は値の型には使えません。implements または型制約で使ってください",
            name.text
        ),
    )
}

fn lookup(
    r: &Resolver<'_, '_>,
    caller: usize,
    reference: &Name,
    exported: bool,
) -> Result<DeclId, Diagnostic> {
    let (module, name) = match reference.text.split_once('.') {
        Some((qualifier, name)) => {
            let module = r.modules[caller]
                .imports
                .get(qualifier)
                .ok_or_else(|| unknown(reference))?;
            (module.0, name)
        }
        None => (caller, reference.text.as_str()),
    };
    let not_contract = || {
        Diagnostic::new(
            reference.span,
            format!("インターフェースの宣言が必要です: {}", reference.text),
        )
    };
    if reference.text == closeable::NAME && !r.names[caller].contains_key(name) {
        return Ok(closeable::ID);
    }
    let item = r
        .names
        .get(module)
        .and_then(|ns| ns.get(name))
        .copied()
        .ok_or_else(not_contract)?;
    let Item::Interface { public, .. } = &r.modules[module].program.items[item] else {
        return Err(not_contract());
    };
    if !public && (module != caller || exported) {
        return Err(Diagnostic::new(
            reference.span,
            format!(
                "非公開のインターフェース `{}` はこの型制約またはモジュールから使えません",
                reference.text
            ),
        ));
    }
    Ok((module, item))
}

pub(super) fn collect(r: &Resolver<'_, '_>) -> Result<InterfaceContracts, ProjectDiagnostic> {
    let mut result = InterfaceContracts::default();
    for (module, input) in r.modules.iter().enumerate() {
        let report = |diagnostic| ProjectDiagnostic {
            module: ModuleId(module),
            diagnostic,
        };
        for (index, item) in input.program.items.iter().enumerate() {
            let id = (module, index);
            let (constraints, public) = match item {
                Item::Struct {
                    type_params,
                    implements,
                    constraints,
                    public,
                    ..
                } => {
                    if let Some(first) = implements.first() {
                        if !type_params.is_empty() {
                            return Err(report(Diagnostic::new(
                                first.span,
                                "ジェネリック構造体では implements を宣言できません".into(),
                            )));
                        }
                        let mut declarations = Vec::with_capacity(implements.len());
                        let mut seen = HashSet::with_capacity(implements.len());
                        for reference in implements {
                            let decl = lookup(r, module, reference, false).map_err(report)?;
                            if !seen.insert(decl) {
                                return Err(report(Diagnostic::new(
                                    reference.span,
                                    format!(
                                        "implements に同じインターフェースが重複しています: {}",
                                        reference.text
                                    ),
                                )));
                            }
                            declarations.push(decl);
                        }
                        result.implements.insert(id, declarations);
                    }
                    (constraints, *public)
                }
                Item::Function(f) => (&f.constraints, f.public),
                Item::Interface { name, .. } => {
                    result.names.insert(id, name.text.clone());
                    continue;
                }
                _ => continue,
            };
            if constraints.iter().any(Option::is_some) {
                let bounds = constraints
                    .iter()
                    .map(|reference| {
                        reference
                            .as_ref()
                            .map(|name| lookup(r, module, name, public))
                            .transpose()
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(report)?;
                result.bounds.insert(id, bounds);
            }
        }
    }
    if result
        .implements
        .values()
        .any(|ids| ids.contains(&closeable::ID))
        || result
            .bounds
            .values()
            .any(|ids| ids.contains(&Some(closeable::ID)))
    {
        result.names.insert(closeable::ID, closeable::NAME.into());
    }
    Ok(result)
}

fn private_nominal<'a>(r: &Resolver<'_, '_>, ty: &'a Type) -> Option<&'a str> {
    if let Type::Struct(nominal) | Type::Enum(nominal) = ty
        && let Some(input) = r.modules.get(nominal.module)
        && matches!(
            input.program.items[nominal.item],
            Item::Struct { public: false, .. } | Item::Enum { public: false, .. }
        )
    {
        return Some(&nominal.name);
    }
    type_walk::children(ty).find_map(|child| private_nominal(r, child))
}

pub(super) fn check_signature(
    r: &Resolver<'_, '_>,
    method: &Function,
    public: bool,
) -> Result<(), Diagnostic> {
    if public {
        for (ty, span) in method
            .params
            .iter()
            .map(|p| (&p.ty, p.name.span))
            .chain(method.result.as_ref().map(|t| (t, method.name.span)))
        {
            if let Some(hidden) = private_nominal(r, ty) {
                return Err(Diagnostic::new(
                    span,
                    format!("公開インターフェースのシグネチャに非公開型 `{hidden}` は使えません"),
                ));
            }
        }
    }
    Ok(())
}

fn same_parameters(left: &Function, right: &Function) -> bool {
    left.params
        .iter()
        .map(|p| &p.ty)
        .eq(right.params.iter().map(|p| &p.ty))
}

pub(super) fn check_implementations(
    programs: &[Program],
    contracts: &mut InterfaceContracts,
) -> Result<(), ProjectDiagnostic> {
    if contracts.implements.is_empty() {
        return Ok(());
    }
    for (module, program) in programs.iter().enumerate() {
        for (index, item) in program.items.iter().enumerate() {
            let owner = (module, index);
            let Some(required) = contracts.implements.get(&owner) else {
                continue;
            };
            let Item::Struct {
                name: struct_name,
                methods,
                implements,
                ..
            } = item
            else {
                unreachable!()
            };
            let mut by_name: HashMap<&str, Vec<(usize, &Function)>> = HashMap::new();
            for (i, method) in methods.iter().enumerate() {
                by_name
                    .entry(&method.name.text)
                    .or_default()
                    .push((i, method));
            }
            for (&contract, reference) in required.iter().zip(implements) {
                let signatures: &[Function] = if contract == closeable::ID {
                    &*closeable::SIGNATURES
                } else if let Item::Interface { methods, .. } =
                    &programs[contract.0].items[contract.1]
                {
                    methods
                } else {
                    unreachable!()
                };
                let mut checked = Vec::with_capacity(signatures.len());
                for signature in signatures {
                    let group = by_name.get(signature.name.text.as_str());
                    let implementation = group.into_iter().flatten().find(|(_, m)| {
                        !m.private && same_parameters(m, signature) && m.result == signature.result
                    });
                    let Some((ordinal, _)) = implementation else {
                        let args = signature
                            .params
                            .iter()
                            .map(|p| p.ty.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let result = signature
                            .result
                            .as_ref()
                            .map(|r| format!(" -> {r}"))
                            .unwrap_or_default();
                        let diagnostic = Diagnostic::new(reference.span, format!(
                            "構造体 `{}` は `{}` を実装していません。一致する公開メソッド `{}({args}){result}` が必要です",
                            struct_name.text, reference.text, signature.name.text))
                            .with_related(group.and_then(|g| g.first()).map(|(_,m)| m.name.span));
                        return Err(ProjectDiagnostic {
                            module: ModuleId(module),
                            diagnostic,
                        });
                    };
                    checked.push(*ordinal);
                }
                contracts.methods.insert((owner, contract), checked);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "interfaces_resolve_tests.rs"]
mod tests;
