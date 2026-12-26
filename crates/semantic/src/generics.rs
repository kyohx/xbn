use xb_syntax::Function;

use super::*;

#[derive(Clone)]
pub(super) struct Instance {
    pub module: ModuleId,
    pub ast: Function,
    pub args: Vec<Type>,
    pub id: FunctionId,
    pub required: usize,
    pub kind: project::FunctionKind,
    pub lineage: Vec<(ModuleId, usize)>,
}

#[derive(Clone)]
pub(super) struct ContractWrapper {
    pub id: FunctionId,
    pub target: FunctionId,
    pub signature: usize,
    pub owner: Type,
    pub arity: usize,
}

#[derive(Default)]
pub(super) struct Instances {
    pub next: usize,
    pub items: Vec<Instance>,
    pub contract_wrappers: Vec<ContractWrapper>,
    pub codecs: Vec<super::json_codec::Codec>,
    pub active: Vec<(ModuleId, usize)>,
}

pub(super) fn substitute(ty: &Type, args: &[Type]) -> Type {
    if let Type::Param(id) = ty {
        args[*id].clone()
    } else {
        type_walk::map_children(ty, |child| {
            Ok::<_, std::convert::Infallible>(substitute(child, args))
        })
        .unwrap()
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

pub(super) fn has_param(ty: &Type) -> bool {
    matches!(ty, Type::Param(_)) || type_walk::children(ty).any(has_param)
}

pub(super) use crate::type_walk::validate;

pub(super) fn specialize_body(body: &mut [Stmt], args: &[Type]) {
    struct Specialize<'a>(&'a [Type]);

    impl walk::VisitMut for Specialize<'_> {
        type Error = std::convert::Infallible;

        fn statement(&mut self, stmt: &mut Stmt) -> Result<(), Self::Error> {
            if let StmtKind::Declare(declaration) = &mut stmt.kind
                && let Some(ty) = &mut declaration.annotation
            {
                *ty = substitute(ty, self.0);
            }
            walk::statement_mut(self, stmt)
        }

        fn catch(&mut self, catch: &mut xb_syntax::Catch) -> Result<(), Self::Error> {
            if let Some(ty) = &mut catch.ty {
                *ty = substitute(ty, self.0);
            }
            walk::statements_mut(self, &mut catch.body)
        }
    }

    walk::statements_mut(&mut Specialize(args), body).unwrap();
}
