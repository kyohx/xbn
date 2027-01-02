//! Control-flow representation consumed by the backend.

use xb_semantic::{
    Comparison, FunctionId, GlobalId, INTEGER_OVERFLOW, LibraryLinkage, Operation, Span,
    StreamStorage, VALUE_ERROR, ZERO_DIVISION,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot(pub usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Instruction {
    /// A statement or loop edge where live managed values have owners.
    Safepoint,
    RecordFailure {
        code: FailureCode,
        span: Span,
        caller: bool,
    },
    Raise {
        value: ValueId,
        span: Span,
    },
    PendingKind {
        dst: ValueId,
    },
    TakePending {
        dst: ValueId,
    },
    RestorePending {
        value: ValueId,
    },
    LiteralAddress {
        dst: ValueId,
        bytes: Vec<u8>,
    },
    ConstInt {
        dst: ValueId,
        value: i64,
    },
    Load {
        dst: ValueId,
        slot: Slot,
    },
    Store {
        slot: Slot,
        value: ValueId,
    },
    Compare {
        dst: ValueId,
        op: Comparison,
        lhs: ValueId,
        rhs: ValueId,
    },
    IntegerBinary {
        dst: ValueId,
        op: IntegerBinary,
        lhs: ValueId,
        rhs: ValueId,
    },
    BitNot {
        dst: ValueId,
        operand: ValueId,
    },
    Select {
        dst: ValueId,
        condition: ValueId,
        when_true: ValueId,
        when_false: ValueId,
    },
    FunctionAddress {
        dst: ValueId,
        function: FunctionId,
    },
    LoadGlobal {
        dst: ValueId,
        global: GlobalId,
    },
    StoreGlobal {
        global: GlobalId,
        value: ValueId,
        initialize: bool,
    },
    Retain {
        value: ValueId,
    },
    ClearSlot {
        slot: Slot,
    },
    ReleaseGlobal {
        global: GlobalId,
    },
    PrintInt {
        value: ValueId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegerBinary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckedArithmetic {
    Add,
    Subtract,
    Multiply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureCode {
    Immediate(RuntimeError),
    Status(ValueId),
}

/// Status codes passed from xb_user_main to the runtime diagnostic function.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeError {
    AddOverflow = xb_semantic::ADD_OVERFLOW,
    NegateOverflow = 2,
    ZeroStep = 3,
    UninitializedGlobal = 4,
    IntegerOverflow = INTEGER_OVERFLOW,
    ZeroDivision = ZERO_DIVISION,
    InvalidShift = VALUE_ERROR,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Terminator {
    Jump(BlockId),
    Branch {
        condition: ValueId,
        when_true: BlockId,
        when_false: BlockId,
    },
    /// Integer keys are distinct and retain their first source-order match.
    Switch {
        value: ValueId,
        entries: Vec<(i64, BlockId)>,
        fallback: BlockId,
    },
    CheckedBinary {
        dst: ValueId,
        op: CheckedArithmetic,
        lhs: ValueId,
        rhs: ValueId,
        next: BlockId,
        overflow: BlockId,
    },
    CheckedNegate {
        dst: ValueId,
        operand: ValueId,
        next: BlockId,
        overflow: BlockId,
    },
    CheckGlobal {
        global: GlobalId,
        next: BlockId,
        failure: BlockId,
    },
    Call {
        target: CallTarget,
        args: Vec<ValueId>,
        result: Option<ValueId>,
        status: ValueId,
        returns_value: bool,
        next: BlockId,
        failure: BlockId,
    },
    Yield {
        value: ValueId,
        resume: BlockId,
        close: BlockId,
    },
    Return(Option<ValueId>),
    Signal,
    Unreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallTarget {
    Direct(FunctionId),
    Indirect(ValueId),
    Runtime(Operation),
}

#[derive(Debug, Default)]
pub struct BasicBlock {
    pub instructions: Vec<Instruction>,
    pub terminator: Option<Terminator>,
}

#[derive(Debug)]
pub struct MirProgram {
    pub uses_threads: bool,
    pub libraries: LibraryLinkage,
    pub functions: Vec<MirFunction>,
    pub entry: FunctionId,
    pub global_count: usize,
    pub sources: Vec<SourceFile>,
}

#[derive(Debug)]
pub struct SourceFile {
    pub path: String,
    pub line_starts: Vec<usize>,
    pub source: String,
}

impl SourceFile {
    pub fn location(&self, offset: usize) -> String {
        let line = self
            .line_starts
            .partition_point(|&start| start <= offset)
            .max(1);
        let column = self.source[self.line_starts[line - 1]..offset]
            .chars()
            .count()
            + 1;
        format!("{}:{line}:{column}", self.path)
    }
}

#[derive(Debug)]
pub struct MirFunction {
    /// Managed slots need addressable storage, not SSA merges, at the shared exit.
    pub share_signal_cleanup: bool,
    pub blocks: Vec<BasicBlock>,
    pub value_count: usize,
    pub slot_count: usize,
    pub parameter_count: usize,
    pub managed_slots: Vec<Slot>,
    pub returns_value: bool,
    pub yield_kind: Option<StreamStorage>,
    pub module: usize,
}
