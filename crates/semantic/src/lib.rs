pub use xb_abi::numeric::{Binary as NumericBinary, NumericMode, OverflowChecks};

mod argument_names;
mod closeable;
mod collections;
mod conditional;
mod constructors;
mod contract_forward;
mod flow;
mod format;
mod generics;
mod json_codec;
mod optional;
mod overload;

pub use xb_abi::{
    ADD_OVERFLOW, EXCEPTION_SIGNAL, EXIT_SIGNAL, INTEGER_OVERFLOW, Operation, STREAM_YIELDED,
    VALUE_ERROR, ZERO_DIVISION,
};
mod methods;
mod project;
mod standard;
mod testing;
pub use testing::{Assertion, AssertionComparison};
#[cfg(test)]
mod contract_call_tests;
#[cfg(test)]
mod regression;
mod type_walk;
mod types;
mod walk;

use project::World;
pub use project::{
    Module, ModuleId, ProjectDiagnostic, TEST_FUNCTION_ENV, analyze_project,
    analyze_project_with_checks, analyze_test_project, analyze_test_project_with_checks,
    check_project,
};
use std::collections::HashMap;
pub use xb_syntax::{BinaryOp, Comparison, ExceptionKind, Span, Type, UnaryOp};
use xb_syntax::{
    CallArguments, Declaration, Diagnostic, Expr, ExprKind, Name, Program, Stmt, StmtKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

#[derive(Debug)]
pub struct HirProgram {
    pub checks: OverflowChecks,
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
    pub stream_kind: Option<i64>,
    pub module: ModuleId,
}

#[derive(Debug)]
pub struct ConstructorFrame {
    pub receiver: LocalId,
    pub fields: Vec<(LocalId, i64)>,
}

#[derive(Debug)]
pub enum HirStmt {
    Block(Vec<HirStmt>),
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

pub fn analyze(program: &Program) -> Result<HirProgram, Diagnostic> {
    analyze_project(
        &[Module {
            program,
            imports: HashMap::new(),
        }],
        &[ModuleId(0)],
    )
    .map_err(|error| error.diagnostic)
}

#[derive(Clone)]
enum BindingValue {
    Local { id: LocalId, writable: bool },
    Global(GlobalId),
    Constant(ConstantValue),
}

#[derive(Clone)]
struct Binding {
    ty: Type,
    value: BindingValue,
}

impl Binding {
    fn expression(&self) -> HirExprKind {
        match &self.value {
            BindingValue::Constant(ConstantValue::Word(value)) => HirExprKind::Int(*value),
            BindingValue::Constant(ConstantValue::Text(value)) => HirExprKind::Data(value.clone()),
            BindingValue::Local { id, .. } => HirExprKind::Local(*id),
            BindingValue::Global(id) => HirExprKind::Global(*id),
        }
    }
}

struct Analyzer<'world, 'source> {
    world: &'world World<'source>,
    module: ModuleId,
    scopes: Vec<HashMap<String, Binding>>,
    local_count: u32,
    managed_locals: Vec<LocalId>,
    known_shapes: HashMap<LocalId, Vec<Option<i64>>>,
    shape_check: std::cell::Cell<collections::ShapeCheck>,
    loop_depth: usize,
    facts: std::cell::RefCell<optional::Facts>,
    loop_exits: Vec<Vec<optional::Facts>>,
    finally_loops: Vec<usize>,
    type_arguments: HashMap<String, Type>,
    applied: &'world [Type],
    unavailable_fields: std::collections::HashSet<String>,
    result: Type,
    receiver: Option<LocalId>,
    initializing_receiver: bool,
    member_owner: Option<(usize, usize)>,
    yield_type: Option<Type>,
    stream_frame_may_cycle: std::cell::Cell<bool>,
}

impl<'world, 'source> Analyzer<'world, 'source> {
    fn new(world: &'world World<'source>, module: ModuleId, result: Type) -> Self {
        Self {
            world,
            module,
            result,
            receiver: None,
            initializing_receiver: false,
            member_owner: None,
            yield_type: None,
            stream_frame_may_cycle: Default::default(),
            scopes: vec![HashMap::new()],
            local_count: 0,
            managed_locals: Vec::new(),
            known_shapes: HashMap::new(),
            shape_check: Default::default(),
            loop_depth: 0,
            facts: Default::default(),
            loop_exits: Vec::new(),
            finally_loops: Vec::new(),
            type_arguments: HashMap::new(),
            applied: &[],
            unavailable_fields: std::collections::HashSet::new(),
        }
    }

    fn function(self, statements: Vec<HirStmt>, parameter_count: usize) -> HirFunction {
        HirFunction {
            constructor: None,
            share_signal_cleanup: false,
            statements,
            local_count: self.local_count,
            parameter_count,
            managed_parameters: self
                .managed_locals
                .into_iter()
                .take_while(|id| (id.0 as usize) < parameter_count)
                .collect(),
            returns_value: self.result != Type::Void && self.yield_type.is_none(),
            stream_kind: self.yield_type.map(|ty| {
                let flags = if self.stream_frame_may_cycle.get() {
                    0
                } else {
                    xb_abi::STREAM_LEAF_FRAME
                };
                ty.storage_kind() | flags
            }),
            module: self.module,
        }
    }

    fn statements(&mut self, body: &[Stmt]) -> Result<Vec<HirStmt>, Diagnostic> {
        let mut statements = Vec::with_capacity(body.len());
        for stmt in body {
            use collections::ShapeCheck;
            let initial = match stmt.kind {
                StmtKind::Declare(_)
                | StmtKind::Assign { .. }
                | StmtKind::Print(_)
                | StmtKind::Return(_) => ShapeCheck::Track,
                _ => {
                    self.known_shapes.clear();
                    ShapeCheck::Discard
                }
            };
            let enclosing = self.shape_check.replace(initial);
            let item = self.statement(stmt)?;
            match self.shape_check.replace(enclosing) {
                ShapeCheck::Track => {}
                ShapeCheck::OutOfBounds(span) => return Err(collections::out_of_bounds(span)),
                ShapeCheck::Discard => self.known_shapes.clear(),
            }
            if let Some(HirStmt::Store { local, value, .. }) = &item {
                if let Some(shape) = self.known_shape(value) {
                    self.known_shapes.insert(*local, shape);
                } else {
                    self.known_shapes.remove(local);
                }
            }
            statements.extend(item);
        }
        Ok(statements)
    }

    fn block(&mut self, body: &[Stmt]) -> Result<Vec<HirStmt>, Diagnostic> {
        self.scopes.push(HashMap::new());
        let result = self.statements(body);
        self.scopes.pop();
        result
    }

    fn statement(&mut self, stmt: &Stmt) -> Result<Option<HirStmt>, Diagnostic> {
        let statement = match &stmt.kind {
            StmtKind::Declare(declaration) => {
                let value = self.initializer(declaration)?;
                if declaration.constant {
                    let constant = evaluate_constant(&value)?;
                    self.declare(
                        &declaration.name,
                        Binding {
                            ty: value.ty,
                            value: BindingValue::Constant(constant),
                        },
                    )?;
                    return Ok(None);
                }
                let local = self.declare_local(&declaration.name, value.ty.clone(), true)?;
                if matches!(
                    value.kind,
                    HirExprKind::Call {
                        callee: Callee::Builtin(Operation::OptionalSome),
                        ..
                    }
                ) {
                    self.facts.get_mut().insert(local);
                }
                HirStmt::Store {
                    local,
                    value,
                    initialize: true,
                }
            }
            StmtKind::Assign {
                target,
                value,
                operator,
            } => {
                if let ExprKind::Index {
                    target, indices, ..
                } = &target.kind
                {
                    let (target, indices, ty) = self.index(target, indices)?;
                    let compound = compound_operator(*operator, &ty, stmt.span)?;
                    if target.ty == Type::Standard(xb_abi::standard::PublicType::Json) {
                        let mut args = indices;
                        let op = if args[0].ty == Type::Int {
                            Operation::JsonSetIndex
                        } else {
                            Operation::JsonSetKey
                        };
                        args.insert(0, target);
                        args.push(self.typed(value, ty)?);
                        return Ok(Some(HirStmt::Call(collections::builtin(
                            op,
                            args,
                            Type::Void,
                            stmt.span,
                        ))));
                    }
                    let value = if target.ty == Type::Bytes {
                        self.byte_value(value)?
                    } else {
                        self.typed(value, ty)?
                    };
                    return Ok(Some(HirStmt::SetIndex {
                        target,
                        indices,
                        value,
                        operator: compound,
                    }));
                }
                if let ExprKind::Member { target, name } = &target.kind {
                    let (target, field, ty) = self.writable_field(target, name)?;
                    let compound = compound_operator(*operator, &ty, stmt.span)?;
                    let value = self.typed(value, ty)?;
                    return Ok(Some(HirStmt::SetField {
                        target,
                        field,
                        value,
                        operator: compound,
                    }));
                }
                let ExprKind::Name(name) = &target.kind else {
                    return Err(Diagnostic::new(target.span, "代入先が不正です".into()));
                };
                if self.is_self_name(name) {
                    return Err(Diagnostic::new(
                        name.span,
                        "`self` 全体には代入できません。フィールドに代入してください".into(),
                    ));
                }
                let binding = self.resolve(name)?.ok_or_else(|| unknown(name))?;
                if matches!(
                    binding.value,
                    BindingValue::Constant(_)
                        | BindingValue::Local {
                            writable: false,
                            ..
                        }
                ) {
                    return Err(Diagnostic::new(
                        name.span,
                        format!("読み取り専用の名前には代入できません: {}", name.text),
                    ));
                }
                let mut value = self
                    .typed(value, binding.ty.clone())
                    .map_err(|error| error.in_context(format!("変数 `{}` への代入", name.text)))?;
                if let Some(operator) = *operator {
                    compound_operator(Some(operator), &binding.ty, stmt.span)?;
                    let lhs = HirExpr {
                        span: name.span,
                        kind: binding.expression(),
                        ty: binding.ty,
                    };
                    value = binary(operator, lhs, value, stmt.span)?;
                }
                if let BindingValue::Local { id, .. } = binding.value {
                    self.facts.get_mut().remove(&id);
                }
                match binding.value {
                    BindingValue::Local {
                        id: local,
                        writable: true,
                    } => HirStmt::Store {
                        local,
                        value,
                        initialize: false,
                    },
                    BindingValue::Global(global) => HirStmt::StoreGlobal {
                        global,
                        value,
                        initialize: false,
                    },
                    _ => unreachable!(),
                }
            }
            StmtKind::Call(expr) => {
                let value = self.expression(expr, false, None)?;
                if matches!(expr.kind, ExprKind::Member { .. })
                    && !matches!(
                        value.kind,
                        HirExprKind::Call {
                            callee: Callee::Method(_),
                            ..
                        }
                    )
                {
                    return Err(Diagnostic::new(
                        expr.span,
                        "代入または呼び出し文が必要です".into(),
                    ));
                }
                HirStmt::Call(value)
            }
            StmtKind::Throw(expr) => {
                let value = self.expression(expr, false, None)?;
                if !matches!(value.ty, Type::Exception(_)) {
                    return Err(Diagnostic::new(
                        expr.span,
                        "`throw` には例外値が必要です".into(),
                    ));
                }
                HirStmt::Throw(value)
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                self.invalidate_writes(body);
                for catch in catches {
                    self.invalidate_writes(&catch.body);
                }
                if let Some(finally) = finally {
                    self.invalidate_writes(finally);
                }
                let facts = self.facts.borrow().clone();
                let body = self.block(body)?;
                let mut seen = Vec::new();
                let mut hir_catches = Vec::new();
                for catch in catches {
                    let kind = match catch.ty.as_ref() {
                        None => ExceptionKind::Error,
                        Some(Type::Exception(kind)) => *kind,
                        _ => {
                            return Err(Diagnostic::new(
                                catch.name.span,
                                "`catch` には標準例外型が必要です".into(),
                            ));
                        }
                    };
                    if seen.contains(&kind) || seen.contains(&ExceptionKind::Error) {
                        return Err(Diagnostic::new(
                            catch.name.span,
                            "重複する catch、またはすべてを捕捉する catch の後に節があります"
                                .into(),
                        ));
                    }
                    seen.push(kind);
                    self.facts.replace(facts.clone());
                    self.scopes.push(HashMap::new());
                    let local = self.declare_local(&catch.name, Type::Exception(kind), true)?;
                    let body = self.statements(&catch.body)?;
                    self.scopes.pop();
                    hir_catches.push(HirCatch { kind, local, body });
                }
                self.facts.replace(facts.clone());
                let finally = if let Some(body) = finally {
                    self.finally_loops.push(self.loop_depth);
                    let body = self.block(body)?;
                    self.finally_loops.pop();
                    Some(body)
                } else {
                    None
                };
                self.facts.replace(facts);
                HirStmt::Try {
                    body,
                    catches: hir_catches,
                    finally,
                }
            }
            StmtKind::With {
                name,
                resource,
                body,
            } => self.with_resource(name, resource, body)?,
            StmtKind::Yield(value) => {
                if !self.finally_loops.is_empty() {
                    return Err(Diagnostic::new(
                        stmt.span,
                        "`finally` の中で `yield` は使えません".into(),
                    ));
                }
                let ty = self.yield_type.clone().expect("function contains yield");
                HirStmt::Yield(self.typed(value, ty)?)
            }
            StmtKind::Return(value) => {
                if self.initializing_receiver && value.is_some() {
                    return Err(Diagnostic::new(
                        stmt.span,
                        "コンストラクターの `return` には値を指定できません".into(),
                    ));
                }
                if !self.finally_loops.is_empty() {
                    return Err(Diagnostic::new(
                        stmt.span,
                        "`finally` の中で `return` は使えません".into(),
                    ));
                }
                if self.yield_type.is_some() {
                    if value.is_some() {
                        return Err(Diagnostic::new(
                            stmt.span,
                            "`yield` を含む関数では値を付けて `return` できません".into(),
                        ));
                    }
                    return Ok(Some(HirStmt::Return(None)));
                }
                let value = match (value, &self.result) {
                    (None, Type::Void) => None,
                    (Some(value), ty) if *ty != Type::Void => Some(
                        self.typed(value, ty.clone())
                            .map_err(|error| error.in_context("戻り値"))?,
                    ),
                    _ => {
                        return Err(Diagnostic::new(
                            stmt.span,
                            "`return` の値が関数の戻り値宣言と一致しません".into(),
                        ));
                    }
                };
                HirStmt::Return(value)
            }
            StmtKind::Print(args) => {
                argument_names::check(args, &[], Some("value"))?;
                self.print(&args.values, stmt.span)?
            }
            StmtKind::If {
                branches,
                else_body,
            } => self.if_statement(branches, else_body)?,
            StmtKind::While { condition, body } => {
                self.invalidate_writes(body);
                let test = self.typed(condition, Type::Bool)?;
                let (yes, no) = self.condition_facts(condition)?;
                self.facts.replace(yes);
                self.loop_exits.push(Vec::new());
                self.loop_depth += 1;
                let body = self.block(body)?;
                self.loop_depth -= 1;
                let mut exits = self.loop_exits.pop().unwrap();
                if !matches!(test.kind, HirExprKind::Bool(true)) {
                    exits.push(no);
                }
                let facts = exits
                    .into_iter()
                    .reduce(|a, b| optional::intersect(a, &b))
                    .unwrap_or_default();
                self.facts.replace(facts);
                HirStmt::While {
                    condition: test,
                    body,
                }
            }
            StmtKind::For {
                name,
                start,
                end,
                step,
                body,
            } => {
                let start = self.typed(start, Type::Int)?;
                let end = self.typed(end, Type::Int)?;
                let step = step
                    .as_ref()
                    .map(|step| self.typed(step, Type::Int))
                    .transpose()?
                    .unwrap_or(HirExpr {
                        span: stmt.span,
                        ty: Type::Int,
                        kind: HirExprKind::Int(1),
                    });
                self.scopes.push(HashMap::new());
                let local = self.declare_local(name, Type::Int, false)?;
                self.invalidate_writes(body);
                let facts = self.facts.borrow().clone();
                self.loop_exits.push(Vec::new());
                self.loop_depth += 1;
                let body = self.statements(body)?;
                self.loop_depth -= 1;
                self.loop_exits.pop();
                self.facts.replace(facts);
                self.scopes.pop();
                HirStmt::For {
                    local,
                    start,
                    end,
                    step,
                    body,
                }
            }
            StmtKind::ForIn {
                name,
                iterable,
                body,
            } => {
                let iterable = self.expression(iterable, false, None)?;
                let element_type = match &iterable.ty {
                    Type::Array(element, _) | Type::Set(element) | Type::Stream(element) => {
                        element.as_ref().clone()
                    }
                    Type::Bytes => Type::Byte,
                    _ => {
                        return Err(Diagnostic::new(
                            iterable.span,
                            "反復可能な値が必要です".into(),
                        ));
                    }
                };
                self.scopes.push(HashMap::new());
                let local = self.declare_local(name, element_type.clone(), false)?;
                self.invalidate_writes(body);
                let facts = self.facts.borrow().clone();
                self.loop_exits.push(Vec::new());
                self.loop_depth += 1;
                let body = self.statements(body)?;
                self.loop_depth -= 1;
                self.loop_exits.pop();
                self.facts.replace(facts);
                self.scopes.pop();
                if matches!(iterable.ty, Type::Stream(_)) {
                    self.stream_loop(local, element_type, iterable, body)?
                } else {
                    HirStmt::ForIn {
                        local,
                        element_type,
                        iterable,
                        body,
                    }
                }
            }
            StmtKind::Break | StmtKind::Continue => {
                let is_break = matches!(stmt.kind, StmtKind::Break);
                let keyword = if is_break { "break" } else { "continue" };
                if self.loop_depth == 0 {
                    return Err(Diagnostic::new(
                        stmt.span,
                        format!("`{keyword}` はループ内でのみ使えます"),
                    ));
                }
                if self
                    .finally_loops
                    .last()
                    .is_some_and(|&depth| self.loop_depth <= depth)
                {
                    return Err(Diagnostic::new(
                        stmt.span,
                        format!("`finally` の外へ `{keyword}` できません"),
                    ));
                }
                if is_break {
                    self.loop_exits
                        .last_mut()
                        .unwrap()
                        .push(self.facts.borrow().clone());
                    HirStmt::Break
                } else {
                    HirStmt::Continue
                }
            }
            StmtKind::Switch {
                target,
                cases,
                fallback,
            } => {
                let target = self.expression(target, false, None)?;
                if !matches!(
                    target.ty,
                    Type::Int
                        | Type::Byte
                        | Type::Enum(_)
                        | Type::String
                        | Type::Bool
                        | Type::Float
                ) {
                    return Err(Diagnostic::new(
                        target.span,
                        "`switch` に対応する型が必要です".into(),
                    ));
                }
                for case in cases {
                    self.invalidate_writes(&case.body);
                }
                self.invalidate_writes(fallback);
                let facts = self.facts.borrow().clone();
                let mut resolved = Vec::with_capacity(cases.len());
                for case in cases {
                    let mut candidates = Vec::with_capacity(case.candidates.len());
                    for candidate in &case.candidates {
                        let expr = self.expression(candidate, true, None)?;
                        let mut expr = expr;
                        promote(&mut expr, &target.ty);
                        require_type(&expr, &target.ty)?;
                        candidates.push(evaluate_constant(&expr)?);
                    }
                    resolved.push(HirCase {
                        candidates,
                        body: self.block(&case.body)?,
                    });
                    self.facts.replace(facts.clone());
                }
                let fallback = self.block(fallback)?;
                self.facts.replace(facts);
                HirStmt::Switch {
                    target,
                    cases: resolved,
                    fallback,
                }
            }
        };
        Ok(Some(statement))
    }

    fn stream_loop(
        &mut self,
        local: LocalId,
        element_type: Type,
        iterable: HirExpr,
        body: Vec<HirStmt>,
    ) -> Result<HirStmt, Diagnostic> {
        let span = iterable.span;
        let stream = self.allocate_local(&iterable.ty, span)?;
        let stream_ref = || HirExpr {
            span,
            ty: iterable.ty.clone(),
            kind: HirExprKind::Local(stream),
        };
        let begin =
            collections::builtin(Operation::StreamBegin, vec![stream_ref()], Type::Void, span);
        let close =
            collections::builtin(Operation::StreamClose, vec![stream_ref()], Type::Void, span);
        let iterate = HirStmt::ForIn {
            local,
            element_type,
            iterable: stream_ref(),
            body,
        };
        Ok(HirStmt::Block(vec![
            HirStmt::Store {
                local: stream,
                value: iterable,
                initialize: true,
            },
            HirStmt::Call(begin),
            HirStmt::Try {
                body: vec![iterate],
                catches: Vec::new(),
                finally: Some(vec![HirStmt::Call(close)]),
            },
        ]))
    }

    fn with_resource(
        &mut self,
        name: &Name,
        resource: &Expr,
        body: &[Stmt],
    ) -> Result<HirStmt, Diagnostic> {
        use xb_abi::standard::PublicType::{File, TcpListener, TcpStream, UdpSocket};

        let value = self.expression(resource, false, None)?;
        let close = match value.ty {
            Type::Standard(File) => Operation::FilesClose,
            Type::Standard(TcpStream | TcpListener) => Operation::TcpClose,
            Type::Standard(UdpSocket) => Operation::UdpClose,
            _ => {
                return Err(Diagnostic::new(
                    resource.span,
                    format!(
                        "`with` にはファイルまたはソケットのハンドルが必要です。式の型は `{}` です",
                        value.ty
                    ),
                ));
            }
        };
        self.scopes.push(HashMap::new());
        let local = self.declare_local(name, value.ty.clone(), false)?;
        let body = self.statements(body)?;
        self.scopes.pop();

        let cleanup = collections::builtin(
            close,
            vec![HirExpr {
                span: name.span,
                ty: value.ty.clone(),
                kind: HirExprKind::Local(local),
            }],
            Type::Void,
            name.span,
        );
        // Acquire before installing the finally handler, and keep the local alive through cleanup.
        Ok(HirStmt::Block(vec![
            HirStmt::Store {
                local,
                value,
                initialize: true,
            },
            HirStmt::Try {
                body,
                catches: Vec::new(),
                finally: Some(vec![HirStmt::Call(cleanup)]),
            },
        ]))
    }

    fn declare(&mut self, name: &Name, binding: Binding) -> Result<(), Diagnostic> {
        if self.is_self_name(name) {
            return Err(Diagnostic::new(
                name.span,
                "メソッド内で `self` を再宣言できません".into(),
            ));
        }
        match self.scopes.last_mut().unwrap().entry(name.text.clone()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(binding);
                Ok(())
            }
            std::collections::hash_map::Entry::Occupied(_) => Err(Diagnostic::new(
                name.span,
                format!("名前が重複しています: {}", name.text),
            )),
        }
    }

    fn declare_local(
        &mut self,
        name: &Name,
        ty: Type,
        writable: bool,
    ) -> Result<LocalId, Diagnostic> {
        let id = self.allocate_local(&ty, name.span)?;
        self.declare(
            name,
            Binding {
                ty,
                value: BindingValue::Local { id, writable },
            },
        )?;
        Ok(id)
    }

    fn allocate_local(&mut self, ty: &Type, span: Span) -> Result<LocalId, Diagnostic> {
        self.note_stream_type(ty);
        let id = LocalId(self.local_count);
        self.local_count = self
            .local_count
            .checked_add(1)
            .ok_or_else(|| Diagnostic::new(span, "変数が多すぎます".into()))?;
        if ty.is_managed() {
            self.managed_locals.push(id);
        }
        Ok(id)
    }

    fn resolve(&self, name: &Name) -> Result<Option<Binding>, Diagnostic> {
        if self.unavailable_fields.contains(&name.text) {
            if name.text == "self" {
                return Err(Diagnostic::new(
                    name.span,
                    "初期化前の `self` は既定値に使えません".into(),
                ));
            }
            return Err(Diagnostic::new(
                name.span,
                format!(
                    "初期化式から自身や後続のフィールド、初期化前のフィールドは参照できません: {}",
                    name.text
                ),
            ));
        }
        if let Some(binding) = self
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(&name.text))
        {
            return Ok(Some(binding.clone()));
        }
        self.world.binding(self.module, name)
    }

    fn initializer(&self, declaration: &Declaration) -> Result<HirExpr, Diagnostic> {
        let expected = declaration.annotation.as_ref();
        if let Some(ty) = expected {
            generics::validate(ty, declaration.name.span)?;
        }
        let mut value = self.expression(&declaration.value, declaration.constant, expected)?;
        if let Some(ty) = expected {
            promote(&mut value, ty);
            require_type(&value, ty).map_err(|error| {
                error.in_context(format!(
                    "{} `{}` の初期値",
                    if declaration.constant {
                        "定数"
                    } else {
                        "変数"
                    },
                    declaration.name.text
                ))
            })?;
        }
        if declaration.constant
            && !matches!(
                value.ty,
                Type::Int | Type::Float | Type::Bool | Type::Byte | Type::String | Type::Enum(_)
            )
        {
            return Err(Diagnostic::new(
                value.span,
                "定数には数値・真偽値・文字列・列挙型の式が必要です".into(),
            ));
        }
        if value.ty == Type::Null {
            return Err(Diagnostic::new(
                value.span,
                "`null` の型を推論できません。Optional 型を指定してください".into(),
            ));
        }
        if value.ty == Type::Void {
            return Err(Diagnostic::new(value.span, "初期化には値が必要です".into()));
        }
        Ok(value)
    }

    fn typed(&self, expr: &Expr, ty: Type) -> Result<HirExpr, Diagnostic> {
        let mut value = self.expression(expr, false, Some(&ty))?;
        promote(&mut value, &ty);
        require_type(&value, &ty)?;
        Ok(value)
    }

    fn note_stream_type(&self, ty: &Type) {
        if self.yield_type.is_some()
            && !self.stream_frame_may_cycle.get()
            && !self.world.is_gc_leaf(ty)
        {
            self.stream_frame_may_cycle.set(true);
        }
    }

    fn expression(
        &self,
        expr: &Expr,
        constant: bool,
        expected: Option<&Type>,
    ) -> Result<HirExpr, Diagnostic> {
        let result = self.expression_inner(expr, constant, expected)?;
        // MIR can keep an iterable or another temporary in the frame across
        // a yield. Its type matters even if no source local names it.
        self.note_stream_type(&result.ty);
        Ok(result)
    }

    fn expression_inner(
        &self,
        expr: &Expr,
        constant: bool,
        expected: Option<&Type>,
    ) -> Result<HirExpr, Diagnostic> {
        let (kind, ty) = match &expr.kind {
            ExprKind::Float(value) => (HirExprKind::Int(*value as i64), Type::Float),
            ExprKind::Int(value) => (HirExprKind::Int(*value), Type::Int),
            ExprKind::Bool(value) => (HirExprKind::Bool(*value), Type::Bool),
            ExprKind::Null => (HirExprKind::Int(0), Type::Null),
            ExprKind::String(value) => {
                return Ok(collections::literal(
                    value.as_bytes(),
                    Type::String,
                    expr.span,
                ));
            }
            ExprKind::Interpolated(parts) => {
                if constant {
                    return Err(non_constant(expr.span));
                }
                return self.interpolation(parts, expr.span);
            }
            ExprKind::Bytes(value) => {
                if constant {
                    return Err(non_constant(expr.span));
                }
                return Ok(collections::literal(value, Type::Bytes, expr.span));
            }
            ExprKind::Braces(elements) => {
                if constant {
                    return Err(non_constant(expr.span));
                }
                return self.braces(elements, expected, expr.span);
            }
            ExprKind::Array(elements) => {
                if constant {
                    return Err(non_constant(expr.span));
                }
                return self.array_literal(elements, expected, expr.span);
            }
            ExprKind::Index {
                target, indices, ..
            } => {
                if constant {
                    return Err(non_constant(expr.span));
                }
                let (target, mut indices, ty) = self.index(target, indices)?;
                let op = if target.ty == Type::Standard(xb_abi::standard::PublicType::Json) {
                    if indices[0].ty == Type::Int {
                        Operation::JsonGetIndex
                    } else {
                        Operation::JsonGetKey
                    }
                } else {
                    Operation::Get
                };
                indices.insert(0, target);
                return Ok(collections::builtin(op, indices, ty, expr.span));
            }
            ExprKind::Name(name) => {
                if self.is_self_name(name) {
                    let message = if self.initializing_receiver {
                        "初期化中の `self` 自体は持ち出せません。フィールドの読み書きにだけ使えます"
                    } else {
                        "受け手 `self` 自体は持ち出せません。フィールドの参照かメソッドの呼び出しに使ってください"
                    };
                    return Err(Diagnostic::new(name.span, message.into()));
                }
                if constant
                    && (self.world.is_global(self.module, name)
                        && !self
                            .scopes
                            .iter()
                            .any(|scope| scope.contains_key(&name.text)))
                {
                    return Err(non_constant(name.span));
                }
                if let Some(binding) = self.resolve(name)? {
                    if constant && !matches!(binding.value, BindingValue::Constant(_)) {
                        return Err(non_constant(name.span));
                    }
                    return Ok(self.resolved_value(binding, expr.span, expected));
                } else {
                    self.function_value(None, name, expected, constant)?
                }
            }
            ExprKind::Member { target, name } => {
                let enum_type = if let ExprKind::Name(qualifier) = &target.kind
                    && self.resolve(qualifier)?.is_none()
                {
                    if let Some(module) = self.world.standard_module(self.module, qualifier)
                        && let Some((ty, value)) = module.constant(&name.text)
                    {
                        return Ok(HirExpr {
                            span: expr.span,
                            ty: standard::language_type(ty),
                            kind: HirExprKind::Int(value),
                        });
                    }
                    if self.world.is_import(self.module, qualifier) {
                        let (kind, ty) =
                            self.function_value(Some(qualifier), name, expected, constant)?;
                        return Ok(HirExpr {
                            span: expr.span,
                            ty,
                            kind,
                        });
                    }
                    self.world.type_named(self.module, None, qualifier)
                } else if let ExprKind::Member {
                    target: base,
                    name: ty,
                } = &target.kind
                    && let ExprKind::Name(module) = &base.kind
                    && self.world.is_import(self.module, module)
                    && self.resolve(module)?.is_none()
                {
                    Some(
                        self.world
                            .type_named(self.module, Some(module), ty)
                            .ok_or_else(|| unknown(ty))?,
                    )
                } else {
                    None
                };
                if let Some(Type::Enum(id)) = enum_type {
                    let value = self.world.enum_value(self.module, &id, name)?;
                    return Ok(HirExpr {
                        span: expr.span,
                        ty: Type::Enum(id),
                        kind: HirExprKind::Int(value),
                    });
                }
                if constant {
                    return Err(non_constant(expr.span));
                }
                let receiver = self.receiver_value(target)?;
                if let Some(contract) = self.receiver_contract(&receiver.ty, name)? {
                    let message = if self.world.contract_methods(contract.decl, name).is_some() {
                        format!(
                            "契約のメソッド `{}` は関数値にできません。括弧を付けて呼び出してください",
                            name.text
                        )
                    } else {
                        format!(
                            "インターフェースはメンバー `{}` を宣言していません",
                            name.text
                        )
                    };
                    return Err(Diagnostic::new(name.span, message));
                }
                if let Type::Struct(id) = &receiver.ty
                    && let Some(method) = self.lookup_methods(id, name)?
                {
                    if !method.clone().next().unwrap().ast.property {
                        return Err(Diagnostic::new(
                            name.span,
                            format!(
                                "メソッド `{}` は関数値にできません。括弧を付けて呼び出してください",
                                name.text
                            ),
                        ));
                    }
                    self.shape_check.set(collections::ShapeCheck::Discard);
                    return self.method_call(
                        target,
                        receiver,
                        name,
                        method,
                        None,
                        &CallArguments::default(),
                        expr.span,
                    );
                }
                let (field, ty) = self.field_type(&receiver, name, false)?;
                return Ok(collections::builtin(
                    Operation::GetField,
                    vec![receiver, collections::integer(field as i64, name.span)],
                    ty,
                    expr.span,
                ));
            }
            ExprKind::Call { target, args } => {
                if constant {
                    return Err(non_constant(expr.span));
                }
                self.shape_check.set(collections::ShapeCheck::Discard);
                return self.call(target, args, expr.span, expected);
            }
            ExprKind::Unary(op, operand) => {
                let mut operand = self.expression(operand, constant, None)?;
                let ty = fixed_unary_result(*op).unwrap_or_else(|| {
                    if operand.ty == Type::Float {
                        Type::Float
                    } else {
                        Type::Int
                    }
                });
                promote(&mut operand, &ty);
                require_type(&operand, &ty)?;
                if *op == UnaryOp::Positive {
                    return Ok(operand);
                }
                if ty == Type::Float {
                    return Ok(collections::builtin(
                        Operation::FloatNegate,
                        vec![operand],
                        ty,
                        expr.span,
                    ));
                }
                (HirExprKind::Unary(*op, Box::new(operand)), ty)
            }
            ExprKind::Binary(op, lhs, rhs) => {
                return self.binary_expr(*op, lhs, rhs, expr.span, constant);
            }
        };
        Ok(HirExpr {
            span: expr.span,
            ty,
            kind,
        })
    }

    fn is_generic_target(&self, target: &Expr) -> Result<bool, Diagnostic> {
        let (qualifier, name) = match &target.kind {
            ExprKind::Name(name) if self.resolve(name)?.is_none() => (None, name),
            ExprKind::Member { target, name } => match &target.kind {
                ExprKind::Name(module)
                    if self.resolve(module)?.is_none()
                        && self.world.is_import(self.module, module) =>
                {
                    (Some(module), name)
                }
                _ => return Ok(false),
            },
            _ => return Ok(false),
        };
        if qualifier.is_some_and(|module| {
            self.world.standard_module(self.module, module) == Some(xb_abi::standard::Module::Json)
        }) && matches!(name.text.as_str(), "decode" | "encode")
        {
            return Ok(true);
        }
        if qualifier.is_some_and(|module| {
            self.world.standard_module(self.module, module) == Some(xb_abi::standard::Module::Test)
        }) {
            return Ok(matches!(
                name.text.as_str(),
                "assert" | "assert_equal" | "assert_throws"
            ));
        }
        Ok(self
            .world
            .type_named(self.module, qualifier, name)
            .is_some_and(|ty| matches!(ty, Type::Struct(id) if self.world.struct_arity(&id) != 0))
            || self
                .world
                .candidates(self.module, qualifier, name)
                .ok()
                .is_some_and(|mut group| {
                    group.any(|function| !function.ast.type_params.is_empty())
                }))
    }

    fn function_value(
        &self,
        qualifier: Option<&Name>,
        name: &Name,
        expected: Option<&Type>,
        constant: bool,
    ) -> Result<(HirExprKind, Type), Diagnostic> {
        let functions: Vec<_> = self
            .world
            .candidates(self.module, qualifier, name)?
            .collect();
        if constant {
            return Err(non_constant(name.span));
        }
        let mut matching = functions.iter().copied().filter(|function| {
            function.ast.type_params.is_empty() && expected.is_none_or(|ty| function.ty() == *ty)
        });
        let function = matching.next().ok_or_else(|| {
            let mut error = Diagnostic::new(
                name.span,
                format!("指定された型に一致する関数がありません: {}", name.text),
            );
            if let Some(expected) = expected {
                let actual = functions
                    .iter()
                    .map(|function| format!("`{}`", function.ty()))
                    .collect::<Vec<_>>()
                    .join("、");
                error.message.push_str(&format!(
                    "。必要な型は `{expected}`、定義されている型は {actual} です"
                ));
            }
            error.with_hint(
                "関数の引数型と戻り値型を確認してください。関数値には一致する関数型が必要です",
            )
        })?;
        if matching.next().is_some() {
            return Err(ambiguous(name.span));
        }
        Ok((HirExprKind::Function(function.id), function.ty()))
    }

    fn call(
        &self,
        target: &Expr,
        actual: &CallArguments,
        span: Span,
        expected: Option<&Type>,
    ) -> Result<HirExpr, Diagnostic> {
        let args = actual.values.as_slice();
        let (base, explicit) = match &target.kind {
            ExprKind::Index {
                target, type_args, ..
            } if self.is_generic_target(target)? => {
                let args = type_args
                    .as_ref()
                    .ok_or_else(|| Diagnostic::new(span, "角括弧には型引数が必要です".into()))?;
                let args = args
                    .iter()
                    .map(|ty| {
                        self.world
                            .type_argument(self.module, ty, &self.type_arguments, span)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                (target.as_ref(), Some(args))
            }
            _ => (target, None),
        };
        let named = match &base.kind {
            ExprKind::Name(name) if self.resolve(name)?.is_none() => Some((None, name)),
            ExprKind::Member { target, name } => {
                if let ExprKind::Name(module) = &target.kind
                    && self.resolve(module)?.is_none()
                    && self.world.is_import(self.module, module)
                {
                    Some((Some(module), name))
                } else {
                    None
                }
            }
            _ => None,
        };
        let (callee, args, ty) = if let Some((module, name)) = named {
            if let Some(module) = module
                && let Some(standard) = self.world.standard_module(self.module, module)
            {
                if standard == xb_abi::standard::Module::Json
                    && matches!(name.text.as_str(), "decode" | "encode")
                {
                    argument_names::check(
                        actual,
                        &[if name.text == "decode" {
                            "text"
                        } else {
                            "value"
                        }],
                        None,
                    )?;
                    return self.json_codec_call(name, args, explicit.as_deref(), span);
                }
                if standard == xb_abi::standard::Module::Test {
                    if let Some(formals) = argument_names::test(&name.text) {
                        argument_names::check(actual, formals, None)?;
                    }
                    return self.test_call(name, args, explicit.as_deref(), span);
                }
                if explicit.is_some() {
                    return Err(Diagnostic::new(
                        span,
                        "標準関数に型引数は指定できません".into(),
                    ));
                }
                return self.standard_call(standard, name, actual, span);
            }
            if module.is_none()
                && let Some(kind) = ExceptionKind::named(&name.text)
            {
                let [message] = args else {
                    return Err(Diagnostic::new(
                        span,
                        "例外の生成には文字列が1つ必要です".into(),
                    ));
                };
                argument_names::check(actual, &["message"], None)?;
                let message = self.typed(message, Type::String)?;
                return Ok(collections::builtin(
                    Operation::ExceptionNew,
                    vec![collections::integer(kind as i64, span), message],
                    Type::Exception(kind),
                    span,
                ));
            }
            if self.world.contract_named(self.module, module, name) {
                return Err(Diagnostic::new(
                    name.span,
                    format!(
                        "インターフェース `{}` は値として生成できません。実装する構造体を指定してください",
                        name.text
                    ),
                ));
            }
            if let Some(Type::Struct(id)) = self.world.type_named(self.module, module, name) {
                let id = self.world.bind_struct_arguments(id, name, explicit)?;
                if let Some(ctor) = self.world.explicit_constructor(&id) {
                    let params = &ctor.ast.params;
                    argument_names::check_positions(
                        actual,
                        argument_names::Position::Argument,
                        params.len(),
                        |i| params.get(i).map(|p| p.name.text.as_str()),
                    )?;
                    let required = params.iter().take_while(|p| p.default.is_none()).count();
                    if !(required..=params.len()).contains(&args.len()) {
                        return Err(argument_count(
                            span,
                            &name.text,
                            args.len(),
                            [(required, params.len())],
                        ));
                    }
                    let arguments = self
                        .check_arguments(
                            args,
                            params
                                .iter()
                                .map(|p| generics::substitute(&p.ty, &id.arguments)),
                        )?
                        .values;
                    return Ok(project::direct_call(
                        self.world.member_call_id(ctor, &id, args.len(), span)?,
                        arguments,
                        Type::Struct(id),
                        span,
                    ));
                }
                let declarations = self.world.field_declarations(&id);
                let fields: Vec<_> = declarations
                    .iter()
                    .filter(|p| !p.private)
                    .map(|p| (&p.name, generics::substitute(&p.ty, &id.arguments)))
                    .collect();
                let name_check = argument_names::check_positions(
                    actual,
                    argument_names::Position::Field,
                    fields.len(),
                    |i| fields.get(i).map(|(n, _)| n.text.as_str()),
                );
                // Only error reporting needs to look up names outside the public positions.
                if name_check.is_err() {
                    let private: std::collections::HashSet<_> = declarations
                        .iter()
                        .filter(|p| p.private)
                        .map(|p| p.name.text.as_str())
                        .collect();
                    if let Some(named) = actual
                        .names
                        .iter()
                        .find(|n| private.contains(n.name.text.as_str()))
                    {
                        return Err(Diagnostic::new(
                            named.name.span,
                            format!(
                                "非公開フィールド `{}` は直接生成の引数に指定できません",
                                named.name.text
                            ),
                        ));
                    }
                }
                if let Some(field) = declarations
                    .iter()
                    .find(|p| p.private && p.default.is_none())
                {
                    return Err(Diagnostic::new(
                        span,
                        format!(
                            "非公開フィールド `{}` に既定値がないため、`{}` を直接生成できません",
                            field.name.text, id.name
                        ),
                    ));
                }
                name_check?;
                if let Some(constructor) = self.world.constructor(&id) {
                    if !(constructor.required..=fields.len()).contains(&args.len()) {
                        return Err(argument_count(
                            span,
                            &name.text,
                            args.len(),
                            [(constructor.required, fields.len())],
                        ));
                    }
                    let arguments = self
                        .check_arguments(args, fields.iter().map(|(_, ty)| ty.clone()))?
                        .values;
                    let function = self
                        .world
                        .member_call_id(constructor, &id, args.len(), span)?;
                    return Ok(HirExpr {
                        span,
                        ty: Type::Struct(id),
                        kind: HirExprKind::Call {
                            callee: Callee::Direct(function),
                            args: arguments,
                        },
                    });
                }
                if fields.len() != args.len() {
                    return Err(argument_count(
                        span,
                        &name.text,
                        args.len(),
                        [(fields.len(), fields.len())],
                    ));
                }
                let mut resolved = Vec::with_capacity(fields.len() * 2);
                for ((_, ty), expr) in fields.iter().zip(args) {
                    generics::validate(ty, expr.span)?;
                    resolved.push(collections::integer(
                        self.world.collection_storage_kind(ty),
                        expr.span,
                    ));
                    resolved.push(self.typed(expr, ty.clone())?);
                }
                return Ok(collections::builtin(
                    Operation::StructLiteral,
                    resolved,
                    Type::Struct(id.clone()),
                    span,
                ));
            }
            if module.is_none() && !self.world.has_function(self.module, name) {
                if !actual.names.is_empty()
                    && let Some((formals, rest)) = argument_names::builtin(&name.text)
                {
                    argument_names::check(actual, formals, rest)?;
                }
                if name.text == "format" {
                    return self.format_call(args, span);
                }
                if let Some(builtin) = self.standard_builtin(name, args, span)? {
                    return Ok(builtin);
                }
                if let Some(builtin) = self.collection_builtin(name, actual, span, expected)? {
                    return Ok(builtin);
                }
            }
            let mut functions: Vec<_> = self.world.candidates(self.module, module, name)?.collect();
            let has_bounded_overload = functions.len() > 1
                && !self.type_arguments.is_empty()
                && functions
                    .iter()
                    .any(|f| f.ast.constraints.iter().any(Option::is_some));
            let site = (self.module.0, span.start);
            if has_bounded_overload
                && let Some(chosen) = self.world.checked_overloads.borrow().get(&site)
            {
                functions.retain(|f| f.source_key() == *chosen);
            }
            let mut candidates = functions.iter().copied().filter(|function| {
                (function.required..=function.ast.params.len()).contains(&args.len())
            });
            let Some(first) = candidates.next() else {
                return Err(argument_count(
                    span,
                    &name.text,
                    args.len(),
                    functions.iter().map(|f| (f.required, f.ast.params.len())),
                ));
            };
            // Never use a supplied name to select a candidate. When arity alone
            // identifies a declaration, its names are known even if types fail.
            let check_names = |function: &project::DeclaredFunction<'_>| {
                let params = &function.ast.params;
                argument_names::check_positions(
                    actual,
                    argument_names::Position::Argument,
                    params.len(),
                    |i| params.get(i).map(|p| p.name.text.as_str()),
                )
            };
            if !actual.names.is_empty() {
                let mut possible = std::iter::once(first)
                    .chain(candidates.clone())
                    .filter(|f| {
                        explicit
                            .as_ref()
                            .is_none_or(|types| types.len() == f.ast.type_params.len())
                    });
                if let Some(only) = possible.next()
                    && possible.next().is_none()
                {
                    check_names(only)?;
                }
            }
            let resolved = overload::resolve(
                std::iter::once(first).chain(candidates),
                |function| {
                    let inferred = if let Some(types) = &explicit {
                        types.clone()
                    } else if function.ast.type_params.is_empty() {
                        Vec::new()
                    } else {
                        let mut slots = vec![None; function.ast.type_params.len()];
                        for (parameter, arg) in function.ast.params.iter().zip(args) {
                            let value = self.expression(arg, false, None)?;
                            if !generics::fill(&parameter.ty, &value.ty, &mut slots) {
                                return Err(Diagnostic::new(
                                    arg.span,
                                    "型引数の推論が一致しません".into(),
                                ));
                            }
                        }
                        generics::complete_call_contract_inference(
                            self, function, &mut slots, span,
                        )?;
                        slots
                            .into_iter()
                            .collect::<Option<Vec<_>>>()
                            .ok_or_else(|| Diagnostic::new(span, "型引数を推論できません".into()))?
                    };
                    if inferred.len() != function.ast.type_params.len() {
                        return Err(Diagnostic::new(span, "型引数の個数が不正です".into()));
                    }
                    if !inferred.is_empty() {
                        if !self.type_arguments.is_empty()
                            && self.world.forbidden_forwards.borrow().contains(&(
                                self.module.0,
                                span.start,
                                function.ast.name.span.start,
                            ))
                        {
                            return Err(Diagnostic::new(
                                span,
                                format!(
                                    "関数 `{}` が要求するインターフェースは呼び出し元の型パラメータで保証されていません",
                                    name.text
                                ),
                            ));
                        }
                        self.world.check_function_args(function, &inferred, span)?;
                    }
                    let parameters = function
                        .ast
                        .params
                        .iter()
                        .map(|parameter| generics::substitute(&parameter.ty, &inferred));
                    let arguments = self
                        .check_arguments(args, parameters)
                        .map_err(|error| error.in_context(format!("関数 `{}`", name.text)))?;
                    Ok(overload::Match {
                        candidate: (function, inferred),
                        arguments,
                        arity: function.ast.params.len(),
                    })
                },
                || {
                    Diagnostic::new(span, format!("関数 `{}` の引数の型に一致する定義がありません", name.text))
                    .with_hint("同じ名前の関数の引数型を確認してください。戻り値の型では呼び出し先を区別できません")
                },
                target.span,
            )?;
            let (function, inferred) = resolved.candidate;
            check_names(function)?;
            // A concrete type may implement more contracts than the template
            // promises. Keep its checked declaration; re-type the arguments.
            if has_bounded_overload
                && self
                    .world
                    .abstract_bounds
                    .borrow()
                    .as_deref()
                    .is_some_and(|bounds| bounds.iter().any(Option::is_some))
            {
                self.world
                    .checked_overloads
                    .borrow_mut()
                    .insert(site, function.source_key());
            }
            let arguments = resolved.arguments.values;
            let result = generics::substitute(&function.result(), &inferred);
            generics::validate(&result, span)?;
            let id = if inferred.is_empty() {
                function.call_id(args.len())
            } else {
                self.world
                    .instantiate(function, inferred, args.len(), span)?
            };
            (Callee::Direct(id), arguments, result)
        } else {
            let value = if let ExprKind::Member {
                target: source,
                name,
            } = &target.kind
            {
                let receiver = self.receiver_value(source)?;
                if let Some((op, ty)) = closeable::handle_method(&receiver, name, actual, span)? {
                    return Ok(collections::builtin(op, vec![receiver], ty, span));
                }
                if let Some(contract) = self.receiver_contract(&receiver.ty, name)? {
                    let methods = self
                        .world
                        .contract_methods(contract.decl, name)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                name.span,
                                format!("インターフェースにメソッド `{}` はありません", name.text),
                            )
                        })?;
                    return self.method_call(
                        source,
                        receiver,
                        name,
                        methods,
                        Some(contract),
                        actual,
                        span,
                    );
                }
                if let Type::Struct(id) = &receiver.ty
                    && let Some(method) = self.lookup_methods(id, name)?
                {
                    return self.method_call(source, receiver, name, method, None, actual, span);
                }
                let (index, ty) = self.field_type(&receiver, name, false)?;
                collections::builtin(
                    Operation::GetField,
                    vec![receiver, collections::integer(index as i64, name.span)],
                    ty,
                    target.span,
                )
            } else {
                self.expression(target, false, None)?
            };
            let Type::Function(params, result) = &value.ty else {
                return Err(Diagnostic::new(
                    target.span,
                    "呼び出しには関数が必要です".into(),
                ));
            };
            argument_names::require_positional(actual, span)?;
            if args.len() != params.len() {
                return Err(argument_count(
                    span,
                    "関数値",
                    args.len(),
                    [(params.len(), params.len())],
                ));
            }
            let arguments = params
                .iter()
                .zip(args)
                .map(|(ty, arg)| self.typed(arg, ty.clone()))
                .collect::<Result<Vec<_>, _>>()?;
            let ty = result.as_deref().cloned().unwrap_or(Type::Void);
            (Callee::Indirect(Box::new(value)), arguments, ty)
        };
        Ok(HirExpr {
            span,
            ty,
            kind: HirExprKind::Call { callee, args },
        })
    }
}

fn unknown(name: &Name) -> Diagnostic {
    Diagnostic::new(name.span, format!("未定義の名前です: {}", name.text)).with_hint(
        "名前のつづりと大文字・小文字、宣言したスコープ、必要な `import` を確認してください",
    )
}

fn argument_count(
    span: Span,
    name: &str,
    actual: usize,
    counts: impl IntoIterator<Item = (usize, usize)>,
) -> Diagnostic {
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_unstable();
    counts.dedup();
    let expected = counts
        .into_iter()
        .map(|(first, last)| {
            if first == last {
                first.to_string()
            } else {
                format!("{first}〜{last}")
            }
        })
        .collect::<Vec<_>>()
        .join(" または ");
    Diagnostic::new(span, format!("`{name}` の引数の個数が一致しません。必要な個数は {expected} 個、実際の個数は {actual} 個です"))
        .with_hint("呼び出す関数の定義を確認し、引数の個数を合わせてください")
}

fn ambiguous(span: Span) -> Diagnostic {
    Diagnostic::new(span, "オーバーロードの解決が曖昧です".into())
}

fn non_constant(span: Span) -> Diagnostic {
    Diagnostic::new(span, "定数式には変数や関数を使えません".into())
}

fn conflicting_enum<'a>(expected: &'a Type, actual: &Type) -> Option<&'a str> {
    if let (Type::Enum(left), Type::Enum(right)) = (expected, actual)
        && left.module != right.module
        && left.name == right.name
    {
        return Some(&left.name);
    }
    type_walk::children(expected)
        .zip(type_walk::children(actual))
        .find_map(|(left, right)| conflicting_enum(left, right))
}

fn require_type(expr: &HirExpr, ty: &Type) -> Result<(), Diagnostic> {
    if expr.ty != *ty {
        let expected = ty.to_string();
        let actual = expr.ty.to_string();
        if expected == actual
            && let Some(name) = conflicting_enum(ty, &expr.ty)
        {
            return Err(Diagnostic::new(
                expr.span,
                format!("型が一致しません。列挙型 `{name}` の定義元のモジュールが異なります"),
            ));
        }
        return Err(Diagnostic::new(
            expr.span,
            format!("型が一致しません。必要な型は `{expected}`、実際の型は `{actual}` です"),
        ).with_hint(if *ty == Type::String {
            "文字列リテラルは二重引用符で囲んでください。値を文字列に変換する場合は `str(...)` を使ってください"
        } else if *ty == Type::Bool {
            "条件には `bool` 型の式を使ってください。数値などを比較する場合は `==`、`<` などで条件を表してください"
        } else {
            "渡す値の型と、型注釈や関数の定義を確認してください"
        }));
    }
    Ok(())
}

fn promote(value: &mut HirExpr, expected: &Type) {
    if *expected == Type::Float && matches!(value.ty, Type::Int | Type::Byte) {
        if let HirExprKind::Int(number) = value.kind {
            value.ty = Type::Float;
            value.kind = HirExprKind::Int((number as f64).to_bits() as i64);
        } else {
            let span = value.span;
            let operand = std::mem::replace(value, collections::integer(0, span));
            *value = collections::builtin(Operation::IntToFloat, vec![operand], Type::Float, span);
        }
        return;
    }
    if *expected == Type::Exception(ExceptionKind::Error) && matches!(value.ty, Type::Exception(_))
    {
        value.ty = expected.clone();
        return;
    }
    if let Type::Optional(inner) = expected {
        if matches!(value.ty, Type::Optional(_)) {
            return;
        }
        optional::promote_optional(value, inner);
        return;
    }
    if (value.ty == Type::Byte && *expected == Type::Int)
        || (value.ty == Type::Int
            && *expected == Type::Byte
            && matches!(value.kind, HirExprKind::Int(n) if u8::try_from(n).is_ok()))
    {
        value.ty = expected.clone();
    }
}

/// A result type independent of operand types, provided ordinary type
/// checking succeeds. Arithmetic with a type-dependent result is excluded.
fn fixed_unary_result(op: UnaryOp) -> Option<Type> {
    match op {
        UnaryOp::Not => Some(Type::Bool),
        UnaryOp::BitNot => Some(Type::Int),
        UnaryOp::Positive | UnaryOp::Negate => None,
    }
}

fn fixed_binary_result(op: BinaryOp) -> Option<Type> {
    match op {
        BinaryOp::Compare(_) | BinaryOp::And | BinaryOp::Or => Some(Type::Bool),
        BinaryOp::IntegerDivide
        | BinaryOp::Remainder
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::ShiftLeft
        | BinaryOp::ShiftRight => Some(Type::Int),
        BinaryOp::Divide => Some(Type::Float),
        BinaryOp::Add
        | BinaryOp::Subtract
        | BinaryOp::Multiply
        | BinaryOp::Power
        | BinaryOp::Coalesce => None,
    }
}

fn binary(
    op: BinaryOp,
    mut lhs: HirExpr,
    mut rhs: HirExpr,
    span: Span,
) -> Result<HirExpr, Diagnostic> {
    if lhs.ty == Type::String && rhs.ty == Type::String {
        let operation = match op {
            BinaryOp::Add => Some((Operation::Concat, Type::String)),
            BinaryOp::Compare(Comparison::Equal) => Some((Operation::TextEqual, Type::Bool)),
            BinaryOp::Compare(Comparison::NotEqual) => Some((Operation::TextNotEqual, Type::Bool)),
            _ => None,
        };
        if let Some((op, ty)) = operation {
            return Ok(collections::builtin(op, vec![lhs, rhs], ty, span));
        }
    }
    use xb_abi::standard::PublicType::{DateTime, Duration};
    let date_operation = match (op, &lhs.ty, &rhs.ty) {
        (BinaryOp::Add, Type::Standard(DateTime), Type::Standard(Duration)) => {
            Some((Operation::DateAddDuration, DateTime))
        }
        (BinaryOp::Subtract, Type::Standard(DateTime), Type::Standard(Duration)) => {
            Some((Operation::DateSubtractDuration, DateTime))
        }
        (BinaryOp::Subtract, Type::Standard(DateTime), Type::Standard(DateTime)) => {
            Some((Operation::DateDifference, Duration))
        }
        (BinaryOp::Add, Type::Standard(Duration), Type::Standard(Duration)) => {
            Some((Operation::DurationAdd, Duration))
        }
        (BinaryOp::Subtract, Type::Standard(Duration), Type::Standard(Duration)) => {
            Some((Operation::DurationSubtract, Duration))
        }
        _ => None,
    };
    if let Some((operation, ty)) = date_operation {
        return Ok(collections::builtin(
            operation,
            vec![lhs, rhs],
            Type::Standard(ty),
            span,
        ));
    }
    if let Some(operation) = numeric_binary(op) {
        let float = op == BinaryOp::Divide
            || (!matches!(
                op,
                BinaryOp::IntegerDivide
                    | BinaryOp::Remainder
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
                    | BinaryOp::ShiftLeft
                    | BinaryOp::ShiftRight
            ) && (lhs.ty == Type::Float || rhs.ty == Type::Float));
        if float || op == BinaryOp::Power {
            let operand_type = if float { Type::Float } else { Type::Int };
            promote(&mut lhs, &operand_type);
            promote(&mut rhs, &operand_type);
            require_type(&lhs, &operand_type)?;
            require_type(&rhs, &operand_type)?;
            let ty = fixed_binary_result(op).unwrap_or(operand_type);
            return Ok(collections::builtin(
                Operation::Numeric,
                vec![
                    collections::integer(operation as i64, span),
                    collections::integer(float.into(), span),
                    lhs,
                    rhs,
                ],
                ty,
                span,
            ));
        }
    }
    let operand_type = match op {
        BinaryOp::Add
        | BinaryOp::Subtract
        | BinaryOp::Multiply
        | BinaryOp::IntegerDivide
        | BinaryOp::Remainder
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::ShiftLeft
        | BinaryOp::ShiftRight => Type::Int,
        BinaryOp::And | BinaryOp::Or => Type::Bool,
        BinaryOp::Coalesce => unreachable!("coalesce is typed separately"),
        BinaryOp::Compare(Comparison::Equal | Comparison::NotEqual)
            if matches!(lhs.ty, Type::Bool | Type::Enum(_)) =>
        {
            lhs.ty.clone()
        }
        BinaryOp::Compare(_) => Type::Int,
        _ => unreachable!("numeric operator is resolved above"),
    };
    let ty = fixed_binary_result(op).unwrap_or_else(|| operand_type.clone());
    promote(&mut lhs, &operand_type);
    promote(&mut rhs, &operand_type);
    require_type(&lhs, &operand_type)?;
    require_type(&rhs, &operand_type)?;
    Ok(HirExpr {
        span,
        ty,
        kind: HirExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
    })
}

fn compound_operator(
    op: Option<BinaryOp>,
    ty: &Type,
    span: Span,
) -> Result<Option<xb_abi::numeric::Binary>, Diagnostic> {
    if let Some(op) = op {
        match (op, ty) {
            (BinaryOp::Add, Type::String) | (_, Type::Float) => {}
            (op, Type::Int) if op != BinaryOp::Divide => {}
            _ => {
                return Err(Diagnostic::new(
                    span,
                    format!("型 `{ty}` に対応する複合代入が必要です"),
                ));
            }
        }
    }
    Ok(op.and_then(numeric_binary))
}

pub fn numeric_binary(op: BinaryOp) -> Option<xb_abi::numeric::Binary> {
    use xb_abi::numeric::Binary;
    Some(match op {
        BinaryOp::Add => Binary::Add,
        BinaryOp::Subtract => Binary::Subtract,
        BinaryOp::Multiply => Binary::Multiply,
        BinaryOp::Divide => Binary::Divide,
        BinaryOp::IntegerDivide => Binary::IntegerDivide,
        BinaryOp::Remainder => Binary::Remainder,
        BinaryOp::Power => Binary::Power,
        BinaryOp::BitAnd => Binary::BitAnd,
        BinaryOp::BitOr => Binary::BitOr,
        BinaryOp::BitXor => Binary::BitXor,
        BinaryOp::ShiftLeft => Binary::ShiftLeft,
        BinaryOp::ShiftRight => Binary::ShiftRight,
        BinaryOp::Compare(Comparison::Equal) => Binary::Equal,
        BinaryOp::Compare(Comparison::NotEqual) => Binary::NotEqual,
        BinaryOp::Compare(Comparison::Less) => Binary::Less,
        BinaryOp::Compare(Comparison::LessEqual) => Binary::LessEqual,
        BinaryOp::Compare(Comparison::Greater) => Binary::Greater,
        BinaryOp::Compare(Comparison::GreaterEqual) => Binary::GreaterEqual,
        _ => return None,
    })
}

fn evaluate_numeric_constant(
    op: NumericBinary,
    mode: NumericMode,
    lhs: i64,
    rhs: i64,
    span: Span,
) -> Result<ConstantValue, Diagnostic> {
    op.evaluate(mode, lhs, rhs)
        .map(ConstantValue::Word)
        .map_err(|error| {
            Diagnostic::new(
                span,
                match error {
                    ZERO_DIVISION => "定数式でゼロ除算が発生しました",
                    VALUE_ERROR => "定数式の整数演算に範囲外の値を使っています",
                    _ => "定数式が int の範囲を超えています",
                }
                .into(),
            )
        })
}

fn evaluate_constant(expr: &HirExpr) -> Result<ConstantValue, Diagnostic> {
    evaluate_expression(expr, OverflowChecks::On)
}

// Required constants always use checked arithmetic. Flow analysis evaluates
// expressions that run at execution time with the project's arithmetic mode.
fn evaluate_expression(
    expr: &HirExpr,
    checks: OverflowChecks,
) -> Result<ConstantValue, Diagnostic> {
    let evaluate = |expr| evaluate_expression(expr, checks);
    let word = |expr| match evaluate(expr)? {
        ConstantValue::Word(word) => Ok(word),
        _ => Err(non_constant(expr.span)),
    };
    match &expr.kind {
        HirExprKind::Int(value) => Ok(ConstantValue::Word(*value)),
        HirExprKind::Bool(value) => Ok(ConstantValue::Word((*value).into())),
        HirExprKind::Unary(UnaryOp::Not, operand) => {
            Ok(ConstantValue::Word((word(operand)? == 0).into()))
        }
        HirExprKind::Binary(op, lhs, rhs) if matches!(op, BinaryOp::And | BinaryOp::Or) => {
            let lhs = word(lhs)? != 0;
            let result = if *op == BinaryOp::And {
                lhs && word(rhs)? != 0
            } else {
                lhs || word(rhs)? != 0
            };
            Ok(ConstantValue::Word(result.into()))
        }
        HirExprKind::Binary(op, lhs, rhs) => {
            let op = numeric_binary(*op).ok_or_else(|| non_constant(expr.span))?;
            evaluate_numeric_constant(
                op,
                NumericMode::new(false, checks),
                word(lhs)?,
                word(rhs)?,
                expr.span,
            )
        }
        HirExprKind::Unary(UnaryOp::BitNot, operand) => Ok(ConstantValue::Word(!word(operand)?)),
        HirExprKind::Call {
            callee: Callee::Builtin(Operation::FloatNegate),
            args,
        } => Ok(ConstantValue::Word(word(&args[0])? ^ i64::MIN)),
        HirExprKind::Call {
            callee: Callee::Builtin(Operation::IntToFloat),
            args,
        } => Ok(ConstantValue::Word(
            (word(&args[0])? as f64).to_bits() as i64
        )),
        HirExprKind::Call {
            callee: Callee::Builtin(Operation::Numeric),
            args,
        } => {
            let op = xb_abi::numeric::Binary::from_word(word(&args[0])?).unwrap();
            evaluate_numeric_constant(
                op,
                NumericMode::new(word(&args[1])? != 0, checks),
                word(&args[2])?,
                word(&args[3])?,
                expr.span,
            )
        }
        HirExprKind::Data(bytes) if expr.ty == Type::String => {
            Ok(ConstantValue::Text(bytes.clone()))
        }
        HirExprKind::Unary(UnaryOp::Negate, operand) => {
            let ConstantValue::Word(value) = evaluate(operand)? else {
                return Err(non_constant(expr.span));
            };
            evaluate_numeric_constant(
                NumericBinary::Subtract,
                NumericMode::new(false, checks),
                0,
                value,
                expr.span,
            )
        }
        HirExprKind::Call {
            callee: Callee::Builtin(op @ (Operation::TextEqual | Operation::TextNotEqual)),
            args,
        } => {
            let (ConstantValue::Text(left), ConstantValue::Text(right)) =
                (evaluate(&args[0])?, evaluate(&args[1])?)
            else {
                return Err(non_constant(expr.span));
            };
            Ok(ConstantValue::Word(i64::from(
                (left == right) == (*op == Operation::TextEqual),
            )))
        }
        HirExprKind::Call {
            callee: Callee::Builtin(Operation::Concat),
            args,
        } => {
            let (ConstantValue::Text(mut left), ConstantValue::Text(right)) =
                (evaluate(&args[0])?, evaluate(&args[1])?)
            else {
                return Err(non_constant(expr.span));
            };
            left.extend_from_slice(&right);
            Ok(ConstantValue::Text(left))
        }
        _ => Err(non_constant(expr.span)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_preceding_locals() {
        let ast =
            xb_syntax::parse("func main()\nlet a: int = 4\nlet b = a\nprint(b)\nendfunc").unwrap();
        let hir = analyze(&ast).unwrap();
        let main = &hir.functions[0];
        assert_eq!(main.local_count, 2);
        let HirStmt::Print(expr) = &main.statements[2] else {
            panic!("expected print")
        };
        assert!(matches!(expr.kind, HirExprKind::Local(LocalId(1))));
        assert_eq!(expr.ty, Type::Int);
    }

    #[test]
    fn rejects_invalid_function_interfaces_and_calls() {
        let main = "func main()\nendfunc\n";
        for (source, expected) in [
            ("func main(argument: int)\nendfunc".to_owned(), "引数と戻り値のない"),
            (format!("{main}func empty() -> int\nendfunc"), "値を返さず"),
            (format!("{main}func conditional(x: bool) -> int\nif x then\nreturn 1\nendif\nendfunc"), "値を返さず"),
            (format!("{main}func wrong() -> bool\nreturn 1\nendfunc"), "bool"),
            (format!("{main}func wrong()\nreturn 1\nendfunc"), "戻り値宣言"),
            (format!("{main}func f(x: int = 1, y: int)\nendfunc"), "末尾"),
            (format!("{main}func f(x: int = y, y: int = 1)\nendfunc"), "未定義"),
            (format!("{main}func f(x: int)\nendfunc\nfunc f(x: int) -> int\nreturn x\nendfunc"), "重複"),
            ("func main()\nf(true)\nendfunc\nfunc f(x: int)\nendfunc".to_owned(), "int"),
            ("func main()\nf()\nendfunc\nfunc f(x: int)\nendfunc".to_owned(), "個数"),
            ("func main()\nf(1)\nendfunc\nfunc f(x: int, y: int = 0)\nendfunc\nfunc f(x: int, y: bool = false)\nendfunc".to_owned(), "曖昧"),
            ("func main()\nlet op = f\nop()\nendfunc\nfunc f(x: int = 1)\nendfunc".to_owned(), "必要な個数は 1 個、実際の個数は 0 個"),
            ("func main()\nlet op: func(bool) = f\nendfunc\nfunc f(x: int)\nendfunc".to_owned(), "一致する関数"),
        ] {
            let ast = xb_syntax::parse(&source).unwrap();
            let error = analyze(&ast).unwrap_err();
            assert!(error.message.contains(expected), "{source}: {error:?}");
        }
    }

    #[test]
    fn rejects_invalid_names_types_and_control_flow() {
        for (body, expected, marked) in [
            ("let a: int = a", "未定義", "a"),
            ("print(a)\nlet a: int = 5", "未定義", "a"),
            ("let a: int = 4\nlet a: int = 5", "重複", "a"),
            ("if 1 then\nendif", "bool", "1"),
            ("let a = false and 10", "bool", "10"),
            ("print(is_closed())", "引数が1つ必要です", "is_closed()"),
            ("print(is_closed(1))", "引数の型は `int` です", "1"),
            ("break", "ループ", "break"),
            ("for a = 1 to 2\na += 1\nnext", "読み取り専用", "a"),
            ("const a = 4\na = 5", "読み取り専用", "a"),
            ("if true then\nlet a = 5\nendif\nprint(a)", "未定義", "a"),
            ("let a = 1\nswitch a\ncase a\nendswitch", "定数式", "a"),
            (
                "const a = 9223372036854775807 + 1",
                "範囲",
                "9223372036854775807 + 1",
            ),
        ] {
            let source = format!("func main()\n{body}\nendfunc");
            let error = analyze(&xb_syntax::parse(&source).unwrap()).unwrap_err();
            assert!(error.message.contains(expected), "{error:?}");
            assert_eq!(&source[error.span.start..error.span.end], marked);
        }
    }
}

#[cfg(test)]
mod constructor_tests;

#[cfg(test)]
mod generic_method_tests;
