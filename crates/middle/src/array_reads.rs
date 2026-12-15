use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Index {
    Slot(Slot),
    Literal(i64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Address(Slot, Index);

impl Address {
    pub(super) fn of(args: &[HirExpr]) -> Option<Self> {
        let [array, index] = args else { return None };
        let HirExprKind::Local(id) = array.kind else {
            return None;
        };
        let index = match index.kind {
            HirExprKind::Local(id) => Index::Slot(local_slot(id)),
            HirExprKind::Int(value) => Index::Literal(value),
            _ => return None,
        };
        Some(Self(local_slot(id), index))
    }
}

// Two successful reads cover both sides of a swap without per-function allocation.
// The local array owns each referenced element until a write, clear or unknown call.
#[derive(Clone, Copy, Default)]
pub(super) struct Reads([Option<(Address, ValueId)>; 2]);

impl Reads {
    pub(super) fn get(&self, address: Address) -> Option<ValueId> {
        self.0
            .iter()
            .flatten()
            .find_map(|&(key, value)| (key == address).then_some(value))
    }

    pub(super) fn remember(&mut self, address: Address, value: ValueId) {
        self.0 = [Some((address, value)), self.0[0]];
    }

    pub(super) fn invalidate(&mut self, slot: Slot) {
        for entry in &mut self.0 {
            if let Some((Address(array, index), _)) = *entry
                && (array == slot || index == Index::Slot(slot))
            {
                *entry = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(body: &str) -> usize {
        let source = format!(
            "func main()\nlet a = [1, 2]\nlet i = 0\nlet j = 1\n{body}\nendfunc\n\
             func change(a: int[])\na[0] = 2\nendfunc"
        );
        let ast = xb_syntax::parse(&source).unwrap();
        let program = lower(&xb_semantic::analyze(&ast).unwrap());
        program.functions[0]
            .blocks
            .iter()
            .filter(|block| {
                matches!(
                    block.terminator,
                    Some(Terminator::Call {
                        target: CallTarget::Runtime(Operation::ArrayGet),
                        ..
                    })
                )
            })
            .count()
    }

    #[test]
    fn reuses_only_dominating_reads_with_stable_inputs() {
        assert_eq!(reads("let x = a[i] * a[i]"), 1);
        assert_eq!(reads("let x = a[0] + a[0]"), 1);
        assert_eq!(reads("let x = a[i] + a[j]"), 2);
        for statement in ["i = j", "a = [4]", "b[i] = 4", "change(b)", "remove_at(a, 0)"] {
            let body = format!("let b = a\nlet x = a[i]\n{statement}\nlet y = a[i]");
            assert_eq!(reads(&body), 2, "{statement}");
        }
        assert_eq!(reads("if i == j then\nlet x = a[i]\nendif\nlet y = a[i]"), 2);
        assert_eq!(reads("while a[i] > 0\na[i] = 7\nbreak\nendwhile\nlet y = a[i]"), 2);
    }

    #[test]
    fn reuses_the_last_scan_result_in_a_swap() {
        let body = "while a[j] > 1\nj -= 1\nendwhile\nif i <= j then\n\
                     let old = a[i]\na[i] = a[j]\na[j] = old\nendif";
        assert_eq!(reads(body), 2);
    }
}
