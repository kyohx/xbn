use super::*;
use xb_semantic::{Assertion, AssertionComparison};

impl Builder {
    pub(super) fn assertion(&mut self, assertion: Assertion, args: &[HirExpr], span: Span) {
        // Keep the evaluated operands alive for either the comparison or its diagnostic.
        let args: Vec<_> = args.iter().map(|arg| self.expression(arg)).collect();
        let previous_span = self.span;
        self.span = span;
        match (assertion, args.as_slice()) {
            (Assertion::Condition, &[condition, message]) => {
                self.check_assertion(condition, Operation::AssertFailure, vec![message]);
            }
            (
                Assertion::Equal {
                    comparison,
                    actual_tag,
                    expected_tag,
                },
                &[actual, expected, message],
            ) => {
                let condition = self.assertion_equal(comparison, actual, expected);
                let actual_tag = self.integer(actual_tag);
                let expected_tag = self.integer(expected_tag);
                self.check_assertion(
                    condition,
                    Operation::AssertEqualFailure,
                    vec![message, actual_tag, actual, expected_tag, expected],
                );
            }
            (Assertion::Throws(kind), &[action, message]) => {
                self.assertion_throws(kind, action, message)
            }
            _ => unreachable!("assertion arguments were checked in HIR"),
        }
        self.span = previous_span;
    }

    fn check_assertion(&mut self, condition: ValueId, op: Operation, args: Vec<ValueId>) {
        let passed = self.new_block();
        let failed = self.new_block();
        self.branch(condition, passed, failed);
        self.start(failed);
        self.raise_assertion(op, args);
        self.start(passed);
    }

    fn raise_assertion(&mut self, op: Operation, args: Vec<ValueId>) {
        let value = self.runtime(op, args, true).unwrap();
        self.own_temporary(value);
        self.emit(Instruction::Raise {
            value,
            span: self.span,
        });
        self.forward(self.handlers.last().copied());
        // The failure edge emitted its releases. This owner does not exist at the join.
        self.temporaries.pop();
    }

    fn assertion_equal(
        &mut self,
        comparison: AssertionComparison,
        left: ValueId,
        right: ValueId,
    ) -> ValueId {
        match comparison {
            AssertionComparison::Word => self.compare(Comparison::Equal, left, right),
            AssertionComparison::Text => self
                .runtime(Operation::TextEqual, vec![left, right], true)
                .unwrap(),
            AssertionComparison::Float {
                convert_left,
                convert_right,
            } => {
                let left = if convert_left {
                    self.runtime(Operation::IntToFloat, vec![left], true)
                        .unwrap()
                } else {
                    left
                };
                let right = if convert_right {
                    self.runtime(Operation::IntToFloat, vec![right], true)
                        .unwrap()
                } else {
                    right
                };
                let equal = self.integer(NumericBinary::Equal as i64);
                let float = self.integer(1);
                self.runtime(Operation::Numeric, vec![equal, float, left, right], true)
                    .unwrap()
            }
            AssertionComparison::Optional { float } => {
                let float = self.integer(float.into());
                self.runtime(Operation::OptionalEqual, vec![left, right, float], true)
                    .unwrap()
            }
        }
    }

    fn assertion_throws(&mut self, expected: ExceptionKind, action: ValueId, message: ValueId) {
        let caught = self.new_block();
        let mismatch = self.new_block();
        let passed = self.new_block();
        let actual_kind = self.new_slot();

        // Only exceptions raised by the callback are matched. All its arguments,
        // including the assertion message, have already been evaluated.
        self.handlers.push(self.destination(caught));
        self.lower_call(CallTarget::Indirect(action), Vec::new(), false, false);
        self.handlers.pop();

        let no_exception = self.integer(0);
        self.store(actual_kind, no_exception);
        self.finish(Terminator::Jump(mismatch));

        self.start(caught);
        let kind = self.fresh_value();
        self.emit(Instruction::PendingKind { dst: kind });
        let exception = self.new_block();
        let exit = self.new_block();
        self.branch(kind, exception, exit);

        self.start(exit);
        self.forward(self.handlers.last().copied());

        self.start(exception);
        self.store(actual_kind, kind);
        let from = self.temporaries.len();
        let pending = self.take_pending();
        self.own_temporary(pending);
        self.clear_temporaries(from);

        if expected == ExceptionKind::Error {
            self.finish(Terminator::Jump(passed));
        } else {
            let expected_word = self.integer(expected as i64);
            let matches = self.compare(Comparison::Equal, kind, expected_word);
            self.branch(matches, passed, mismatch);
        }

        self.start(mismatch);
        let actual = self.load(actual_kind);
        let expected = self.integer(expected as i64);
        self.raise_assertion(
            Operation::AssertThrowsFailure,
            vec![message, expected, actual],
        );
        self.start(passed);
    }
}
