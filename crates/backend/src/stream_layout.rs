use xb_middle::{CallTarget, FailureCode, Instruction, MirFunction, Terminator};

/// Zero-based payload indices. The runtime keeps the resume state in word zero.
pub(super) struct StreamLayout {
    pub slots: Vec<Option<usize>>,
    pub values: Vec<Option<usize>>,
    pub words: usize,
}

#[derive(Default, Clone)]
struct Access {
    reads: Vec<usize>,
    writes: Vec<usize>,
    required: bool,
}

impl Access {
    fn read(&mut self, block: usize) {
        // Only a read before the block's first write needs an incoming value.
        if self.writes.last() != Some(&block) && self.reads.last() != Some(&block) {
            self.reads.push(block);
        }
    }

    fn write(&mut self, block: usize) {
        if self.writes.last() != Some(&block) {
            self.writes.push(block);
        }
    }

    fn spans_yield(
        mut self,
        id: usize,
        function: &MirFunction,
        predecessors: &[Vec<usize>],
        stop: &mut [usize],
    ) -> bool {
        if self.required {
            return true;
        }
        for b in self.writes {
            stop[b] = id;
        }
        while let Some(b) = self.reads.pop() {
            for &pred in &predecessors[b] {
                // Even a write in the yielding block precedes suspension.
                if matches!(
                    function.blocks[pred].terminator,
                    Some(Terminator::Yield { .. })
                ) {
                    return true;
                }
                if stop[pred] == id {
                    continue;
                }
                stop[pred] = id;
                self.reads.push(pred);
            }
        }
        false
    }
}

impl StreamLayout {
    pub fn new(function: &MirFunction) -> Self {
        let mut slots = vec![Access::default(); function.slot_count];
        let mut values = vec![Access::default(); function.value_count];
        let mut predecessors = vec![Vec::new(); function.blocks.len()];

        // The factory copies arguments before the first resume. Frame::drop can
        // visit every managed slot, even if the stream is never consumed.
        for slot in &mut slots[..function.parameter_count] {
            slot.required = true;
        }
        for slot in &function.managed_slots {
            slots[slot.0].required = true;
        }

        for id in function.reverse_postorder() {
            let b = id.0;
            let block = &function.blocks[b];
            for instruction in &block.instructions {
                use Instruction::*;
                match *instruction {
                    Load { slot, dst } => {
                        slots[slot.0].read(b);
                        values[dst.0].write(b);
                    }
                    Store { slot, value } => {
                        values[value.0].read(b);
                        slots[slot.0].write(b);
                    }
                    Raise { value, .. }
                    | RestorePending { value }
                    | StoreGlobal { value, .. }
                    | Retain { value }
                    | PrintInt { value }
                    | RecordFailure {
                        code: FailureCode::Status(value),
                        ..
                    } => values[value.0].read(b),
                    Compare { dst, lhs, rhs, .. } | IntegerBinary { dst, lhs, rhs, .. } => {
                        values[lhs.0].read(b);
                        values[rhs.0].read(b);
                        values[dst.0].write(b);
                    }
                    BitNot { dst, operand } => {
                        values[operand.0].read(b);
                        values[dst.0].write(b);
                    }
                    Select {
                        dst,
                        condition,
                        when_true,
                        when_false,
                    } => {
                        values[condition.0].read(b);
                        values[when_true.0].read(b);
                        values[when_false.0].read(b);
                        values[dst.0].write(b);
                    }
                    PendingKind { dst }
                    | TakePending { dst }
                    | LiteralAddress { dst, .. }
                    | ConstInt { dst, .. }
                    | FunctionAddress { dst, .. }
                    | LoadGlobal { dst, .. } => values[dst.0].write(b),
                    Safepoint
                    | ClearSlot { .. }
                    | ReleaseGlobal { .. }
                    | RecordFailure {
                        code: FailureCode::Immediate(_),
                        ..
                    } => {}
                }
            }

            use Terminator::*;
            match *block
                .terminator
                .as_ref()
                .expect("MIR block must be terminated")
            {
                Jump(next) => predecessors[next.0].push(b),
                Branch {
                    condition,
                    when_true,
                    when_false,
                } => {
                    values[condition.0].read(b);
                    predecessors[when_true.0].push(b);
                    predecessors[when_false.0].push(b);
                }
                CheckedBinary {
                    dst,
                    lhs,
                    rhs,
                    next,
                    overflow,
                    ..
                } => {
                    values[lhs.0].read(b);
                    values[rhs.0].read(b);
                    values[dst.0].write(b);
                    predecessors[next.0].push(b);
                    predecessors[overflow.0].push(b);
                }
                CheckedNegate {
                    dst,
                    operand,
                    next,
                    overflow,
                } => {
                    values[operand.0].read(b);
                    values[dst.0].write(b);
                    predecessors[next.0].push(b);
                    predecessors[overflow.0].push(b);
                }
                CheckGlobal { next, failure, .. } => {
                    predecessors[next.0].push(b);
                    predecessors[failure.0].push(b);
                }
                Call {
                    target,
                    ref args,
                    result,
                    status,
                    next,
                    failure,
                    ..
                } => {
                    if let CallTarget::Indirect(value) = target {
                        values[value.0].read(b);
                    }
                    for value in args {
                        values[value.0].read(b);
                    }
                    if let Some(dst) = result {
                        values[dst.0].write(b);
                    }
                    values[status.0].write(b);
                    predecessors[next.0].push(b);
                    predecessors[failure.0].push(b);
                }
                Yield {
                    value,
                    resume,
                    close,
                } => {
                    values[value.0].read(b);
                    predecessors[resume.0].push(b);
                    predecessors[close.0].push(b);
                }
                Return(Some(value)) => values[value.0].read(b),
                Return(None) | Signal | Unreachable => {}
            }
        }

        // Walk backwards from each incoming use until a definition or yield.
        // A generation per location avoids a dense block x value matrix.
        let mut stop = vec![usize::MAX; function.blocks.len()];
        let mut count = 0;
        let mut indices = slots
            .into_iter()
            .chain(values)
            .enumerate()
            .map(|(id, access)| {
                if access.spans_yield(id, function, &predecessors, &mut stop) {
                    let index = count;
                    count += 1;
                    Some(index)
                } else {
                    None
                }
            });
        let slots = indices.by_ref().take(function.slot_count).collect();
        let values = indices.collect();
        Self {
            slots,
            values,
            words: count + 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_incoming_arguments_and_live_slots_need_frame_words() {
        let ast = xb_syntax::parse(
            r#"
func series(n: int) -> stream[int]
    let local = n + 1
    let saved = local + 2
    yield local
    local = 0
    yield saved + local
endfunc

func main()
endfunc
"#,
        )
        .unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let program = xb_middle::lower(&hir);
        let function = program
            .functions
            .iter()
            .find(|f| f.yield_kind.is_some())
            .unwrap();
        let layout = StreamLayout::new(function);
        assert_eq!(layout.words, 3); // state, n, saved
        assert_eq!(layout.slots[0], Some(0));
        assert!(layout.values.iter().all(Option::is_none));
    }
}
