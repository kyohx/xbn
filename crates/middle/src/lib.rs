mod array_reads;
mod control_flow;
mod exceptions;
mod integer_ranges;
mod iteration;
mod lower;
mod mir;
mod stable;
mod testing;
mod tiny_calls;

pub use lower::lower;
pub use mir::{
    BasicBlock, BlockId, CallTarget, CheckedArithmetic, FailureCode, Instruction, IntegerBinary,
    MirFunction, MirProgram, RuntimeError, Slot, SourceFile, Terminator, ValueId,
};

use exceptions::{Destination, FinallyFrame, Transfer};
use xb_semantic::{
    BinaryOp, Callee, ConstantValue, ElementStorage, GlobalId, HirCase, HirCatch, HirExpr,
    HirExprKind, HirFunction, HirIfBranch, HirProgram, HirStmt, LocalId, StorageKind,
    Type, UnaryOp,
};
pub use xb_semantic::{
    LibraryLinkage, Comparison, EXCEPTION_SIGNAL, EXIT_SIGNAL, ExceptionKind, FunctionId, Operation,
    STREAM_YIELDED, Span,
};
use xb_semantic::{NumericBinary, numeric_binary};

fn byte_literal(value: &HirExpr) -> Option<i64> {
    let HirExprKind::Call {
        callee: Callee::Builtin(Operation::ByteCast),
        args,
    } = &value.kind
    else {
        return None;
    };
    match args.as_slice() {
        [HirExpr {
            kind: HirExprKind::Int(value @ 0..=255),
            ..
        }] => Some(*value),
        _ => None,
    }
}

// The for counter is read-only. Both ranges are inclusive, so an empty
// collection (upper bound -1) executes neither body. Checked advancement
// already exits on overflow. Do not trust arbitrary step expressions.
fn bounded_array(start: &HirExpr, end: &HirExpr, step: &HirExpr) -> Option<LocalId> {
    let (low, high) = match &step.kind {
        HirExprKind::Int(1..) => (start, end),
        HirExprKind::Int(..=-1) => (end, start),
        HirExprKind::Int(0) => return None,
        HirExprKind::Unary(UnaryOp::Negate, value)
            if matches!(value.kind, HirExprKind::Int(1..)) =>
        {
            (end, start)
        }
        _ => return None,
    };
    if matches!(low.kind, HirExprKind::Int(0..))
        && let HirExprKind::Binary(BinaryOp::Subtract, len, offset) = &high.kind
        && matches!(offset.kind, HirExprKind::Int(1))
    {
        return stable::length_local(len);
    }
    None
}

// These expressions can be evaluated before or after a bounds check without side effects.
fn is_infallible_value(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::Int(_) | HirExprKind::Bool(_) | HirExprKind::Local(_) | HirExprKind::Function(_)
    )
}

fn is_array_read_with_infallible_arguments(expr: &HirExpr) -> bool {
    matches!(
        &expr.kind,
        HirExprKind::Call {
            callee: Callee::Builtin(Operation::Get),
            args,
        } if matches!(&args[0].ty, Type::Array(_, 1)) && args.iter().all(is_infallible_value)
    )
}

struct Builder {
    program: MirFunction,
    current: Option<BlockId>,
    array_reads: array_reads::Reads,
    ranges: integer_ranges::Facts,
    versioned_loop: bool,
    loop_targets: Vec<LoopTargets>,
    locals: Vec<Slot>,
    temporaries: Vec<Slot>,
    span: Span,
    handlers: Vec<Destination>,
    finally_stack: Vec<usize>,
    finally_frames: Vec<FinallyFrame>,
    cached_length: Option<(LocalId, ValueId)>,
    return_slot: Option<Slot>,
    constructor: Option<(LocalId, Vec<(Slot, ElementStorage)>, Destination)>,
}

#[derive(Clone, Copy)]
struct LoopTargets {
    in_bounds: Option<(LocalId, Slot)>,
    exit: Destination,
    advance: Destination,
    finally_depth: usize,
    has_break: bool,
}

impl Builder {
    fn initializing_field(&self, target: &HirExpr, field: usize) -> Option<Slot> {
        let (receiver, slots, _) = self.constructor.as_ref()?;
        matches!(target.kind, HirExprKind::Local(id) if id == *receiver).then(|| slots[field].0)
    }

    fn compound_value(
        &mut self,
        read: Operation,
        args: Vec<ValueId>,
        rhs: &HirExpr,
        operator: NumericBinary,
    ) -> ValueId {
        let lhs = self.runtime(read, args, true).unwrap();
        self.compound_rhs(lhs, rhs, operator)
    }

    fn compound_rhs(&mut self, lhs: ValueId, rhs: &HirExpr, operator: NumericBinary) -> ValueId {
        if rhs.ty == Type::String {
            self.own_temporary(lhs);
            let rhs = self.expression(rhs);
            let result = self
                .runtime(Operation::Concat, vec![lhs, rhs], true)
                .unwrap();
            self.own_temporary(result);
            result
        } else if rhs.ty == Type::Float {
            let rhs = self.expression(rhs);
            self.generic_numeric(operator, true, lhs, rhs)
        } else {
            self.integer_operation(operator, lhs, rhs)
        }
    }

    fn clear_locals(&mut self, from: usize) {
        if let Some(current) = self.current {
            self.program.blocks[current.0].instructions.extend(
                self.locals[from..]
                    .iter()
                    .rev()
                    .map(|&slot| Instruction::ClearSlot { slot }),
            );
        }
    }

    fn emit_clear_temporaries(&mut self, from: usize) {
        if let Some(current) = self.current {
            self.program.blocks[current.0].instructions.extend(
                self.temporaries[from..]
                    .iter()
                    .rev()
                    .map(|&slot| Instruction::ClearSlot { slot }),
            );
        }
    }

    fn clear_temporaries(&mut self, from: usize) {
        self.emit_clear_temporaries(from);
        self.temporaries.truncate(from);
    }

    fn scalar_expression(&mut self, expr: &HirExpr) -> ValueId {
        let from = self.temporaries.len();
        let value = self.expression(expr);
        self.clear_temporaries(from);
        value
    }

    fn copy_to_slot(&mut self, slot: Slot, value: ValueId) {
        self.emit(Instruction::Retain { value });
        self.emit(Instruction::ClearSlot { slot });
        self.store(slot, value);
    }

    fn own_temporary(&mut self, value: ValueId) {
        let slot = self.new_slot();
        self.program.managed_slots.push(slot);
        self.temporaries.push(slot);
        self.store(slot, value);
    }

    fn if_statement(&mut self, branches: &[HirIfBranch], else_body: &[HirStmt]) {
        let join = self.new_block();
        for branch in branches {
            let condition = self.scalar_expression(&branch.condition);
            let body_block = self.new_block();
            let next = self.new_block();
            let reads = self.array_reads;
            self.branch(condition, body_block, next);

            self.start(body_block);
            self.array_reads = reads;
            let facts = self.ranges.mark();
            self.ranges.assume(&branch.condition, &branch.body, 4);
            self.statements(&branch.body);
            self.ranges.restore(facts);
            self.finish(Terminator::Jump(join));
            self.start(next);
        }
        self.statements(else_body);
        self.finish(Terminator::Jump(join));
        self.start(join);
    }

    fn push_loop_targets(&mut self, exit: BlockId, advance: BlockId, locals: usize) {
        let destination = Destination {
            block: exit,
            locals,
            temporaries: self.temporaries.len(),
        };
        self.loop_targets.push(LoopTargets {
            in_bounds: None,
            exit: destination,
            advance: Destination {
                block: advance,
                ..destination
            },
            finally_depth: self.finally_stack.len(),
            has_break: false,
        });
    }

    fn while_loop(&mut self, condition: &HirExpr, body: &[HirStmt]) {
        // A direct comparison evaluates len even on the zero-iteration path.
        // Never move it past a fallible operand or out of a short-circuit expression.
        let previous = self.cached_length;
        if let HirExprKind::Binary(BinaryOp::Compare(_), left, right) = &condition.kind {
            let (other, length) = if is_infallible_value(left) {
                (left, right)
            } else {
                (right, left)
            };
            if is_infallible_value(other)
                && let Some(local) = stable::length_local(length)
                && stable::stable_length(body, local)
            {
                self.cached_length = Some((local, self.scalar_expression(length)));
            }
        }
        let header = self.new_block();
        let body_block = self.new_block();
        let exit = self.new_block();
        let advance = self.new_block();
        self.finish(Terminator::Jump(header));

        self.start(header);
        let condition = self.scalar_expression(condition);
        let reads = self.array_reads;
        self.branch(condition, body_block, exit);

        self.start(body_block);
        self.push_loop_targets(exit, advance, self.locals.len());
        self.statements(body);
        let targets = self.loop_targets.pop().unwrap();
        self.finish(Terminator::Jump(advance));
        self.start(advance);
        self.mark_safepoint();
        self.finish(Terminator::Jump(header));

        self.start(exit);
        // Only a failed condition reaches this exit if no break bypasses it.
        if !targets.has_break {
            self.array_reads = reads;
        }
        self.cached_length = previous;
    }

    // The proof only removes the preflight before the RHS. Keep the checked
    // runtime store, including its ownership and error-handling contract.
    fn index_in_bounds(&self, target: &HirExpr, indices: &[HirExpr]) -> bool {
        let Some((array, counter)) = self.loop_targets.last().and_then(|scope| scope.in_bounds)
        else {
            return false;
        };
        matches!(target.ty, Type::Array(_, 1) | Type::Bytes)
            && matches!(target.kind, HirExprKind::Local(id) if id == array)
            && matches!(indices, [HirExpr { kind: HirExprKind::Local(id), .. }] if local_slot(*id) == counter)
    }

    fn for_loop(
        &mut self,
        slot: Slot,
        start: &HirExpr,
        end: &HirExpr,
        step: &HirExpr,
        body: &[HirStmt],
    ) {
        let range = self.ranges.loop_bounds(start, end, step);
        let direction = self.ranges.get(step);
        let eligible = !self.versioned_loop
            && !self.program.managed_slots.is_empty() // never multiply idle/busy GC copies
            && self.program.yield_kind.is_none()
            && (direction.0 > 0 || direction.1 < 0)
            && (range.0 < integer_ranges::GUARD_RANGE.0 || range.1 > integer_ranges::GUARD_RANGE.1)
            && self.ranges.versionable(body, slot, range);
        let in_bounds = bounded_array(start, end, step)
            .filter(|&array| stable::stable_length(body, array))
            .map(|array| (array, slot));
        let start = self.expression(start);
        let end = self.expression(end);
        let step = self.expression(step);
        let zero = self.integer(0);
        let zero_step = self.compare(Comparison::Equal, step, zero);
        let setup = self.new_block();
        let failure = self.error_block(RuntimeError::ZeroStep);
        self.branch(zero_step, failure, setup);

        self.start(setup);
        let ascending = self.compare(Comparison::Greater, step, zero);
        let exit = self.new_block();
        let bounds = (start, end, step, ascending);
        if eligible {
            self.versioned_loop = true;
            let normal = self.new_block();
            let fast = self.new_block();
            let (low, high) = if direction.0 > 0 {
                (start, end)
            } else {
                (end, start)
            };
            let fact = integer_ranges::GUARD_RANGE;
            if range.0 < fact.0 {
                let min = self.integer(fact.0);
                let valid = self.compare(Comparison::GreaterEqual, low, min);
                let next = self.new_block();
                self.branch(valid, next, normal);
                self.start(next);
            }
            if range.1 > fact.1 {
                let max = self.integer(fact.1);
                let valid = self.compare(Comparison::LessEqual, high, max);
                self.branch(valid, fast, normal);
            } else {
                self.finish(Terminator::Jump(fast));
            }
            self.start(fast);
            self.for_body(
                slot,
                bounds,
                body,
                exit,
                in_bounds,
                integer_ranges::Interval(range.0.max(fact.0), range.1.min(fact.1)),
            );
            self.start(normal);
        }
        self.for_body(slot, bounds, body, exit, in_bounds, range);
        self.start(exit);
    }

    fn for_body(
        &mut self,
        slot: Slot,
        bounds: (ValueId, ValueId, ValueId, ValueId),
        body: &[HirStmt],
        exit: BlockId,
        in_bounds: Option<(LocalId, Slot)>,
        range: integer_ranges::Interval,
    ) {
        let (start, end, step, ascending) = bounds;
        let bind = self.new_block();
        let advance = self.new_block();
        let candidate = self.new_slot();
        self.store(candidate, start);
        self.finish(Terminator::Jump(bind));

        self.start(bind);
        let value = self.load(candidate);
        let le = self.compare(Comparison::LessEqual, value, end);
        let ge = self.compare(Comparison::GreaterEqual, value, end);
        let in_range = self.fresh_value();
        self.emit(Instruction::Select {
            dst: in_range,
            condition: ascending,
            when_true: le,
            when_false: ge,
        });
        let body_block = self.new_block();
        self.branch(in_range, body_block, exit);

        self.start(body_block);
        self.store(slot, value);
        self.push_loop_targets(exit, advance, self.locals.len());
        self.loop_targets.last_mut().unwrap().in_bounds = in_bounds;
        let facts = self.ranges.mark();
        self.ranges.push(slot, range);
        self.statements(body);
        self.ranges.restore(facts);
        self.loop_targets.pop();

        self.finish(Terminator::Jump(advance));
        self.start(advance);
        let current = self.load(slot);
        // Signed overflow in the step means the mathematical value already passed the bound.
        let next = self.checked_add(current, step, exit);
        self.store(candidate, next);
        self.mark_safepoint();
        self.finish(Terminator::Jump(bind));
    }

    fn for_in(&mut self, slot: Slot, element: &Type, iterable: &HirExpr, body: &[HirStmt]) {
        let source = self.expression(iterable);
        // expression() keeps the source alive through every exit. Sets need
        // materialization and multidimensional arrays need a flattened shape.
        let sequence = if matches!(iterable.ty, Type::Array(_, 1) | Type::Bytes)
            && iteration::read_only_body(body)
        {
            source
        } else {
            let snapshot = self
                .runtime(Operation::Snapshot, vec![source], true)
                .unwrap();
            self.own_temporary(snapshot);
            snapshot
        };
        let len = self.runtime(Operation::Len, vec![sequence], true).unwrap();
        let index_slot = self.new_slot();
        let zero = self.integer(0);
        let one = self.integer(1);
        self.store(index_slot, zero);
        let header = self.new_block();
        let body_block = self.new_block();
        let exit = self.new_block();
        let advance = self.new_block();
        self.finish(Terminator::Jump(header));
        self.start(header);
        let index = self.load(index_slot);
        let in_range = self.compare(Comparison::Less, index, len);
        self.branch(in_range, body_block, exit);

        self.start(body_block);
        let scope = self.locals.len();
        if element.is_managed() {
            self.program.managed_slots.push(slot);
            self.locals.push(slot);
        }
        let value = self
            .runtime(Operation::Get, vec![sequence, index], true)
            .unwrap();
        self.store(slot, value);
        self.push_loop_targets(exit, advance, scope);
        self.statements(body);
        self.loop_targets.pop();
        self.clear_locals(scope);
        self.locals.truncate(scope);
        self.finish(Terminator::Jump(advance));
        self.start(advance);
        let next = self.checked_add(index, one, exit);
        self.store(index_slot, next);
        self.mark_safepoint();
        self.finish(Terminator::Jump(header));
        self.start(exit);
    }

    fn for_stream(&mut self, slot: Slot, element: &Type, iterable: &HirExpr, body: &[HirStmt]) {
        let source = self.expression(iterable);
        let header = self.new_block();
        let body_block = self.new_block();
        let exit = self.new_block();
        let advance = self.new_block();
        self.finish(Terminator::Jump(header));

        self.start(header);
        // On the success edge the status distinguishes a yield from EOF.
        // The yielded word is already owned, even when it represents null.
        let (value, status) = self.lower_call(
            CallTarget::Runtime(Operation::StreamPoll),
            vec![source],
            true,
            true,
        );
        self.branch(status, body_block, exit);

        self.start(body_block);
        let value = value.unwrap();
        let scope = self.locals.len();
        if element.is_managed() {
            self.program.managed_slots.push(slot);
            self.locals.push(slot);
        }
        self.store(slot, value);
        self.push_loop_targets(exit, advance, scope);
        self.statements(body);
        self.loop_targets.pop();
        self.clear_locals(scope);
        self.locals.truncate(scope);
        self.finish(Terminator::Jump(advance));
        self.start(advance);
        self.mark_safepoint();
        self.finish(Terminator::Jump(header));

        self.start(exit);
    }

    fn switch_statement(&mut self, target: &HirExpr, cases: &[HirCase], fallback: &[HirStmt]) {
        // A few ordered comparisons are cheap. Larger integral switches give
        // the backend the whole dispatch; strings and floats keep their existing semantics.
        const MIN_SWITCH_KEYS: usize = 8;
        if matches!(target.ty, Type::Int | Type::Enum(_))
            && cases.iter().map(|c| c.candidates.len()).sum::<usize>() >= MIN_SWITCH_KEYS
        {
            self.integer_switch(target, cases, fallback);
            return;
        }
        let float = target.ty == Type::Float;
        let target = self.expression(target);
        let join = self.new_block();
        for case in cases {
            let body = self.new_block();
            let next_case = self.new_block();
            let (last, rest) = case.candidates.split_last().expect("a case has candidates");
            for candidate in rest {
                let matches = self.case_matches(target, candidate, float);
                let next = self.new_block();
                self.branch(matches, body, next);
                self.start(next);
            }
            let matches = self.case_matches(target, last, float);
            self.branch(matches, body, next_case);

            self.start(body);
            self.statements(&case.body);
            self.finish(Terminator::Jump(join));
            self.start(next_case);
        }
        self.statements(fallback);
        self.finish(Terminator::Jump(join));
        self.start(join);
    }

    fn integer_switch(&mut self, target: &HirExpr, cases: &[HirCase], fallback: &[HirStmt]) {
        let value = self.expression(target);
        let join = self.new_block();
        let otherwise = self.new_block();
        let bodies: Vec<_> = cases.iter().map(|_| self.new_block()).collect();
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        for (case, &body) in cases.iter().zip(&bodies) {
            for candidate in &case.candidates {
                let ConstantValue::Word(key) = *candidate else {
                    unreachable!("integer or enum case must be a word")
                };
                if seen.insert(key) {
                    entries.push((key, body));
                }
            }
        }
        self.finish(Terminator::Switch {
            value,
            entries,
            fallback: otherwise,
        });
        for (case, body) in cases.iter().zip(bodies) {
            self.start(body);
            self.statements(&case.body);
            self.finish(Terminator::Jump(join));
        }
        self.start(otherwise);
        self.statements(fallback);
        self.finish(Terminator::Jump(join));
        self.start(join);
    }

    fn case_matches(&mut self, target: ValueId, candidate: &ConstantValue, float: bool) -> ValueId {
        match candidate {
            ConstantValue::Word(word) => {
                let candidate = self.integer(*word);
                if float {
                    let operator = self.integer(NumericBinary::Equal as i64);
                    let float = self.integer(1);
                    self.runtime(
                        Operation::Numeric,
                        vec![operator, float, target, candidate],
                        true,
                    )
                    .unwrap()
                } else {
                    self.compare(Comparison::Equal, target, candidate)
                }
            }
            ConstantValue::Text(text) => {
                let from = self.temporaries.len();
                let candidate = self.data_value(text, &Type::String);
                self.own_temporary(candidate);
                let matches = self
                    .runtime(Operation::TextEqual, vec![target, candidate], true)
                    .unwrap();
                self.clear_temporaries(from);
                matches
            }
        }
    }

    fn data_value(&mut self, data: &[u8], ty: &Type) -> ValueId {
        let addr = self.fresh_value();
        self.emit(Instruction::LiteralAddress {
            dst: addr,
            bytes: data.to_vec(),
        });
        let len = self.integer(data.len() as i64);
        let op = if *ty == Type::String {
            Operation::TextLiteral
        } else {
            Operation::BytesLiteral
        };
        self.runtime(op, vec![addr, len], true).unwrap()
    }

    fn assignment_value(&mut self, expr: &HirExpr) -> ValueId {
        let value = self.transfer_value(expr);
        if expr.ty.is_managed() {
            self.own_temporary(value);
        }
        value
    }

    // The caller must immediately take ownership, before a release, call or
    // safepoint. Subexpressions remain protected on every failure path.
    fn transfer_value(&mut self, expr: &HirExpr) -> ValueId {
        if expr.ty.storage_kind() == StorageKind::Record {
            let value = self.expression(expr);
            self.runtime(Operation::CopyStruct, vec![value], true).unwrap()
        } else if let Some(value) = self.literal_field(expr) {
            // Field evaluation owns a temporary share, including on failure
            // in a later initializer. Give the caller an independent share.
            if expr.ty.is_managed() {
                self.emit(Instruction::Retain { value });
            }
            value
        } else {
            self.owned_expression(expr)
        }
    }

    // The caller evaluates only expressions that cannot replace the local's owner
    // before using the receiver. The runtime call never consumes the reference.
    fn array_receiver(&mut self, expr: &HirExpr) -> ValueId {
        if let HirExprKind::Local(id) = expr.kind {
            self.load(local_slot(id))
        } else {
            self.expression(expr)
        }
    }

    // Only a read directly on a literal can bypass the record. Stored records,
    // write targets (BorrowField) and constructors with defaults still use the
    // normal path. Each field gets its usual copy and temporary lifetime.
    fn literal_field(&mut self, expr: &HirExpr) -> Option<ValueId> {
        let HirExprKind::Call {
            callee: Callee::Builtin(Operation::GetField),
            args,
        } = &expr.kind
        else {
            return None;
        };
        let [record, index] = args.as_slice() else {
            return None;
        };
        let HirExprKind::Call {
            callee: Callee::Builtin(Operation::StructLiteral),
            args: fields,
        } = &record.kind
        else {
            return None;
        };
        let HirExprKind::Int(index) = index.kind else {
            return None;
        };
        let mut selected = None;
        // StructLiteral pairs each field with a constant storage tag.
        for (i, pair) in fields.chunks_exact(2).enumerate() {
            let value = self.assignment_value(&pair[1]);
            if i as i64 == index {
                selected = Some(value);
            }
        }
        Some(selected.expect("validated field index"))
    }

    fn expression(&mut self, expr: &HirExpr) -> ValueId {
        if let Some(value) = self.literal_field(expr) {
            // assignment_value already owns managed results. Do not register twice.
            return value;
        }
        let value = self.owned_expression(expr);
        if expr.ty.is_managed() {
            self.own_temporary(value);
        }
        value
    }

    fn owned_expression(&mut self, expr: &HirExpr) -> ValueId {
        let previous_span = self.span;
        self.span = expr.span;
        let value = self.expression_value(expr);
        if expr.ty.is_managed()
            && matches!(expr.kind, HirExprKind::Local(_) | HirExprKind::Global(_))
        {
            self.emit(Instruction::Retain { value });
        }
        self.span = previous_span;
        value
    }

    fn expression_value(&mut self, expr: &HirExpr) -> ValueId {
        match &expr.kind {
            HirExprKind::Int(value) => self.integer(*value),
            HirExprKind::Bool(value) => self.integer(i64::from(*value)),
            HirExprKind::Data(data) => self.data_value(data, &expr.ty),
            HirExprKind::Local(id) => self.load(local_slot(*id)),
            HirExprKind::Global(id) => {
                self.check_global(*id);
                let dst = self.fresh_value();
                self.emit(Instruction::LoadGlobal { dst, global: *id });
                dst
            }
            HirExprKind::Function(id) => {
                let dst = self.fresh_value();
                self.emit(Instruction::FunctionAddress { dst, function: *id });
                dst
            }
            HirExprKind::Call { .. } => self
                .call(expr, true)
                .expect("call expression returns a value"),
            HirExprKind::Unary(op, operand) => {
                if *op == UnaryOp::Negate && self.ranges.get(operand).0 > i64::MIN {
                    let operand = self.expression(operand);
                    let zero = self.integer(0);
                    return self.integer_binary(IntegerBinary::Subtract, zero, operand);
                }
                let operand = self.expression(operand);
                match op {
                    UnaryOp::Negate => {
                        let dst = self.fresh_value();
                        let next = self.new_block();
                        let overflow = self.error_block(RuntimeError::NegateOverflow);
                        self.finish(Terminator::CheckedNegate {
                            dst,
                            operand,
                            next,
                            overflow,
                        });
                        self.start(next);
                        dst
                    }
                    UnaryOp::BitNot => {
                        let dst = self.fresh_value();
                        self.emit(Instruction::BitNot { dst, operand });
                        dst
                    }
                    UnaryOp::Positive => unreachable!("operator lowered before MIR"),
                    UnaryOp::Not => {
                        let zero = self.integer(0);
                        self.compare(Comparison::Equal, operand, zero)
                    }
                }
            }
            HirExprKind::Binary(op, lhs, rhs) => {
                if *op == BinaryOp::Coalesce {
                    return self.coalesce(lhs, rhs);
                }
                if matches!(op, BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply)
                    && expr.ty == Type::Int
                    && self
                        .ranges
                        .get(lhs)
                        .result(*op, self.ranges.get(rhs))
                        .is_some()
                {
                    let lhs = self.expression(lhs);
                    let rhs = self.expression(rhs);
                    let op = match op {
                        BinaryOp::Add => IntegerBinary::Add,
                        BinaryOp::Subtract => IntegerBinary::Subtract,
                        _ => IntegerBinary::Multiply,
                    };
                    return self.integer_binary(op, lhs, rhs);
                }
                let lhs = self.expression(lhs);
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    return self.short_circuit(*op, lhs, rhs);
                }
                match op {
                    BinaryOp::Compare(op) => {
                        let rhs = self.expression(rhs);
                        self.compare(*op, lhs, rhs)
                    }
                    op => self.integer_operation(
                        numeric_binary(*op).expect("operator lowered before MIR"),
                        lhs,
                        rhs,
                    ),
                }
            }
        }
    }

    fn call(&mut self, expr: &HirExpr, use_result: bool) -> Option<ValueId> {
        let HirExprKind::Call { callee, args } = &expr.kind else {
            unreachable!("call statement must contain a call");
        };
        if let Some((local, value)) = self.cached_length
            && stable::length_local(expr) == Some(local)
        {
            return Some(value);
        }
        let target = match callee {
            Callee::Assert(assertion) => {
                self.assertion(*assertion, args, expr.span);
                return None;
            }
            Callee::Builtin(op @ (Operation::GetField | Operation::BorrowField))
                if let [
                    target,
                    HirExpr {
                        kind: HirExprKind::Int(index),
                        ..
                    },
                ] = args.as_slice()
                    && let Some(slot) = self.initializing_field(target, *index as usize) =>
            {
                let v = self.load(slot);
                if expr.ty.storage_kind() == StorageKind::Record && *op == Operation::GetField {
                    return self.runtime(Operation::CopyStruct, vec![v], true);
                }
                if expr.ty.is_managed() {
                    self.emit(Instruction::Retain { value: v });
                }
                return Some(v);
            }
            Callee::Direct(id) | Callee::Method(id) => CallTarget::Direct(*id),
            Callee::Builtin(Operation::Get) if args[0].ty == Type::Bytes => {
                CallTarget::Runtime(Operation::BytesGet)
            }
            Callee::Builtin(Operation::Get) if matches!(args[0].ty, Type::Array(_, 1)) => {
                CallTarget::Runtime(Operation::ArrayGet)
            }
            Callee::Builtin(op) => CallTarget::Runtime(*op),
            Callee::Indirect(expr) => CallTarget::Indirect(self.expression(expr)),
        };
        let array_read = matches!(target, CallTarget::Runtime(Operation::ArrayGet));
        // Record reads create independent copies, not aliases of the stored value.
        let address = if use_result && array_read && expr.ty.storage_kind() != StorageKind::Record {
            array_reads::Address::of(args)
        } else {
            None
        };
        if let Some(address) = address
            && let Some(value) = self.array_reads.get(address)
        {
            if expr.ty.is_managed() {
                self.emit(Instruction::Retain { value });
            }
            return Some(value);
        }
        let borrow_receiver = array_read && args[1..].iter().all(is_infallible_value);
        let args = args
            .iter()
            .enumerate()
            .map(|(index, arg)| match target {
                // Pin the receiver before the explicit arguments; normal temporary
                // cleanup covers failure in an argument or the call, including exit.
                _ if index == 0 && matches!(callee, Callee::Method(_)) => self.expression(arg),
                CallTarget::Runtime(
                    Operation::ArrayLiteral
                    | Operation::ArrayFill
                    | Operation::DictLiteral
                    | Operation::StructLiteral,
                )
                | CallTarget::Direct(_)
                | CallTarget::Indirect(_) => self.assignment_value(arg),
                _ if borrow_receiver && index == 0 => self.array_receiver(arg),
                _ => self.expression(arg),
            })
            .collect();
        let returns_value = expr.ty != Type::Void;
        let previous_span = self.span;
        self.span = expr.span;
        let (result, _) = self.lower_call(target, args, returns_value, use_result);
        if let (Some(address), Some(value)) = (address, result) {
            self.array_reads.remember(address, value);
        }
        self.span = previous_span;
        result
    }

    fn runtime(
        &mut self,
        op: Operation,
        args: Vec<ValueId>,
        returns_value: bool,
    ) -> Option<ValueId> {
        self.lower_call(CallTarget::Runtime(op), args, returns_value, returns_value)
            .0
    }

    fn lower_call(
        &mut self,
        target: CallTarget,
        args: Vec<ValueId>,
        returns_value: bool,
        use_result: bool,
    ) -> (Option<ValueId>, ValueId) {
        let reads = self.array_reads;
        let result = (returns_value && use_result).then(|| self.fresh_value());
        let status = self.fresh_value();
        let failure = self.new_block();
        let next = self.new_block();
        self.finish(Terminator::Call {
            target,
            args,
            result,
            status,
            next,
            failure,
            returns_value,
        });
        self.start(failure);
        self.emit(Instruction::RecordFailure {
            code: FailureCode::Status(status),
            span: self.span,
            caller: matches!(
                target,
                CallTarget::Direct(_)
                    | CallTarget::Indirect(_)
                    | CallTarget::Runtime(Operation::StreamPoll | Operation::StreamClose)
            ),
        });
        self.forward(self.handlers.last().copied());
        self.start(next);
        if matches!(
            target,
            CallTarget::Runtime(Operation::ArrayGet | Operation::ArrayCheckIndex)
        ) {
            self.array_reads = reads;
        }
        (result, status)
    }

    fn check_global(&mut self, global: GlobalId) {
        let next = self.new_block();
        let failure = self.error_block(RuntimeError::UninitializedGlobal);
        self.finish(Terminator::CheckGlobal {
            global,
            next,
            failure,
        });
        self.start(next);
    }

    fn coalesce(&mut self, lhs: &HirExpr, rhs: &HirExpr) -> ValueId {
        let left = self.expression(lhs);
        let present = self.new_block();
        let fallback = self.new_block();
        let join = self.new_block();
        let slot = self.new_slot();
        self.branch(left, present, fallback);

        self.start(present);
        let value = self
            .runtime(Operation::OptionalValue, vec![left], true)
            .unwrap();
        self.store(slot, value);
        self.finish(Terminator::Jump(join));

        self.start(fallback);
        let value = self.expression(rhs);
        if rhs.ty.is_managed() {
            self.emit(Instruction::Retain { value });
        }
        self.store(slot, value);
        self.finish(Terminator::Jump(join));

        self.start(join);
        self.load(slot)
    }

    fn short_circuit(&mut self, op: BinaryOp, lhs: ValueId, rhs: &HirExpr) -> ValueId {
        let result = self.new_slot();
        let evaluate = self.new_block();
        let join = self.new_block();
        self.store(result, lhs);
        if op == BinaryOp::And {
            self.branch(lhs, evaluate, join);
        } else {
            self.branch(lhs, join, evaluate);
        }

        self.start(evaluate);
        let rhs = self.scalar_expression(rhs);
        self.store(result, rhs);
        self.finish(Terminator::Jump(join));

        self.start(join);
        self.load(result)
    }

    fn integer(&mut self, value: i64) -> ValueId {
        let dst = self.fresh_value();
        self.emit(Instruction::ConstInt { dst, value });
        dst
    }

    fn load(&mut self, slot: Slot) -> ValueId {
        let dst = self.fresh_value();
        self.emit(Instruction::Load { dst, slot });
        dst
    }

    fn store(&mut self, slot: Slot, value: ValueId) {
        self.emit(Instruction::Store { slot, value });
    }

    fn compare(&mut self, op: Comparison, lhs: ValueId, rhs: ValueId) -> ValueId {
        let dst = self.fresh_value();
        self.emit(Instruction::Compare { dst, op, lhs, rhs });
        dst
    }

    fn generic_numeric(
        &mut self,
        op: NumericBinary,
        float: bool,
        lhs: ValueId,
        rhs: ValueId,
    ) -> ValueId {
        let operator = self.integer(op as i64);
        let float = self.integer(float.into());
        self.runtime(Operation::Numeric, vec![operator, float, lhs, rhs], true)
            .unwrap()
    }

    fn integer_operation(
        &mut self,
        op: NumericBinary,
        lhs: ValueId,
        rhs_expr: &HirExpr,
    ) -> ValueId {
        let rhs = self.expression(rhs_expr);
        match op {
            NumericBinary::Add | NumericBinary::Subtract | NumericBinary::Multiply => {
                let (operation, error) = match op {
                    NumericBinary::Add => (CheckedArithmetic::Add, RuntimeError::AddOverflow),
                    NumericBinary::Subtract => (
                        CheckedArithmetic::Subtract,
                        RuntimeError::IntegerOverflow,
                    ),
                    NumericBinary::Multiply => (
                        CheckedArithmetic::Multiply,
                        RuntimeError::IntegerOverflow,
                    ),
                    _ => unreachable!(),
                };
                let failure = self.error_block(error);
                self.checked_binary(operation, lhs, rhs, failure)
            }
            NumericBinary::IntegerDivide | NumericBinary::Remainder => {
                let divisor = match rhs_expr.kind {
                    HirExprKind::Int(value) => Some(value),
                    _ => None,
                };
                if divisor.is_none_or(|value| value == 0) {
                    let zero = self.integer(0);
                    let zero_divisor = self.compare(Comparison::Equal, rhs, zero);
                    self.reject_if(zero_divisor, RuntimeError::ZeroDivision);
                }
                let operation = if op == NumericBinary::IntegerDivide {
                    if divisor.is_none_or(|value| value == -1) {
                        let min = self.integer(i64::MIN);
                        let minus_one = self.integer(-1);
                        let min_dividend = self.compare(Comparison::Equal, lhs, min);
                        let minus_one_divisor = self.compare(Comparison::Equal, rhs, minus_one);
                        let overflow = self.integer_binary(
                            IntegerBinary::BitAnd,
                            min_dividend,
                            minus_one_divisor,
                        );
                        self.reject_if(overflow, RuntimeError::IntegerOverflow);
                    }
                    IntegerBinary::Divide
                } else {
                    IntegerBinary::Remainder
                };
                self.integer_binary(operation, lhs, rhs)
            }
            NumericBinary::ShiftLeft | NumericBinary::ShiftRight => {
                // A valid shift count only uses the low six bits.
                if !matches!(rhs_expr.kind, HirExprKind::Int(0..=63)) {
                    let high_bits = self.integer(!63);
                    let invalid = self.integer_binary(IntegerBinary::BitAnd, rhs, high_bits);
                    self.reject_if(invalid, RuntimeError::InvalidShift);
                }
                let operation = if op == NumericBinary::ShiftLeft {
                    IntegerBinary::ShiftLeft
                } else {
                    IntegerBinary::ShiftRight
                };
                self.integer_binary(operation, lhs, rhs)
            }
            NumericBinary::BitAnd => self.integer_binary(IntegerBinary::BitAnd, lhs, rhs),
            NumericBinary::BitOr => self.integer_binary(IntegerBinary::BitOr, lhs, rhs),
            NumericBinary::BitXor => self.integer_binary(IntegerBinary::BitXor, lhs, rhs),
            NumericBinary::Power => self.generic_numeric(op, false, lhs, rhs),
            _ => unreachable!("not an integer arithmetic operator"),
        }
    }

    fn integer_binary(&mut self, op: IntegerBinary, lhs: ValueId, rhs: ValueId) -> ValueId {
        let dst = self.fresh_value();
        self.emit(Instruction::IntegerBinary { dst, op, lhs, rhs });
        dst
    }

    fn reject_if(&mut self, condition: ValueId, error: RuntimeError) {
        let failure = self.error_block(error);
        let next = self.new_block();
        self.branch(condition, failure, next);
        self.start(next);
    }

    fn checked_add(&mut self, lhs: ValueId, rhs: ValueId, overflow: BlockId) -> ValueId {
        self.checked_binary(CheckedArithmetic::Add, lhs, rhs, overflow)
    }

    fn checked_binary(
        &mut self,
        op: CheckedArithmetic,
        lhs: ValueId,
        rhs: ValueId,
        overflow: BlockId,
    ) -> ValueId {
        let dst = self.fresh_value();
        let next = self.new_block();
        self.finish(Terminator::CheckedBinary {
            dst,
            op,
            lhs,
            rhs,
            next,
            overflow,
        });
        self.start(next);
        dst
    }

    fn new_slot(&mut self) -> Slot {
        let slot = Slot(self.program.slot_count);
        self.program.slot_count += 1;
        slot
    }

    fn fresh_value(&mut self) -> ValueId {
        let id = ValueId(self.program.value_count);
        self.program.value_count += 1;
        id
    }

    fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.program.blocks.len());
        self.program.blocks.push(BasicBlock::default());
        id
    }

    fn error_block(&mut self, error: RuntimeError) -> BlockId {
        let current = self.current.take();
        let id = self.new_block();
        self.start(id);
        self.emit(Instruction::RecordFailure {
            code: FailureCode::Immediate(error),
            span: self.span,
            caller: false,
        });
        self.forward(self.handlers.last().copied());
        self.current = current;
        id
    }

    fn start(&mut self, block: BlockId) {
        debug_assert!(self.current.is_none());
        // Never carry reads across a join or back edge without proof of dominance.
        self.array_reads = array_reads::Reads::default();
        self.current = Some(block);
    }

    fn emit(&mut self, instruction: Instruction) {
        match instruction {
            Instruction::Store { slot, .. } | Instruction::ClearSlot { slot } => {
                self.array_reads.invalidate(slot)
            }
            Instruction::StoreGlobal { .. } => self.array_reads = array_reads::Reads::default(),
            _ => {}
        }
        self.program.blocks[self.current.unwrap().0]
            .instructions
            .push(instruction);
    }

    fn mark_safepoint(&mut self) {
        if let Some(current) = self.current {
            let instructions = &mut self.program.blocks[current.0].instructions;
            if !matches!(instructions.last(), Some(Instruction::Safepoint)) {
                instructions.push(Instruction::Safepoint);
            }
        }
    }

    fn branch(&mut self, condition: ValueId, when_true: BlockId, when_false: BlockId) {
        self.finish(Terminator::Branch {
            condition,
            when_true,
            when_false,
        });
    }

    fn finish(&mut self, terminator: Terminator) {
        if let Some(id) = self.current.take() {
            self.program.blocks[id.0].terminator = Some(terminator);
        }
    }
}

fn local_slot(id: LocalId) -> Slot {
    Slot(id.0 as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xb_semantic::analyze;
    use xb_syntax::parse;

    fn integer_errors(op: &str, rhs: &str) -> Vec<RuntimeError> {
        let source = format!(
            "func calc(x: int, n: int) -> int\nconst NEG_ONE = -1\nconst SHIFT = 13\nreturn x {op} {rhs}\nendfunc\nfunc main()\nendfunc"
        );
        let mir = lower(&analyze(&parse(&source).unwrap()).unwrap());
        mir.functions[0]
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter_map(|i| match i {
                Instruction::RecordFailure {
                    code: FailureCode::Immediate(error),
                    ..
                } => Some(*error),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_known_valid_shift_counts_omit_the_range_check() {
        for op in ["<<", ">>"] {
            for (count, checked) in [
                ("0", false),
                ("SHIFT", false),
                ("63", false),
                ("64", true),
                ("-1", true),
                ("n", true),
            ] {
                assert_eq!(
                    integer_errors(op, count).contains(&RuntimeError::InvalidShift),
                    checked,
                    "{op} {count}"
                );
            }
        }
    }

    #[test]
    fn integer_division_keeps_only_possible_errors_for_known_divisors() {
        for (divisor, zero, overflow) in [
            ("0", true, false),
            ("3", false, false),
            ("NEG_ONE", false, true),
            ("n", true, true),
        ] {
            for op in ["//", "%"] {
                let errors = integer_errors(op, divisor);
                assert_eq!(
                    errors.contains(&RuntimeError::ZeroDivision),
                    zero,
                    "{op} {divisor}"
                );
                assert_eq!(
                    errors.contains(&RuntimeError::IntegerOverflow),
                    op == "//" && overflow,
                    "{op} {divisor}"
                );
            }
        }
    }

    #[test]
    fn stream_loop_uses_the_poll_status_instead_of_unwrapping_an_envelope() {
        let source = r#"
func items() -> stream[int]
    yield 0
endfunc

func main()
    for item in items()
        print(item)
    next
endfunc
"#;
        let mir = lower(&analyze(&parse(source).unwrap()).unwrap());
        let mut polls = 0;
        for block in mir.functions.iter().flat_map(|f| &f.blocks) {
            if let Some(Terminator::Call {
                target: CallTarget::Runtime(op),
                ..
            }) = block.terminator
            {
                assert!(!matches!(op, Operation::OptionalValue | Operation::StreamNext));
                if op == Operation::StreamPoll {
                    polls += 1;
                }
            }
        }
        assert_eq!(polls, 1);
    }

    #[test]
    fn nested_call_lowers_like_a_direct_call_with_trailing_value_parameters() {
        let src = "struct S\nv: int\nendstruct\nfunc outer(s: S) -> int\n\
                   func plus(x: int) -> int\nreturn x + s.v\nendfunc\nreturn plus(1)\nendfunc\n\
                   func main()\nprint(outer(S(7)))\nendfunc";
        let hir = analyze(&parse(src).unwrap()).unwrap();
        let helper = hir.functions.iter().position(|f| f.parameter_count == 2).unwrap();
        let mir = lower(&hir);
        let caller = mir.functions.iter().find(|f| f.blocks.iter().any(|b| matches!(
            &b.terminator, Some(Terminator::Call {target: CallTarget::Direct(id), args, ..})
                if id.0 == helper && args.len() == 2
        ))).expect("explicit integer, then captured record");
        let calls = || caller.blocks.iter().filter_map(|b| match &b.terminator {
            Some(Terminator::Call { target, .. }) => Some(*target),
            _ => None,
        });
        assert_eq!(calls().filter(|op| *op == CallTarget::Runtime(Operation::CopyStruct)).count(), 1);
        assert!(!calls().any(|op| matches!(op, CallTarget::Indirect(_))));
    }

    #[test]
    fn method_receiver_is_pinned_but_never_copied() {
        // The identical explicit operand of an ordinary direct call still needs a value copy.
        let src = "struct S\nv: int\nfunc read() -> int\nreturn self.v\nendfunc\nendstruct\n\
                   func normal(s: S) -> int\nreturn s.v\nendfunc\n\
                   func via_method(s: S) -> int\nreturn s.read()\nendfunc\n\
                   func via_function(s: S) -> int\nreturn normal(s)\nendfunc\nfunc main()\nendfunc";
        let mir = lower(&analyze(&parse(src).unwrap()).unwrap());
        for (id, expected) in [(2, 0), (3, 1)] {
            let f = &mir.functions[id];
            let copies = f
                .blocks
                .iter()
                .filter(|b| {
                    matches!(
                        b.terminator,
                        Some(Terminator::Call {
                            target: CallTarget::Runtime(Operation::CopyStruct),
                            ..
                        })
                    )
                })
                .count();
            assert_eq!(copies, expected);
            assert!(f.blocks.iter().any(|b| matches!(
                b.terminator,
                Some(Terminator::Call {
                    target: CallTarget::Direct(_),
                    ..
                })
            )));
            assert!(
                f.blocks
                    .iter()
                    .flat_map(|b| &b.instructions)
                    .any(|op| matches!(op, Instruction::Retain { .. }))
            );
        }
    }

    #[test]
    fn opaque_method_pins_reference_before_evaluating_explicit_arguments() {
        use std::collections::HashMap;
        use xb_semantic::{LibraryPlan, Module, ModuleId, analyze_linked_project};
        let source = parse(
            "import sdk\nfunc invoke(value: sdk.Session) -> sdk.Session\nreturn value.apply(sdk.open())\nendfunc\nfunc main()\nendfunc",
        ).unwrap();
        let mut sdk = parse(
            "pub struct Session\nfunc apply(other:Session)->Session\nendfunc\nendstruct\npub func open()->Session\nendfunc",
        ).unwrap();
        let xb_syntax::Item::Struct {
            name,
            methods,
            implements,
            ..
        } = &mut sdk.items[0]
        else {
            unreachable!()
        };
        sdk.items[0] = xb_syntax::Item::NativeReference {
            name: name.clone(),
            methods: std::mem::take(methods),
            implements: std::mem::take(implements),
        };
        let (hir, _) = analyze_linked_project(
            &[
                Module {
                    selected_imports: Vec::new(),
                    program: &source,
                    imports: HashMap::from([("sdk".into(), ModuleId(1))]),
                },
                Module {
                    selected_imports: Vec::new(),
                    program: &sdk,
                    imports: HashMap::new(),
                },
            ],
            &[ModuleId(1), ModuleId(0)],
            false,
            &LibraryPlan {
                thread_safe_symbols: Default::default(),
                export: None,
                imports: HashMap::from([(1, "sdk".into())]),
            },
        )
        .unwrap();
        let imported = |suffix: &str| {
            let (&id, _) = hir
                .libraries
                .imports
                .iter()
                .find(|(_, s)| s.ends_with(suffix))
                .unwrap();
            FunctionId(id)
        };
        let method = imported("_m_7_Session_5_apply_0_1");
        let open = imported("_f_0__4_open_0_0");
        let mir = lower(&hir);
        let caller = &mir.functions[0];
        let receiver = caller
            .blocks
            .iter()
            .find_map(|b| match &b.terminator {
                Some(Terminator::Call {
                    target: CallTarget::Direct(id),
                    args,
                    ..
                }) if *id == method => {
                    assert_eq!(args.len(), 2);
                    Some(args[0])
                }
                _ => None,
            })
            .unwrap();
        let argument_call = caller
            .blocks
            .iter()
            .find(|b| {
                matches!(
                    b.terminator,
                    Some(Terminator::Call { target: CallTarget::Direct(id), .. }) if id == open
                )
            })
            .unwrap();
        assert!(
            argument_call
                .instructions
                .iter()
                .any(|op| matches!(op, Instruction::Retain { value } if *value == receiver))
        );
        assert!(!caller.blocks.iter().any(|b| matches!(
            b.terminator,
            Some(Terminator::Call {
                target: CallTarget::Runtime(Operation::CopyStruct),
                ..
            })
        )));
    }

    #[test]
    fn contract_reads_are_specialized_to_the_same_pinned_direct_method_call() {
        let src = "interface Reads\nfunc read() -> int\nendinterface\n\
                   struct S implements Reads\nv:int\nfunc read() -> int\nreturn self.v\nendfunc\nendstruct\n\
                   func via[T: Reads](s:T) -> int\nreturn s.read()\nendfunc\n\
                   func direct(s:S) -> int\nreturn s.read()\nendfunc\n\
                   func main()\nlet item=S(1)\nprint(via(item),via[S](item),direct(item))\nendfunc";
        let generic = src
            .replace(
                "interface Reads\nfunc read() -> int",
                "interface Reads[E]\nfunc read() -> E",
            )
            .replace("implements Reads\n", "implements Reads[int]\n")
            .replace("via[T: Reads](s:T) -> int", "via[E, T: Reads[E]](s:T) -> E")
            .replace("via[S](item)", "via[int,S](item)");
        for src in [src, generic.as_str()] {
            let mir = lower(&analyze(&parse(src).unwrap()).unwrap());
            let mut calls = 0;
            for f in &mir.functions {
                for b in &f.blocks {
                    if let Some(Terminator::Call { target, .. }) = &b.terminator {
                        assert!(!matches!(target, CallTarget::Indirect(_)));
                        if matches!(target, CallTarget::Direct(FunctionId(0))) {
                            calls += 1;
                            assert!(!f.blocks.iter().any(|b| matches!(
                                b.terminator,
                                Some(Terminator::Call {
                                    target: CallTarget::Runtime(Operation::CopyStruct),
                                    ..
                                })
                            )));
                        }
                    }
                }
            }
            // `via(item)` and `via[S](item)` share one body; direct has the other call.
            assert_eq!(calls, 2);
        }
    }

    #[test]
    fn with_guards_record_binding_only_after_successful_enter() {
        let source = r#"
struct ResultValue
    n: int
endstruct
struct Manager implements ContextManager[ResultValue]
    func enter() -> ResultValue
        return ResultValue(1)
    endfunc
    func exit()
    endfunc
endstruct
func use_manager(m: Manager)
    with value = m
        print(value.n)
    endwith
endfunc
func main()
endfunc
"#;
        let hir = analyze(&parse(source).unwrap()).unwrap();
        let mir = lower(&hir);
        let body = &mir.functions[2];
        let call = |wanted| {
            body.blocks.iter().find_map(|block| match &block.terminator {
                Some(Terminator::Call { target, failure, .. }) if *target == wanted => Some(*failure),
                _ => None,
            }).unwrap()
        };
        let reaches_exit = |start: BlockId| {
            let mut pending = vec![start];
            let mut seen = vec![false; body.blocks.len()];
            while let Some(id) = pending.pop() {
                if seen[id.0] {
                    continue;
                }
                seen[id.0] = true;
                let term = body.blocks[id.0].terminator.as_ref().unwrap();
                if matches!(term, Terminator::Call { target: CallTarget::Direct(FunctionId(1)), .. }) {
                    return true;
                }
                term.for_each_successor(|next| pending.push(next));
            }
            false
        };
        assert!(!reaches_exit(call(CallTarget::Direct(FunctionId(0)))));
        assert!(reaches_exit(call(CallTarget::Runtime(Operation::CopyStruct))));
    }

    #[test]
    fn only_direct_literal_reads_skip_the_record() {
        for (body, expected) in [
            ("let n = Pair(1, 2).y", 0),
            ("let p = Pair(1, 2)\nlet n = p.y", 1),
        ] {
            let source = format!(
                "struct Pair\nx: int\ny: int\nendstruct\nfunc main()\n{body}\nendfunc"
            );
            let mir = lower(&analyze(&parse(&source).unwrap()).unwrap());
            for op in [Operation::StructLiteral, Operation::GetField] {
                let count = mir.functions[0]
                    .blocks
                    .iter()
                    .filter(|block| {
                        matches!(block.terminator, Some(Terminator::Call {
                            target: CallTarget::Runtime(target), ..
                        }) if target == op)
                    })
                    .count();
                assert_eq!(count, expected, "{body}: {op:?}");
            }
        }
    }

    #[test]
    fn only_stable_loop_lengths_are_reused() {
        for (update, calls) in [
            ("a[i] = a[i] + 1", 1),
            ("if i == 1 then\ncontinue\nendif", 1),
            ("a = other", 2),
            ("remove_at(shared, 0)", 2),
            ("if i == 0 then\nappend(shared, 0)\nendif", 2),
            ("let n = change(shared)", 2),
            ("let n = a[change(shared)]", 2),
        ] {
            let source = format!(
                "func main()\nlet a = [1, 2]\nlet shared = a\nlet other = [1]\nlet i = 0\n\
                 while i < len(a)\nlet size = len(a)\n{update}\ni += 1\nendwhile\n\
                 let after = len(a)\nendfunc\n\
                 func change(a: int[]) -> int\nremove_at(a, 0)\nreturn 0\nendfunc"
            );
            let mir = lower(&analyze(&parse(&source).unwrap()).unwrap());
            let count = mir.functions[0]
                .blocks
                .iter()
                .filter(|block| {
                    matches!(
                        block.terminator,
                        Some(Terminator::Call {
                            target: CallTarget::Runtime(Operation::Len),
                            ..
                        })
                    )
                })
                .count();
            assert_eq!(count, calls + 1, "{update}");
        }
    }

    #[test]
    fn owned_slots_are_released_when_a_call_fails() {
        let source = "func main()\nlet values = [1]\nrun(values)\nendfunc\n\
                      func run(values: int[])\nendfunc";
        let ast = parse(source).unwrap();
        let mir = lower(&analyze(&ast).unwrap());
        let caller = &mir.functions[0];
        let failure = caller
            .blocks
            .iter()
            .find_map(|block| match block.terminator.as_ref() {
                Some(Terminator::Call {
                    target: CallTarget::Direct(FunctionId(1)),
                    failure,
                    ..
                }) => Some(*failure),
                _ => None,
            })
            .unwrap();
        assert!(matches!(
            caller.blocks[failure.0].terminator,
            Some(Terminator::Signal)
        ));
        assert!(
            caller.blocks[failure.0]
                .instructions
                .contains(&Instruction::ClearSlot { slot: Slot(0) })
        );

        let callee = &mir.functions[1];
        assert_eq!(callee.managed_slots, [Slot(0)]);
        assert!(
            callee.blocks[0]
                .instructions
                .contains(&Instruction::ClearSlot { slot: Slot(0) })
        );
    }

    #[test]
    fn new_locals_and_direct_returns_take_only_the_last_owned_share() {
        let ast = parse(
            "func main()\nlet a = [1]\nlet b = a\nlet c = take(b)\nendfunc\n\
             func take(a: int[]) -> int[]\nreturn a\nendfunc",
        )
        .unwrap();
        let mir = lower(&analyze(&ast).unwrap());
        let retains = |function: &MirFunction| {
            function
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .filter(|op| matches!(op, Instruction::Retain { .. }))
                .count()
        };
        // The copy of a and the argument to take each need one share.
        assert_eq!(retains(&mir.functions[0]), 2);
        assert_eq!(retains(&mir.functions[1]), 1);
        assert_eq!(mir.functions[1].managed_slots, [Slot(0)]);
    }

    #[test]
    fn records_safepoints_after_temporaries_and_on_an_empty_loop_back_edge() {
        let ast =
            parse("func main()\nlet values = [[1]]\nlet keep = false\nwhile keep\nendwhile\nendfunc")
                .unwrap();
        let mir = lower(&analyze(&ast).unwrap());
        let blocks = &mir.functions[0].blocks;

        assert!(
            blocks
                .iter()
                .any(|block| block.instructions.windows(2).any(|pair| {
                    matches!(
                        pair,
                        [Instruction::ClearSlot { .. }, Instruction::Safepoint]
                    )
                }))
        );
        let (header, body) = blocks
            .iter()
            .enumerate()
            .find_map(|(header, block)| {
                let Some(Terminator::Branch { when_true, .. }) = block.terminator.as_ref() else {
                    return None;
                };
                let body = &blocks[when_true.0];
                let Some(Terminator::Jump(advance)) = body.terminator else {
                    return None;
                };
                let advance = &blocks[advance.0];
                matches!(advance.terminator, Some(Terminator::Jump(target)) if target.0 == header)
                    .then_some((header, advance))
            })
            .unwrap();
        assert_eq!(body.instructions, [Instruction::Safepoint]);
        assert_eq!(body.terminator, Some(Terminator::Jump(BlockId(header))));
    }

    #[test]
    fn checked_adds_preserve_evaluation_order_and_failure_edges() {
        let ast = parse("func main()\nlet a: int = 1\nprint(a + 2 + 3)\nendfunc").unwrap();
        let mir = lower(&analyze(&ast).unwrap());
        let mir = &mir.functions[0];
        let entry = &mir.blocks[0];
        assert_eq!(
            entry.instructions,
            [
                Instruction::ConstInt {
                    dst: ValueId(0),
                    value: 1
                },
                Instruction::Store {
                    slot: Slot(0),
                    value: ValueId(0)
                },
                Instruction::Safepoint,
                Instruction::Load {
                    dst: ValueId(1),
                    slot: Slot(0)
                },
                Instruction::ConstInt {
                    dst: ValueId(2),
                    value: 2
                },
            ],
        );
        let Terminator::CheckedBinary {
            op: CheckedArithmetic::Add,
            dst,
            lhs,
            rhs,
            next,
            overflow,
        } = entry.terminator.clone().unwrap()
        else {
            panic!("expected checked add")
        };
        assert_eq!((dst, lhs, rhs), (ValueId(3), ValueId(1), ValueId(2)));
        let Terminator::CheckedBinary {
            op: CheckedArithmetic::Add,
            dst,
            lhs,
            rhs,
            next,
            overflow: second_overflow,
        } = mir.blocks[next.0].terminator.clone().unwrap()
        else {
            panic!("expected checked add")
        };
        assert_eq!((dst, lhs, rhs), (ValueId(5), ValueId(3), ValueId(4)));
        for block in [overflow, second_overflow] {
            let failure = &mir.blocks[block.0];
            assert_eq!(failure.terminator, Some(Terminator::Signal));
            assert!(matches!(
                failure.instructions.first(),
                Some(Instruction::RecordFailure {
                    code: FailureCode::Immediate(RuntimeError::AddOverflow),
                    ..
                })
            ));
        }
        assert_eq!(
            mir.blocks[next.0].instructions,
            [
                Instruction::PrintInt { value: ValueId(5) },
                Instruction::Safepoint
            ]
        );
        assert_eq!(
            mir.blocks[next.0].terminator,
            Some(Terminator::Return(None))
        );
    }

    #[test]
    fn only_proved_stores_skip_the_preflight() {
        for (range, body, expected) in [
            ("0 to len(a) - 1", "a[i] = i + 1", 0),
            ("len(a) - 1 to 0 step -1", "a[i] = i + 1", 0),
            ("0 to len(a) - 1 step 2", "a[i] = i + 1", 0),
            ("0 to len(a)", "a[i] = i + 1", 1),
            ("-1 to len(a) - 1", "a[i] = i + 1", 1),
            ("0 to len(a) - 1 step k", "a[i] = i + 1", 1),
            ("0 to len(a) - 1", "a[i + 1] = i + 1", 1),
            ("0 to len(a) - 1", "other[i] = i + 1", 1),
            ("0 to len(a) - 1", "a = other\na[i] = i + 1", 1),
            ("0 to len(a) - 1", "remove_at(shared, 0)\na[i] = i + 1", 1),
            ("0 to len(a) - 1", "a[i] = shrink(shared)", 1),
        ] {
            let source = format!(
                "func main()\nlet a = [1, 2]\nlet shared = a\nlet other = [1]\nlet k = 1\n\
                 for i = {range}\n{body}\nnext\nendfunc\n\
                 func shrink(a: int[]) -> int\nremove_at(a, 0)\nreturn 0\nendfunc"
            );
            let mir = lower(&analyze(&parse(&source).unwrap()).unwrap());
            let count = |op| {
                mir.functions[0]
                    .blocks
                    .iter()
                    .filter(|block| {
                        matches!(block.terminator, Some(Terminator::Call {
                            target: CallTarget::Runtime(target), ..
                        }) if target == op)
                    })
                    .count()
            };
            assert_eq!(
                count(Operation::ArrayCheckIndex),
                expected,
                "{range}: {body}"
            );
            assert_eq!(count(Operation::ArraySet), 1);
        }
    }
}
