//! Successor traversal, ordering and loop analysis on completed MIR graphs.

use crate::{BlockId, Instruction, MirFunction, Terminator};

impl Terminator {
    pub fn for_each_successor(&self, mut visit: impl FnMut(BlockId)) {
        match *self {
            Self::Jump(next) => visit(next),
            Self::Switch {
                ref entries,
                fallback,
                ..
            } => {
                for &(_, body) in entries {
                    visit(body);
                }
                visit(fallback);
            }
            Self::Branch {
                when_true: a,
                when_false: b,
                ..
            }
            | Self::CheckedBinary {
                next: a,
                overflow: b,
                ..
            }
            | Self::CheckedNegate {
                next: a,
                overflow: b,
                ..
            }
            | Self::Call {
                next: a,
                failure: b,
                ..
            }
            | Self::CheckGlobal {
                next: a,
                failure: b,
                ..
            }
            | Self::Yield {
                resume: a,
                close: b,
                ..
            } => {
                visit(a);
                visit(b);
            }
            Self::Return(_) | Self::Signal | Self::Unreachable => {}
        }
    }
}

impl MirFunction {
    /// Only this bounded subset may enter an unpolled body when its thread has
    /// no pending collection. Calls, managed owners, streams, globals, and new
    /// instructions are excluded unless proven incapable of creating work.
    pub fn can_skip_idle_gc_in_loop(&self) -> bool {
        if !self.managed_slots.is_empty() || self.yield_kind.is_some() || self.blocks.len() > 64 {
            return false;
        }
        let mut blocks = self.blocks.len();
        let mut instructions = 0;
        for block in &self.blocks {
            instructions += block.instructions.len();
            if let Some(Terminator::Switch { entries, .. }) = &block.terminator {
                // Charge the ordered comparisons represented by this compact terminator.
                blocks += entries.len().saturating_sub(1);
                instructions += 2 * entries.len(); // integer constant and comparison per key
            }
            if blocks > 64 || instructions > 192 {
                return false;
            }
        }
        let mut seen = vec![false; self.blocks.len()];
        let mut has_back_edge = false;
        for id in self.reverse_postorder() {
            let block = &self.blocks[id.0];
            let term = block.terminator.as_ref().unwrap();
            if !matches!(
                term,
                Terminator::Jump(_)
                    | Terminator::Branch { .. }
                    | Terminator::Switch { .. }
                    | Terminator::CheckedBinary { .. }
                    | Terminator::CheckedNegate { .. }
                    | Terminator::Return(_)
                    | Terminator::Signal
                    | Terminator::Unreachable
            ) || !block.instructions.iter().all(|inst| {
                matches!(
                    inst,
                    Instruction::Safepoint | Instruction::ConstInt { .. } | Instruction::Load { .. }
                    | Instruction::Store { .. } | Instruction::Compare { .. }
                    | Instruction::IntegerBinary { .. } | Instruction::BitNot { .. }
                    | Instruction::Select { .. }
                    // Checked arithmetic can record a leaf exception and read its kind.
                    | Instruction::RecordFailure { .. } | Instruction::PendingKind { .. }
                )
            }) {
                return false;
            }
            seen[id.0] = true;
            term.for_each_successor(|to| has_back_edge |= seen[to.0]);
        }
        has_back_edge
    }

    /// Orders reachable blocks so that definitions in dominating blocks precede uses.
    pub fn reverse_postorder(&self) -> Vec<BlockId> {
        let mut order = Vec::new();
        let mut visited = vec![false; self.blocks.len()];
        let mut stack = vec![(BlockId(0), false)];
        while let Some((id, expanded)) = stack.pop() {
            if expanded {
                order.push(id);
            } else if !visited[id.0] {
                visited[id.0] = true;
                stack.push((id, true));
                let terminator = self.blocks[id.0]
                    .terminator
                    .as_ref()
                    .expect("MIR block must be terminated");
                terminator.for_each_successor(|id| stack.push((id, false)));
            }
        }
        order.reverse();
        order
    }
}
