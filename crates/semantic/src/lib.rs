pub use xb_abi::numeric::Binary as NumericBinary;
pub use xb_abi::storage::{ElementStorage, StorageKind, StreamStorage};

mod analyze;
mod argument_names;
mod call_target;
mod closeable;
mod collections;
mod conditional;
mod context_manager;
mod constructors;
mod contract_forward;
mod flow;
mod format;
mod generics;
mod hir;
mod json_codec;
mod optional;
mod overload;

pub use xb_abi::{
    ADD_OVERFLOW, EXCEPTION_SIGNAL, EXIT_SIGNAL, INTEGER_OVERFLOW, Operation, STREAM_YIELDED,
    VALUE_ERROR, ZERO_DIVISION,
};
mod methods;
mod nested;
mod nested_captures;
mod project;
mod standard;
mod testing;
mod threads;
#[cfg(test)]
mod thread_reference_tests;
pub use analyze::analyze;
pub use hir::{
    Assertion, AssertionComparison, Callee, ConstantValue, ConstructorFrame, FunctionId, GlobalId,
    HirCase, HirCatch, HirExpr, HirExprKind, HirFunction, HirIfBranch, HirProgram, HirStmt, LocalId,
};
#[cfg(test)]
mod contract_call_tests;
#[cfg(test)]
mod native_reference_tests;
#[cfg(test)]
mod regression;
#[cfg(test)]
mod shared_struct_tests;
mod type_walk;
mod types;
mod walk;
mod with_resource;

use call_target::{CallTarget, Check, Dispatch, NamedCall};
use project::World;
pub use project::library::{LibraryPlan, LibraryLinkage, analyze_linked_project};
pub use project::{
    Module, ModuleId, ProjectDiagnostic, TEST_FUNCTION_ENV, analyze_project, analyze_test_project,
    check_project,
};
use std::collections::HashMap;
pub use xb_syntax::{BinaryOp, Comparison, ExceptionKind, Span, Type, UnaryOp};
use xb_syntax::{
    CallArguments, Declaration, Diagnostic, Expr, ExprKind, Name, Program, Stmt, StmtKind,
};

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
    nested: Option<Box<nested::Scope>>,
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
    fn declare(&mut self, name: &Name, binding: Binding) -> Result<(), Diagnostic> {
        if self.is_self_name(name) {
            return Err(Diagnostic::new(
                name.span,
                "メソッド内で `self` を再宣言できません".into(),
            ));
        }
        if let Some(scope) = &mut self.nested {
            scope.bindings.insert(name.span.start, binding.clone());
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
                if let Some(id) = receiver.ty.member_nominal()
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
                return self.call(target, args, expr.span, expected, false);
            }
            ExprKind::SharedStruct(call) => {
                if constant {
                    return Err(non_constant(expr.span));
                }
                let ExprKind::Call { target, args } = &call.kind else {
                    unreachable!("parser supplies the constructor call");
                };
                if !self.call_target(target)?.named().is_some_and(|n| {
                    matches!(n.dispatch(self, Check::Concrete), Dispatch::Record(_))
                }) {
                    return Err(Diagnostic::new(
                        target.span,
                        "共有参照の生成には構造体の型名が必要です".into(),
                    ));
                }
                self.shape_check.set(collections::ShapeCheck::Discard);
                let mut value = self.call(target, args, expr.span, None, false)?;
                // The ordinary constructor returns a newly owned, completely initialized
                // record. Retag only that fresh handle; do not expose the constructor receiver.
                value.ty = Type::SharedStruct(Box::new(value.ty));
                return Ok(value);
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
        thread_entry: bool,
    ) -> Result<HirExpr, Diagnostic> {
        let head = self.call_target(target)?;
        if let CallTarget::Nested {
            name,
            keys,
            indexed,
        } = head
        {
            if indexed {
                return Err(Diagnostic::new(
                    target.span,
                    "関数内関数には型引数を指定できません".into(),
                ));
            }
            return self.nested_call(name, keys, actual, span);
        }
        let args = actual.values.as_slice();
        let (callee, args, ty) = if let CallTarget::Named(named) = head {
            let NamedCall { module, name, .. } = named;
            let explicit = named.type_args.resolve(self, span)?;
            let dispatch = named.dispatch(self, Check::Concrete);
            if let Dispatch::Standard(standard) = dispatch {
                if standard == xb_abi::standard::Module::Thread {
                    return self.thread_call(name, actual, explicit, span);
                }
                if named.is_json_codec(standard) {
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
            if let Dispatch::Exception(kind) = dispatch {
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
            if matches!(dispatch, Dispatch::Contract) {
                return Err(Diagnostic::new(
                    name.span,
                    format!(
                        "インターフェース `{}` は値として生成できません。実装する構造体を指定してください",
                        name.text
                    ),
                ));
            }
            if matches!(dispatch, Dispatch::NativeReference) {
                return Err(Diagnostic::new(
                    name.span,
                    format!(
                        "Rust 管理型 `{}` は直接生成できません。ライブラリの公開関数を使用してください",
                        name.text
                    ),
                ));
            }
            if let Dispatch::Record(id) = dispatch {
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
                        self.world.collection_storage_kind(ty).word(),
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
            if matches!(dispatch, Dispatch::BuiltinFallback) {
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
                        generics::complete_call_contract_inference(self, function, &mut slots, span)?;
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
            if thread_entry && !function.valid_thread_entry() {
                return Err(Diagnostic::new(
                    span,
                    "thread.spawn の開始先には0または1引数のトップレベル関数が必要です".into(),
                ));
            }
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
                if let Some(call) = self.thread_method(&receiver, name, actual, span)? {
                    return Ok(call);
                }
                if matches!(name.text.as_str(), "enter" | "exit")
                    && let Some(close) = closeable::close_op(&receiver.ty)
                {
                    if !actual.values.is_empty() {
                        return Err(argument_count(span, &name.text, actual.values.len(), [(0, 0)]));
                    }
                    return Ok(if name.text == "enter" {
                        HirExpr { span, ..receiver }
                    } else {
                        collections::builtin(close, vec![receiver], Type::Void, span)
                    });
                }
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
                if let Some(id) = receiver.ty.member_nominal()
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

fn conflicting_native_reference<'a>(expected: &'a Type, actual: &Type) -> Option<&'a str> {
    if let (Type::NativeReference(left), Type::NativeReference(right)) = (expected, actual)
        && left.module != right.module
        && left.name == right.name
    {
        return Some(&left.name);
    }
    type_walk::children(expected)
        .zip(type_walk::children(actual))
        .find_map(|(left, right)| conflicting_native_reference(left, right))
}

fn require_type(expr: &HirExpr, ty: &Type) -> Result<(), Diagnostic> {
    if expr.ty != *ty {
        let expected = ty.to_string();
        let actual = expr.ty.to_string();
        if expected == actual
            && let Some(name) = conflicting_native_reference(ty, &expr.ty)
        {
            return Err(Diagnostic::new(
                expr.span,
                format!("型が一致しません。Rust 管理型 `{name}` の定義元のモジュールが異なります"),
            ));
        }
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
    float: bool,
    lhs: i64,
    rhs: i64,
    span: Span,
) -> Result<ConstantValue, Diagnostic> {
    op.evaluate(float, lhs, rhs)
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
    let overflow = || Diagnostic::new(expr.span, "定数式が int の範囲を超えています".into());
    let word = |expr| match evaluate_constant(expr)? {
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
            evaluate_numeric_constant(op, false, word(lhs)?, word(rhs)?, expr.span)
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
                word(&args[1])? != 0,
                word(&args[2])?,
                word(&args[3])?,
                expr.span,
            )
        }
        HirExprKind::Data(bytes) if expr.ty == Type::String => {
            Ok(ConstantValue::Text(bytes.clone()))
        }
        HirExprKind::Unary(UnaryOp::Negate, operand) => {
            let ConstantValue::Word(value) = evaluate_constant(operand)? else {
                return Err(non_constant(expr.span));
            };
            Ok(ConstantValue::Word(
                value.checked_neg().ok_or_else(overflow)?,
            ))
        }
        HirExprKind::Call {
            callee: Callee::Builtin(op @ (Operation::TextEqual | Operation::TextNotEqual)),
            args,
        } => {
            let (ConstantValue::Text(left), ConstantValue::Text(right)) =
                (evaluate_constant(&args[0])?, evaluate_constant(&args[1])?)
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
                (evaluate_constant(&args[0])?, evaluate_constant(&args[1])?)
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
