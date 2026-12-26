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
        self.push(slot, GUARD_RANGE);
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
        let HirExprKind::Local(local) = &l.kind else {
            return;
        };
        let n = match &r.kind {
            HirExprKind::Int(n) => *n,
            HirExprKind::Unary(UnaryOp::Negate, x) => {
                let HirExprKind::Int(v) = x.kind else { return };
                let Some(v) = v.checked_neg() else { return };
                v
            }
            _ => return,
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
            Comparison::Equal => Interval(n, n),
            Comparison::Less => Interval(i64::MIN, n.saturating_sub(1)),
            Comparison::Greater => Interval(n.saturating_add(1), i64::MAX),
            Comparison::LessEqual => Interval(i64::MIN, n),
            Comparison::GreaterEqual => Interval(n, i64::MAX),
            _ => return,
        };
        self.push(local_slot(*local), r)
    }
}

// Conservative, common subdomain for signed offsets. The runtime guard only
// compares endpoints with constants; it cannot overflow or signal early.
pub(super) const GUARD_RANGE: Interval = Interval(i32::MIN as i64, i32::MAX as i64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proven_intervals_cover_every_result_including_extrema() {
        let edges = [
            i64::MIN,
            i64::MIN + 1,
            -3037000500,
            -2,
            -1,
            0,
            1,
            2,
            3037000500,
            i64::MAX - 1,
            i64::MAX,
        ];
        for (i, &a) in edges.iter().enumerate() {
            for &b in &edges[i..] {
                for (j, &c) in edges.iter().enumerate() {
                    for &d in &edges[j..] {
                        for op in [BinaryOp::Add, BinaryOp::Subtract, BinaryOp::Multiply] {
                            let actual = Interval(a, b).result(op, Interval(c, d));
                            let mut extrema = vec![];
                            for x in [a, b] {
                                for y in [c, d] {
                                    extrema.push(match op {
                                        BinaryOp::Add => x.checked_add(y),
                                        BinaryOp::Subtract => x.checked_sub(y),
                                        _ => x.checked_mul(y),
                                    });
                                }
                            }
                            if extrema.contains(&None) {
                                assert_eq!(actual, None);
                            } else {
                                assert_eq!(
                                    actual,
                                    Some(Interval(
                                        extrema.iter().flatten().copied().min().unwrap(),
                                        extrema.iter().flatten().copied().max().unwrap()
                                    ))
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn mir(body: &str) -> MirFunction {
        let source =
            format!("func calc(n: int, a: int[]) -> int\n{body}\nendfunc\nfunc main()\nendfunc");
        lower(&xb_semantic::analyze(&xb_syntax::parse(&source).unwrap()).unwrap())
            .functions
            .remove(0)
    }

    fn checked(f: &MirFunction, op: CheckedArithmetic) -> usize {
        f.blocks.iter().filter(|b|matches!(b.terminator,Some(Terminator::CheckedBinary{op:actual,..}) if actual==op)).count()
    }

    #[test]
    fn comparison_fact_does_not_survive_assignment_or_other_branch() {
        let f = mir("if n >= -10 and n <= 10 then\nreturn n * 2\nendif\nreturn n * 3");
        assert_eq!(checked(&f, CheckedArithmetic::Multiply), 1);
        let f = mir("if n >= 0 and n <= 1 then\nn = a[0]\nreturn n * 2\nendif\nreturn 0");
        assert_eq!(checked(&f, CheckedArithmetic::Multiply), 1);
        let f = mir(
            "if a[0] >= 0 and a[0] <= 1 then\nlet shared = a\nshared[0] = n\nreturn a[0] * 2\nendif\nreturn 0",
        );
        assert_eq!(checked(&f, CheckedArithmetic::Multiply), 1);
    }

    #[test]
    fn ordered_loop_keeps_fallback_and_does_not_duplicate_gc_versions() {
        let f = mir("let s = 0\nfor i = 9 to -5 step -2\ns = i * 4 - -i + 1\nnext\nreturn s");
        assert_eq!(checked(&f, CheckedArithmetic::Multiply), 0);
        assert_eq!(checked(&f, CheckedArithmetic::Subtract), 0);
        assert_eq!(checked(&f, CheckedArithmetic::Add), 1); // advancement
        assert!(
            f.blocks
                .iter()
                .all(|b| !matches!(b.terminator, Some(Terminator::CheckedNegate { .. })))
        );
        let f = mir("let s = 0\nfor i = n to 0 step -1\ns = i * 4\nnext\nreturn s");
        assert_eq!(checked(&f, CheckedArithmetic::Multiply), 1);
        assert!(
            f.blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .any(|i| matches!(
                    i,
                    Instruction::IntegerBinary {
                        op: IntegerBinary::Multiply,
                        ..
                    }
                ))
        );
        assert!(!f.can_skip_idle_gc_in_loop());
        let f = mir(
            "let s = 0\nfor i = 0 to n\ns = i * 4\nif i == 4 then\nbreak\nendif\nnext\nreturn s",
        );
        assert_eq!(checked(&f, CheckedArithmetic::Multiply), 1);
        assert!(
            !f.blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .any(|i| matches!(
                    i,
                    Instruction::IntegerBinary {
                        op: IntegerBinary::Multiply,
                        ..
                    }
                ))
        );
    }
}
