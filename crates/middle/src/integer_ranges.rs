//! Lexical range facts for signed integer expressions. Never infer a value for
//! an element, field or global: other code may change it through an alias.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Interval(pub i64, pub i64);

impl Interval {
    pub const ANY: Self = Self(i64::MIN, i64::MAX);

    fn intersect(self, other: Self) -> Self {
        let (lo, hi) = (self.0.max(other.0), self.1.min(other.1));
        if lo <= hi { Self(lo, hi) } else { Self::ANY }
    }

    pub fn result(self, op: BinaryOp, rhs: Self) -> Option<Self> {
        let (a, b, c, d) = (
            i128::from(self.0),
            i128::from(self.1),
            i128::from(rhs.0),
            i128::from(rhs.1),
        );
        let (lo, hi) = match op {
            BinaryOp::Add => (a + c, b + d),
            BinaryOp::Subtract => (a - d, b - c),
            BinaryOp::Multiply => {
                let (ac, ad, bc, bd) = (a * c, a * d, b * c, b * d);
                (ac.min(ad).min(bc).min(bd), ac.max(ad).max(bc).max(bd))
            }
            _ => return None,
        };
        Some(Self(i64::try_from(lo).ok()?, i64::try_from(hi).ok()?))
    }
}

#[derive(Default)]
pub(super) struct Facts(Vec<(Slot, Interval)>);

impl Facts {
    pub fn push(&mut self, slot: Slot, range: Interval) {
        if range != Interval::ANY && self.0.len() < 16 {
            self.0.push((slot, range));
        }
    }
    pub fn mark(&self) -> usize {
        self.0.len()
    }
    pub fn restore(&mut self, n: usize) {
        self.0.truncate(n)
    }

    pub fn get(&self, expr: &HirExpr) -> Interval {
        self.bound(expr, 8)
    }

    fn bound(&self, e: &HirExpr, depth: usize) -> Interval {
        use BinaryOp::*;
        if e.ty == Type::Byte {
            return Interval(0, 255);
        }
        if depth == 0 || e.ty != Type::Int {
            return Interval::ANY;
        }
        match &e.kind {
            HirExprKind::Int(n) => Interval(*n, *n),
            HirExprKind::Local(id) => self
                .0
                .iter()
                .filter(|(s, _)| *s == local_slot(*id))
                .fold(Interval::ANY, |a, (_, b)| a.intersect(*b)),
            HirExprKind::Unary(UnaryOp::Negate, x) => Interval(0, 0)
                .result(Subtract, self.bound(x, depth - 1))
                .unwrap_or(Interval::ANY),
            HirExprKind::Binary(BitAnd, l, r) => {
                for x in [l, r] {
                    if let HirExprKind::Int(n @ 0..) = x.kind {
                        return Interval(0, n);
                    }
                }
                Interval::ANY
            }
            HirExprKind::Binary(op @ (Add | Subtract | Multiply), l, r) => self
                .bound(l, depth - 1)
                .result(*op, self.bound(r, depth - 1))
                .unwrap_or(Interval::ANY),
            _ => Interval::ANY,
        }
    }

    pub fn loop_bounds(&self, start: &HirExpr, end: &HirExpr, step: &HirExpr) -> Interval {
        let s = self.get(start);
        let e = self.get(end);
        let d = self.get(step);
        let r = if d.0 > 0 {
            Interval(s.0, e.1)
        } else if d.1 < 0 {
            Interval(e.0, s.1)
        } else {
            Interval(s.0.min(e.0), s.1.max(e.1))
        };
        if r.0 > r.1 { Interval::ANY } else { r }
    }

    // A single small straight-line loop may use a checked fallback. Only
    // duplicate non-owning int assignments and their scalar expressions.
    pub fn versionable(&mut self, body: &[HirStmt], slot: Slot, range: Interval) -> bool {
        let mut budget = 32usize;
        let mut expressions = Vec::new();
        fn visit<'a>(x: &'a HirExpr, budget: &mut usize, found: &mut Vec<&'a HirExpr>) -> bool {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            match &x.kind {
                HirExprKind::Int(_) | HirExprKind::Local(_) => true,
                HirExprKind::Unary(_, a) => {
                    if matches!(x.kind, HirExprKind::Unary(UnaryOp::Negate, _)) {
                        found.push(x)
                    }
                    visit(a, budget, found)
                }
                HirExprKind::Binary(op, l, r) => {
                    if matches!(op, BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply) {
                        found.push(x)
                    }
                    visit(l, budget, found) && visit(r, budget, found)
                }
                HirExprKind::Call {
                    callee: Callee::Builtin(Operation::Get),
                    args,
                } if x.ty == Type::Int => args.iter().all(|a| visit(a, budget, found)),
                _ => false,
            }
        }
        if body.is_empty() || body.len()>4 || !body.iter().all(|stmt| matches!(stmt,
            HirStmt::Store{value,..} if value.ty==Type::Int && visit(value,&mut budget,&mut expressions)))
        {return false}
        let scope = self.mark();
        self.push(slot, range);
        let needs = |e: &HirExpr, f: &Self| match &e.kind {
            HirExprKind::Unary(_, x) => f.get(x).0 == i64::MIN,
            HirExprKind::Binary(op, l, r) => f.get(l).result(*op, f.get(r)).is_none(),
            _ => false,
        };
        expressions.retain(|e| needs(e, self));
        self.push(slot, IO32);
        let profitable = expressions.iter().any(|e| !needs(e, self));
        self.restore(scope);
        profitable
    }

    // Only refine small, straight-line branches. Unsupported statements or
    // writes to this local suppress the fact for the whole branch. Int locals
    // are values and calls cannot take their address.
    pub fn assume(&mut self, condition: &HirExpr, body: &[HirStmt], depth: usize) {
        if body.len() > 16 || depth == 0 {
            return;
        }
        let HirExprKind::Binary(op, l, r) = &condition.kind else {
            return;
        };
        if *op == BinaryOp::And {
            self.assume(l, body, depth - 1);
            self.assume(r, body, depth - 1);
            return;
        }
        let BinaryOp::Compare(cmp) = op else { return };
        let (HirExprKind::Local(local), HirExprKind::Int(n)) = (&l.kind, &r.kind) else {
            return;
        };
        if l.ty != Type::Int
            || r.ty != Type::Int
            || !body.iter().all(|s| match s {
                HirStmt::Store { local: id, .. } => id != local,
                HirStmt::Return(_) | HirStmt::Print(_) | HirStmt::Break | HirStmt::Continue => true,
                _ => false,
            })
        {
            return;
        }
        let r = match cmp {
            Comparison::Equal => Interval(*n, *n),
            Comparison::Less => Interval(i64::MIN, n.saturating_sub(1)),
            Comparison::Greater => Interval(n.saturating_add(1), i64::MAX),
            Comparison::LessEqual => Interval(i64::MIN, *n),
            Comparison::GreaterEqual => Interval(*n, i64::MAX),
            _ => return,
        };
        self.push(local_slot(*local), r)
    }
}

// Conservative, common subdomain for signed offsets. The runtime guard only
// compares endpoints with constants; it cannot overflow or signal early.
pub(super) const IO32: Interval = Interval(i32::MIN as i64, i32::MAX as i64);
