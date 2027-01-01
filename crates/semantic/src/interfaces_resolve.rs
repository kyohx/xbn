//! Declaration identity, type bounds, and exact signature matching; no runtime interface type.
use super::*;
use std::borrow::Cow;
use xb_syntax::{ContractRef, Function};

pub(crate) type DeclId = (usize, usize);

/// A nominal interface identity, including normalized type arguments.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Contract {
    pub decl: DeclId,
    pub arguments: Vec<Type>,
}

impl Contract {
    pub(crate) fn plain(decl: DeclId) -> Self {
        Self {
            decl,
            arguments: Vec::new(),
        }
    }

    pub(crate) fn substituted(&self, args: &[Type]) -> Self {
        Self {
            decl: self.decl,
            arguments: self
                .arguments
                .iter()
                .map(|t| generics::substitute(t, args))
                .collect(),
        }
    }
}

#[derive(Default, Debug)]
pub(crate) struct InterfaceContracts {
    pub(crate) bounds: HashMap<DeclId, Vec<Option<Contract>>>,
    pub(crate) implements: HashMap<DeclId, Vec<Contract>>,
    names: HashMap<DeclId, String>,
    // Key: (concrete struct declaration, interface declaration). Entries are
    // struct-method ordinals in the order of the interface's declarations.
    methods: HashMap<(DeclId, Contract), Vec<usize>>,
}

impl InterfaceContracts {
    pub(crate) fn implements_closeable(&self, owner: &Nominal) -> bool {
        self.method_impl(
            (owner.module, owner.item),
            &Contract::plain(closeable::ID),
            1,
        )
        .is_some()
    }

    pub(crate) fn uses_builtin(&self, id: DeclId) -> bool {
        self.names.contains_key(&id)
    }

    /// Return only the language-provided declaration, never a lookalike.
    pub(crate) fn context_manager(
        &self,
        ty: &Type,
        caller: &[Option<Contract>],
    ) -> Option<Contract> {
        match ty {
            Type::Param(i) => caller
                .get(*i)?
                .as_ref()
                .filter(|c| c.decl == context_manager::ID)
                .cloned(),
            ty if ty.member_nominal().is_some() => {
                let n = ty.member_nominal().unwrap();
                self.implements
                    .get(&(n.module, n.item))?
                    .iter()
                    .find(|c| c.decl == context_manager::ID)
                    .cloned()
            }
            _ => context_manager::native(ty).cloned(),
        }
    }

    pub(crate) fn method_impl(
        &self,
        owner: DeclId,
        contract: &Contract,
        ordinal: usize,
    ) -> Option<usize> {
        self.methods
            .get(&(owner, contract.clone()))?
            .get(ordinal)
            .copied()
    }

    pub(crate) fn check_arguments(
        &self,
        owner: DeclId,
        args: &[Type],
        caller_bounds: &[Option<Contract>],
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
            let bound = bound.substituted(args);
            let valid = match ty {
                Type::Param(slot) => {
                    caller_bounds.get(*slot).and_then(Option::as_ref) == Some(&bound)
                }
                ty if ty.member_nominal().is_some() => {
                    let id = ty.member_nominal().unwrap();
                    self.implements
                        .get(&(id.module, id.item))
                        .is_some_and(|ids| ids.contains(&bound))
                }
                ty if bound.decl == closeable::ID && bound.arguments.is_empty() => {
                    closeable::close_op(ty).is_some()
                }
                ty if bound.decl == context_manager::ID => {
                    context_manager::native(ty) == Some(&bound)
                }
                _ => false,
            };
            if !valid {
                return Err(Diagnostic::new(
                    span,
                    format!(
                        "型 `{ty}` は要求されたインターフェース `{}` を実装していません",
                        self.describe(&bound)
                    ),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn describe(&self, contract: &Contract) -> String {
        let name = &self.names[&contract.decl];
        if contract.arguments.is_empty() {
            return name.clone();
        }
        format!(
            "{name}[{}]",
            contract
                .arguments
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    pub(crate) fn check_type(
        &self,
        ty: &Type,
        caller_bounds: &[Option<Contract>],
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
        None => (r.selected[caller].get(&reference.text).map_or(caller, |id| id.0), reference.text.as_str()),
    };
    let not_contract = || {
        Diagnostic::new(
            reference.span,
            format!("インターフェースの宣言が必要です: {}", reference.text),
        )
    };
    if !r.names[caller].contains_key(name) {
        match reference.text.as_str() {
            closeable::NAME => return Ok(closeable::ID),
            context_manager::NAME => return Ok(context_manager::ID),
            _ => {}
        }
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

fn resolve_reference(
    r: &Resolver<'_, '_>,
    module: usize,
    reference: &ContractRef,
    params: &[Name],
    exported: bool,
) -> Result<Contract, Diagnostic> {
    let decl = lookup(r, module, &reference.name, exported)?;
    let arity = if decl == closeable::ID {
        0
    } else if decl == context_manager::ID {
        1
    } else if let Item::Interface { type_params, .. } = &r.modules[decl.0].program.items[decl.1] {
        type_params.len()
    } else {
        unreachable!()
    };
    if reference.arguments.len() != arity {
        return Err(Diagnostic::new(
            reference.name.span,
            format!(
                "インターフェース `{}` の型引数の個数が不正です（必要: {arity}、指定: {}）",
                reference.name.text,
                reference.arguments.len()
            ),
        ));
    }
    let mut arguments = reference.arguments.clone();
    for arg in &mut arguments {
        r.ty(
            module,
            arg,
            Scope {
                params,
                bounds: &[],
            },
            &mut Vec::new(),
        )
        .map_err(|mut err| {
            if err.span.start == err.span.end {
                err.span = reference.name.span;
            }
            err
        })?;
        if exported && let Some(hidden) = private_nominal(r, arg) {
            return Err(Diagnostic::new(
                reference.name.span,
                format!("公開する型制約に非公開型 `{hidden}` は使えません"),
            ));
        }
    }
    Ok(Contract { decl, arguments })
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
            let native = matches!(item, Item::NativeReference { .. });
            let (type_params, implements, constraints, public): (
                &[Name],
                &[ContractRef],
                &[Option<ContractRef>],
                bool,
            ) = match item {
                Item::Struct {
                    type_params,
                    implements,
                    constraints,
                    public,
                    ..
                } => (type_params, implements, constraints, *public),
                Item::NativeReference { implements, .. } => (&[], implements, &[], true),
                Item::Function(f) => (&f.type_params, &[], &f.constraints, f.public),
                Item::Interface { name, .. } => {
                    result.names.insert(id, name.text.clone());
                    continue;
                }
                _ => continue,
            };
            if let Some(first) = implements.first() {
                if !type_params.is_empty() {
                    return Err(report(Diagnostic::new(
                        first.name.span,
                        "ジェネリック構造体では implements を宣言できません".into(),
                    )));
                }
                let mut declarations = Vec::with_capacity(implements.len());
                let mut seen = HashSet::with_capacity(implements.len());
                for reference in implements {
                    let decl =
                        resolve_reference(r, module, reference, &[], false).map_err(report)?;
                    if native && !matches!(decl.decl, closeable::ID | context_manager::ID) {
                        return Err(report(Diagnostic::new(
                            reference.name.span,
                            "Rust 管理型は組み込みのインターフェースだけを実装できます".into(),
                        )));
                    }
                    if public
                        && (decl.decl == context_manager::ID
                            || r.modules.get(decl.decl.0).is_some_and(|input| {
                                matches!(
                                    input.program.items[decl.decl.1],
                                    Item::Interface { public: true, .. }
                                )
                            }))
                        && let Some(hidden) =
                            decl.arguments.iter().find_map(|ty| private_nominal(r, ty))
                    {
                        return Err(report(Diagnostic::new(
                            reference.name.span,
                            format!(
                                "公開構造体が公開インターフェースを実装する型引数に非公開型 `{hidden}` は使えません"
                            ),
                        )));
                    }
                    if !seen.insert(decl.clone()) {
                        return Err(report(Diagnostic::new(
                            reference.name.span,
                            format!(
                                "implements に同じインターフェースが重複しています: {}",
                                reference.name.text
                            ),
                        )));
                    }
                    declarations.push(decl);
                }
                result.implements.insert(id, declarations);
            }
            if constraints.iter().any(Option::is_some) {
                let bounds = constraints
                    .iter()
                    .map(|reference| {
                        reference
                            .as_ref()
                            .map(|reference| {
                                resolve_reference(r, module, reference, type_params, public)
                            })
                            .transpose()
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(report)?;
                result.bounds.insert(id, bounds);
            }
        }
    }
    for (id, name) in [
        (closeable::ID, closeable::NAME),
        (context_manager::ID, context_manager::NAME),
    ] {
        if result
            .implements
            .values()
            .flatten()
            .chain(result.bounds.values().flatten().flatten())
            .any(|c| c.decl == id)
        {
            result.names.insert(id, name.into());
        }
    }
    if !result
        .implements
        .values()
        .flatten()
        .any(|c| !c.arguments.is_empty())
        && !result
            .bounds
            .values()
            .flatten()
            .flatten()
            .any(|c| !c.arguments.is_empty())
    {
        return Ok(result);
    }
    // Contract arguments can contain constrained generic structs. The first
    // pass normalizes them before any bounds are known; prove those nested
    // bounds only after the declaration table is complete.
    for (module, input) in r.modules.iter().enumerate() {
        for (index, item) in input.program.items.iter().enumerate() {
            let id = (module, index);
            let report = |diagnostic| ProjectDiagnostic {
                module: ModuleId(module),
                diagnostic,
            };
            let bounds = result.bounds.get(&id).map_or(&[][..], Vec::as_slice);
            let (references, implements): (&[Option<ContractRef>], &[ContractRef]) = match item {
                Item::Struct {
                    constraints,
                    implements,
                    ..
                } => (constraints, implements),
                Item::NativeReference { implements, .. } => (&[], implements),
                Item::Function(f) => (&f.constraints, &[]),
                _ => continue,
            };
            if let Some(contracts) = result.implements.get(&id) {
                for (contract, reference) in contracts.iter().zip(implements) {
                    for arg in &contract.arguments {
                        result
                            .check_type(arg, &[], reference.name.span)
                            .map_err(report)?;
                    }
                }
            }
            for (bound, reference) in bounds.iter().zip(references) {
                if let (Some(bound), Some(reference)) = (bound, reference) {
                    for arg in &bound.arguments {
                        result
                            .check_type(arg, bounds, reference.name.span)
                            .map_err(report)?;
                    }
                }
            }
        }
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

/// Even an unused bound must be a valid instantiation of its signature.
/// Abstract caller parameters defer key validation just as ordinary generic types do.
pub(super) fn check_bound_signatures(
    programs: &[Program],
    contracts: &InterfaceContracts,
) -> Result<(), ProjectDiagnostic> {
    if !contracts
        .bounds
        .values()
        .flatten()
        .flatten()
        .any(|c| !c.arguments.is_empty())
    {
        return Ok(());
    }
    fn validate(ty: &Type, span: Span) -> Result<(), Diagnostic> {
        type_walk::validate_outer(ty, span, type_walk::KeyMode::Generic)?;
        for child in type_walk::children(ty) {
            validate(child, span)?;
        }
        Ok(())
    }
    for (module, program) in programs.iter().enumerate() {
        for (index, item) in program.items.iter().enumerate() {
            let Some(bounds) = contracts.bounds.get(&(module, index)) else {
                continue;
            };
            let references = match item {
                Item::Struct { constraints, .. } => constraints,
                Item::Function(f) => &f.constraints,
                _ => continue,
            };
            for (contract, reference) in bounds.iter().zip(references) {
                let (Some(contract), Some(reference)) = (contract, reference) else {
                    continue;
                };
                if contract.arguments.is_empty() {
                    continue;
                }
                let methods = signatures(programs, contract.decl);
                let report = |diagnostic| ProjectDiagnostic {
                    module: ModuleId(module),
                    diagnostic,
                };
                let mut signatures = HashSet::new();
                for method in methods {
                    let args = method
                        .params
                        .iter()
                        .map(|p| generics::substitute(&p.ty, &contract.arguments))
                        .collect::<Vec<_>>();
                    for ty in &args {
                        validate(ty, reference.name.span).map_err(report)?;
                    }
                    if let Some(result) = &method.result {
                        validate(
                            &generics::substitute(result, &contract.arguments),
                            reference.name.span,
                        )
                        .map_err(report)?;
                    }
                    if !signatures.insert((method.name.text.as_str(), args)) {
                        return Err(report(Diagnostic::new(
                            reference.name.span,
                            format!(
                                "型引数を代入するとインターフェース `{}` のメソッド `{}` が重複します",
                                reference.name.text, method.name.text
                            ),
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

fn signatures(programs: &[Program], decl: DeclId) -> &[Function] {
    match decl {
        closeable::ID => &*closeable::SIGNATURES,
        context_manager::ID => &*context_manager::SIGNATURES,
        (module, item) => match &programs[module].items[item] {
            Item::Interface { methods, .. } => methods,
            _ => unreachable!("resolved interface"),
        },
    }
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
            let (Item::Struct {
                name: struct_name,
                methods,
                implements,
                ..
            }
            | Item::NativeReference {
                name: struct_name,
                methods,
                implements,
            }) = item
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
            for (contract, reference) in required.iter().zip(implements) {
                let signatures = signatures(programs, contract.decl);
                let mut checked = Vec::with_capacity(signatures.len());
                let mut instantiated = HashSet::new();
                for original in signatures {
                    let signature = if contract.arguments.is_empty() {
                        Cow::Borrowed(original)
                    } else {
                        let mut specialized = original.clone();
                        for p in &mut specialized.params {
                            p.ty = generics::substitute(&p.ty, &contract.arguments);
                            generics::validate(&p.ty, reference.name.span).map_err(
                                |diagnostic| ProjectDiagnostic {
                                    module: ModuleId(module),
                                    diagnostic,
                                },
                            )?;
                        }
                        if let Some(ty) = &mut specialized.result {
                            *ty = generics::substitute(ty, &contract.arguments);
                            generics::validate(ty, reference.name.span).map_err(|diagnostic| {
                                ProjectDiagnostic {
                                    module: ModuleId(module),
                                    diagnostic,
                                }
                            })?;
                        }
                        if !instantiated.insert((
                            original.name.text.as_str(),
                            specialized
                                .params
                                .iter()
                                .map(|p| p.ty.clone())
                                .collect::<Vec<_>>(),
                        )) {
                            return Err(ProjectDiagnostic {
                                module: ModuleId(module),
                                diagnostic: Diagnostic::new(
                                    reference.name.span,
                                    format!(
                                        "型引数を代入するとインターフェース `{}` のメソッド `{}` が重複します",
                                        reference.name.text, original.name.text
                                    ),
                                ),
                            });
                        }
                        Cow::Owned(specialized)
                    };
                    let group = by_name.get(signature.name.text.as_str());
                    let implementation = group.into_iter().flatten().find(|(_, m)| {
                        !m.private && same_parameters(m, &signature) && m.result == signature.result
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
                        let diagnostic = Diagnostic::new(reference.name.span, format!(
                            "構造体 `{}` は `{}` を実装していません。一致する公開メソッド `{}({args}){result}` が必要です",
                            struct_name.text, reference.name.text, signature.name.text))
                            .with_related(group.and_then(|g| g.first()).map(|(_,m)| m.name.span));
                        return Err(ProjectDiagnostic {
                            module: ModuleId(module),
                            diagnostic,
                        });
                    };
                    checked.push(*ordinal);
                }
                contracts.methods.insert((owner, contract.clone()), checked);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "interfaces_resolve_tests.rs"]
mod tests;
