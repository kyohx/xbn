use xb_syntax::Function;

use super::*;

#[derive(Clone)]
pub(super) struct Instance {
    pub module: ModuleId,
    pub ast: Function,
    pub args: Vec<Type>,
    pub id: FunctionId,
    pub required: usize,
    pub lineage: Vec<(ModuleId, usize)>,
}

#[derive(Default)]
pub(super) struct Instances {
    pub next: usize,
    pub items: Vec<Instance>,
    pub active: Vec<(ModuleId, usize)>,
}

pub(super) fn substitute(ty: &Type, args: &[Type]) -> Type {
    match ty {
        Type::Param(id) => args[*id].clone(),
        Type::Array(element, rank) => Type::Array(Box::new(substitute(element, args)), *rank),
        Type::Optional(inner) => Type::Optional(Box::new(substitute(inner, args))),
        Type::Set(inner) => Type::Set(Box::new(substitute(inner, args))),
        Type::Stream(inner) => Type::Stream(Box::new(substitute(inner, args))),
        Type::Dict(key, value) => Type::Dict(
            Box::new(substitute(key, args)),
            Box::new(substitute(value, args)),
        ),
        Type::Function(params, result) => Type::Function(
            params.iter().map(|param| substitute(param, args)).collect(),
            result
                .as_deref()
                .map(|result| Box::new(substitute(result, args))),
        ),
        Type::Struct(id) => {
            let mut id = id.clone();
            id.arguments = id.arguments.iter().map(|ty| substitute(ty, args)).collect();
            Type::Struct(id)
        }
        _ => ty.clone(),
    }
}

pub(super) fn fill(pattern: &Type, actual: &Type, slots: &mut [Option<Type>]) -> bool {
    match (pattern, actual) {
        (Type::Param(id), actual) if !matches!(actual, Type::Void | Type::Null) => {
            match &mut slots[*id] {
                Some(ty) => ty == actual,
                slot @ None => {
                    *slot = Some(actual.clone());
                    true
                }
            }
        }
        (Type::Param(_), _) => false,
        (Type::Array(a, left), Type::Array(b, right)) if left == right => fill(a, b, slots),
        (Type::Optional(a), Type::Optional(b))
        | (Type::Set(a), Type::Set(b))
        | (Type::Stream(a), Type::Stream(b)) => fill(a, b, slots),
        (Type::Dict(ak, av), Type::Dict(bk, bv)) => fill(ak, bk, slots) && fill(av, bv, slots),
        (Type::Struct(a), Type::Struct(b)) if a.module == b.module && a.item == b.item => a
            .arguments
            .iter()
            .zip(&b.arguments)
            .all(|(a, b)| fill(a, b, slots)),
        (Type::Function(a, ar), Type::Function(b, br)) if a.len() == b.len() => {
            a.iter().zip(b).all(|(a, b)| fill(a, b, slots))
                && match (ar, br) {
                    (Some(a), Some(b)) => fill(a, b, slots),
                    (None, None) => true,
                    _ => false,
                }
        }
        _ => !has_param(pattern),
    }
}

fn has_param(ty: &Type) -> bool {
    match ty {
        Type::Param(_) => true,
        Type::Array(ty, _) | Type::Optional(ty) | Type::Set(ty) | Type::Stream(ty) => has_param(ty),
        Type::Dict(a, b) => has_param(a) || has_param(b),
        Type::Struct(id) => id.arguments.iter().any(has_param),
        Type::Function(args, result) => {
            args.iter().any(has_param) || result.as_deref().is_some_and(has_param)
        }
        _ => false,
    }
}

pub(super) fn validate(ty: &Type, span: Span) -> Result<(), Diagnostic> {
    match ty {
        Type::Array(inner, _) | Type::Stream(inner) => validate(inner, span)?,
        Type::Optional(inner) => {
            if matches!(**inner, Type::Optional(_)) {
                return Err(Diagnostic {
                    span,
                    message: "Optional 型を二重にできません".into(),
                });
            }
            validate(inner, span)?;
        }
        Type::Set(key) => collections::require_key(key, span)?,
        Type::Dict(key, value) => {
            collections::require_key(key, span)?;
            validate(value, span)?;
        }
        Type::Function(params, result) => {
            for param in params {
                validate(param, span)?;
            }
            if let Some(result) = result {
                validate(result, span)?;
            }
        }
        Type::Struct(id) => {
            for arg in &id.arguments {
                validate(arg, span)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn specialize_body(body: &mut [Stmt], args: &[Type]) {
    for statement in body {
        match &mut statement.kind {
            StmtKind::Declare(declaration) => {
                if let Some(ty) = &mut declaration.annotation {
                    *ty = substitute(ty, args);
                }
            }
            StmtKind::If {
                then_body,
                else_body,
                ..
            } => {
                specialize_body(then_body, args);
                specialize_body(else_body, args);
            }
            StmtKind::For { body, .. }
            | StmtKind::ForIn { body, .. }
            | StmtKind::While { body, .. }
            | StmtKind::With { body, .. } => specialize_body(body, args),
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                specialize_body(body, args);
                for catch in catches {
                    if let Some(ty) = &mut catch.ty {
                        *ty = substitute(ty, args);
                    }
                    specialize_body(&mut catch.body, args);
                }
                if let Some(finally) = finally {
                    specialize_body(finally, args);
                }
            }
            StmtKind::Switch {
                cases, fallback, ..
            } => {
                for case in cases {
                    specialize_body(&mut case.body, args);
                }
                specialize_body(fallback, args);
            }
            _ => {}
        }
    }
}
