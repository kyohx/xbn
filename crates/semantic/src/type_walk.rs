//! Structural operations on types, shared by substitution and type-argument resolution.
use super::*;

pub(super) fn map_children<E>(
    ty: &Type,
    mut map: impl FnMut(&Type) -> Result<Type, E>,
) -> Result<Type, E> {
    Ok(match ty {
        Type::Array(inner, rank) => Type::Array(Box::new(map(inner)?), *rank),
        Type::Optional(inner) => Type::Optional(Box::new(map(inner)?)),
        Type::SharedStruct(inner) => Type::SharedStruct(Box::new(map(inner)?)),
        Type::Set(inner) => Type::Set(Box::new(map(inner)?)),
        Type::Stream(inner) => Type::Stream(Box::new(map(inner)?)),
        Type::Thread(kind, inner) => Type::Thread(*kind, Box::new(map(inner)?)),
        Type::Dict(key, value) => Type::Dict(Box::new(map(key)?), Box::new(map(value)?)),
        Type::Function(params, result) => Type::Function(
            params.iter().map(&mut map).collect::<Result<_, _>>()?,
            result
                .as_deref()
                .map(|ty| map(ty).map(Box::new))
                .transpose()?,
        ),
        Type::Struct(id) => {
            let mut id = id.clone();
            id.arguments = id.arguments.iter().map(map).collect::<Result<_, _>>()?;
            Type::Struct(id)
        }
        Type::Named {
            module,
            name,
            arguments,
        } => Type::Named {
            module: module.clone(),
            name: name.clone(),
            arguments: arguments.iter().map(map).collect::<Result<_, _>>()?,
        },
        Type::Int
        | Type::Float
        | Type::Bool
        | Type::Void
        | Type::Null
        | Type::String
        | Type::Byte
        | Type::Bytes
        | Type::Standard(_)
        | Type::Exception(_)
        | Type::Param(_)
        | Type::NativeReference(_)
        | Type::Enum(_) => ty.clone(),
    })
}

pub(super) fn children(ty: &Type) -> impl Iterator<Item = &Type> {
    let (first, last): (&[Type], Option<&Type>) = match ty {
        Type::Array(inner, _)
        | Type::Optional(inner)
        | Type::Set(inner)
        | Type::Stream(inner)
        | Type::Thread(_, inner)
        | Type::SharedStruct(inner) => (std::slice::from_ref(inner), None),
        Type::Dict(key, value) => (std::slice::from_ref(key), Some(value)),
        Type::Function(params, result) => (params, result.as_deref()),
        Type::Struct(id) => (&id.arguments, None),
        Type::Named { arguments, .. } => (arguments, None),
        Type::Int
        | Type::Float
        | Type::Bool
        | Type::Void
        | Type::Null
        | Type::String
        | Type::Byte
        | Type::Bytes
        | Type::Standard(_)
        | Type::Exception(_)
        | Type::Param(_)
        | Type::NativeReference(_)
        | Type::Enum(_) => (&[], None),
    };
    first.iter().chain(last)
}

#[derive(Clone, Copy)]
pub(super) enum KeyMode {
    Generic,
    Concrete,
}

/// Declaration resolution permits key parameters until a generic type is instantiated.
pub(super) fn validate_outer(ty: &Type, span: Span, mode: KeyMode) -> Result<(), Diagnostic> {
    match ty {
        Type::SharedStruct(inner) if !matches!(**inner, Type::Struct(_)) => Err(Diagnostic::new(
            span,
            "共有参照型には構造体の型名が必要です".into(),
        )),
        Type::Optional(inner) if matches!(**inner, Type::Optional(_)) => Err(Diagnostic::new(
            span,
            "Optional 型を二重にできません".into(),
        )),
        Type::Set(key) | Type::Dict(key, _) => {
            if matches!(mode, KeyMode::Generic) && matches!(**key, Type::Param(_)) {
                Ok(())
            } else {
                collections::require_key(key, span)
            }
        }
        _ => Ok(()),
    }
}

pub(super) fn validate(ty: &Type, span: Span) -> Result<(), Diagnostic> {
    validate_outer(ty, span, KeyMode::Concrete)?;
    for child in children(ty) {
        validate(child, span)?;
    }
    Ok(())
}
