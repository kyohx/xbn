pub use xb_abi::ExceptionKind;
use xb_abi::storage::StorageKind;

mod enum_members;
mod expr_children;
mod formatter;
mod lexer;
pub mod limits;
mod parser;
#[cfg(test)]
mod properties;

pub use enum_members::enum_members;
pub use formatter::format_source;
pub use lexer::is_identifier;
pub use parser::parse;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    fn through(self, end: Self) -> Self {
        Self {
            start: self.start,
            end: end.end,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgumentNameError {
    Mismatch,
    /// The call span and the name prefixes to omit from its positional example.
    Indirect(Box<(Span, Vec<Span>)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
    pub hint: Option<String>,
    pub related: Option<Span>,
    pub limit: Option<limits::Limit>,
    pub argument_name: Option<ArgumentNameError>,
}

impl Diagnostic {
    pub fn new(span: Span, message: String) -> Self {
        Self {
            span,
            message,
            hint: None,
            related: None,
            limit: None,
            argument_name: None,
        }
    }

    pub fn with_argument_name_error(mut self, error: ArgumentNameError) -> Self {
        self.argument_name = Some(error);
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn with_related(mut self, span: Option<Span>) -> Self {
        self.related = span;
        self
    }

    pub fn in_context(mut self, context: impl std::fmt::Display) -> Self {
        // An outer call does not own a nested argument-name error or its correction.
        if self.argument_name.is_none() {
            self.message = format!("{context}: {}", self.message);
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub span: Span,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Import(Import),
    Function(Function),
    Declaration(Declaration),
    Alias {
        name: Name,
        public: bool,
        ty: Type,
    },
    Interface {
        name: Name,
        public: bool,
        type_params: Vec<Name>,
        methods: Vec<Function>,
    },
    Struct {
        name: Name,
        type_params: Vec<Name>,
        constraints: Vec<Option<ContractRef>>,
        implements: Vec<ContractRef>,
        public: bool,
        fields: Vec<Parameter>,
        methods: Vec<Function>,
        constructor: Option<Box<Constructor>>,
    },
    /// Internal declaration reconstructed from a Rust-native library manifest.
    /// The source parser never creates this item.
    NativeReference {
        name: Name,
        methods: Vec<Function>,
        implements: Vec<ContractRef>,
    },
    Enum {
        name: Name,
        public: bool,
        members: Vec<(Name, Option<Expr>)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub name: Name,
    pub kind: ImportKind,
    pub selection: ImportSelection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportSelection {
    Module,
    All(Span),
    Names(Vec<Name>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    Standard,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constructor {
    /// The keyword supplies the declaration span, not a callable method name.
    pub body: Function,
    pub end: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    pub private: bool,
    pub property: bool,
    pub name: Name,
    pub type_params: Vec<Name>,
    /// Empty when unconstrained, otherwise one optional contract per type parameter.
    pub constraints: Vec<Option<ContractRef>>,
    pub public: bool,
    pub params: Vec<Parameter>,
    pub result: Option<Type>,
    pub statements: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    /// True only for a private struct field.
    pub private: bool,
    pub name: Name,
    pub ty: Type,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub name: Name,
    pub annotation: Option<Type>,
    pub value: Expr,
    pub constant: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    pub span: Span,
    pub kind: StmtKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StmtKind {
    NestedFunction(Box<Function>),
    Declare(Declaration),
    Call(Expr),
    Return(Option<Expr>),
    Yield(Expr),
    Throw(Expr),
    Try {
        body: Vec<Stmt>,
        catches: Vec<Catch>,
        finally: Option<Vec<Stmt>>,
    },
    With {
        name: Name,
        resource: Expr,
        body: Vec<Stmt>,
    },
    Assign {
        target: Expr,
        value: Expr,
        operator: Option<BinaryOp>,
    },
    Print(CallArguments),
    If {
        branches: Vec<IfBranch>,
        else_body: Vec<Stmt>,
    },
    While {
        condition: Expr,
        body: Vec<Stmt>,
    },
    For {
        name: Name,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
        body: Vec<Stmt>,
    },
    ForIn {
        name: Name,
        iterable: Expr,
        body: Vec<Stmt>,
    },
    Break,
    Continue,
    Switch {
        target: Expr,
        cases: Vec<Case>,
        fallback: Vec<Stmt>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfBranch {
    pub condition: Expr,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catch {
    pub name: Name,
    pub ty: Option<Type>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub candidates: Vec<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThreadType {
    Thread,
    Channel,
    Sender,
    Receiver,
}

impl ThreadType {
    pub const ALL: [Self;4] = [Self::Thread,Self::Channel,Self::Sender,Self::Receiver];

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind|kind.name()==name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Thread => "Thread",
            Self::Channel => "Channel",
            Self::Sender => "Sender",
            Self::Receiver => "Receiver",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int,
    Float,
    Standard(xb_abi::standard::PublicType),
    Thread(ThreadType, Box<Type>),
    Bool,
    Void,
    Null,
    Exception(ExceptionKind),
    Optional(Box<Type>),
    String,
    Byte,
    Bytes,
    Named {
        module: Option<Name>,
        name: Name,
        arguments: Vec<Type>,
    },
    Param(usize),
    Struct(Nominal),
    /// Resolved nominal reference to an opaque Rust-managed object.
    NativeReference(Nominal),
    Enum(Nominal),
    Array(Box<Type>, usize),
    Dict(Box<Type>, Box<Type>),
    Set(Box<Type>),
    Stream(Box<Type>),
    Function(Vec<Type>, Option<Box<Type>>),
    /// Owning reference to an XBN structure (unresolved named type before type checking).
    SharedStruct(Box<Type>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Nominal {
    pub module: usize,
    pub item: usize,
    pub arguments: Vec<Type>,
    pub name: String,
}

impl Type {
    pub fn record_nominal(&self) -> Option<&Nominal> {
        match self {
            Self::Struct(id) => Some(id),
            Self::SharedStruct(inner) => match inner.as_ref() {
                Self::Struct(id) => Some(id),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn member_nominal(&self) -> Option<&Nominal> {
        match self {
            Self::NativeReference(id) => Some(id),
            _ => self.record_nominal(),
        }
    }

    pub fn is_managed(&self) -> bool {
        self.storage_kind().is_managed()
    }

    pub fn storage_kind(&self) -> StorageKind {
        match self {
            Self::Array(..)
            | Self::Dict(..)
            | Self::Set(..)
            | Self::Stream(..)
            | Self::Thread(..)
            | Self::String
            | Self::Bytes
            | Self::Exception(_)
            | Self::NativeReference(_)
            | Self::SharedStruct(_) => StorageKind::Reference,
            Self::Struct(..) => StorageKind::Record,
            Self::Standard(ty) => {
                if ty.fields().is_empty() {
                    StorageKind::Reference
                } else {
                    StorageKind::Record
                }
            }
            Self::Optional(_) => StorageKind::Optional,
            _ => StorageKind::Immediate,
        }
    }
}

impl std::fmt::Display for Type {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Int => f.write_str("int"),
            Self::Float => f.write_str("float"),
            Self::Standard(ty) => write!(f, "{}.{}", ty.module().name(), ty.name()),
            Self::Thread(kind, inner) => write!(f, "thread.{}[{inner}]", kind.name()),
            Self::Bool => f.write_str("bool"),
            Self::Void => f.write_str("void"),
            Self::Null => f.write_str("null"),
            Self::Exception(kind) => f.write_str(kind.name()),
            Self::Optional(ty) => write!(f, "{ty}?"),
            Self::SharedStruct(ty) => write!(f, "&{ty}"),
            Self::Struct(id) | Self::Enum(id) | Self::NativeReference(id) => {
                f.write_str(&id.name)?;
                fmt_arguments(f, &id.arguments)
            }
            Self::Param(index) => write!(f, "T{index}"),
            Self::Named {
                module,
                name,
                arguments,
            } => {
                if let Some(module) = module {
                    write!(f, "{}.", module.text)?;
                }
                f.write_str(&name.text)?;
                fmt_arguments(f, arguments)
            }
            Self::String => f.write_str("str"),
            Self::Bytes => f.write_str("bytes"),
            Self::Byte => f.write_str("byte"),
            Self::Dict(key, value) => write!(f, "dict[{key}, {value}]"),
            Self::Set(ty) => write!(f, "set[{ty}]"),
            Self::Stream(ty) => write!(f, "stream[{ty}]"),
            Self::Array(element, rank) => write!(f, "{element}[{}]", ",".repeat(rank - 1)),
            Self::Function(params, result) => {
                f.write_str("func(")?;
                for (index, ty) in params.iter().enumerate() {
                    if index != 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{ty}")?;
                }
                f.write_str(")")?;
                if let Some(result) = result {
                    write!(f, " -> {result}")?;
                }
                Ok(())
            }
        }
    }
}

fn fmt_arguments(f: &mut std::fmt::Formatter<'_>, arguments: &[Type]) -> std::fmt::Result {
    if arguments.is_empty() {
        return Ok(());
    }
    f.write_str("[")?;
    for (index, ty) in arguments.iter().enumerate() {
        if index != 0 {
            f.write_str(", ")?;
        }
        write!(f, "{ty}")?;
    }
    f.write_str("]")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name {
    pub span: Span,
    pub text: String,
}

/// An interface reference in an implements list or a type parameter bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractRef {
    pub name: Name,
    pub arguments: Vec<Type>,
}

impl std::ops::Deref for ContractRef {
    type Target = Name;

    fn deref(&self) -> &Name {
        &self.name
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub span: Span,
    pub kind: ExprKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallArguments {
    pub values: Vec<Expr>,
    /// Position and source spelling of explicit names only; empty for positional calls.
    pub names: Vec<ArgumentName>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgumentName {
    pub index: usize,
    pub name: Name,
    pub equal: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Int(i64),
    Float(u64),
    Bool(bool),
    Null,
    String(String),
    Interpolated(Vec<InterpolationPart>),
    Bytes(Vec<u8>),
    Array(Vec<Expr>),
    Braces(Vec<(Expr, Option<Expr>)>),
    Index {
        target: Box<Expr>,
        indices: Vec<Expr>,
        type_args: Option<Vec<Type>>,
    },
    Name(Name),
    Member {
        target: Box<Expr>,
        name: Name,
    },
    Call {
        target: Box<Expr>,
        args: CallArguments,
    },
    Unary(UnaryOp, Box<Expr>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
    /// Explicit owning-reference creation; contains a structure constructor call.
    SharedStruct(Box<Expr>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterpolationPart {
    Text(String),
    Value { expr: Expr, format: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Positive,
    BitNot,
    Negate,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    IntegerDivide,
    Remainder,
    Power,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
    Compare(Comparison),
    And,
    Or,
    Coalesce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}
