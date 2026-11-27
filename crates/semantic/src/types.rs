use std::collections::{HashMap, HashSet};

use xb_syntax::{Item, Nominal};

use super::*;

pub(super) fn resolve(modules: &[Module<'_>]) -> Result<Vec<Program>, ProjectDiagnostic> {
    let mut names = Vec::with_capacity(modules.len());
    for (index, module) in modules.iter().enumerate() {
        let mut namespace = HashMap::new();
        for (item, decl) in module.program.items.iter().enumerate() {
            if let Item::Alias { name, .. } | Item::Struct { name, .. } | Item::Enum { name, .. } =
                decl
                && namespace.insert(name.text.as_str(), item).is_some()
            {
                return Err(ProjectDiagnostic {
                    module: ModuleId(index),
                    diagnostic: Diagnostic {
                        span: name.span,
                        message: format!("型名が重複しています: {}", name.text),
                    },
                });
            }
        }
        names.push(namespace);
    }
    let resolver = Resolver { modules, names };
    let mut programs = Vec::with_capacity(modules.len());
    for (index, module) in modules.iter().enumerate() {
        let mut program = module.program.clone();
        let check = |diagnostic| ProjectDiagnostic {
            module: ModuleId(index),
            diagnostic,
        };
        for item in &mut program.items {
            match item {
                Item::Alias { ty, .. } => resolver
                    .ty(index, ty, &[], &mut Vec::new())
                    .map_err(check)?,
                Item::Struct {
                    fields,
                    type_params,
                    ..
                } => {
                    check_params(type_params).map_err(check)?;
                    let mut seen = HashSet::new();
                    for (name, ty) in fields {
                        if !seen.insert(name.text.as_str()) {
                            return Err(check(Diagnostic {
                                span: name.span,
                                message: format!("フィールドが重複しています: {}", name.text),
                            }));
                        }
                        resolver
                            .ty(index, ty, type_params, &mut Vec::new())
                            .map_err(check)?;
                    }
                }
                Item::Function(function) => {
                    check_params(&function.type_params).map_err(check)?;
                    for parameter in &mut function.params {
                        resolver
                            .ty(
                                index,
                                &mut parameter.ty,
                                &function.type_params,
                                &mut Vec::new(),
                            )
                            .map_err(check)?;
                    }
                    if let Some(ty) = &mut function.result {
                        resolver
                            .ty(index, ty, &function.type_params, &mut Vec::new())
                            .map_err(check)?;
                    }
                    resolver
                        .body(index, &mut function.statements, &function.type_params)
                        .map_err(check)?;
                }
                Item::Declaration(decl) => resolver.declaration(index, decl, &[]).map_err(check)?,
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
                    diagnostic: Diagnostic {
                        span: name.span,
                        message: "構造体を値として再帰的に含めることはできません".into(),
                    },
                })?;
            }
        }
    }
    Ok(programs)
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
    for (_, ty) in fields {
        if let Type::Struct(id) = ty {
            check_layout(programs, (id.module, id.item), seen, complete)?;
        }
    }
    seen.remove(&id);
    complete.insert(id);
    Ok(())
}

struct Resolver<'a, 'b> {
    modules: &'a [Module<'b>],
    names: Vec<HashMap<&'b str, usize>>,
}

impl Resolver<'_, '_> {
    fn ty(
        &self,
        caller: usize,
        ty: &mut Type,
        params: &[Name],
        active: &mut Vec<(usize, usize)>,
    ) -> Result<(), Diagnostic> {
        match ty {
            Type::Named {
                module,
                name,
                arguments,
            } => {
                if module.is_none()
                    && arguments.is_empty()
                    && let Some(index) = params.iter().position(|param| param.text == name.text)
                {
                    *ty = Type::Param(index);
                    return Ok(());
                }
                for arg in arguments.iter_mut() {
                    self.ty(caller, arg, params, active)?;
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
                    caller
                };
                if let Some(module) = ModuleId(index).standard() {
                    if arguments.is_empty()
                        && let Some(standard) =
                            xb_abi::standard::PublicType::named(module, &name.text)
                    {
                        *ty = Type::Standard(standard);
                        return Ok(());
                    }
                    return Err(unknown(name));
                }
                let namespace = self.names.get(index).ok_or_else(|| unknown(name))?;
                let item = namespace
                    .get(name.text.as_str())
                    .copied()
                    .ok_or_else(|| unknown(name))?;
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
                    } if module.is_none() || *public => {
                        if id.arguments.len() != type_params.len() {
                            return Err(Diagnostic {
                                span: name.span,
                                message: "構造体の型引数の個数が不正です".into(),
                            });
                        }
                        Type::Struct(id)
                    }
                    Item::Enum { .. } if module.is_none() && id.arguments.is_empty() => {
                        Type::Enum(id)
                    }
                    Item::Alias { public, ty, .. }
                        if (module.is_none() || *public) && id.arguments.is_empty() =>
                    {
                        if active.contains(&(index, item)) {
                            return Err(Diagnostic {
                                span: name.span,
                                message: "型エイリアスが循環しています".into(),
                            });
                        }
                        active.push((index, item));
                        let mut ty = ty.clone();
                        // A foreign alias is also checked in its own file. Keep this diagnostic's span local.
                        self.ty(index, &mut ty, &[], active).map_err(|mut error| {
                            if caller != index {
                                error.span = name.span;
                            }
                            error
                        })?;
                        active.pop();
                        ty
                    }
                    _ => {
                        return Err(Diagnostic {
                            span: name.span,
                            message: "公開されていない型です".into(),
                        });
                    }
                };
            }
            Type::Optional(element) => {
                self.ty(caller, element, params, active)?;
                if matches!(**element, Type::Optional(_)) {
                    return Err(Diagnostic {
                        span: Span { start: 0, end: 0 },
                        message: "Optional 型を二重にできません".into(),
                    });
                }
            }
            Type::Array(element, _) | Type::Stream(element) => {
                self.ty(caller, element, params, active)?;
            }
            Type::Dict(key, value) => {
                self.ty(caller, key, params, active)?;
                self.ty(caller, value, params, active)?;
                validate_key(key)?;
            }
            Type::Set(key) => {
                self.ty(caller, key, params, active)?;
                validate_key(key)?;
            }
            Type::Function(args, result) => {
                for arg in args {
                    self.ty(caller, arg, params, active)?;
                }
                if let Some(result) = result {
                    self.ty(caller, result, params, active)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn declaration(
        &self,
        module: usize,
        decl: &mut Declaration,
        params: &[Name],
    ) -> Result<(), Diagnostic> {
        if let Some(ty) = &mut decl.annotation {
            self.ty(module, ty, params, &mut Vec::new())
                .map_err(|mut err| {
                    if err.span.start == err.span.end {
                        err.span = decl.name.span;
                    }
                    err
                })?;
        }
        Ok(())
    }

    fn body(&self, module: usize, body: &mut [Stmt], params: &[Name]) -> Result<(), Diagnostic> {
        for statement in body {
            match &mut statement.kind {
                StmtKind::Declare(decl) => self.declaration(module, decl, params)?,
                StmtKind::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    self.body(module, then_body, params)?;
                    self.body(module, else_body, params)?;
                }
                StmtKind::While { body, .. }
                | StmtKind::For { body, .. }
                | StmtKind::ForIn { body, .. }
                | StmtKind::With { body, .. } => self.body(module, body, params)?,
                StmtKind::Try {
                    body,
                    catches,
                    finally,
                } => {
                    self.body(module, body, params)?;
                    for catch in catches {
                        if let Some(ty) = &mut catch.ty {
                            self.ty(module, ty, params, &mut Vec::new())?;
                        }
                        self.body(module, &mut catch.body, params)?;
                    }
                    if let Some(finally) = finally {
                        self.body(module, finally, params)?;
                    }
                }
                StmtKind::Switch {
                    cases, fallback, ..
                } => {
                    for case in cases {
                        self.body(module, &mut case.body, params)?;
                    }
                    self.body(module, fallback, params)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn check_params(params: &[Name]) -> Result<(), Diagnostic> {
    let mut seen = HashSet::new();
    for param in params {
        if !seen.insert(&param.text) {
            return Err(Diagnostic {
                span: param.span,
                message: "型パラメータが重複しています".into(),
            });
        }
    }
    Ok(())
}

fn validate_key(key: &Type) -> Result<(), Diagnostic> {
    if matches!(key, Type::Param(_)) {
        return Ok(());
    }
    collections::require_key(key, Span { start: 0, end: 0 })
}

pub(super) fn enum_members(
    members: &[(Name, Option<Expr>)],
) -> Result<HashMap<String, i64>, Diagnostic> {
    let mut names = HashMap::new();
    let mut values = HashSet::new();
    let mut next = Some(0);
    for (name, expr) in members {
        let value = if let Some(expr) = expr {
            enum_number(expr, &names)?
        } else {
            next.ok_or_else(|| Diagnostic {
                span: name.span,
                message: "列挙値が int の範囲外です".into(),
            })?
        };
        if !values.insert(value) || names.insert(name.text.clone(), value).is_some() {
            return Err(Diagnostic {
                span: name.span,
                message: "列挙値の名前または内部値が重複しています".into(),
            });
        }
        next = value.checked_add(1);
    }
    Ok(names)
}

fn enum_number(expr: &Expr, names: &HashMap<String, i64>) -> Result<i64, Diagnostic> {
    let error = || Diagnostic {
        span: expr.span,
        message: "列挙値には範囲内の整数定数が必要です".into(),
    };
    match &expr.kind {
        ExprKind::Int(n) => Ok(*n),
        ExprKind::Name(name) => names.get(&name.text).copied().ok_or_else(error),
        ExprKind::Unary(UnaryOp::Negate, value) => {
            enum_number(value, names)?.checked_neg().ok_or_else(error)
        }
        ExprKind::Binary(BinaryOp::Add, lhs, rhs) => enum_number(lhs, names)?
            .checked_add(enum_number(rhs, names)?)
            .ok_or_else(error),
        _ => Err(error()),
    }
}
