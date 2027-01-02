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
    pub arguments: Vec<Type>,
    pub owner: Type,
    pub arity: usize,
}

pub(super) struct ThreadDefault {
    pub module: ModuleId,
    pub result: Type,
    pub argument: Type,
    pub default: Expr,
    pub type_params: Vec<Name>,
    pub applied: Vec<Type>,
    pub wrapper: HirExpr,
}

#[derive(Default)]
pub(super) struct Instances {
    pub next: usize,
    pub uses_threads: bool,
    pub thread_defaults: std::collections::BTreeMap<usize, ThreadDefault>,
    pub thread_default_ids: HashMap<(usize, usize, usize), FunctionId>,
    pub nested: std::collections::BTreeMap<usize, HirFunction>,
    pub nested_arities: HashMap<usize, usize>,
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
        (Type::SharedStruct(a), Type::SharedStruct(b)) => fill(a, b, slots),
        (Type::Thread(ak, a), Type::Thread(bk, b)) if ak == bk => fill(a, b, slots),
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

/// The interface's type arguments may fill only slots not already determined
/// from the call's actual arguments. Candidate matching is exact, including
/// nested types and nominal declaration identity.
fn match_contract(
    pattern: &types::Contract,
    candidate: &types::Contract,
    slots: &mut [Option<Type>],
) -> bool {
    if pattern.decl != candidate.decl || pattern.arguments.len() != candidate.arguments.len() {
        return false;
    }
    for (p, a) in pattern.arguments.iter().zip(&candidate.arguments) {
        if !fill(p, a, slots) {
            return false;
        }
    }
    // fill() ignores non-parametric subexpressions because ordinary call
    // typing allows promotions. A declared contract instead requires equality.
    let args: Vec<_> = slots
        .iter()
        .map(|t| t.clone().unwrap_or(Type::Void))
        .collect();
    pattern.substituted(&args) == *candidate
}

pub(super) fn function_bounds<'w>(
    world: &'w World<'_>,
    f: &project::DeclaredFunction<'_>,
) -> Option<(types::DeclId, &'w [Option<types::Contract>])> {
    let &id = world.template_owners.get(&f.source_key())?;
    Some((id, world.contracts.bounds.get(&id)?.as_slice()))
}

/// Type parameters needed to prove every bound, including the unbounded
/// parameters appearing as type arguments of another parameter's contract.
pub(super) fn proof_slots(bounds: &[Option<types::Contract>]) -> Vec<bool> {
    fn mark(ty: &Type, needed: &mut [bool]) {
        if let Type::Param(i) = ty {
            needed[*i] = true;
        }
        for child in type_walk::children(ty) {
            mark(child, needed);
        }
    }
    let mut needed = vec![false; bounds.len()];
    for (i, bound) in bounds.iter().enumerate() {
        if let Some(bound) = bound {
            needed[i] = true;
            for ty in &bound.arguments {
                mark(ty, &mut needed);
            }
        }
    }
    needed
}

/// Preserve contract-derived type arguments when specializing a checked
/// template. A concrete actual may implement more contracts than promised by
/// its caller's bound; those extra contracts cannot affect the inferred type.
pub(super) fn complete_call_contract_inference(
    a: &Analyzer<'_, '_>,
    f: &project::DeclaredFunction<'_>,
    slots: &mut Vec<Option<Type>>,
    span: Span,
) -> Result<(), Diagnostic> {
    if !function_bounds(a.world, f)
        .is_some_and(|(_, bounds)| bounds.iter().flatten().any(|b| !b.arguments.is_empty()))
    {
        return Ok(());
    }
    let key = (a.module.0, span.start, f.source_key());
    let abstract_call = a.world.abstract_bounds.borrow().is_some();
    if !abstract_call && !a.applied.is_empty() {
        if let Some(fixed) = a.world.inferred_contract_sites.borrow().get(&key) {
            for (slot, fixed) in slots.iter_mut().zip(fixed) {
                if let Some(ty) = fixed {
                    let ty = substitute(ty, a.applied);
                    if slot.as_ref().is_some_and(|known| *known != ty) {
                        return Err(Diagnostic::new(
                            span,
                            "型引数の推論が呼び出し元のインターフェース制約と一致しません".into(),
                        ));
                    }
                    *slot = Some(ty);
                }
            }
        }
        return complete_contract_inference(a, f, slots, span);
    }
    let before = abstract_call.then(|| slots.clone());
    complete_contract_inference(a, f, slots, span)?;
    if let Some(before) = before {
        let fixed: Vec<_> = before
            .iter()
            .zip(slots.iter())
            .map(|(old, new)| old.is_none().then(|| new.clone()).flatten())
            .collect();
        if fixed.iter().any(Option::is_some) {
            a.world
                .inferred_contract_sites
                .borrow_mut()
                .insert(key, fixed);
        }
    }
    Ok(())
}

/// Complete argument-based inference using the known receiver declarations.
/// Constraints may refer to the same unknown parameter; solve them together
/// before deciding whether a candidate is unique.
pub(super) fn complete_contract_inference(
    a: &Analyzer<'_, '_>,
    f: &project::DeclaredFunction<'_>,
    slots: &mut Vec<Option<Type>>,
    span: Span,
) -> Result<(), Diagnostic> {
    let world = a.world;
    let Some((owner, bounds)) = function_bounds(world, f) else {
        return Ok(());
    };
    if !bounds.iter().flatten().any(|b| !b.arguments.is_empty()) {
        return Ok(());
    }
    // Explicit arguments and ordinary argument typing already determine every
    // slot in this common case. The usual exact bound check is sufficient.
    if proof_slots(bounds)
        .iter()
        .zip(slots.iter())
        .all(|(needed, t)| !needed || t.is_some())
    {
        return Ok(());
    }
    let callers = world.abstract_bounds.borrow();
    let callers = callers.as_deref().unwrap_or(&[]);
    struct Search<'a> {
        contracts: &'a types::InterfaceContracts,
        caller: &'a [Option<types::Contract>],
        bounds: &'a [Option<types::Contract>],
        owner: types::DeclId,
        span: Span,
        solutions: Vec<(Vec<Option<Type>>, Vec<&'a types::Contract>)>,
        error: Option<Diagnostic>,
        work: usize,
        pending: Vec<(Vec<Option<Type>>, Vec<bool>, Vec<&'a types::Contract>)>,
    }
    impl<'a> Search<'a> {
        fn visit(
            &mut self,
            slots: Vec<Option<Type>>,
            mut done: Vec<bool>,
            trace: Vec<&'a types::Contract>,
        ) {
            // Identical inferred type tuples are the same specialization.
            let mut best: Option<(usize, Vec<(Vec<Option<Type>>, &'a types::Contract)>)> = None;
            for (i, bound) in self.bounds.iter().enumerate() {
                let Some(bound) = bound.as_ref().filter(|_| !done[i]) else {
                    continue;
                };
                let Some(receiver) = &slots[i] else {
                    continue;
                };
                let candidates: &[types::Contract] = match receiver {
                    ty if ty.member_nominal().is_some() => {
                        let n = ty.member_nominal().unwrap();
                        self.contracts
                            .implements
                            .get(&(n.module, n.item))
                            .map_or(&[], Vec::as_slice)
                    }
                    Type::Param(i) => self
                        .caller
                        .get(*i)
                        .and_then(Option::as_ref)
                        .map_or(&[], std::slice::from_ref),
                    ty if bound.decl == context_manager::ID => {
                        context_manager::native(ty).map_or(&[], std::slice::from_ref)
                    }
                    _ => &[],
                };
                let mut alternatives = Vec::new();
                for candidate in candidates.iter().filter(|c| c.decl == bound.decl) {
                    // Bound the total number of copied slots as well as
                    // visited states. Supplying explicit types avoids search.
                    self.work = self.work.saturating_add(slots.len().max(1));
                    if self.work > MAX_INFERENCE_WORK {
                        return;
                    }
                    let mut inferred = slots.clone();
                    if match_contract(bound, candidate, &mut inferred) {
                        alternatives.push((inferred, candidate));
                    }
                }
                if alternatives.is_empty() {
                    self.error = Some(Diagnostic::new(
                        self.span,
                        format!(
                            "型 `{receiver}` は要求されたインターフェース `{}` を実装していません",
                            self.contracts.describe(bound)
                        ),
                    ));
                    return;
                }
                if best
                    .as_ref()
                    .is_none_or(|(_, old)| alternatives.len() < old.len())
                {
                    best = Some((i, alternatives));
                }
            }
            if let Some((i, alternatives)) = best {
                done[i] = true;
                for (next, candidate) in alternatives.into_iter().rev() {
                    let mut trace = trace.clone();
                    trace.push(candidate);
                    self.pending.push((next, done.clone(), trace));
                }
                return;
            }
            if done.iter().any(|v| !*v) {
                self.error = Some(Diagnostic::new(
                    self.span,
                    "型引数の推論に必要な契約の実装型が不明です。型引数を明示してください".into(),
                ));
                return;
            }
            let args: Vec<_> = slots
                .iter()
                .map(|t| t.clone().unwrap_or(Type::Void))
                .collect();
            if let Err(error) =
                self.contracts
                    .check_arguments(self.owner, &args, self.caller, self.span)
            {
                self.error = Some(error);
                return;
            }
            if self.solutions.iter().all(|(old, _)| *old != slots) {
                self.solutions.push((slots, trace));
            }
        }
    }
    // Ordinary (non-generic) bounds cannot themselves infer a slot. They are
    // still checked against each completed tuple before accepting a solution.
    let done = bounds
        .iter()
        .map(|b| b.as_ref().is_none_or(|b| b.arguments.is_empty()))
        .collect();
    // A wide declaration must not recurse on the Rust stack, and an
    // adversarial set of candidate tuples must not grow without a bound.
    const MAX_INFERENCE_WORK: usize = 262_144;
    let mut search = Search {
        contracts: &world.contracts,
        caller: callers,
        bounds,
        owner,
        span,
        solutions: Vec::new(),
        error: None,
        work: 0,
        pending: vec![(slots.clone(), done, Vec::new())],
    };
    while let Some((candidate, done, trace)) = search.pending.pop() {
        search.work = search.work.saturating_add(bounds.len().max(1));
        if search.work > MAX_INFERENCE_WORK {
            break;
        }
        search.visit(candidate, done, trace);
        if search.solutions.len() >= 2 || search.work > MAX_INFERENCE_WORK {
            break;
        }
    }
    if search.work > MAX_INFERENCE_WORK {
        return Err(Diagnostic::new(
            span,
            "契約の型引数の推論候補が多すぎます。型引数を明示してください".into(),
        ));
    }
    match search.solutions.as_mut_slice() {
        [(only, _)] => {
            *slots = std::mem::take(only);
            Ok(())
        }
        [] => Err(search
            .error
            .unwrap_or_else(|| Diagnostic::new(span, "型引数を推論できません".into()))),
        [(_, left), (_, right), ..] => {
            let trace = |items: &[&types::Contract]| {
                items
                    .iter()
                    .map(|c| world.describe_candidate(a.module, c))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            Err(Diagnostic::new(
                span,
                format!(
                    "契約の型引数の推論が曖昧です: {} / {}。型引数を明示してください",
                    trace(left),
                    trace(right)
                ),
            ))
        }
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
            if let StmtKind::NestedFunction(f) = &mut stmt.kind {
                for p in &mut f.params {
                    p.ty = substitute(&p.ty, self.0);
                }
                if let Some(ty) = &mut f.result {
                    *ty = substitute(ty, self.0);
                }
                specialize_body(&mut f.statements, self.0);
            }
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

#[cfg(test)]
#[path = "generic_contract_inference_tests.rs"]
mod tests;
