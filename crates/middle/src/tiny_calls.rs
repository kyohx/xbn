use super::*;

// A single straight-line return. Never move a safepoint, a managed owner, an
// exception edge or a call (including recursive calls) across a function boundary.
const MAX_VALUES: usize = 7;
const MAX_SITES: usize = 8;

#[derive(Clone, Copy)]
enum Step {
    Arg(usize),
    Const(i64),
    Binary(IntegerBinary, ValueId, ValueId),
    Compare(Comparison, ValueId, ValueId),
}

fn recipe(f: &MirFunction) -> Option<Vec<Step>> {
    let [block] = f.blocks.as_slice() else {
        return None;
    };
    let Some(Terminator::Return(Some(result))) = block.terminator else {
        return None;
    };
    if f.yield_kind.is_some()
        || !f.managed_slots.is_empty()
        || f.parameter_count > 4
        || block.instructions.len() > MAX_VALUES
        || result.0 + 1 != block.instructions.len()
    {
        return None;
    }
    let mut steps = Vec::new();
    for inst in &block.instructions {
        let (dst, step) = match *inst {
            Instruction::Load { dst, slot } if slot.0 < f.parameter_count => {
                (dst, Step::Arg(slot.0))
            }
            Instruction::ConstInt { dst, value } => (dst, Step::Const(value)),
            Instruction::IntegerBinary { dst, op, lhs, rhs }
                if matches!(
                    op,
                    IntegerBinary::BitAnd | IntegerBinary::BitOr | IntegerBinary::BitXor
                ) || (matches!(op, IntegerBinary::ShiftLeft | IntegerBinary::ShiftRight)
                    && matches!(steps.get(rhs.0), Some(Step::Const(0..=63)))) =>
            {
                (dst, Step::Binary(op, lhs, rhs))
            }
            Instruction::Compare { dst, op, lhs, rhs } => (dst, Step::Compare(op, lhs, rhs)),
            _ => return None,
        };
        if dst.0 != steps.len() {
            return None;
        }
        steps.push(step);
    }
    matches!(steps.last(), Some(Step::Binary(..) | Step::Compare(..))).then_some(steps)
}

pub(super) fn expand(functions: &mut [MirFunction]) {
    // Snapshot candidates before rewriting callers: no transitive expansion.
    let recipes: Vec<_> = functions.iter().map(recipe).collect();
    for caller in functions.iter_mut().filter(|f| f.yield_kind.is_none()) {
        let mut sites = 0;
        for block in &mut caller.blocks {
            let Some(Terminator::Call {
                target: CallTarget::Direct(id),
                args,
                result: Some(result),
                next,
                ..
            }) = &block.terminator
            else {
                continue;
            };
            let Some(steps) = &recipes[id.0] else {
                continue;
            };
            // Arguments are already evaluated exactly once, left-to-right. A
            // parameter load just reuses its value, even for repeated parameters.
            let mut values = [ValueId(0); MAX_VALUES];
            for (i, &step) in steps.iter().enumerate() {
                if let Step::Arg(arg) = step {
                    values[i] = args[arg];
                    continue;
                }
                let dst = if i + 1 == steps.len() {
                    *result
                } else {
                    let dst = ValueId(caller.value_count);
                    caller.value_count += 1;
                    dst
                };
                block.instructions.push(match step {
                    Step::Const(value) => Instruction::ConstInt { dst, value },
                    Step::Binary(op, a, b) => Instruction::IntegerBinary {
                        dst,
                        op,
                        lhs: values[a.0],
                        rhs: values[b.0],
                    },
                    Step::Compare(op, a, b) => Instruction::Compare {
                        dst,
                        op,
                        lhs: values[a.0],
                        rhs: values[b.0],
                    },
                    Step::Arg(_) => unreachable!(),
                });
                values[i] = dst;
            }
            block.terminator = Some(Terminator::Jump(*next));
            sites += 1;
            if sites == MAX_SITES {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(source: &str) -> MirProgram {
        let ast = xb_syntax::parse(source).unwrap();
        lower(&xb_semantic::analyze(&ast).unwrap())
    }

    fn calls(f: &MirFunction) -> Vec<usize> {
        f.blocks
            .iter()
            .filter_map(|b| match &b.terminator {
                Some(Terminator::Call {
                    target: CallTarget::Direct(id),
                    ..
                }) => Some(id.0),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_bounded_infallible_no_poll_returns_expand() {
        let p = program(
            "func green(x: int) -> int\nreturn (x >> 8) & 255\nendfunc\n\
            func add(x: int) -> int\nreturn x + 1\nendfunc\n\
            func dynamic(x: int) -> int\nreturn x >> x\nendfunc\n\
            func polled(x: int) -> int\nlet y = x\nreturn y & 255\nendfunc\n\
            func owner(x: int[], y: int) -> int\nreturn y & 255\nendfunc\n\
            func checked(x: int) -> int\nreturn x // 3\nendfunc\n\
            func wrapper(x: int) -> int\nreturn green(x)\nendfunc\n\
            func main()\nprint(green(add(dynamic(polled(owner([1], checked(wrapper(1))))))))\nendfunc",
        );
        assert_eq!(calls(&p.functions[7]), vec![6, 5, 4, 3, 2, 1]);
        assert!(calls(&p.functions[6]).is_empty());
    }

    #[test]
    fn caps_expansion_per_caller() {
        let sites = "print(mask(42))\n".repeat(MAX_SITES + 2);
        let p = program(&format!(
            "func mask(x: int) -> int\nreturn x & 7\nendfunc\nfunc main()\n{sites}endfunc"
        ));
        assert_eq!(calls(&p.functions[1]), vec![0; 2]);
    }
}
