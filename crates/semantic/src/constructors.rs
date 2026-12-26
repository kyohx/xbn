//! A constructor owns independent field slots until every field is ready to publish.
use super::*;
use std::collections::HashSet;
use xb_syntax::{Function, Nominal, Parameter};

pub(super) fn declaration(
    world: &World<'_>,
    owner: &Nominal,
    fields: &[Parameter],
    ctor: &Function,
) -> Result<HirFunction, Diagnostic> {
    let module = ModuleId(owner.module);
    let mut signature = Analyzer::new(world, module, Type::Void);
    signature.applied = &owner.arguments;
    signature.type_arguments = ctor
        .type_params
        .iter()
        .zip(&owner.arguments)
        .map(|(name, ty)| (name.text.clone(), ty.clone()))
        .collect();
    // A same-named global must not expose self before parameter binding is complete.
    signature.unavailable_fields.insert("self".into());
    let mut optional = false;
    for p in &ctor.params {
        generics::validate(&p.ty, p.name.span)?;
        if let Some(e) = &p.default {
            optional = true;
            signature.typed(e, p.ty.clone())?;
        } else if optional {
            return Err(Diagnostic::new(
                p.name.span,
                "デフォルト引数は仮引数の末尾に並べてください".into(),
            ));
        }
        signature.declare_local(&p.name, p.ty.clone(), true)?;
    }

    // Field names shadow module declarations, including before initialization.
    // Constructor parameters are deliberately absent from this scope.
    let mut body = Analyzer::new(world, module, Type::Void);
    body.applied = signature.applied;
    body.type_arguments = signature.type_arguments;
    body.member_owner = Some((owner.module, owner.item));
    for p in &ctor.params {
        body.declare_local(&p.name, p.ty.clone(), true)?;
    }
    let name = Name {
        text: "self".into(),
        span: ctor.name.span,
    };
    let this = body.declare_local(&name, Type::Struct(owner.clone()), true)?;
    let params = std::mem::replace(&mut body.scopes, vec![Default::default()]);
    body.unavailable_fields = fields.iter().map(|f| f.name.text.clone()).collect();
    let mut slots = Vec::with_capacity(fields.len());
    let mut prefix = Vec::new();
    for f in fields {
        let ty = generics::substitute(&f.ty, &owner.arguments);
        generics::validate(&ty, f.name.span)?;
        let value = f
            .default
            .as_ref()
            .map(|e| body.typed(e, ty.clone()))
            .transpose()
            .map_err(|err| err.in_context(format!("フィールド `{}` の既定値", f.name.text)))?;
        let slot = body.allocate_local(&ty, f.name.span)?;
        slots.push((slot, world.collection_storage_kind(&ty)));
        if let Some(value) = value {
            body.unavailable_fields.remove(&f.name.text);
            body.declare(
                &f.name,
                Binding {
                    ty,
                    value: BindingValue::Local {
                        id: slot,
                        writable: true,
                    },
                },
            )?;
            // Field slots have function lifetime. Ordinary reassignment also handles
            // the first write (a managed slot starts without an owned reference).
            prefix.push(HirStmt::Store {
                local: slot,
                value,
                initialize: false,
            });
        }
    }
    body.scopes = params;
    body.unavailable_fields.clear();
    body.receiver = Some(this);
    body.initializing_receiver = true;
    if let Some(span) = flow::first_yield(&ctor.statements) {
        return Err(Diagnostic::new(
            span,
            "コンストラクターで `yield` は使えません".into(),
        ));
    }
    let statements = body.statements(&ctor.statements)?;
    let guard = Init {
        fields,
        this,
        world,
    };
    let mut exits = guard.sequence(
        &statements,
        fields.iter().map(|f| f.default.is_some()).collect(),
    )?;
    for edge in [Edge::Next, Edge::Return] {
        if let Some(state) = exits.take(edge)
            && let Some(i) = state.iter().position(|set| !set)
        {
            return Err(Diagnostic::new(
                ctor.name.span,
                format!(
                    "コンストラクターが未初期化のフィールド `{}` を残して正常終了する経路があります",
                    fields[i].name.text
                ),
            ));
        }
    }
    prefix.extend(statements);
    let mut f = body.function(prefix, ctor.params.len());
    f.returns_value = true;
    f.constructor = Some(ConstructorFrame {
        receiver: this,
        fields: slots,
    });
    Ok(f)
}

type State = Vec<bool>;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    Next,
    Return,
    Break,
    Continue,
    Exit,
    Throw(Option<ExceptionKind>),
}

#[derive(Default)]
struct Edges(Vec<(Edge, State)>);
impl Edges {
    fn join(&mut self, edge: Edge, state: State) {
        if let Some((_, before)) = self.0.iter_mut().find(|(e, _)| *e == edge) {
            for (set, other) in before.iter_mut().zip(state) {
                *set &= other;
            }
        } else {
            self.0.push((edge, state));
        }
    }
    fn merge(&mut self, rhs: Self) {
        for (e, s) in rhs.0 {
            self.join(e, s);
        }
    }
    fn take(&mut self, edge: Edge) -> Option<State> {
        let i = self.0.iter().position(|(e, _)| *e == edge)?;
        Some(self.0.swap_remove(i).1)
    }
    fn throws(&mut self, kind: ExceptionKind, state: &State) {
        self.join(Edge::Throw(Some(kind)), state.clone());
    }

    // Record the ABI exceptions, returning whether the operation can produce a value.
    #[must_use]
    fn numeric(
        &mut self,
        checks: OverflowChecks,
        op: NumericBinary,
        float: bool,
        lhs: Option<&HirExpr>,
        rhs: &HirExpr,
        state: &State,
    ) -> bool {
        use ExceptionKind::{OverflowError, ValueError, ZeroDivisionError};
        use NumericBinary::*;
        if float {
            // Integer-only operators on a float compound target are rejected by the ABI.
            if matches!(
                op,
                IntegerDivide | Remainder | BitAnd | BitOr | BitXor | ShiftLeft | ShiftRight
            ) {
                self.throws(ValueError, state);
                return false;
            }
            return true;
        }
        let right = known_word(rhs, checks);
        if let (Some(a), Some(b)) = (lhs.and_then(|x| known_word(x, checks)), right) {
            if let Err(error) = op.evaluate(NumericMode::new(false, checks), a, b) {
                self.throws(
                    match error {
                        ZERO_DIVISION => ZeroDivisionError,
                        VALUE_ERROR => ValueError,
                        INTEGER_OVERFLOW => OverflowError,
                        _ => unreachable!(),
                    },
                    state,
                );
                return false;
            }
            return true;
        }
        match op {
            Add | Subtract | Multiply if checks == OverflowChecks::On => {
                self.throws(OverflowError, state)
            }
            IntegerDivide | Remainder => {
                if right.is_none_or(|n| n == 0) {
                    self.throws(ZeroDivisionError, state);
                    if right == Some(0) {
                        return false;
                    }
                }
                if checks == OverflowChecks::On
                    && op == IntegerDivide
                    && right.is_none_or(|n| n == -1)
                {
                    self.throws(OverflowError, state);
                }
            }
            ShiftLeft | ShiftRight if right.is_none_or(|n| !(0..64).contains(&n)) => {
                self.throws(ValueError, state);
                if right.is_some() {
                    return false;
                }
            }
            Power => {
                if right.is_none_or(|n| n < 0) {
                    self.throws(ValueError, state);
                    if right.is_some() {
                        return false;
                    }
                }
                if checks == OverflowChecks::On && right.is_none_or(|n| n > 1) {
                    self.throws(OverflowError, state);
                }
            }
            _ => {}
        }
        true
    }

    fn next(state: State) -> Self {
        Self(vec![(Edge::Next, state)])
    }
}

struct Init<'a, 'w> {
    world: &'a World<'w>,
    fields: &'a [Parameter],
    this: LocalId,
}
impl Init<'_, '_> {
    fn is_self(&self, x: &HirExpr) -> bool {
        matches!(x.kind,HirExprKind::Local(id) if id==self.this)
    }

    fn read(&self, index: usize, at: Span, s: &State) -> Result<(), Diagnostic> {
        if !s[index] {
            return Err(Diagnostic::new(
                at,
                format!(
                    "未初期化のフィールド `{}` は読み取れません",
                    self.fields[index].name.text
                ),
            ));
        }
        Ok(())
    }

    // Inspect typed projections, including borrows of nested records and implicit
    // calls generated by the type checker. False means evaluation cannot return a
    // value; abrupt edges retain the state *before* any enclosing store.
    fn expr(&self, x: &HirExpr, s: &State, ex: &mut Edges) -> Result<bool, Diagnostic> {
        use HirExprKind::*;
        match &x.kind {
            Int(_) | Bool(_) | Function(_) => {}
            Data(_) => ex.join(Edge::Throw(Some(ExceptionKind::OverflowError)), s.clone()),
            Global(_) => {
                ex.throws(ExceptionKind::ValueError, s);
                if matches!(x.ty, Type::Struct(_)) {
                    ex.throws(ExceptionKind::OverflowError, s);
                }
            }
            Local(_) if matches!(x.ty, Type::Struct(_)) && !self.is_self(x) => {
                ex.join(Edge::Throw(Some(ExceptionKind::OverflowError)), s.clone())
            }
            Local(_) => {}
            Unary(op, v) => {
                if !self.expr(v, s, ex)? {
                    return Ok(false);
                }
                if self.world.checks == OverflowChecks::On
                    && *op == UnaryOp::Negate
                    && x.ty == Type::Int
                {
                    let n = known_word(v, self.world.checks);
                    if n.is_none_or(|n| n == i64::MIN) {
                        ex.throws(ExceptionKind::OverflowError, s);
                    }
                    if n == Some(i64::MIN) {
                        return Ok(false);
                    }
                }
            }
            Binary(op, a, b) => {
                if !self.expr(a, s, ex)? {
                    return Ok(false);
                }
                // A short-circuit branch can return a value even if its RHS cannot.
                let evaluate_rhs = match op {
                    BinaryOp::And => known_word(a, self.world.checks).map(|n| n != 0),
                    BinaryOp::Or => known_word(a, self.world.checks).map(|n| n == 0),
                    BinaryOp::Coalesce => match a.kind {
                        Int(0) => Some(true),
                        Call {
                            callee: Callee::Builtin(Operation::OptionalSome),
                            ..
                        } => Some(false),
                        _ => None,
                    },
                    _ => Some(true),
                };
                if evaluate_rhs != Some(false)
                    && !self.expr(b, s, ex)?
                    && evaluate_rhs == Some(true)
                {
                    return Ok(false);
                }
                if let Some(numeric) = numeric_binary(*op) {
                    return Ok(ex.numeric(self.world.checks, numeric, false, Some(a), b, s));
                } else if *op == BinaryOp::Coalesce && matches!(x.ty, Type::Struct(_)) {
                    ex.throws(ExceptionKind::OverflowError, s);
                }
            }
            Call { callee, args } => {
                if let Callee::Indirect(target) = callee
                    && !self.expr(target, s, ex)?
                {
                    return Ok(false);
                }
                for a in args {
                    if !self.expr(a, s, ex)? {
                        return Ok(false);
                    }
                }
                match callee {
                    Callee::Builtin(Operation::GetField | Operation::BorrowField) => {
                        if self.is_self(&args[0])
                            && let Int(i) = args[1].kind
                        {
                            self.read(i as usize, args[1].span, s)?;
                        }
                        if matches!(x.ty, Type::Struct(_)) {
                            ex.join(Edge::Throw(Some(ExceptionKind::OverflowError)), s.clone());
                        }
                    }
                    Callee::Builtin(Operation::SystemExit) => {
                        // The runtime validates the code before requesting termination.
                        let code = known_word(&args[0], self.world.checks);
                        // Immediate termination never transfers control to XBN finally blocks.
                        let cleanup = args.get(1).is_none_or(|v| {
                            known_word(v, self.world.checks).is_none_or(|n| n == 0)
                        });
                        if cleanup && code.is_none_or(|n| u8::try_from(n).is_ok()) {
                            ex.join(Edge::Exit, s.clone());
                        }
                        if code.is_none_or(|n| u8::try_from(n).is_err()) {
                            ex.throws(ExceptionKind::ValueError, s);
                        }
                        return Ok(false);
                    }
                    Callee::Builtin(Operation::Numeric) => {
                        let Int(op) = args[0].kind else {
                            unreachable!()
                        };
                        let Int(float) = args[1].kind else {
                            unreachable!()
                        };
                        return Ok(ex.numeric(
                            self.world.checks,
                            NumericBinary::from_word(op).unwrap(),
                            float != 0,
                            Some(&args[2]),
                            &args[3],
                            s,
                        ));
                    }
                    Callee::Builtin(Operation::FloatNegate | Operation::IntToFloat) => {}
                    Callee::Builtin(Operation::ExceptionNew) => {
                        ex.join(Edge::Throw(Some(ExceptionKind::OverflowError)), s.clone())
                    }
                    _ => {
                        ex.join(Edge::Throw(None), s.clone());
                        ex.join(Edge::Exit, s.clone());
                    }
                }
            }
        }
        Ok(true)
    }

    fn sequence(&self, body: &[HirStmt], initial: State) -> Result<Edges, Diagnostic> {
        let mut exits = Edges::next(initial);
        for stmt in body {
            let Some(s) = exits.take(Edge::Next) else {
                break;
            };
            exits.merge(self.statement(stmt, s)?);
        }
        Ok(exits)
    }

    fn statement(&self, stmt: &HirStmt, mut s: State) -> Result<Edges, Diagnostic> {
        use HirStmt::*;
        let mut ex = Edges::default();
        let next = match stmt {
            Block(body) => return self.sequence(body, s),
            Return(_) => Edge::Return,
            Break => Edge::Break,
            Continue => Edge::Continue,
            Throw(x) => {
                if !self.expr(x, &s, &mut ex)? {
                    return Ok(ex);
                }
                let Type::Exception(kind) = x.ty else {
                    unreachable!()
                };
                let concrete = matches!(
                    x.kind,
                    HirExprKind::Call {
                        callee: Callee::Builtin(Operation::ExceptionNew),
                        ..
                    }
                );
                Edge::Throw((concrete || kind != ExceptionKind::Error).then_some(kind))
            }
            Yield(_) => unreachable!("constructor yield rejected"),
            StoreGlobal {
                value, initialize, ..
            } => {
                // MIR checks the target's initialization flag before evaluating the RHS.
                if !initialize {
                    ex.throws(ExceptionKind::ValueError, &s);
                }
                if !self.expr(value, &s, &mut ex)? {
                    return Ok(ex);
                }
                Edge::Next
            }
            Store { value, .. } | Print(value) | Call(value) => {
                if !self.expr(value, &s, &mut ex)? {
                    return Ok(ex);
                }
                Edge::Next
            }
            SetField {
                target,
                field,
                value,
                operator,
            } => {
                if !self.expr(target, &s, &mut ex)? {
                    return Ok(ex);
                }
                let direct = self.is_self(target);
                if direct && operator.is_some() {
                    self.read(*field, target.span, &s)?;
                }
                if !self.expr(value, &s, &mut ex)? {
                    return Ok(ex);
                }
                if matches!(value.ty, Type::Struct(_))
                    || (operator.is_some() && value.ty == Type::String)
                {
                    ex.throws(ExceptionKind::OverflowError, &s);
                } else if let Some(op) = operator
                    && !ex.numeric(
                        self.world.checks,
                        *op,
                        value.ty == Type::Float,
                        None,
                        value,
                        &s,
                    )
                {
                    return Ok(ex);
                }
                if direct {
                    s[*field] = true;
                }
                Edge::Next
            }
            SetIndex {
                target,
                indices,
                value,
                operator,
            } => {
                if !self.expr(target, &s, &mut ex)? {
                    return Ok(ex);
                }
                for i in indices {
                    if !self.expr(i, &s, &mut ex)? {
                        return Ok(ex);
                    }
                }
                // An indexed place is evaluated before the RHS. Bounds checking may
                // be delayed for an infallible RHS, but that cannot change its edges.
                // A plain dictionary write inserts a missing key; only an update
                // reads the old entry before evaluating the replacement.
                match &target.ty {
                    Type::Array(..) | Type::Bytes => ex.throws(ExceptionKind::IndexError, &s),
                    Type::Dict(..) if operator.is_some() => ex.throws(ExceptionKind::KeyError, &s),
                    Type::Dict(..) => {}
                    _ => unreachable!("invalid indexed assignment target"),
                }
                if !self.expr(value, &s, &mut ex)? {
                    return Ok(ex);
                }
                if let Some(op) = operator
                    && value.ty != Type::String
                    && !ex.numeric(
                        self.world.checks,
                        *op,
                        value.ty == Type::Float,
                        None,
                        value,
                        &s,
                    )
                {
                    return Ok(ex);
                }
                // A wrapping integer array update only reads and writes a word.
                // The index and operand exceptions were recorded above.
                let wrapping_update = self.world.checks == OverflowChecks::Off
                    && matches!(&target.ty, Type::Array(element, _) if **element == Type::Int)
                    && matches!(
                        operator,
                        Some(NumericBinary::Add | NumericBinary::Subtract | NumericBinary::Multiply)
                    );
                if !wrapping_update {
                    ex.join(Edge::Throw(None), s.clone());
                }
                Edge::Next
            }
            If {
                branches,
                else_body,
            } => {
                for b in branches {
                    if !self.expr(&b.condition, &s, &mut ex)? {
                        return Ok(ex);
                    }
                    let k = flow::known_bool(&b.condition, self.world.checks);
                    if k != Some(false) {
                        ex.merge(self.sequence(&b.body, s.clone())?);
                    }
                    if k == Some(true) {
                        return Ok(ex);
                    }
                }
                ex.merge(self.sequence(else_body, s)?);
                return Ok(ex);
            }
            Switch {
                target,
                cases,
                fallback,
            } => {
                if !self.expr(target, &s, &mut ex)? {
                    return Ok(ex);
                }
                let known = constant_selector(target, self.world.checks);
                let mut seen = HashSet::new();
                for c in cases {
                    if target.ty == Type::String {
                        // A string case materializes the candidate before comparing it.
                        ex.throws(ExceptionKind::OverflowError, &s);
                    }
                    let mut reachable = false;
                    for candidate in &c.candidates {
                        if let Some(key) = case_key(candidate, &target.ty) {
                            if let Some(value) = &known {
                                if Some(&key) == value.as_ref() {
                                    ex.merge(self.sequence(&c.body, s)?);
                                    return Ok(ex);
                                }
                            } else {
                                reachable |= seen.insert(key);
                            }
                        }
                    }
                    if reachable {
                        ex.merge(self.sequence(&c.body, s.clone())?);
                    }
                }
                let covered = |n| seen.contains(&ConstantValue::Word(n));
                let exhaustive = known.is_none()
                    && match &target.ty {
                        Type::Bool => covered(0) && covered(1),
                        Type::Enum(id) => self.world.enum_values_covered(id, covered),
                        _ => false,
                    };
                if !exhaustive {
                    ex.merge(self.sequence(fallback, s)?);
                }
                return Ok(ex);
            }
            While { condition, body } => {
                if !self.expr(condition, &s, &mut ex)? {
                    return Ok(ex);
                }
                let known = flow::known_bool(condition, self.world.checks);
                if known != Some(true) {
                    ex.join(Edge::Next, s.clone());
                }
                if known != Some(false) {
                    ex.merge(self.iteration(body, s, known == Some(true))?);
                }
                return Ok(ex);
            }
            For {
                start,
                end,
                step,
                body,
                ..
            } => {
                for x in [start, end, step] {
                    if !self.expr(x, &s, &mut ex)? {
                        return Ok(ex);
                    }
                }
                let bounds = (
                    flow::known_int(start, self.world.checks),
                    flow::known_int(end, self.world.checks),
                    flow::known_int(step, self.world.checks),
                );
                if bounds.2 == Some(0) {
                    ex.throws(ExceptionKind::ValueError, &s);
                    return Ok(ex);
                }
                if bounds.2.is_none() {
                    ex.throws(ExceptionKind::ValueError, &s);
                }
                let enters = match bounds {
                    (Some(a), Some(b), Some(d)) => Some(if d > 0 { a <= b } else { a >= b }),
                    _ => None,
                };
                if enters != Some(true) {
                    ex.join(Edge::Next, s.clone());
                }
                if enters != Some(false) {
                    ex.merge(self.iteration(body, s, false)?);
                }
                return Ok(ex);
            }
            ForIn { iterable, body, .. } => {
                if !self.expr(iterable, &s, &mut ex)? {
                    return Ok(ex);
                }
                if matches!(iterable.ty, Type::Stream(_)) {
                    ex.join(Edge::Exit, s.clone());
                }
                ex.join(Edge::Throw(None), s.clone());
                ex.join(Edge::Next, s.clone());
                ex.merge(self.iteration(body, s, false)?);
                return Ok(ex);
            }
            Try {
                body,
                catches,
                finally,
            } => {
                let inner = self.sequence(body, s)?;
                let mut handlers: Vec<Edges> =
                    (0..catches.len()).map(|_| Edges::default()).collect();
                for (e, s) in inner.0 {
                    if let Edge::Throw(kind) = e {
                        for k in ExceptionKind::ALL
                            .into_iter()
                            .filter(|k| kind.is_none_or(|specified| specified == *k))
                        {
                            if let Some(i) = catches
                                .iter()
                                .position(|c| c.kind == ExceptionKind::Error || c.kind == k)
                            {
                                handlers[i].join(Edge::Next, s.clone());
                            } else {
                                ex.join(Edge::Throw(Some(k)), s.clone());
                            }
                        }
                        continue;
                    }
                    ex.join(e, s);
                }
                for (catch, mut h) in catches.iter().zip(handlers) {
                    if let Some(s) = h.take(Edge::Next) {
                        ex.merge(self.sequence(&catch.body, s)?);
                    }
                }
                if let Some(cleanup) = finally {
                    return self.cleanup(cleanup, ex);
                }
                return Ok(ex);
            }
        };
        ex.join(next, s);
        Ok(ex)
    }

    fn iteration(&self, body: &[HirStmt], s: State, infinite: bool) -> Result<Edges, Diagnostic> {
        // Every iteration enters with at least the first iteration's initialized fields.
        let mut ex = self.sequence(body, s)?;
        let fall = ex.take(Edge::Next);
        let repeated = ex.take(Edge::Continue);
        if !infinite {
            for s in fall.into_iter().chain(repeated) {
                ex.join(Edge::Next, s);
            }
        }
        if let Some(s) = ex.take(Edge::Break) {
            ex.join(Edge::Next, s);
        }
        Ok(ex)
    }

    fn cleanup(&self, body: &[HirStmt], mut incoming: Edges) -> Result<Edges, Diagnostic> {
        let Some((_, first)) = incoming.0.first() else {
            return Ok(incoming);
        };
        let mut common = first.clone();
        for (_, s) in &incoming.0[1..] {
            for (f, v) in common.iter_mut().zip(s) {
                *f &= v;
            }
        }
        // Check finally once, even when deeply nested. Fields only become initialized;
        // add its guaranteed writes to each original continuation independently.
        let mut finish = self.sequence(body, common)?;
        if let Some(done) = finish.take(Edge::Next) {
            for (_, s) in &mut incoming.0 {
                for (f, v) in s.iter_mut().zip(&done) {
                    *f |= v;
                }
            }
            finish.merge(incoming);
        }
        Ok(finish)
    }
}

// NaN never matches a float case; -0.0 and +0.0 compare equal in MIR.
fn case_key(value: &ConstantValue, ty: &Type) -> Option<ConstantValue> {
    if *ty == Type::Float
        && let ConstantValue::Word(bits) = value
    {
        let value = f64::from_bits(*bits as u64);
        if value.is_nan() {
            return None;
        }
        if value == 0.0 {
            return Some(ConstantValue::Word(0));
        }
    }
    Some(value.clone())
}

// Outer None: dynamic. Inner None: known NaN.
fn constant_selector(expr: &HirExpr, checks: OverflowChecks) -> Option<Option<ConstantValue>> {
    if matches!(expr.kind, HirExprKind::Local(_) | HirExprKind::Global(_)) {
        return None;
    }
    Some(case_key(&evaluate_expression(expr, checks).ok()?, &expr.ty))
}

fn known_word(expr: &HirExpr, checks: OverflowChecks) -> Option<i64> {
    if matches!(expr.kind, HirExprKind::Local(_) | HirExprKind::Global(_)) {
        return None;
    }
    match evaluate_expression(expr, checks).ok()? {
        ConstantValue::Word(word) => Some(word),
        ConstantValue::Text(_) => None,
    }
}
