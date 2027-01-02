use std::collections::{HashMap, HashSet};

use xb_syntax::{Item, Nominal};

use super::*;

#[path = "interfaces_resolve.rs"]
mod interfaces;
pub(super) use interfaces::{Contract, DeclId, InterfaceContracts};

type Bounds<'a> = &'a [Option<Contract>];

#[derive(Clone, Copy, Default)]
struct Scope<'a> {
    params: &'a [Name],
    bounds: Bounds<'a>,
}

pub(super) fn resolve(
    modules: &[Module<'_>],
    selected: &[super::project::imports::SelectedNames],
) -> Result<(Vec<Program>, InterfaceContracts), ProjectDiagnostic> {
    let mut names = Vec::with_capacity(modules.len());
    for (index, module) in modules.iter().enumerate() {
        let mut namespace = HashMap::new();
        for (item, decl) in module.program.items.iter().enumerate() {
            if let Item::Alias { name, .. }
            | Item::Struct { name, .. }
            | Item::Enum { name, .. }
            | Item::NativeReference { name, .. }
            | Item::Interface { name, .. } = decl
                && namespace.insert(name.text.as_str(), item).is_some()
            {
                return Err(ProjectDiagnostic {
                    module: ModuleId(index),
                    diagnostic: Diagnostic::new(
                        name.span,
                        format!("型名が重複しています: {}", name.text),
                    ),
                });
            }
        }
        names.push(namespace);
    }
    let mut resolver = Resolver {
        modules,
        selected,
        names,
        contracts: InterfaceContracts::default(),
    };
    resolver.contracts = interfaces::collect(&resolver)?;
    let mut programs = Vec::with_capacity(modules.len());
    for (index, module) in modules.iter().enumerate() {
        let mut program = module.program.clone();
        let check = |diagnostic| ProjectDiagnostic {
            module: ModuleId(index),
            diagnostic,
        };
        for (item_index, item) in program.items.iter_mut().enumerate() {
            let bounds = resolver
                .contracts
                .bounds
                .get(&(index, item_index))
                .map_or(&[][..], |b| b.as_slice());
            match item {
                Item::Alias { ty, .. } => resolver
                    .ty(index, ty, Scope::default(), &mut Vec::new())
                    .map_err(check)?,
                Item::Struct {
                    fields,
                    methods,
                    constructor,
                    type_params,
                    ..
                } => {
                    check_params(type_params).map_err(check)?;
                    let scope = Scope {
                        params: type_params,
                        bounds,
                    };
                    let mut seen = HashSet::new();
                    let mut has_default = false;
                    for field in fields {
                        let name = &field.name;
                        if !seen.insert(name.text.as_str()) {
                            return Err(check(Diagnostic::new(
                                name.span,
                                format!("フィールドが重複しています: {}", name.text),
                            )));
                        }
                        if field.default.is_some() {
                            has_default = true;
                        } else if has_default {
                            return Err(check(Diagnostic::new(
                                name.span,
                                "初期値を持つフィールドは末尾に並べてください".into(),
                            )));
                        }
                        resolver
                            .ty(index, &mut field.ty, scope, &mut Vec::new())
                            .map_err(check)?;
                    }
                    if let Some(c) = constructor {
                        c.body.type_params.clone_from(type_params);
                        resolver
                            .function(index, &mut c.body, bounds)
                            .map_err(check)?;
                    }
                    // Ordinary methods may share a name; fields and properties never do.
                    let mut ordinary = HashSet::new();
                    for method in methods.iter() {
                        let name = method.name.text.as_str();
                        if seen.contains(name) || (method.property && ordinary.contains(name)) {
                            return Err(check(Diagnostic::new(
                                method.name.span,
                                format!(
                                    "フィールドまたはメソッドの名前が重複しています: {}",
                                    method.name.text
                                ),
                            )));
                        }
                        if method.property {
                            seen.insert(name);
                        } else {
                            ordinary.insert(name);
                        }
                        if method.property {
                            if let Some(param) = method.params.first() {
                                return Err(check(Diagnostic::new(
                                    param.name.span,
                                    "プロパティに明示引数は指定できません".into(),
                                )));
                            }
                            if method.result.is_none() {
                                return Err(check(Diagnostic::new(
                                    method.name.span,
                                    "プロパティには戻り値の型を明示してください".into(),
                                )));
                            }
                        }
                        if let Some(param) = method.type_params.first() {
                            return Err(check(Diagnostic::new(
                                param.span,
                                "メソッド独自の型パラメータは指定できません".into(),
                            )));
                        }
                    }
                    for method in methods {
                        // Members inherit the owner parameters, never a separate parameter list.
                        method.type_params.clone_from(type_params);
                        resolver.function(index, method, bounds).map_err(check)?;
                    }
                }
                Item::NativeReference { methods, .. } => {
                    let mut seen = HashSet::new();
                    for method in methods.iter() {
                        let name = &method.name;
                        if !seen.insert(name.text.as_str()) {
                            return Err(check(Diagnostic::new(
                                name.span,
                                format!("Rust 管理型のメソッドが重複しています: {}", name.text),
                            )));
                        }
                        if method.private
                            || method.property
                            || !method.type_params.is_empty()
                            || !method.constraints.is_empty()
                            || !method.statements.is_empty()
                            || method
                                .params
                                .iter()
                                .any(|p| p.private || p.default.is_some())
                        {
                            return Err(check(Diagnostic::new(
                                name.span,
                                "Rust 管理型のメソッドは公開シグネチャだけを宣言できます".into(),
                            )));
                        }
                    }
                    for method in methods {
                        resolver.function(index, method, &[]).map_err(check)?;
                    }
                }
                Item::Function(function) => {
                    resolver.function(index, function, bounds).map_err(check)?;
                }
                Item::Interface {
                    public,
                    methods,
                    type_params,
                    ..
                } => {
                    check_params(type_params).map_err(check)?;
                    for method in methods.iter_mut() {
                        method.type_params.clone_from(type_params);
                        // Only the contract module is in scope, not the implementing type.
                        resolver.function(index, method, &[]).map_err(check)?;
                        interfaces::check_signature(&resolver, method, *public).map_err(check)?;
                    }
                }
                Item::Declaration(decl) => resolver
                    .declaration(index, decl, Scope::default())
                    .map_err(check)?,
                _ => {}
            }
        }
        programs.push(program);
    }
    let mut complete = HashSet::new();
    for (module, program) in programs.iter().enumerate() {
        for (item, decl) in program.items.iter().enumerate() {
            if let Item::Struct { name, .. } = decl {
                check_layout(
                    &programs,
                    (module, item),
                    &mut HashSet::new(),
                    &mut complete,
                )
                .map_err(|()| ProjectDiagnostic {
                    module: ModuleId(module),
                    diagnostic: Diagnostic::new(
                        name.span,
                        "構造体を値として再帰的に含めることはできません".into(),
                    ),
                })?;
            }
        }
    }
    interfaces::check_bound_signatures(&programs, &resolver.contracts)?;
    interfaces::check_implementations(&programs, &mut resolver.contracts)?;
    Ok((programs, resolver.contracts))
}

fn check_layout(
    programs: &[Program],
    id: (usize, usize),
    seen: &mut HashSet<(usize, usize)>,
    complete: &mut HashSet<(usize, usize)>,
) -> Result<(), ()> {
    if complete.contains(&id) {
        return Ok(());
    }
    if !seen.insert(id) {
        return Err(());
    }
    let Item::Struct { fields, .. } = &programs[id.0].items[id.1] else {
        unreachable!()
    };
    for field in fields {
        if let Type::Struct(id) = &field.ty {
            check_layout(programs, (id.module, id.item), seen, complete)?;
        }
    }
    seen.remove(&id);
    complete.insert(id);
    Ok(())
}

pub(super) fn concrete_type_arguments(name: &Name) -> Diagnostic {
    Diagnostic::new(
        name.span,
        format!("具体型を指す `{}` に型引数は指定できません", name.text),
    )
}

fn enum_type_arguments(name: &Name) -> Diagnostic {
    Diagnostic::new(name.span, "列挙型に型引数は指定できません".into())
}

struct Resolver<'a, 'b> {
    modules: &'a [Module<'b>],
    selected: &'a [super::project::imports::SelectedNames],
    names: Vec<HashMap<&'b str, usize>>,
    contracts: InterfaceContracts,
}

impl Resolver<'_, '_> {
    fn function(
        &self,
        index: usize,
        function: &mut xb_syntax::Function,
        bounds: Bounds<'_>,
    ) -> Result<(), Diagnostic> {
        check_params(&function.type_params)?;
        let scope = Scope {
            params: &function.type_params,
            bounds,
        };
        for parameter in &mut function.params {
            self.ty(index, &mut parameter.ty, scope, &mut Vec::new())?;
        }
        if let Some(ty) = &mut function.result {
            self.ty(index, ty, scope, &mut Vec::new())?;
        }
        self.body(index, &mut function.statements, scope)?;
        Ok(())
    }

    fn ty(
        &self,
        caller: usize,
        ty: &mut Type,
        scope: Scope<'_>,
        active: &mut Vec<(usize, usize)>,
    ) -> Result<(), Diagnostic> {
        match ty {
            Type::Named {
                module,
                name,
                arguments,
            } => {
                if module.is_none()
                    && let Some(index) = scope
                        .params
                        .iter()
                        .position(|param| param.text == name.text)
                {
                    if !arguments.is_empty() {
                        return Err(concrete_type_arguments(name));
                    }
                    *ty = Type::Param(index);
                    return Ok(());
                }
                if module.is_none()
                    && arguments.is_empty()
                    && let Some(kind) = ExceptionKind::named(&name.text)
                {
                    *ty = Type::Exception(kind);
                    return Ok(());
                }
                let index = if let Some(module) = module {
                    self.modules[caller]
                        .imports
                        .get(&module.text)
                        .map(|id| id.0)
                        .ok_or_else(|| unknown(module))?
                } else {
                    self.selected[caller]
                        .get(&name.text)
                        .map_or(caller, |id| id.0)
                };
                if ModuleId(index).standard() == Some(xb_abi::standard::Module::Thread)
                    && let Some(kind) = xb_syntax::ThreadType::named(&name.text)
                {
                    let [arg] = arguments.as_mut_slice() else {
                        return Err(Diagnostic::new(name.span, "スレッド型には型引数が1つ必要です".into()));
                    };
                    if kind == xb_syntax::ThreadType::Thread && super::threads::is_void_spelling(arg) {
                        *arg = Type::Void;
                    } else {
                        self.ty(caller, arg, scope, active)?;
                    }
                    *ty = Type::Thread(kind, Box::new(arg.clone()));
                    return Ok(());
                }
                for arg in arguments.iter_mut() {
                    self.ty(caller, arg, scope, active)?;
                }
                if let Some(module) = ModuleId(index).standard() {
                    let standard = xb_abi::standard::PublicType::named(module, &name.text)
                        .ok_or_else(|| unknown(name))?;
                    if !arguments.is_empty() {
                        return Err(if standard.enum_members().is_some() {
                            enum_type_arguments(name)
                        } else {
                            unknown(name)
                        });
                    }
                    *ty = super::standard::public_type(standard);
                    return Ok(());
                }
                let namespace = self.names.get(index).ok_or_else(|| unknown(name))?;
                let item = namespace.get(name.text.as_str()).copied().ok_or_else(|| {
                    if module.is_none()
                        && matches!(name.text.as_str(), closeable::NAME | context_manager::NAME)
                    {
                        interfaces::value_type(name)
                    } else {
                        unknown(name)
                    }
                })?;
                let id = Nominal {
                    module: index,
                    item,
                    arguments: std::mem::take(arguments),
                    name: name.text.clone(),
                };
                *ty = match &self.modules[index].program.items[item] {
                    Item::Struct {
                        type_params,
                        public,
                        ..
                    } if module.is_none() && index == caller || *public => {
                        if id.arguments.len() != type_params.len() {
                            return Err(Diagnostic::new(
                                name.span,
                                "構造体の型引数の個数が不正です".into(),
                            ));
                        }
                        self.contracts.check_arguments(
                            (index, item),
                            &id.arguments,
                            scope.bounds,
                            name.span,
                        )?;
                        Type::Struct(id)
                    }
                    Item::NativeReference { .. } => {
                        if !id.arguments.is_empty() {
                            return Err(concrete_type_arguments(name));
                        }
                        Type::NativeReference(id)
                    }
                    Item::Enum { public, .. } if module.is_none() && index == caller || *public => {
                        if !id.arguments.is_empty() {
                            return Err(enum_type_arguments(name));
                        }
                        Type::Enum(id)
                    }
                    Item::Interface { public, .. }
                        if module.is_none() && index == caller || *public =>
                    {
                        return Err(interfaces::value_type(name));
                    }
                    Item::Alias { public, ty, .. }
                        if module.is_none() && index == caller || *public =>
                    {
                        if !id.arguments.is_empty() {
                            return Err(concrete_type_arguments(name));
                        }
                        if active.contains(&(index, item)) {
                            return Err(Diagnostic::new(
                                name.span,
                                "型エイリアスが循環しています".into(),
                            ));
                        }
                        active.push((index, item));
                        let mut ty = ty.clone();
                        // A foreign alias is also checked in its own file. Keep this diagnostic's span local.
                        self.ty(index, &mut ty, Scope::default(), active).map_err(
                            |mut error| {
                                if caller != index {
                                    error.span = name.span;
                                }
                                error
                            },
                        )?;
                        active.pop();
                        ty
                    }
                    _ => {
                        return Err(Diagnostic::new(name.span, "公開されていない型です".into()));
                    }
                };
            }
            Type::Optional(element)
            | Type::SharedStruct(element)
            | Type::Array(element, _)
            | Type::Stream(element)
            | Type::Thread(_, element)
            | Type::Set(element) => {
                self.ty(caller, element, scope, active)?;
            }
            Type::Dict(key, value) => {
                self.ty(caller, key, scope, active)?;
                self.ty(caller, value, scope, active)?;
            }
            Type::Function(args, result) => {
                for arg in args {
                    self.ty(caller, arg, scope, active)?;
                }
                if let Some(result) = result {
                    self.ty(caller, result, scope, active)?;
                }
            }
            _ => {}
        }
        type_walk::validate_outer(ty, Span { start: 0, end: 0 }, type_walk::KeyMode::Generic)
    }

    fn declaration(
        &self,
        module: usize,
        decl: &mut Declaration,
        scope: Scope<'_>,
    ) -> Result<(), Diagnostic> {
        if let Some(ty) = &mut decl.annotation {
            self.ty(module, ty, scope, &mut Vec::new())
                .map_err(|mut err| {
                    if err.span.start == err.span.end {
                        err.span = decl.name.span;
                    }
                    err
                })?;
        }
        Ok(())
    }

    fn body(&self, module: usize, body: &mut [Stmt], scope: Scope<'_>) -> Result<(), Diagnostic> {
        walk::statements_mut(
            &mut BodyResolver {
                resolver: self,
                module,
                scope,
            },
            body,
        )
    }
}

struct BodyResolver<'a, 'b, 'c> {
    resolver: &'a Resolver<'b, 'c>,
    module: usize,
    scope: Scope<'a>,
}

impl walk::VisitMut for BodyResolver<'_, '_, '_> {
    type Error = Diagnostic;

    fn statement(&mut self, stmt: &mut Stmt) -> Result<(), Diagnostic> {
        if let StmtKind::NestedFunction(f) = &mut stmt.kind {
            if let Some(p) = f.type_params.first() {
                return Err(Diagnostic::new(p.span,"関数内関数に独自の型パラメータは宣言できません。外側の関数の型パラメータは使えます".into()));
            }
            for p in &mut f.params {
                self.resolver
                    .ty(self.module, &mut p.ty, self.scope, &mut Vec::new())?;
            }
            if let Some(ty) = &mut f.result {
                self.resolver
                    .ty(self.module, ty, self.scope, &mut Vec::new())?;
            }
            return self
                .resolver
                .body(self.module, &mut f.statements, self.scope);
        }
        if let StmtKind::Declare(decl) = &mut stmt.kind {
            self.resolver.declaration(self.module, decl, self.scope)?;
        }
        walk::statement_mut(self, stmt)
    }

    fn catch(&mut self, catch: &mut xb_syntax::Catch) -> Result<(), Diagnostic> {
        if let Some(ty) = &mut catch.ty {
            self.resolver
                .ty(self.module, ty, self.scope, &mut Vec::new())?;
        }
        walk::statements_mut(self, &mut catch.body)
    }
}

fn check_params(params: &[Name]) -> Result<(), Diagnostic> {
    let mut seen = HashSet::new();
    for param in params {
        if !seen.insert(&param.text) {
            return Err(Diagnostic::new(
                param.span,
                "型パラメータが重複しています".into(),
            ));
        }
    }
    Ok(())
}

pub(super) use xb_syntax::enum_members;
