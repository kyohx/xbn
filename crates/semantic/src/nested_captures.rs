//! A lifted function has one provisional hidden slot per possible outer binding.
//! Once overload and default-argument selection are known, retain only slots
//! actually read by that entry, including forwarding through recursive calls.
use super::*;
use std::collections::HashSet;

type Slot = (usize, usize);

pub(super) fn finalize(functions: &mut [HirFunction], explicit: &HashMap<usize, usize>) {
    if explicit.is_empty() {
        return;
    }
    let mut needed = HashSet::new();
    let mut incoming: HashMap<Slot, Vec<Slot>> = HashMap::new();
    for (&id, &arity) in explicit {
        let f = &mut functions[id];
        let hidden = arity..f.parameter_count;
        // Forwarded slots only count when the selected callee reads them.
        walk(
            &mut f.statements,
            &mut |local| {
                let n = local.0 as usize;
                if hidden.contains(&n) {
                    needed.insert((id, n));
                }
            },
            &mut |callee, args| {
                let len = explicit.get(&callee).copied().unwrap_or(args.len());
                for (index, arg) in args.iter().enumerate().skip(len) {
                    let HirExprKind::Local(local) = arg.kind else {
                        unreachable!("capture is an immutable local read")
                    };
                    if hidden.contains(&(local.0 as usize)) {
                        incoming
                            .entry((callee, index))
                            .or_default()
                            .push((id, local.0 as usize));
                    }
                }
                len
            },
        );
    }
    let mut queue: Vec<_> = needed.iter().copied().collect();
    while let Some(live) = queue.pop() {
        for &slot in incoming.get(&live).into_iter().flatten() {
            if needed.insert(slot) {
                queue.push(slot);
            }
        }
    }
    let mut layouts = HashMap::new();
    for (&id, &arity) in explicit {
        let count = functions[id].parameter_count;
        if (arity..count).all(|i| needed.contains(&(id, i))) {
            continue;
        }
        let mut indices = Vec::with_capacity(count);
        let mut new = 0;
        for i in 0..count {
            indices.push((i < arity || needed.contains(&(id, i))).then(|| {
                new += 1;
                new - 1
            }));
        }
        layouts.insert(id, (indices, count - new));
    }
    if layouts.is_empty() {
        return;
    }
    for (id, f) in functions.iter_mut().enumerate() {
        let layout = layouts.get(&id);
        let remap = |local: &mut LocalId| {
            if let Some((indices, removed)) = layout {
                let old = local.0 as usize;
                local.0 = match indices.get(old) {
                    Some(new) => new.expect("dead capture has no remaining uses"),
                    None => old - removed,
                } as u32;
            }
        };
        walk(&mut f.statements, &mut |l| remap(l), &mut |callee, args| {
            if let Some((indices, _)) = layouts.get(&callee) {
                let mut i = indices.iter();
                args.retain(|_| i.next().unwrap().is_some());
            }
            args.len()
        });
        if let Some((indices, removed)) = layout {
            // Only nested functions can change their layout; they never have a constructor frame.
            debug_assert!(f.constructor.is_none());
            f.managed_parameters.retain_mut(|l| {
                if indices[l.0 as usize].is_none() {
                    false
                } else {
                    remap(l);
                    true
                }
            });
            f.parameter_count -= removed;
            f.local_count -= *removed as u32;
        }
    }
}

// Visit all local reads and destinations. Direct calls visit only the prefix
// returned by the callback: the first pass treats hidden operands as edges,
// and the second pass visits all surviving operands after compacting the call.
type Local<'a> = dyn FnMut(&mut LocalId) + 'a;
type Call<'a> = dyn FnMut(usize, &mut Vec<HirExpr>) -> usize + 'a;
fn expr(e: &mut HirExpr, local: &mut Local<'_>, call: &mut Call<'_>) {
    match &mut e.kind {
        HirExprKind::Local(l) => local(l),
        HirExprKind::Call { callee, args } => {
            let len = match callee {
                Callee::Direct(id) => call(id.0, args),
                Callee::Indirect(e) => {
                    expr(e, local, call);
                    args.len()
                }
                Callee::Method(_) | Callee::Builtin(_) | Callee::Assert(_) => args.len(),
            };
            for e in &mut args[..len] {
                expr(e, local, call);
            }
        }
        HirExprKind::Unary(_, a) => expr(a, local, call),
        HirExprKind::Binary(_, a, b) => {
            expr(a, local, call);
            expr(b, local, call);
        }
        HirExprKind::Int(_)
        | HirExprKind::Bool(_)
        | HirExprKind::Data(_)
        | HirExprKind::Global(_)
        | HirExprKind::Function(_) => (),
    }
}
fn walk(stmts: &mut [HirStmt], local: &mut Local<'_>, call: &mut Call<'_>) {
    for s in stmts {
        match s {
            HirStmt::Block(b) => walk(b, local, call),
            HirStmt::Store {
                local: l, value, ..
            }
            | HirStmt::Pin { local: l, value } => {
                local(l);
                expr(value, local, call);
            }
            HirStmt::SetField { target, value, .. } => {
                expr(target, local, call);
                expr(value, local, call);
            }
            HirStmt::SetIndex {
                target,
                indices,
                value,
                ..
            } => {
                expr(target, local, call);
                for e in indices {
                    expr(e, local, call);
                }
                expr(value, local, call);
            }
            HirStmt::Return(Some(e))
            | HirStmt::Yield(e)
            | HirStmt::Throw(e)
            | HirStmt::Call(e)
            | HirStmt::Print(e)
            | HirStmt::StoreGlobal { value: e, .. } => expr(e, local, call),
            HirStmt::Try {
                body,
                catches,
                finally,
            } => {
                walk(body, local, call);
                for c in catches {
                    local(&mut c.local);
                    walk(&mut c.body, local, call);
                }
                if let Some(b) = finally {
                    walk(b, local, call);
                }
            }
            HirStmt::If {
                branches,
                else_body,
            } => {
                for b in branches {
                    expr(&mut b.condition, local, call);
                    walk(&mut b.body, local, call);
                }
                walk(else_body, local, call);
            }
            HirStmt::While { condition, body } => {
                expr(condition, local, call);
                walk(body, local, call);
            }
            HirStmt::For {
                local: l,
                start,
                end,
                step,
                body,
            } => {
                local(l);
                for e in [start, end, step] {
                    expr(e, local, call);
                }
                walk(body, local, call);
            }
            HirStmt::ForIn {
                local: l,
                iterable,
                body,
                ..
            } => {
                local(l);
                expr(iterable, local, call);
                walk(body, local, call);
            }
            HirStmt::Switch {
                target,
                cases,
                fallback,
            } => {
                expr(target, local, call);
                for c in cases {
                    walk(&mut c.body, local, call);
                }
                walk(fallback, local, call);
            }
            HirStmt::Return(None) | HirStmt::Break | HirStmt::Continue => (),
        }
    }
}
