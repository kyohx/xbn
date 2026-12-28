//! An unconstrained template retains XBN's existing per-specialization checks.
//! Only calls crossing into a constrained declaration need a guarantee before
//! specialization. Keep symbolic local types so copying a parameter to a local
//! cannot manufacture that guarantee.
use super::*;
use xb_syntax::{Function, InterpolationPart};

// A result that can only be typed after specialization carries no guarantee.
const UNKNOWN: Type = Type::Param(usize::MAX);

pub(super) fn check(
    world: &World<'_>,
    module: ModuleId,
    f: &Function,
    kind: &project::FunctionKind,
) -> Result<(), Diagnostic> {
    let mut a = Analyzer::new(world, module, Type::Void);
    a.prepare_nested(
        f,
        matches!(
            kind,
            project::FunctionKind::Method(_) | project::FunctionKind::ExplicitConstructor
        ),
    )?;
    a.type_arguments = f
        .type_params
        .iter()
        .enumerate()
        .map(|(i, n)| (n.text.clone(), Type::Param(i)))
        .collect();
    // Explicit initializers keep field defaults outside the function AST.
    // Only earlier defaulted fields are in scope here, not init parameters.
    if matches!(kind, project::FunctionKind::ExplicitConstructor)
        && let Some(Type::Struct(owner)) = &f.result
    {
        let fields = world.field_declarations(owner);
        let mut defaults = Analyzer::new(world, module, Type::Void);
        defaults.type_arguments = a.type_arguments.clone();
        defaults.member_owner = Some((owner.module, owner.item));
        defaults.unavailable_fields = fields.iter().map(|f| f.name.text.clone()).collect();
        for field in fields {
            if let Some(expr) = &field.default {
                scan_expr(&defaults, expr)?;
                defaults.unavailable_fields.remove(&field.name.text);
                defaults.declare_local(&field.name, field.ty.clone(), true)?;
            }
        }
    }
    for p in &f.params {
        if let Some(e) = &p.default {
            scan_expr(&a, e)?;
        }
        a.declare_local(&p.name, p.ty.clone(), true)?;
    }
    let owner = match kind {
        project::FunctionKind::Method(ty) => Some(ty),
        project::FunctionKind::ExplicitConstructor => f.result.as_ref(),
        _ => None,
    };
    if let Some(Type::Struct(owner)) = owner {
        a.member_owner = Some((owner.module, owner.item));
        let name = Name {
            text: "self".into(),
            span: f.name.span,
        };
        a.receiver = Some(a.declare_local(&name, Type::Struct(owner.clone()), true)?);
    }
    scan_body(&mut a, &f.statements).map(|_| ())
}

fn scoped(
    a: &mut Analyzer<'_, '_>,
    name: Option<(&Name, Type)>,
    body: &[Stmt],
) -> Result<Vec<HirStmt>, Diagnostic> {
    a.scopes.push(HashMap::new());
    if let Some((n, ty)) = name {
        a.declare_local(n, ty, true)?;
    }
    let result = scan_body(a, body);
    a.scopes.pop();
    result
}

fn scan_body(a: &mut Analyzer<'_, '_>, body: &[Stmt]) -> Result<Vec<HirStmt>, Diagnostic> {
    // Only keep control flow. Reuse the normal HIR reachability rules (including
    // known loop bounds and duplicate switch cases) when joining Optional facts.
    // No expression or statement in this skeleton is emitted.
    let mut flow = Vec::new();
    for stmt in body {
        match &stmt.kind {
            StmtKind::NestedFunction(f) => {
                // The body has its own control flow; only its contract obligations escape.
                a.bind_nested_proof(f);
                let facts = a.facts.borrow().clone();
                a.scopes.push(HashMap::new());
                for p in &f.params {
                    if let Some(e) = &p.default {
                        scan_expr(a, e)?;
                    }
                    a.declare_local(&p.name, p.ty.clone(), true)?;
                }
                scan_body(a, &f.statements)?;
                a.scopes.pop();
                a.facts.replace(facts);
            }
            StmtKind::Declare(d) => {
                scan_expr(a, &d.value)?;
                let ty = d
                    .annotation
                    .clone()
                    .or_else(|| evidence_type(a, &d.value))
                    .unwrap_or(UNKNOWN);
                // Preserve constant control conditions and proven implicit Some.
                // A deferred initializer may still have a guaranteed payload.
                let mut is_some = false;
                if d.constant || matches!(&ty, Type::Optional(_)) {
                    if let Ok(v) = a.initializer(d) {
                        if d.constant
                            && let Ok(value) = evaluate_constant(&v)
                        {
                            a.declare(
                                &d.name,
                                Binding {
                                    ty: v.ty,
                                    value: BindingValue::Constant(value),
                                },
                            )?;
                            continue;
                        }
                        is_some = matches!(
                            v.kind,
                            HirExprKind::Call {
                                callee: Callee::Builtin(Operation::OptionalSome),
                                ..
                            }
                        );
                    } else if let Type::Optional(inner) = &ty {
                        is_some = !generics::has_param(inner)
                            && evidence_type(a, &d.value).as_ref() == Some(inner);
                    }
                }
                let local = a.declare_local(&d.name, ty, true)?;
                if is_some {
                    a.facts.get_mut().insert(local);
                }
            }
            StmtKind::Return(Some(x)) | StmtKind::Throw(x) => {
                scan_expr(a, x)?;
                flow.push(HirStmt::Return(None));
            }
            StmtKind::Yield(x) => scan_expr(a, x)?,
            StmtKind::Call(x) => {
                scan_expr(a, x)?;
                // Only a direct call to the built-in exit terminates the flow.
                if let ExprKind::Call { target, .. } = &x.kind
                    && let Some((Some(module), name, _)) = named_target(a, target)?
                    && name.text == "exit"
                    && a.world.standard_module(a.module, module)
                        == Some(xb_abi::standard::Module::System)
                {
                    flow.push(HirStmt::Return(None));
                }
            }
            StmtKind::Assign { target, value, .. } => {
                scan_expr(a, target)?;
                scan_expr(a, value)?;
                if let ExprKind::Name(name) = &target.kind
                    && let Some(Binding {
                        value: BindingValue::Local { id, .. },
                        ..
                    }) = a.resolve(name)?
                {
                    a.facts.get_mut().remove(&id);
                }
            }
            StmtKind::Print(args) => {
                for e in &args.values {
                    scan_expr(a, e)?;
                }
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                let mut outcomes = Vec::with_capacity(branches.len());
                let mut checked = Vec::with_capacity(branches.len());
                for b in branches {
                    scan_expr(a, &b.condition)?;
                    let condition = flow_value(a, &b.condition, Type::Bool);
                    let (yes, no) = a.condition_facts(&b.condition)?;
                    a.facts.replace(yes);
                    let branch = scoped(a, None, &b.body)?;
                    outcomes.push((
                        flow::known_bool(&condition),
                        (a.facts.replace(no), flow::can_fall_through(&branch)),
                    ));
                    checked.push(HirIfBranch {
                        condition,
                        body: branch,
                    });
                }
                let else_body = scoped(a, None, else_body)?;
                let tail = (a.facts.take(), flow::can_fall_through(&else_body));
                let (facts, _) = outcomes.into_iter().rev().fold(tail, |tail, (known, yes)| {
                    conditional::merge_branch(known, yes, tail)
                });
                a.facts.replace(facts);
                flow.push(HirStmt::If {
                    branches: checked,
                    else_body,
                });
            }
            StmtKind::While { condition, body } => {
                a.invalidate_writes(body);
                scan_expr(a, condition)?;
                let condition_hir = flow_value(a, condition, Type::Bool);
                let (yes, no) = a.condition_facts(condition)?;
                a.facts.replace(yes);
                a.loop_exits.push(vec![]);
                let body = scoped(a, None, body)?;
                let mut exits = a.loop_exits.pop().unwrap();
                if !matches!(condition_hir.kind, HirExprKind::Bool(true)) {
                    exits.push(no);
                }
                flow.push(HirStmt::While {
                    condition: condition_hir,
                    body,
                });
                a.facts.replace(
                    exits
                        .into_iter()
                        .reduce(|a, b| optional::intersect(a, &b))
                        .unwrap_or_default(),
                );
            }
            StmtKind::For {
                name,
                start,
                end,
                step,
                body,
            } => {
                for e in [Some(start), Some(end), step.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    scan_expr(a, e)?;
                }
                let start = flow_value(a, start, Type::Int);
                let end = flow_value(a, end, Type::Int);
                let step = step.as_ref().map_or_else(
                    || collections::integer(1, stmt.span),
                    |e| flow_value(a, e, Type::Int),
                );
                flow.push(HirStmt::For {
                    local: LocalId(0),
                    start,
                    end,
                    step,
                    body: scan_for(a, name, Type::Int, body)?,
                });
            }
            StmtKind::ForIn {
                name,
                iterable,
                body,
            } => {
                scan_expr(a, iterable)?;
                let ty = match evidence_type(a, iterable) {
                    Some(Type::Array(t, _) | Type::Set(t) | Type::Stream(t)) => *t,
                    Some(Type::Bytes) => Type::Byte,
                    _ => UNKNOWN,
                };
                scan_for(a, name, ty, body)?;
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                a.invalidate_writes(body);
                for c in catches {
                    a.invalidate_writes(&c.body);
                }
                if let Some(b) = finally {
                    a.invalidate_writes(b);
                }
                let entry = a.facts.borrow().clone();
                let body = scoped(a, None, body)?;
                let mut checked = Vec::with_capacity(catches.len());
                for c in catches {
                    a.facts.replace(entry.clone());
                    let kind = if let Some(Type::Exception(kind)) = &c.ty {
                        *kind
                    } else {
                        ExceptionKind::Error
                    };
                    let body = scoped(a, Some((&c.name, Type::Exception(kind))), &c.body)?;
                    checked.push(HirCatch {
                        kind,
                        local: LocalId(0),
                        body,
                    });
                }
                a.facts.replace(entry.clone());
                let finally = finally.as_ref().map(|b| scoped(a, None, b)).transpose()?;
                a.facts.replace(entry);
                flow.push(HirStmt::Try {
                    body,
                    catches: checked,
                    finally,
                });
            }
            StmtKind::With {
                name,
                resource,
                body,
            } => {
                scan_expr(a, resource)?;
                let ty = evidence_type(a, resource).unwrap_or(UNKNOWN);
                let bound = if let Some(c) = a.world.contracts.context_manager(&ty, &[]) {
                    c.arguments[0].clone()
                } else if matches!(ty, Type::Param(_)) {
                    // Unconstrained templates could already close native handles.
                    // At this site, specialization must use the native identity binding.
                    a.world
                        .native_only_with
                        .borrow_mut()
                        .insert((a.module.0, resource.span.start));
                    ty
                } else {
                    return Err(Diagnostic::new(
                        resource.span,
                        "`with` の管理対象には組み込みの ContextManager[T] の実装または型制約が必要です".into(),
                    ));
                };
                flow.extend(scoped(a, Some((name, bound)), body)?);
            }
            StmtKind::Switch {
                target,
                cases,
                fallback,
            } => {
                scan_expr(a, target)?;
                let mut target = flow_value(a, target, UNKNOWN);
                for c in cases {
                    a.invalidate_writes(&c.body);
                }
                a.invalidate_writes(fallback);
                let entry = a.facts.borrow().clone();
                let mut checked = Vec::with_capacity(cases.len());
                let mut all_known = true;
                for c in cases {
                    let mut candidates = Vec::new();
                    for e in &c.candidates {
                        scan_expr(a, e)?;
                        let candidate = a.expression(e, true, None).ok().and_then(|mut v| {
                            promote(&mut v, &target.ty);
                            (v.ty == target.ty)
                                .then(|| evaluate_constant(&v).ok())
                                .flatten()
                        });
                        if let Some(value) = candidate {
                            candidates.push(value);
                        } else {
                            all_known = false;
                        }
                    }
                    let body = scoped(a, None, &c.body)?;
                    checked.push(HirCase { candidates, body });
                    a.facts.replace(entry.clone());
                }
                if !all_known {
                    // A deferred case may match. Keep all branches reachable.
                    target.kind = HirExprKind::Local(LocalId(0));
                    for (i, case) in checked.iter_mut().enumerate() {
                        case.candidates = vec![ConstantValue::Word(i as i64)];
                    }
                }
                let fallback = scoped(a, None, fallback)?;
                a.facts.replace(entry);
                flow.push(HirStmt::Switch {
                    target,
                    cases: checked,
                    fallback,
                });
            }
            StmtKind::Break => {
                if let Some(exits) = a.loop_exits.last_mut() {
                    exits.push(a.facts.borrow().clone());
                }
                flow.push(HirStmt::Break);
            }
            StmtKind::Return(None) => flow.push(HirStmt::Return(None)),
            StmtKind::Continue => flow.push(HirStmt::Continue),
        }
    }
    Ok(flow)
}

fn flow_value(a: &Analyzer<'_, '_>, e: &Expr, ty: Type) -> HirExpr {
    a.expression(e, false, None).unwrap_or_else(|_| HirExpr {
        span: e.span,
        ty,
        kind: HirExprKind::Local(LocalId(0)),
    })
}

fn scan_for(
    a: &mut Analyzer<'_, '_>,
    name: &Name,
    ty: Type,
    body: &[Stmt],
) -> Result<Vec<HirStmt>, Diagnostic> {
    a.scopes.push(HashMap::new());
    a.declare_local(name, ty, true)?;
    a.invalidate_writes(body);
    let entry = a.facts.borrow().clone();
    a.loop_exits.push(vec![]);
    let flow = scan_body(a, body)?;
    a.loop_exits.pop();
    a.facts.replace(entry);
    a.scopes.pop();
    Ok(flow)
}

pub(super) fn scan_expr(a: &Analyzer<'_, '_>, e: &Expr) -> Result<(), Diagnostic> {
    let scan = |v: &Expr| scan_expr(a, v);
    match &e.kind {
        ExprKind::Name(name) if name.text == "self" && a.unavailable_fields.contains("self") => {
            return Err(Diagnostic::new(
                name.span,
                "契約の既定値に `self` は使えません".into(),
            ));
        }
        ExprKind::Call { target, args } => {
            scan(target)?;
            for v in &args.values {
                scan(v)?;
            }
            if let Some((q, n, explicit)) = named_target(a, target)? {
                // A bound can occur inside any explicit argument, including an
                // unbounded slot or a stdlib call. Do not resolve unrelated
                // legacy template types before specialization.
                if let Some(types) = explicit {
                    for ty in types {
                        check_nested_bounds(a, ty, e.span)?;
                    }
                }
                if let Some(Type::Struct(id)) = a.world.type_named(a.module, q, n) {
                    if a.world.contracts.bounds.contains_key(&(id.module, id.item))
                        && let Some(types) = explicit
                    {
                        a.world.bind_struct_arguments(
                            id,
                            n,
                            Some(resolve_args(a, types, e.span)?),
                        )?;
                    }
                } else if let Ok(group) = a.world.candidates(a.module, q, n) {
                    let mut valid = false;
                    let mut failure = None;
                    for f in group.filter(|f| {
                        (f.required..=f.ast.params.len()).contains(&args.values.len())
                            && explicit.is_none_or(|ts| ts.len() == f.ast.type_params.len())
                    }) {
                        if let Err(error) = prove_forwards(a, f, explicit, &args.values, e.span) {
                            a.world.forbidden_forwards.borrow_mut().insert((
                                a.module.0,
                                e.span.start,
                                f.ast.name.span.start,
                            ));
                            failure = Some(error);
                        } else {
                            valid = true;
                        }
                    }
                    if !valid && let Some(err) = failure {
                        return Err(err);
                    }
                }
            }
        }
        ExprKind::Index {
            target, indices, ..
        } => {
            scan(target)?;
            for v in indices {
                scan(v)?;
            }
        }
        ExprKind::Member { target, .. } | ExprKind::Unary(_, target) => scan(target)?,
        ExprKind::Binary(op, x, y) => {
            scan(x)?;
            if matches!(op, BinaryOp::And | BinaryOp::Or) {
                let (yes, no) = a.condition_facts(x)?;
                let old = a.facts.replace(if *op == BinaryOp::And { yes } else { no });
                let result = scan(y);
                a.facts.replace(old);
                result?;
            } else {
                scan(y)?;
            }
        }
        ExprKind::Array(es) => {
            for x in es {
                scan(x)?;
            }
        }
        ExprKind::Braces(es) => {
            for (k, v) in es {
                scan(k)?;
                if let Some(v) = v {
                    scan(v)?;
                }
            }
        }
        ExprKind::Interpolated(ps) => {
            for p in ps {
                if let InterpolationPart::Value { expr, .. } = p {
                    scan(expr)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

type NamedTarget<'s> = (Option<&'s Name>, &'s Name, Option<&'s [Type]>);

fn named_target<'s>(
    a: &Analyzer<'_, '_>,
    e: &'s Expr,
) -> Result<Option<NamedTarget<'s>>, Diagnostic> {
    let (target, explicit) = match &e.kind {
        ExprKind::Index {
            target, type_args, ..
        } if a.is_generic_target(target)? => (target.as_ref(), type_args.as_deref()),
        _ => (e, None),
    };
    Ok(match &target.kind {
        ExprKind::Name(n)
            if a.nested
                .as_ref()
                .is_some_and(|s| s.plan.calls.contains_key(&n.span.start)) =>
        {
            None
        }
        ExprKind::Name(n) if a.resolve(n)?.is_none() => Some((None, n, explicit)),
        ExprKind::Member { target, name } => match &target.kind {
            ExprKind::Name(q) if a.resolve(q)?.is_none() && a.world.is_import(a.module, q) => {
                Some((Some(q), name, explicit))
            }
            _ => None,
        },
        _ => None,
    })
}

fn resolve_args(a: &Analyzer<'_, '_>, types: &[Type], span: Span) -> Result<Vec<Type>, Diagnostic> {
    types
        .iter()
        .map(|t| a.world.type_argument(a.module, t, &a.type_arguments, span))
        .collect()
}

fn check_nested_bounds(a: &Analyzer<'_, '_>, ty: &Type, span: Span) -> Result<(), Diagnostic> {
    if let Type::Named { module, name, .. } = ty
        && !(module.is_none() && a.type_arguments.contains_key(&name.text))
        && let Some(Type::Struct(id)) = a.world.type_named(a.module, module.as_ref(), name)
        && a.world.contracts.bounds.contains_key(&(id.module, id.item))
    {
        a.world
            .type_argument(a.module, ty, &a.type_arguments, span)?;
        return Ok(());
    }
    if let Type::Struct(_) = ty {
        return a.world.contracts.check_type(ty, &[], span);
    }
    for child in type_walk::children(ty) {
        check_nested_bounds(a, child, span)?;
    }
    Ok(())
}

// Reuse expression typing with symbolic, typed operands when an inner
// expression cannot yet be checked. Only the resulting type is evidence;
// temporary HIR is discarded. In particular an operand gets its own type,
// never an expected type guessed from the outer call's contract.
type EvidenceCache = HashMap<usize, Option<Type>>;

fn replay_known_operands(
    a: &Analyzer<'_, '_>,
    e: &Expr,
    cache: &mut EvidenceCache,
) -> Option<Type> {
    let mut proof = Analyzer::new(a.world, a.module, Type::Void);
    proof.type_arguments = a.type_arguments.clone();
    proof.member_owner = a.member_owner;
    let mut operand = |expr: &Expr| -> Option<Expr> {
        let ty = cached_evidence(a, expr, cache)?;
        // An internal name that cannot occur in the source language.
        let name = Name {
            text: format!("\0proof{}", proof.local_count),
            span: expr.span,
        };
        proof.declare_local(&name, ty, true).ok()?;
        Some(Expr {
            span: expr.span,
            kind: ExprKind::Name(name),
        })
    };
    let kind = match &e.kind {
        ExprKind::Call { target, args } => {
            let named = named_target(a, target).ok()?;
            let builtin_format = named.is_some_and(|(q, name, explicit)| {
                q.is_none()
                    && explicit.is_none()
                    && name.text == "format"
                    && !a.world.has_function(a.module, name)
                    && a.world.type_named(a.module, None, name).is_none()
                    && !a.world.contract_named(a.module, None, name)
            });
            let base = if named.is_some() {
                target.clone()
            } else if let ExprKind::Member {
                target: receiver,
                name,
            } = &target.kind
            {
                Box::new(Expr {
                    span: target.span,
                    kind: ExprKind::Member {
                        target: Box::new(operand(receiver)?),
                        name: name.clone(),
                    },
                })
            } else {
                Box::new(operand(target)?)
            };
            ExprKind::Call {
                target: base,
                args: CallArguments {
                    values: args
                        .values
                        .iter()
                        .enumerate()
                        .map(|(i, arg)| {
                            if i == 0 && builtin_format {
                                // The pattern is checked as a compile-time constant.
                                // Preserve that fact when replaying with typed locals.
                                let value = a.expression(arg, true, Some(&Type::String)).ok()?;
                                let ConstantValue::Text(text) = evaluate_constant(&value).ok()?
                                else {
                                    return None;
                                };
                                Some(Expr {
                                    span: arg.span,
                                    kind: ExprKind::String(String::from_utf8(text).ok()?),
                                })
                            } else {
                                operand(arg)
                            }
                        })
                        .collect::<Option<_>>()?,
                    names: args.names.clone(),
                },
            }
        }
        ExprKind::Index {
            target, indices, ..
        } => ExprKind::Index {
            target: Box::new(operand(target)?),
            indices: indices.iter().map(&mut operand).collect::<Option<_>>()?,
            type_args: None,
        },
        ExprKind::Member { target, name } => ExprKind::Member {
            target: Box::new(operand(target)?),
            name: name.clone(),
        },
        ExprKind::Interpolated(parts) => ExprKind::Interpolated(
            parts
                .iter()
                .map(|part| match part {
                    InterpolationPart::Text(text) => Some(InterpolationPart::Text(text.clone())),
                    InterpolationPart::Value { expr, format } => Some(InterpolationPart::Value {
                        expr: operand(expr)?,
                        format: format.clone(),
                    }),
                })
                .collect::<Option<_>>()?,
        ),
        ExprKind::Array(values) => {
            ExprKind::Array(values.iter().map(&mut operand).collect::<Option<_>>()?)
        }
        ExprKind::Braces(values) => ExprKind::Braces(
            values
                .iter()
                .map(|(key, value)| {
                    Some((
                        operand(key)?,
                        match value {
                            Some(v) => Some(operand(v)?),
                            None => None,
                        },
                    ))
                })
                .collect::<Option<_>>()?,
        ),
        ExprKind::Binary(op, lhs, rhs) => {
            ExprKind::Binary(*op, Box::new(operand(lhs)?), Box::new(operand(rhs)?))
        }
        ExprKind::Unary(op, value) => ExprKind::Unary(*op, Box::new(operand(value)?)),
        _ => return None,
    };
    proof
        .expression(&Expr { span: e.span, kind }, false, None)
        .ok()
        .map(|v| v.ty)
}

// The output of some expressions is known even if a deferred operand has
// no type evidence at all (for example an array's index or the arguments of
// a constructor). Keep only a type guaranteed by the declared result or the
// container's shape. Actual arity, types, visibility, and initialization
// remain checked by the ordinary specialization.
fn evidence_type(a: &Analyzer<'_, '_>, e: &Expr) -> Option<Type> {
    cached_evidence(a, e, &mut EvidenceCache::new())
}

fn cached_evidence(a: &Analyzer<'_, '_>, e: &Expr, cache: &mut EvidenceCache) -> Option<Type> {
    // Each expression tree is checked in a single abstract local scope.
    // Replaying an operand and projecting its type may visit the same node.
    // Do not recursively prove it twice.
    let key = e as *const Expr as usize;
    if let Some(known) = cache.get(&key) {
        return known.clone();
    }
    let ty = infer_evidence(a, e, cache);
    cache.insert(key, ty.clone());
    ty
}

fn infer_evidence(a: &Analyzer<'_, '_>, e: &Expr, cache: &mut EvidenceCache) -> Option<Type> {
    if let Ok(value) = a.expression(e, false, None) {
        return Some(value.ty);
    }
    if let Some(ty) = replay_known_operands(a, e, cache) {
        return Some(ty);
    }
    match &e.kind {
        ExprKind::Index {
            target, indices, ..
        } => match cached_evidence(a, target, cache)? {
            Type::Array(element, rank) if indices.len() == rank => Some(*element),
            Type::Dict(_, value) if indices.len() == 1 => Some(*value),
            Type::Bytes if indices.len() == 1 => Some(Type::Byte),
            _ => None,
        },
        ExprKind::Binary(BinaryOp::Coalesce, lhs, _) => match cached_evidence(a, lhs, cache)? {
            Type::Optional(inner) => Some(*inner),
            _ => None,
        },
        ExprKind::Unary(op, operand) if deferred_operand(a, operand, cache) => {
            fixed_unary_result(*op)
        }
        ExprKind::Binary(op, lhs, rhs)
            if deferred_operand(a, lhs, cache) || deferred_operand(a, rhs, cache) =>
        {
            fixed_binary_result(*op)
        }
        ExprKind::Interpolated(parts) if parts.iter().any(|part| {
            matches!(part, InterpolationPart::Value { expr, .. } if deferred_operand(a,expr,cache))
        }) => Some(Type::String),
        ExprKind::Array(values) => {
            let element = cached_evidence(a, values.first()?, cache)?;
            // Only a numeric first element can change type due to a later
            // element; the regular expression resolver handles that case.
            (!matches!(
                element,
                Type::Int | Type::Byte | Type::Param(_) | Type::Void | Type::Null
            ))
            .then(|| Type::Array(Box::new(element), 1))
        }
        ExprKind::Braces(values) => {
            let (key, value) = values.first()?;
            let key = cached_evidence(a, key, cache).unwrap_or(UNKNOWN);
            match value {
                Some(value) => Some(Type::Dict(
                    Box::new(key),
                    Box::new(cached_evidence(a, value, cache).unwrap_or(UNKNOWN)),
                )),
                None => Some(Type::Set(Box::new(key))),
            }
        }
        ExprKind::Call { target, args } => call_result_evidence(a, target, args, e.span, cache),
        _ => None,
    }
}

// No successful concrete check means the ordinary resolver must run again
// on specialization. A fixed result type is evidence only of that result;
// it does not prove that an operand satisfies a contract.
fn deferred_operand(a: &Analyzer<'_, '_>, expr: &Expr, cache: &mut EvidenceCache) -> bool {
    cached_evidence(a, expr, cache).is_none_or(|ty| generics::has_param(&ty))
}

fn common_result(mut results: impl Iterator<Item = Option<Type>>) -> Option<Type> {
    let first = results.next()??;
    results
        .all(|ty| ty.as_ref() == Some(&first))
        .then_some(first)
}

// Keep a candidate unless a known argument disproves it. The ordinary
// expected-type check and promotions take precedence over independent
// evidence. Never reject on a symbolic type, contextual collection/function
// typing, potential Optional narrowing, or an uninspected int-to-byte value.
fn arguments_may_match(
    a: &Analyzer<'_, '_>,
    function: &project::DeclaredFunction<'_>,
    supplied: Option<&[Type]>,
    args: &[Expr],
    cache: &mut EvidenceCache,
) -> bool {
    let parameters = function.ast.params.iter().map(|param| {
        supplied.map_or_else(
            || param.ty.clone(),
            |types| generics::substitute(&param.ty, types),
        )
    });
    parameter_types_may_match(a, parameters, args, cache)
}

fn parameter_types_may_match(
    a: &Analyzer<'_, '_>,
    parameters: impl Iterator<Item = Type>,
    args: &[Expr],
    cache: &mut EvidenceCache,
) -> bool {
    parameters.zip(args).all(|(expected, arg)| {
        if generics::has_param(&expected) {
            return true;
        }
        let Some(actual) = cached_evidence(a, arg, cache) else {
            return true;
        };
        if generics::has_param(&actual)
            || matches!(
                actual,
                Type::Array(..)
                    | Type::Dict(..)
                    | Type::Set(_)
                    | Type::Function(..)
                    | Type::Optional(_)
            )
        {
            return true;
        }
        let mut value = match a.expression(arg, false, Some(&expected)) {
            Ok(value) => value,
            Err(_) => {
                if actual == Type::Int && expected == Type::Byte {
                    return true;
                }
                HirExpr {
                    span: arg.span,
                    ty: actual,
                    kind: HirExprKind::Local(LocalId(0)),
                }
            }
        };
        promote(&mut value, &expected);
        value.ty == expected || generics::has_param(&value.ty)
    })
}

fn call_result_evidence(
    a: &Analyzer<'_, '_>,
    target: &Expr,
    args: &CallArguments,
    span: Span,
    cache: &mut EvidenceCache,
) -> Option<Type> {
    if let Some(candidates) = a.nested_proof_candidates(target, args.values.len()) {
        return common_result(candidates.filter_map(|(params, result)| {
            parameter_types_may_match(a, params.iter().map(|p| p.ty.clone()), &args.values, cache)
                .then(|| Some(result.clone()))
        }));
    }
    if let Some((q, n, explicit)) = named_target(a, target).ok()? {
        let supplied = explicit
            .map(|ts| resolve_args(a, ts, span))
            .transpose()
            .ok()?;
        if let Some(Type::Struct(id)) = a.world.type_named(a.module, q, n) {
            return a
                .world
                .bind_struct_arguments(id, n, supplied)
                .ok()
                .map(Type::Struct);
        }
        if let Some(module) = q.and_then(|q| a.world.standard_module(a.module, q)) {
            // These two typed JSON functions are not ABI overloads. Their
            // result is fixed by the direction or by the explicit result type.
            if module == xb_abi::standard::Module::Json
                && matches!(n.text.as_str(), "decode" | "encode")
            {
                if args.values.len() != 1 || !deferred_operand(a, &args.values[0], cache) {
                    return None;
                }
                return match (n.text.as_str(), supplied.as_deref()) {
                    ("decode", Some([ty])) => {
                        argument_names::check(args, &["text"], None).ok()?;
                        Some(ty.clone())
                    }
                    ("encode", None) => {
                        argument_names::check(args, &["value"], None).ok()?;
                        Some(Type::String)
                    }
                    _ => None,
                };
            }
            if explicit.is_some() {
                return None;
            }
            // A symbolic argument postpones overload selection, but cannot
            // change a return type shared by every possible ABI signature.
            let possible = module.functions(&n.text).filter(|entry| {
                entry.parameters.len() == args.values.len()
                    && parameter_types_may_match(
                        a,
                        entry
                            .parameters
                            .iter()
                            .copied()
                            .map(standard::language_type),
                        &args.values,
                        cache,
                    )
            });
            return common_result(
                possible.map(|entry| Some(standard::language_type(entry.result))),
            );
        }
        // Follow the same dispatch order as the ordinary call checker. An
        // exception constructor precedes ordinary names; other builtins must
        // not shadow an ordinary function, local, or imported declaration.
        if q.is_none()
            && explicit.is_none()
            && let Some(kind) = ExceptionKind::named(&n.text)
        {
            argument_names::check(args, &["message"], None).ok()?;
            return (args.values.len() == 1 && deferred_operand(a, &args.values[0], cache))
                .then_some(Type::Exception(kind));
        }
        if a.world.contract_named(a.module, q, n) {
            return None;
        }
        if q.is_none()
            && explicit.is_none()
            && !a.world.has_function(a.module, n)
            && let Some(result) = standard::fixed_builtin_result(&n.text, args.values.len())
            && args
                .values
                .iter()
                .any(|arg| deferred_operand(a, arg, cache))
        {
            if let Some((formals, rest)) = argument_names::builtin(&n.text) {
                argument_names::check(args, formals, rest).ok()?;
            } else if n.text == "contains" {
                // The 2nd name depends on the concrete receiver shape.
                argument_names::check(args, &["target", "key"], None)
                    .or_else(|_| argument_names::check(args, &["target", "value"], None))
                    .ok()?;
            }
            return Some(result);
        }
        let group = a.world.candidates(a.module, q, n).ok()?;
        let possible: Vec<_> = group
            .filter(|f| {
                (f.required..=f.ast.params.len()).contains(&args.values.len())
                    && explicit.is_none_or(|ts| ts.len() == f.ast.type_params.len())
                    && arguments_may_match(a, f, supplied.as_deref(), &args.values, cache)
            })
            .collect();
        return common_result(possible.into_iter().map(|f| {
            let ty = f.result();
            if let Some(ts) = &supplied {
                return Some(generics::substitute(&ty, ts));
            }
            if !generics::has_param(&ty) {
                return Some(ty);
            }
            let mut slots = vec![None; f.ast.type_params.len()];
            for (param, arg) in f.ast.params.iter().zip(&args.values) {
                if let Some(actual) = cached_evidence(a, arg, cache)
                    && !generics::fill(&param.ty, &actual, &mut slots)
                {
                    return None;
                }
            }
            generics::complete_contract_inference(a, f, &mut slots, span).ok()?;
            let slots: Vec<_> = slots.into_iter().map(|ty| ty.unwrap_or(UNKNOWN)).collect();
            Some(generics::substitute(&ty, &slots))
        }));
    }
    if let ExprKind::Member {
        target: receiver,
        name,
    } = &target.kind
        && let Some(Type::Struct(id)) = cached_evidence(a, receiver, cache)
        && let Some(methods) = a.lookup_methods(&id, name).ok()?
    {
        return common_result(
            methods
                .filter(|m| {
                    (m.required..=m.ast.params.len()).contains(&args.values.len())
                        && arguments_may_match(a, m, Some(&id.arguments), &args.values, cache)
                })
                .map(|m| Some(generics::substitute(&m.result(), &id.arguments))),
        );
    }
    // A function value's return type also does not depend on its arguments.
    match cached_evidence(a, target, cache)? {
        Type::Function(params, result) if params.len() == args.values.len() => result.map(|ty| *ty),
        _ => None,
    }
}

/// The ordinary resolver still checks every argument when concrete types are
/// available. Here only the source of the *bounded* slots matters. A legacy
/// expression such as `n + 1` in a different argument need not type-check
/// against an abstract parameter just because the same call has a bound.
fn prove_forwards(
    a: &Analyzer<'_, '_>,
    f: &project::DeclaredFunction<'_>,
    explicit: Option<&[Type]>,
    values: &[Expr],
    span: Span,
) -> Result<(), Diagnostic> {
    let Some((_, bounds)) = generics::function_bounds(a.world, f) else {
        return Ok(());
    };
    let needed = generics::proof_slots(bounds);
    let n = f.ast.type_params.len();
    let mut proof = vec![Type::Void; n];
    if let Some(types) = explicit {
        for (i, ty) in types.iter().enumerate().filter(|(i, _)| needed[*i]) {
            proof[i] = a
                .world
                .type_argument(a.module, ty, &a.type_arguments, span)?;
        }
    } else {
        fn bound_occurs(t: &Type, needed: &[bool]) -> bool {
            matches!(t, Type::Param(i) if needed[*i])
                || type_walk::children(t).any(|t| bound_occurs(t, needed))
        }
        let mut slots = vec![None; n];
        for (p, v) in f.ast.params.iter().zip(values) {
            if !bound_occurs(&p.ty, &needed) {
                continue;
            }
            let ty = evidence_type(a, v).unwrap_or(UNKNOWN);
            // Ignore unbounded slots not mentioned in any contract, but
            // never ignore conflicting evidence for a slot used by a bound.
            fn bounded_pattern(t: &Type, needed: &[bool]) -> Type {
                if matches!(t, Type::Param(i) if !needed[*i]) {
                    return Type::Void;
                }
                type_walk::map_children(t, |child| {
                    Ok::<_, std::convert::Infallible>(bounded_pattern(child, needed))
                })
                .unwrap()
            }
            if !generics::fill(&bounded_pattern(&p.ty, &needed), &ty, &mut slots) {
                return Err(Diagnostic::new(v.span,
                    "制約付き型引数の推論が一致しません。呼び出し元で必要なインターフェースを保証してください".into()
                ));
            }
        }
        generics::complete_call_contract_inference(a, f, &mut slots, span)?;
        for (i, slot) in slots.into_iter().enumerate().filter(|(i, _)| needed[*i]) {
            proof[i] = slot.filter(|ty| !contains_unknown(ty)).ok_or_else(|| {
                Diagnostic::new(
                    span,
                    format!(
                        "型引数 `{}` が要求するインターフェースを、この呼び出し元で保証できません",
                        f.ast.type_params[i].text
                    ),
                )
            })?;
        }
    }
    a.world.check_function_args(f, &proof, span)
}

fn contains_unknown(ty: &Type) -> bool {
    *ty == UNKNOWN || type_walk::children(ty).any(contains_unknown)
}
