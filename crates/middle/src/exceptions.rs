use super::*;

#[derive(Clone, Copy)]
pub(super) struct Destination {
    pub block: BlockId,
    pub locals: usize,
    pub temporaries: usize,
}

pub(super) struct FinallyFrame {
    entry: BlockId,
    reason: Slot,
    saved_signal: Slot,
    returning: Slot,
    locals: usize,
    temporaries: usize,
    continuations: Vec<BlockId>,
}

#[derive(Clone, Copy)]
pub(super) enum Transfer {
    Jump(Destination),
    Return(Option<(Slot, bool)>),
    Restore(Slot, Option<Destination>),
}

impl Builder {
    pub(super) fn destination(&self, block: BlockId) -> Destination {
        Destination {
            block,
            locals: self.locals.len(),
            temporaries: self.temporaries.len(),
        }
    }

    fn jump_to(&mut self, target: Destination) {
        self.emit_clear_temporaries(target.temporaries);
        self.clear_locals(target.locals);
        self.finish(Terminator::Jump(target.block));
    }

    pub(super) fn forward(&mut self, target: Option<Destination>) {
        if let Some(target) = target {
            self.jump_to(target);
        } else {
            self.finish(Terminator::Signal);
        }
    }

    fn begin_finally(&mut self) -> usize {
        let entry = self.new_block();
        let reason = self.new_slot();
        let saved_signal = self.new_slot();
        self.program.managed_slots.push(saved_signal);
        let returning = self.new_slot();
        let index = self.finally_frames.len();
        self.finally_frames.push(FinallyFrame {
            entry,
            reason,
            saved_signal,
            returning,
            locals: self.locals.len(),
            temporaries: self.temporaries.len(),
            continuations: Vec::new(),
        });
        self.finally_stack.push(index);
        index
    }

    pub(super) fn transfer(&mut self, action: Transfer, keep: usize) {
        let leaving = self.finally_stack[keep..].to_vec();
        self.transfer_through(action, &leaving);
    }

    fn transfer_through(&mut self, action: Transfer, leaving: &[usize]) {
        if let Some((&index, outer)) = leaving.split_last() {
            let frame = &self.finally_frames[index];
            let (entry, reason, returning, locals, temps, choice) = (
                frame.entry,
                frame.reason,
                frame.returning,
                frame.locals,
                frame.temporaries,
                frame.continuations.len(),
            );
            self.emit_clear_temporaries(temps);
            self.clear_locals(locals);
            let value = self.integer(choice as i64);
            self.store(reason, value);
            let value = self.integer(i64::from(matches!(
                action,
                Transfer::Return(Some((_, true)))
            )));
            self.store(returning, value);
            let resume = self.new_block();
            self.finally_frames[index].continuations.push(resume);
            self.finish(Terminator::Jump(entry));
            self.start(resume);
            self.transfer_through(action, outer);
            return;
        }
        match action {
            Transfer::Jump(target) => self.jump_to(target),
            Transfer::Return(value) => {
                let value = value.map(|(slot, managed)| {
                    let value = self.load(slot);
                    if managed {
                        self.emit(Instruction::Retain { value });
                    }
                    value
                });
                self.finish(Terminator::Return(value));
            }
            Transfer::Restore(slot, target) => {
                let value = self.load(slot);
                self.emit(Instruction::RestorePending { value });
                self.emit(Instruction::ClearSlot { slot });
                self.forward(target);
            }
        }
    }

    pub(super) fn return_value(&mut self, expr: Option<&HirExpr>) {
        let value = expr.map(|expr| (self.assignment_value(expr), expr.ty.is_managed()));
        if self.finally_stack.is_empty() {
            let value = value.map(|(value, managed)| {
                // The output is read after the local owners have been cleared.
                if managed {
                    self.emit(Instruction::Retain { value });
                }
                value
            });
            self.finish(Terminator::Return(value));
        } else {
            let value = value.map(|(value, managed)| {
                let slot = if let Some(slot) = self.return_slot {
                    slot
                } else {
                    let slot = self.new_slot();
                    if managed {
                        self.program.managed_slots.push(slot);
                    }
                    self.return_slot = Some(slot);
                    slot
                };
                if managed {
                    self.copy_to_slot(slot, value);
                } else {
                    self.store(slot, value);
                }
                (slot, managed)
            });
            self.transfer(Transfer::Return(value), 0);
        }
    }

    pub(super) fn yield_value(&mut self, expr: &HirExpr) {
        let temps = self.temporaries.len();
        let value = self.assignment_value(expr);
        if expr.ty.is_managed() {
            self.emit(Instruction::Retain { value });
        }
        self.clear_temporaries(temps);
        let resume = self.new_block();
        let close = self.new_block();
        self.finish(Terminator::Yield {
            value,
            resume,
            close,
        });

        self.start(close);
        self.transfer(Transfer::Return(None), 0);
        self.start(resume);
    }

    pub(super) fn try_stmt(
        &mut self,
        body: &[HirStmt],
        catches: &[HirCatch],
        finally: Option<&[HirStmt]>,
    ) {
        let outer = self.handlers.last().copied();
        let depth = self.finally_stack.len();
        let done = self.new_block();
        let done = self.destination(done);
        let dispatch = self.new_block();
        let escaped_block = self.new_block();
        let escaped = self.destination(escaped_block);
        let frame = finally.map(|_| self.begin_finally());
        self.handlers.push(self.destination(dispatch));
        self.statements(body);
        self.handlers.pop();
        if self.current.is_some() {
            self.transfer(Transfer::Jump(done), depth);
        }

        self.start(dispatch);
        if !catches.is_empty() {
            let kind = self.fresh_value();
            self.emit(Instruction::PendingKind { dst: kind });
            for catch in catches {
                let selected = self.new_block();
                let next = self.new_block();
                let test = if catch.kind == ExceptionKind::Error {
                    kind // Exit is represented by kind 0.
                } else {
                    let expected = self.integer(catch.kind as i64);
                    self.compare(Comparison::Equal, kind, expected)
                };
                self.branch(test, selected, next);
                self.start(selected);
                let slot = local_slot(catch.local);
                self.program.managed_slots.push(slot);
                self.locals.push(slot);
                let payload = self.take_pending();
                self.store(slot, payload);
                self.handlers.push(escaped);
                self.statements(&catch.body);
                self.handlers.pop();
                if self.current.is_some() {
                    self.transfer(Transfer::Jump(done), depth);
                }
                self.locals.pop();
                self.start(next);
            }
        }
        self.forward(Some(escaped));

        self.start(escaped.block);
        if let Some(index) = frame {
            let slot = self.finally_frames[index].saved_signal;
            let pending = self.take_pending();
            self.store(slot, pending);
            self.transfer(Transfer::Restore(slot, outer), depth);
            self.finally_stack.pop();
            self.lower_finally(index, finally.unwrap(), outer);
        } else {
            self.forward(outer);
        }
        self.start(done.block);
    }

    pub(super) fn take_pending(&mut self) -> ValueId {
        let dst = self.fresh_value();
        self.emit(Instruction::TakePending { dst });
        dst
    }

    fn lower_finally(&mut self, index: usize, body: &[HirStmt], outer: Option<Destination>) {
        let failed = self.new_block();
        let frame = &self.finally_frames[index];
        let (entry, reason, returning, saved_signal, continuations) = (
            frame.entry,
            frame.reason,
            frame.returning,
            frame.saved_signal,
            frame.continuations.clone(),
        );
        self.start(entry);
        self.handlers.push(self.destination(failed));
        self.statements(body);
        self.handlers.pop();
        if self.current.is_some() {
            let reason = self.load(reason);
            for (choice, target) in continuations.into_iter().enumerate() {
                let next = self.new_block();
                let expected = self.integer(choice as i64);
                let matches = self.compare(Comparison::Equal, reason, expected);
                self.branch(matches, target, next);
                self.start(next);
            }
            self.finish(Terminator::Unreachable);
        }
        self.start(failed);
        self.emit(Instruction::ClearSlot { slot: saved_signal });
        if let Some(slot) = self.return_slot
            && self.program.managed_slots.contains(&slot)
        {
            let discard = self.new_block();
            let resume = self.new_block();
            let returning = self.load(returning);
            self.branch(returning, discard, resume);
            self.start(discard);
            self.emit(Instruction::ClearSlot { slot });
            self.finish(Terminator::Jump(resume));
            self.start(resume);
        }
        self.forward(outer);
    }
}
