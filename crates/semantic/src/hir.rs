//! Typed representation produced by semantic analysis.

use crate::{
    BinaryOp, ElementStorage, ExceptionKind, LibraryLinkage, ModuleId, Operation, Span,
    StreamStorage, Type, UnaryOp,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

#[derive(Debug)]
pub struct HirProgram {
    pub uses_threads: bool,
    pub libraries: LibraryLinkage,
    pub functions: Vec<HirFunction>,
    pub entry: FunctionId,
    pub global_count: usize,
    pub managed_globals: Vec<GlobalId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FunctionId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalId(pub usize);

#[derive(Debug)]
pub struct HirFunction {
    /// Field slots stay rooted until normal completion assembles the record.
    pub constructor: Option<ConstructorFrame>,
    /// Share the exception cleanup block in generated wide-record conversions.
    pub share_signal_cleanup: bool,
    pub statements: Vec<HirStmt>,
    pub local_count: u32,
    pub parameter_count: usize,
    pub managed_parameters: Vec<LocalId>,
    pub returns_value: bool,
    /// Factory ABI: yielded value representation plus independent frame classification.
    pub stream_kind: Option<StreamStorage>,
    pub module: ModuleId,
}

#[derive(Debug)]
pub struct ConstructorFrame {
    pub receiver: LocalId,
    pub fields: Vec<(LocalId, ElementStorage)>,
}

#[derive(Debug)]
pub enum HirStmt {
    Block(Vec<HirStmt>),
    /// Own this exact receiver or call result in a fresh hidden local, without copying a record.
    Pin {
        local: LocalId,
        value: HirExpr,
    },
    Store {
        local: LocalId,
        value: HirExpr,
        initialize: bool,
    },
    Print(HirExpr),
    SetField {
        target: HirExpr,
        field: usize,
        value: HirExpr,
        operator: Option<xb_abi::numeric::Binary>,
    },
    SetIndex {
        target: HirExpr,
        indices: Vec<HirExpr>,
        value: HirExpr,
        operator: Option<xb_abi::numeric::Binary>,
    },
    ForIn {
        local: LocalId,
        element_type: Type,
        iterable: HirExpr,
        body: Vec<HirStmt>,
    },
    Call(HirExpr),
    Return(Option<HirExpr>),
    Yield(HirExpr),
    Throw(HirExpr),
    Try {
        body: Vec<HirStmt>,
        catches: Vec<HirCatch>,
        finally: Option<Vec<HirStmt>>,
    },
    StoreGlobal {
        global: GlobalId,
        value: HirExpr,
        initialize: bool,
    },
    If {
        branches: Vec<HirIfBranch>,
        else_body: Vec<HirStmt>,
    },
    While {
        condition: HirExpr,
        body: Vec<HirStmt>,
    },
    For {
        local: LocalId,
        start: HirExpr,
        end: HirExpr,
        step: HirExpr,
        body: Vec<HirStmt>,
    },
    Break,
    Continue,
    Switch {
        target: HirExpr,
        cases: Vec<HirCase>,
        fallback: Vec<HirStmt>,
    },
}

#[derive(Debug)]
pub struct HirIfBranch {
    pub condition: HirExpr,
    pub body: Vec<HirStmt>,
}

#[derive(Debug)]
pub struct HirCatch {
    pub kind: ExceptionKind,
    pub local: LocalId,
    pub body: Vec<HirStmt>,
}

#[derive(Debug)]
pub struct HirCase {
    pub candidates: Vec<ConstantValue>,
    pub body: Vec<HirStmt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConstantValue {
    Word(i64),
    Text(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct HirExpr {
    pub span: Span,
    pub ty: Type,
    pub kind: HirExprKind,
}

#[derive(Debug, Clone)]
pub enum HirExprKind {
    Int(i64),
    Bool(bool),
    Data(Vec<u8>),
    Local(LocalId),
    Global(GlobalId),
    Function(FunctionId),
    Call { callee: Callee, args: Vec<HirExpr> },
    Unary(UnaryOp, Box<HirExpr>),
    Binary(BinaryOp, Box<HirExpr>, Box<HirExpr>),
}

#[derive(Debug, Clone)]
pub enum Callee {
    Direct(FunctionId),
    Method(FunctionId),
    Builtin(Operation),
    Assert(Assertion),
    Indirect(Box<HirExpr>),
}

#[derive(Debug, Clone, Copy)]
pub enum Assertion {
    Condition,
    Equal {
        comparison: AssertionComparison,
        actual_tag: i64,
        expected_tag: i64,
    },
    Throws(ExceptionKind),
}

#[derive(Debug, Clone, Copy)]
pub enum AssertionComparison {
    Word,
    Text,
    Float {
        convert_left: bool,
        convert_right: bool,
    },
    Optional {
        float: bool,
    },
}
