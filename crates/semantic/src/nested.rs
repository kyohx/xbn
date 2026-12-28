//! Lexical capture planning and lifting. Declaration spans are binding identities;
//! forwarding never re-resolves a capture by its spelling in the caller.
use super::*;
use std::{
    collections::{BTreeSet, HashSet},
    rc::Rc,
};
use xb_syntax::{Function, InterpolationPart};

type Key = usize;
#[derive(Clone)]
enum Symbol {
    Value(Key),
    Functions(Vec<Key>),
}
type Names = HashMap<String, Symbol>;
#[derive(Default)]
pub(super) struct Plan {
    // Only actual references to an outer binding (including calls through other
    // local functions) need an ABI slot.
    errors: Vec<Diagnostic>,
    required: HashMap<Key, BTreeSet<Key>>,
    // Bindings used by the body itself (as distinct from hidden forwarding).
    direct: HashMap<Key, BTreeSet<Key>>,
    // An uncalled child still needs its enclosing bindings' types. These do not
    // become ABI parameters unless a runtime path actually reads them.
    visible: HashMap<Key, BTreeSet<Key>>,
    declarations: Vec<(Key, Key)>,
    owners: HashMap<Key, Key>,
    names: HashMap<Key, Name>,
    edges: Vec<(Key, Key)>,
    pub(super) calls: HashMap<Key, Vec<Key>>,
    overloads: HashMap<Key, Vec<Key>>,
}
impl Plan {
    fn bind(&mut self, owner: Key, names: &mut Names, name: &Name) {
        let key = name.span.start;
        self.names.insert(key, name.clone());
        self.owners.insert(key, owner);
        names.insert(name.text.clone(), Symbol::Value(key));
    }
    fn expr(&mut self, generic: &dyn Fn(&Expr) -> bool, owner: Key, names: &Names, e: &Expr) {
        match &e.kind {
            ExprKind::Name(name) => match names.get(&name.text) {
                Some(Symbol::Value(k)) if self.owners[k] != owner => {
                    self.required.entry(owner).or_default().insert(*k);
                }
                Some(Symbol::Functions(_)) => {
                    self.errors.push(Diagnostic::new(
                        name.span,
                        format!(
                            "関数内関数 `{}` は直接呼び出してください。関数値にはできません",
                            name.text
                        ),
                    ));
                }
                _ => (),
            },
            ExprKind::Call { target, args } => {
                let base = match &target.kind {
                    ExprKind::Index {
                        target,
                        type_args: Some(_),
                        ..
                    } => target,
                    _ => target,
                };
                if let ExprKind::Name(name) = &base.kind
                    && let Some(Symbol::Functions(ids)) = names.get(&name.text)
                {
                    self.calls.insert(name.span.start, ids.clone());
                    self.edges.extend(ids.iter().map(|&callee| (owner, callee)));
                } else {
                    // An index on a value is evaluated. An explicit type argument on a
                    // generic declaration is not, even when its spelling is a local name.
                    let root = match &base.kind {
                        ExprKind::Name(n) => Some(n),
                        ExprKind::Member { target, .. } => match &target.kind {
                            ExprKind::Name(n) => Some(n),
                            _ => None,
                        },
                        _ => None,
                    };
                    let type_application = matches!(
                        target.kind,
                        ExprKind::Index {
                            type_args: Some(_),
                            ..
                        }
                    ) && root.is_some_and(|n| !names.contains_key(&n.text))
                        && generic(base);
                    if !type_application {
                        self.expr(generic, owner, names, target);
                    }
                }
                for e in &args.values {
                    self.expr(generic, owner, names, e);
                }
            }
            ExprKind::Index {
                target, indices, ..
            } => {
                self.expr(generic, owner, names, target);
                for e in indices {
                    self.expr(generic, owner, names, e);
                }
            }
            ExprKind::Unary(_, e) | ExprKind::Member { target: e, .. } => {
                self.expr(generic, owner, names, e)
            }
            ExprKind::Binary(_, a, b) => {
                self.expr(generic, owner, names, a);
                self.expr(generic, owner, names, b);
            }
            ExprKind::Interpolated(parts) => {
                for p in parts {
                    if let InterpolationPart::Value { expr, .. } = p {
                        self.expr(generic, owner, names, expr);
                    }
                }
            }
            ExprKind::Array(v) => {
                for e in v {
                    self.expr(generic, owner, names, e);
                }
            }
            ExprKind::Braces(v) => {
                for (a, b) in v {
                    self.expr(generic, owner, names, a);
                    if let Some(b) = b {
                        self.expr(generic, owner, names, b);
                    }
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::String(_)
            | ExprKind::Bytes(_) => (),
        }
    }
    fn body(
        &mut self,
        generic: &dyn Fn(&Expr) -> bool,
        owner: Key,
        mut names: Names,
        body: &[Stmt],
    ) {
        // An inner declaration may shadow an enclosing declaration; overloads
        // in the same lexical scope accumulate in declaration order.
        let mut groups: HashMap<String, Vec<Key>> = HashMap::new();
        for s in body {
            match &s.kind {
                StmtKind::NestedFunction(f) => {
                    let id = f.name.span.start;
                    // An unused child must still be type-checked in its lexical environment.
                    self.declarations.push((owner, id));
                    if let Some(Symbol::Value(k)) = names.get(&f.name.text)
                        && self.owners[k] == owner
                    {
                        self.errors.push(Diagnostic::new(
                            f.name.span,
                            format!("名前が重複しています: {}", f.name.text),
                        ));
                    }
                    let group = groups.entry(f.name.text.clone()).or_default();
                    self.overloads.insert(id, group.clone());
                    group.push(id);
                    names.insert(f.name.text.clone(), Symbol::Functions(group.clone()));
                    let mut inner = names.clone();
                    for p in &f.params {
                        if let Some(e) = &p.default {
                            self.expr(generic, id, &inner, e);
                        }
                        self.bind(id, &mut inner, &p.name);
                    }
                    self.body(generic, id, inner, &f.statements);
                }
                StmtKind::Declare(d) => {
                    self.expr(generic, owner, &names, &d.value);
                    if groups.contains_key(&d.name.text) {
                        self.errors.push(Diagnostic::new(
                            d.name.span,
                            format!("名前が重複しています: {}", d.name.text),
                        ));
                    }
                    self.bind(owner, &mut names, &d.name);
                }
                StmtKind::Call(e) | StmtKind::Yield(e) | StmtKind::Throw(e) => {
                    self.expr(generic, owner, &names, e)
                }
                StmtKind::Return(e) => {
                    if let Some(e) = e {
                        self.expr(generic, owner, &names, e);
                    }
                }
                StmtKind::Print(a) => {
                    for e in &a.values {
                        self.expr(generic, owner, &names, e);
                    }
                }
                StmtKind::Assign { target, value, .. } => {
                    self.expr(generic, owner, &names, target);
                    self.expr(generic, owner, &names, value);
                }
                StmtKind::While { condition, body } => {
                    self.expr(generic, owner, &names, condition);
                    self.body(generic, owner, names.clone(), body);
                }
                StmtKind::For {
                    name,
                    start,
                    end,
                    step,
                    body,
                } => {
                    self.expr(generic, owner, &names, start);
                    self.expr(generic, owner, &names, end);
                    if let Some(e) = step {
                        self.expr(generic, owner, &names, e);
                    }
                    let mut child = names.clone();
                    self.bind(owner, &mut child, name);
                    self.body(generic, owner, child, body);
                }
                StmtKind::With {
                    name,
                    resource: iterable,
                    body,
                }
                | StmtKind::ForIn {
                    name,
                    iterable,
                    body,
                } => {
                    self.expr(generic, owner, &names, iterable);
                    let mut child = names.clone();
                    self.bind(owner, &mut child, name);
                    self.body(generic, owner, child, body);
                }
                StmtKind::If {
                    branches,
                    else_body,
                } => {
                    for b in branches {
                        self.expr(generic, owner, &names, &b.condition);
                        self.body(generic, owner, names.clone(), &b.body);
                    }
                    self.body(generic, owner, names.clone(), else_body);
                }
                StmtKind::Switch {
                    target,
                    cases,
                    fallback,
                } => {
                    self.expr(generic, owner, &names, target);
                    for c in cases {
                        for e in &c.candidates {
                            self.expr(generic, owner, &names, e);
                        }
                        self.body(generic, owner, names.clone(), &c.body);
                    }
                    self.body(generic, owner, names.clone(), fallback);
                }
                StmtKind::Try {
                    body,
                    catches,
                    finally,
                } => {
                    self.body(generic, owner, names.clone(), body);
                    for c in catches {
                        let mut child = names.clone();
                        self.bind(owner, &mut child, &c.name);
                        self.body(generic, owner, child, &c.body);
                    }
                    if let Some(b) = finally {
                        self.body(generic, owner, names.clone(), b);
                    }
                }
                StmtKind::Break | StmtKind::Continue => (),
            }
        }
    }
    fn build(f: &Function, receiver: bool, generic: &dyn Fn(&Expr) -> bool) -> Self {
        let mut p = Self::default();
        let id = f.name.span.start;
        let mut names = Names::new();
        if receiver {
            p.bind(
                id,
                &mut names,
                &Name {
                    span: f.name.span,
                    text: "self".into(),
                },
            );
        }
        for a in &f.params {
            p.bind(id, &mut names, &a.name);
        }
        p.body(generic, id, names, &f.statements);
        p.direct = p.required.clone();
        propagate(&mut p.required, &p.owners, &p.edges);
        p.visible = p.required.clone();
        propagate(&mut p.visible, &p.owners, &p.declarations);
        p
    }
}
// Propagate each newly required binding once per incoming edge, including
// recursive strongly connected groups and chains whose declarations are reversed.
fn propagate(
    sets: &mut HashMap<Key, BTreeSet<Key>>,
    owners: &HashMap<Key, Key>,
    edges: &[(Key, Key)],
) {
    let mut callers: HashMap<Key, Vec<Key>> = HashMap::new();
    for &(caller, callee) in edges {
        callers.entry(callee).or_default().push(caller);
    }
    let mut pending = sets
        .iter()
        .flat_map(|(&id, ks)| ks.iter().map(move |&k| (id, k)))
        .collect::<Vec<_>>();
    while let Some((id, k)) = pending.pop() {
        for &caller in callers.get(&id).into_iter().flatten() {
            if owners[&k] != caller && sets.entry(caller).or_default().insert(k) {
                pending.push((caller, k));
            }
        }
    }
}
#[derive(Clone)]
struct Lifted {
    id: FunctionId,
    /// One entry for each supported explicit arity; the first is the full body.
    required: usize,
    params: Vec<xb_syntax::Parameter>,
    result: Type,
    captures: Vec<Key>,
}
impl Lifted {
    fn entry(&self, arity: usize) -> FunctionId {
        if arity == self.params.len() {
            self.id
        } else {
            FunctionId(self.id.0 + 1 + arity - self.required)
        }
    }
}
pub(super) struct Scope {
    pub(super) plan: Rc<Plan>,
    pub(super) bindings: HashMap<Key, Binding>,
    pub(super) captured: HashSet<LocalId>,
    functions: HashMap<Key, Rc<Lifted>>,
}
impl Scope {
    fn new(plan: Rc<Plan>) -> Self {
        Self {
            plan,
            bindings: HashMap::new(),
            captured: HashSet::new(),
            functions: HashMap::new(),
        }
    }
}
impl Analyzer<'_, '_> {
    pub(super) fn prepare_nested(
        &mut self,
        f: &Function,
        receiver: bool,
    ) -> Result<(), Diagnostic> {
        if f.statements
            .iter()
            .any(|s| matches!(s.kind, StmtKind::NestedFunction(_)))
        {
            let mut plan = Plan::build(f, receiver, &|target| {
                self.is_generic_target(target).unwrap_or(false)
            });
            if !plan.errors.is_empty() {
                return Err(plan.errors.remove(0));
            }
            self.nested = Some(Box::new(Scope::new(Rc::new(plan))));
        }
        Ok(())
    }
    // The uninstantiated contract scan needs signatures, not captures or generated code.
    pub(super) fn bind_nested_proof(&mut self, f: &Function) {
        self.nested.as_mut().unwrap().functions.insert(
            f.name.span.start,
            Rc::new(Lifted {
                id: FunctionId(0),
                required: f.params.iter().take_while(|p| p.default.is_none()).count(),
                params: f.params.clone(),
                result: f.result.clone().unwrap_or(Type::Void),
                captures: Vec::new(),
            }),
        );
    }

    pub(super) fn nested_proof_candidates(
        &self,
        target: &Expr,
        arity: usize,
    ) -> Option<impl Iterator<Item = (&[xb_syntax::Parameter], &Type)>> {
        let ExprKind::Name(name) = &target.kind else {
            return None;
        };
        let scope = self.nested.as_ref()?;
        let keys = scope.plan.calls.get(&name.span.start)?;
        Some(
            keys.iter()
                .filter_map(|key| scope.functions.get(key))
                .filter(move |f| (f.required..=f.params.len()).contains(&arity))
                .map(|f| (f.params.as_slice(), &f.result)),
        )
    }

    pub(super) fn declare_nested(&mut self, f: &Function) -> Result<(), Diagnostic> {
        let span = f.name.span;
        let plan = self.nested.as_ref().unwrap().plan.clone();
        if plan.overloads[&span.start]
            .iter()
            .filter_map(|k| self.nested.as_ref()?.functions.get(k))
            .any(|known| {
                known
                    .params
                    .iter()
                    .map(|p| &p.ty)
                    .eq(f.params.iter().map(|p| &p.ty))
            })
        {
            return Err(Diagnostic::new(
                span,
                format!("関数の引数型が重複しています: {}", f.name.text),
            ));
        }
        let keys = plan.visible.get(&span.start).cloned().unwrap_or_default();
        let runtime = plan.required.get(&span.start);
        let mut captures = Vec::new();
        for k in &keys {
            let binding = &self.nested.as_ref().unwrap().bindings[k];
            if self.initializing_receiver
                && let BindingValue::Local { id, .. } = binding.value
                && self.receiver == Some(id)
            {
                return Err(Diagnostic::new(
                    span,
                    "初期化中の self は関数内関数に取り込めません".into(),
                ));
            }
            if runtime.is_some_and(|set| set.contains(k))
                && !matches!(binding.value, BindingValue::Constant(_))
            {
                captures.push(*k);
            }
        }
        let required = f.params.iter().take_while(|p| p.default.is_none()).count();
        if let Some(p) = f.params[required..].iter().find(|p| p.default.is_none()) {
            return Err(Diagnostic::new(
                p.name.span,
                "デフォルト引数は末尾に並べてください".into(),
            ));
        }
        let abstract_only = self.world.abstract_bounds.borrow().is_some();
        let id = {
            let mut i = self.world.instances.borrow_mut();
            let id = i.next;
            if !abstract_only {
                i.next += 1 + f.params.len() - required;
            }
            FunctionId(id)
        };
        let d = Rc::new(Lifted {
            id,
            required,
            params: f.params.clone(),
            result: f.result.clone().unwrap_or(Type::Void),
            captures,
        });
        self.nested
            .as_mut()
            .unwrap()
            .functions
            .insert(span.start, d.clone());
        for arity in std::iter::once(f.params.len()).chain(required..f.params.len()) {
            let mut inner = Analyzer::new(self.world, self.module, d.result.clone());
            inner.applied = self.applied;
            inner.type_arguments = self.type_arguments.clone();
            inner.member_owner = self.member_owner;
            inner.nested = Some(Box::new(Scope::new(plan.clone())));
            inner.nested.as_mut().unwrap().functions =
                self.nested.as_ref().unwrap().functions.clone();
            // Actual ABI: supplied arguments (left-to-right) followed by captures.
            // Capture aliases occupy an outer lexical scope, below the parameters.
            let mut supplied = Vec::new();
            for p in &f.params[..arity] {
                generics::validate(&p.ty, p.name.span)?;
                supplied.push(inner.allocate_local(&p.ty, p.name.span)?);
            }
            // All live captures precede any type-only slots.
            for &k in d
                .captures
                .iter()
                .chain(keys.iter().filter(|k| d.captures.binary_search(k).is_err()))
            {
                let n = &plan.names[&k];
                let outer = &self.nested.as_ref().unwrap().bindings[&k];
                let binding = match &outer.value {
                    BindingValue::Constant(_) => outer.clone(),
                    _ => {
                        let id = inner.allocate_local(&outer.ty, span)?;
                        inner.nested.as_mut().unwrap().captured.insert(id);
                        Binding {
                            ty: outer.ty.clone(),
                            value: BindingValue::Local {
                                id,
                                writable: false,
                            },
                        }
                    }
                };
                inner
                    .nested
                    .as_mut()
                    .unwrap()
                    .bindings
                    .insert(k, binding.clone());
                // Do not expose a transitively forwarded name that a closer binding hides.
                if plan
                    .direct
                    .get(&span.start)
                    .is_some_and(|keys| keys.contains(&k))
                {
                    if n.text == "self"
                        && let BindingValue::Local { id, .. } = binding.value
                    {
                        inner.receiver = Some(id);
                    }
                    inner.scopes[0].insert(n.text.clone(), binding);
                }
            }
            inner.scopes.push(HashMap::new());
            for (p, id) in f.params.iter().zip(&supplied) {
                inner.declare(
                    &p.name,
                    Binding {
                        ty: p.ty.clone(),
                        value: BindingValue::Local {
                            id: *id,
                            writable: true,
                        },
                    },
                )?;
            }
            let count = arity + d.captures.len();
            let mut statements = Vec::new();
            if arity == f.params.len() {
                if let Some(site) = flow::first_yield(&f.statements) {
                    let Type::Stream(elem) = &d.result else {
                        return Err(Diagnostic::new(
                            site,
                            "`yield` を含む関数には `-> stream[T]` が必要です".into(),
                        ));
                    };
                    inner.yield_type = Some(*elem.clone());
                    for p in &f.params {
                        inner.note_stream_type(&p.ty);
                    }
                    for k in &d.captures {
                        inner.note_stream_type(&self.nested.as_ref().unwrap().bindings[k].ty);
                    }
                }
                statements = inner.statements(&f.statements)?;
                if f.result.is_some()
                    && inner.yield_type.is_none()
                    && flow::can_fall_through(&statements)
                {
                    return Err(Diagnostic::new(
                        span,
                        "値を返さずに関数の末尾に到達する経路があります".into(),
                    ));
                }
            } else {
                for p in &f.params[arity..] {
                    let value = inner.typed(p.default.as_ref().unwrap(), p.ty.clone())?;
                    let local = inner.declare_local(&p.name, p.ty.clone(), true)?;
                    statements.push(HirStmt::Store {
                        local,
                        value,
                        initialize: true,
                    });
                }
                let mut values = Vec::new();
                for p in &f.params {
                    let b = inner.resolve(&p.name)?.unwrap();
                    values.push(expr(&b, p.name.span));
                }
                for k in &d.captures {
                    values.push(expr(&inner.nested.as_ref().unwrap().bindings[k], span));
                }
                let call = project::direct_call(d.id, values, d.result.clone(), span);
                statements.push(if d.result == Type::Void {
                    HirStmt::Call(call)
                } else {
                    HirStmt::Return(Some(call))
                });
            }
            if !abstract_only {
                let id = d.entry(arity).0;
                let mut instances = self.world.instances.borrow_mut();
                if !d.captures.is_empty() {
                    instances.nested_arities.insert(id, arity);
                }
                instances
                    .nested
                    .insert(id, inner.function(statements, count));
            }
        }
        Ok(())
    }
    pub(super) fn nested_call(
        &self,
        target: &Expr,
        actual: &CallArguments,
        span: Span,
    ) -> Result<Option<HirExpr>, Diagnostic> {
        let Some(scope) = &self.nested else {
            return Ok(None);
        };
        if let ExprKind::Index { target: base, .. } = &target.kind
            && let ExprKind::Name(n) = &base.kind
            && scope.plan.calls.contains_key(&n.span.start)
        {
            return Err(Diagnostic::new(
                target.span,
                "関数内関数には型引数を指定できません".into(),
            ));
        }
        let ExprKind::Name(name) = &target.kind else {
            return Ok(None);
        };
        let Some(keys) = scope.plan.calls.get(&name.span.start) else {
            return Ok(None);
        };
        let n = actual.values.len();
        let all = keys
            .iter()
            .filter_map(|k| scope.functions.get(k))
            .collect::<Vec<_>>();
        let candidates = all
            .iter()
            .copied()
            .filter(|f| (f.required..=f.params.len()).contains(&n))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Err(argument_count(
                span,
                &name.text,
                n,
                all.iter().map(|f| (f.required, f.params.len())),
            ));
        }
        let resolved = overload::resolve(
            candidates,
            |f| {
                Ok(overload::Match {
                    candidate: f,
                    arity: f.params.len(),
                    arguments: self
                        .check_arguments(&actual.values, f.params.iter().map(|p| p.ty.clone()))?,
                })
            },
            || {
                Diagnostic::new(
                    span,
                    format!("関数 {} の引数の型に一致する定義がありません", name.text),
                )
            },
            span,
        )?;
        let f = resolved.candidate;
        argument_names::check_positions(
            actual,
            argument_names::Position::Argument,
            f.params.len(),
            |i| f.params.get(i).map(|p| p.name.text.as_str()),
        )?;
        let mut args = resolved.arguments.values;
        for k in &f.captures {
            args.push(expr(&scope.bindings[k], span));
        }
        Ok(Some(project::direct_call(
            f.entry(n),
            args,
            f.result.clone(),
            span,
        )))
    }
}
fn expr(b: &Binding, span: Span) -> HirExpr {
    HirExpr {
        span,
        ty: b.ty.clone(),
        kind: b.expression(),
    }
}
