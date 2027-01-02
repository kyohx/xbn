//! Build MIR programs, functions and statement control flow from HIR.

use super::*;

pub fn lower(program: &HirProgram) -> MirProgram {
    let mut functions: Vec<_> = program
        .functions
        .iter()
        .enumerate()
        .map(|(id, function)| {
            let globals = if id == program.libraries.cleanup.unwrap_or(program.entry).0 {
                &program.managed_globals[..]
            } else {
                &[]
            };
            lower_function(function, globals)
        })
        .collect();
    tiny_calls::expand(&mut functions);
    MirProgram {
        uses_threads: program.uses_threads,
        libraries:program.libraries.clone(),
        functions,
        entry: program.entry,
        global_count: program.global_count,
        sources: Vec::new(),
    }
}

fn lower_function(function: &HirFunction, globals: &[GlobalId]) -> MirFunction {
    let mut builder = Builder {
        program: MirFunction {
            share_signal_cleanup: function.share_signal_cleanup,
            blocks: vec![BasicBlock::default()],
            value_count: 0,
            slot_count: function.local_count as usize,
            parameter_count: function.parameter_count,
            managed_slots: function
                .managed_parameters
                .iter()
                .copied()
                .map(local_slot)
                .collect(),
            returns_value: function.returns_value,
            yield_kind: function.stream_kind,
            module: function.module.0,
        },
        current: Some(BlockId(0)),
        array_reads: array_reads::Reads::default(),
        ranges: integer_ranges::Facts::default(),
        versioned_loop: false,
        loop_targets: Vec::new(),
        span: Span { start: 0, end: 0 },
        handlers: Vec::new(),
        finally_stack: Vec::new(),
        finally_frames: Vec::new(),
        cached_length: None,
        return_slot: None,
        constructor: None,
        locals: Vec::new(),
        temporaries: Vec::new(),
    };
    if let Some(frame) = &function.constructor {
        let done = builder.new_block();
        let slots: Vec<_> = frame
            .fields
            .iter()
            .map(|&(local, kind)| (local_slot(local), kind))
            .collect();
        for &(slot, kind) in &slots {
            if kind.is_managed() {
                builder.program.managed_slots.push(slot);
            }
        }
        builder.constructor = Some((frame.receiver, slots, builder.destination(done)));
        builder.statements(&function.statements);
        builder.finish(Terminator::Jump(done));
        builder.start(done);
        let (_, fields, _) = builder.constructor.take().unwrap();
        let mut args = Vec::with_capacity(fields.len() * 2);
        for (slot, kind) in fields {
            let tag = builder.integer(kind.word());
            let v = builder.load(slot);
            args.extend([tag, v]);
        }
        // Only normal completion publishes a record. The ABI copies the slots;
        // the ordinary function exit releases their owners on every path.
        let result = builder.runtime(Operation::StructLiteral, args, true);
        builder.finish(Terminator::Return(result));
    } else {
        builder.statements(&function.statements);
        builder.finish(if function.returns_value {
            Terminator::Unreachable
        } else {
            Terminator::Return(None)
        });
    }
    builder.program.managed_slots.dedup();
    if builder.program.share_signal_cleanup {
        // The incoming block still records the failure and its location. Only
        // the slot/global cleanup and propagation of the pending signal move.
        let exit = BlockId(builder.program.blocks.len());
        let mut used = false;
        for block in &mut builder.program.blocks {
            if matches!(block.terminator, Some(Terminator::Signal)) {
                block.terminator = Some(Terminator::Jump(exit));
                used = true;
            }
        }
        if used {
            builder.program.blocks.push(BasicBlock {
                instructions: vec![],
                terminator: Some(Terminator::Signal),
            });
        }
    }
    for block in &mut builder.program.blocks {
        if matches!(
            block.terminator,
            Some(Terminator::Return(_) | Terminator::Signal)
        ) {
            block.instructions.extend(
                builder
                    .program
                    .managed_slots
                    .iter()
                    .rev()
                    .map(|&slot| Instruction::ClearSlot { slot }),
            );
            block.instructions.extend(
                globals
                    .iter()
                    .rev()
                    .map(|&global| Instruction::ReleaseGlobal { global }),
            );
        }
    }
    builder.program
}

impl Builder {
    pub(super) fn statements(&mut self, statements: &[HirStmt]) {
        let scope = self.locals.len();
        for stmt in statements {
            if self.current.is_none() {
                break;
            }
            let temps = self.temporaries.len();
            let old_span = self.span;
            self.span = match stmt {
                HirStmt::StoreGlobal { value, .. } => value.span,
                HirStmt::SetField { target, .. } | HirStmt::SetIndex { target, .. } => target.span,
                HirStmt::For { step, .. } => step.span,
                HirStmt::ForIn { iterable, .. } => iterable.span,
                _ => old_span,
            };
            match stmt {
                HirStmt::Block(body) => self.statements(body),
                HirStmt::Pin { local, value } => {
                    // Unlike assignment, holding a receiver never copies the record.
                    // Publish the owner only after successful evaluation.
                    let slot = local_slot(*local);
                    let result = self.owned_expression(value);
                    if value.ty.is_managed() {
                        self.program.managed_slots.push(slot);
                        self.locals.push(slot);
                    }
                    self.store(slot, result);
                }
                HirStmt::Store {
                    local,
                    value,
                    initialize,
                } => {
                    let slot = local_slot(*local);
                    if *initialize && value.ty.is_managed() {
                        // A fresh local has no prior owner. Its scope clears the slot
                        // on every exit, including continue and exception edges.
                        let value = self.transfer_value(value);
                        self.program.managed_slots.push(slot);
                        self.locals.push(slot);
                        self.store(slot, value);
                    } else {
                        let managed = value.ty.is_managed();
                        let value = self.assignment_value(value);
                        if managed {
                            self.copy_to_slot(slot, value);
                        } else {
                            self.store(slot, value);
                        }
                    }
                }
                HirStmt::StoreGlobal {
                    global,
                    value,
                    initialize,
                } => {
                    if !initialize {
                        self.check_global(*global);
                    }
                    let managed = value.ty.is_managed();
                    let value = self.assignment_value(value);
                    if managed {
                        self.emit(Instruction::Retain { value });
                        self.emit(Instruction::ReleaseGlobal { global: *global });
                    }
                    self.emit(Instruction::StoreGlobal {
                        global: *global,
                        value,
                        initialize: *initialize,
                    });
                }
                HirStmt::Call(expr) => {
                    if expr.ty.is_managed() {
                        self.expression(expr);
                    } else {
                        self.call(expr, false);
                    }
                }
                HirStmt::Return(expr) => {
                    if let Some((_, _, done)) = &self.constructor {
                        debug_assert!(expr.is_none());
                        self.transfer(Transfer::Jump(*done), 0);
                    } else {
                        self.return_value(expr.as_ref());
                    }
                }
                HirStmt::Yield(expr) => self.yield_value(expr),
                HirStmt::Throw(expr) => {
                    let value = self.expression(expr);
                    self.emit(Instruction::Raise {
                        value,
                        span: expr.span,
                    });
                    self.forward(self.handlers.last().copied());
                }
                HirStmt::Try {
                    body,
                    catches,
                    finally,
                } => self.try_stmt(body, catches, finally.as_deref()),
                HirStmt::Print(expr) => {
                    let value = self.expression(expr);
                    self.emit(Instruction::PrintInt { value });
                }
                HirStmt::SetField {
                    target,
                    field,
                    value,
                    operator,
                } => {
                    if let Some(slot) = self.initializing_field(target, *field) {
                        let v = if let Some(op) = operator {
                            let lhs = self.load(slot);
                            if value.ty == Type::String {
                                self.emit(Instruction::Retain { value: lhs });
                            }
                            self.compound_rhs(lhs, value, *op)
                        } else {
                            self.assignment_value(value)
                        };
                        if value.ty.is_managed() {
                            self.copy_to_slot(slot, v);
                        } else {
                            self.store(slot, v);
                        }
                    } else {
                        let base = self.expression(target);
                        let field = self.integer(*field as i64);
                        let arguments = vec![base, field];
                        let value = if let Some(operator) = operator {
                            self.compound_value(Operation::GetField, arguments, value, *operator)
                        } else {
                            self.expression(value)
                        };
                        self.runtime(Operation::SetField, vec![base, field, value], false);
                    }
                }
                HirStmt::SetIndex {
                    target,
                    indices,
                    value,
                    operator,
                } => {
                    let proved = self.index_in_bounds(target, indices);
                    let dictionary = matches!(target.ty, Type::Dict(..));
                    let bytes = target.ty == Type::Bytes;
                    let array = matches!(target.ty, Type::Array(_, 1));
                    let target = if array
                        && indices.iter().all(is_infallible_value)
                        && (is_infallible_value(value) || is_array_read_with_infallible_arguments(value))
                    {
                        self.array_receiver(target)
                    } else {
                        self.expression(target)
                    };
                    let mut args = vec![target];
                    args.extend(indices.iter().map(|index| self.expression(index)));
                    let mut operation = if bytes {
                        Operation::BytesSet
                    } else if array {
                        Operation::ArraySet
                    } else {
                        Operation::Set
                    };
                    let replacement = if let Some(operator) = operator
                        && array
                        && is_infallible_value(value)
                    {
                        // Only a pure, non-throwing RHS may precede the checked read.
                        // Calls (including reads that can fail) keep the read and write separate.
                        operation = Operation::ArrayUpdate;
                        args.push(self.integer(*operator as i64));
                        args.push(self.integer(i64::from(value.ty == Type::Float)));
                        self.expression(value)
                    } else if let Some(operator) = operator {
                        let get = if array { Operation::ArrayGet } else { Operation::Get };
                        self.compound_value(get, args.clone(), value, *operator)
                    } else if bytes && let Some(value) = byte_literal(value) {
                        // Evaluating the literal RHS cannot change the buffer or raise an error.
                        // BytesSet still checks the index before it writes.
                        self.integer(value)
                    } else {
                        if array {
                            // Loading an evaluated local or a literal cannot fail or resize the array.
                            if !proved && !is_infallible_value(value) {
                                self.runtime(Operation::ArrayCheckIndex, args.clone(), false);
                            }
                        } else if !dictionary && !proved {
                            self.runtime(Operation::CheckIndex, args.clone(), false);
                        }
                        self.expression(value)
                    };
                    args.insert(1, replacement);
                    self.runtime(operation, args, false);
                }
                HirStmt::ForIn {
                    local,
                    element_type,
                    iterable,
                    body,
                } => {
                    let slot = local_slot(*local);
                    if matches!(iterable.ty, Type::Stream(_)) {
                        self.for_stream(slot, element_type, iterable, body);
                    } else {
                        self.for_in(slot, element_type, iterable, body);
                    }
                }
                HirStmt::If {
                    branches,
                    else_body,
                } => {
                    self.if_statement(branches, else_body);
                }
                HirStmt::While { condition, body } => self.while_loop(condition, body),
                HirStmt::For {
                    local,
                    start,
                    end,
                    step,
                    body,
                } => {
                    self.for_loop(local_slot(*local), start, end, step, body);
                }
                HirStmt::Break | HirStmt::Continue => {
                    let targets = self.loop_targets.last_mut().unwrap();
                    let target = if matches!(stmt, HirStmt::Break) {
                        targets.has_break = true;
                        targets.exit
                    } else {
                        targets.advance
                    };
                    let depth = targets.finally_depth;
                    self.transfer(Transfer::Jump(target), depth);
                }
                HirStmt::Switch {
                    target,
                    cases,
                    fallback,
                } => self.switch_statement(target, cases, fallback),
            }
            self.clear_temporaries(temps);
            self.mark_safepoint();
            self.span = old_span;
        }
        self.clear_locals(scope);
        self.locals.truncate(scope);
    }
}
