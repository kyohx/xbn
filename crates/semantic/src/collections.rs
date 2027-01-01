use super::*;

pub(super) fn builtin(op: Operation, args: Vec<HirExpr>, ty: Type, span: Span) -> HirExpr {
    HirExpr {
        span,
        ty,
        kind: HirExprKind::Call {
            callee: Callee::Builtin(op),
            args,
        },
    }
}

pub(super) fn integer(value: i64, span: Span) -> HirExpr {
    HirExpr {
        span,
        ty: Type::Int,
        kind: HirExprKind::Int(value),
    }
}

pub(super) fn literal(value: &[u8], ty: Type, span: Span) -> HirExpr {
    HirExpr {
        span,
        ty,
        kind: HirExprKind::Data(value.to_vec()),
    }
}

impl Analyzer<'_, '_> {
    pub(super) fn array_literal(
        &self,
        elements: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        let element_type = match optional_payload(expected) {
            Some(Type::Array(element, 1)) => element.as_ref().clone(),
            _ => {
                let Some(first) = elements.first() else {
                    return Err(Diagnostic::new(
                        span,
                        "空の配列には要素型の指定が必要です".into(),
                    ));
                };
                let ty = self.expression(first, false, None)?.ty;
                if matches!(ty, Type::Int | Type::Byte)
                    && elements[1..]
                        .iter()
                        .map(|expr| self.expression(expr, false, None))
                        .collect::<Result<Vec<_>, _>>()?
                        .iter()
                        .any(|value| value.ty == Type::Float)
                {
                    Type::Float
                } else {
                    ty
                }
            }
        };
        if matches!(element_type, Type::Void | Type::Null) {
            return Err(Diagnostic::new(span, "配列の要素には値が必要です".into()));
        }
        let mut args = vec![integer(
            self.world.collection_storage_kind(&element_type).word(),
            span,
        )];
        for element in elements {
            args.push(self.typed(element, element_type.clone())?);
        }
        Ok(builtin(
            Operation::ArrayLiteral,
            args,
            Type::Array(Box::new(element_type), 1),
            span,
        ))
    }

    pub(super) fn braces(
        &self,
        elements: &[(Expr, Option<Expr>)],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        let (key, value) = match optional_payload(expected) {
            Some(Type::Dict(key, value)) => (key.as_ref().clone(), Some(value.as_ref().clone())),
            Some(Type::Set(key)) => (key.as_ref().clone(), None),
            _ => {
                let Some((key, value)) = elements.first() else {
                    return Err(Diagnostic::new(
                        span,
                        "空の辞書・集合には型の指定が必要です".into(),
                    ));
                };
                let key = self.expression(key, false, None)?.ty;
                let value = value
                    .as_ref()
                    .map(|expr| self.expression(expr, false, None).map(|value| value.ty))
                    .transpose()?;
                (key, value)
            }
        };
        require_key(&key, span)?;
        let mut args = vec![integer(key.storage_kind().word(), span)];
        if let Some(ty) = &value {
            if matches!(*ty, Type::Void | Type::Null) {
                return Err(Diagnostic::new(span, "辞書の項目には値が必要です".into()));
            }
            args.push(integer(self.world.collection_storage_kind(ty).word(), span));
        }
        for (expr, second) in elements {
            args.push(self.typed(expr, key.clone())?);
            match (&value, second) {
                (Some(ty), Some(expr)) => args.push(self.typed(expr, ty.clone())?),
                (None, None) => {}
                _ => {
                    return Err(Diagnostic::new(
                        expr.span,
                        "辞書と集合の要素を混在できません".into(),
                    ));
                }
            }
        }
        let (op, ty) = match value {
            Some(value) => (
                Operation::DictLiteral,
                Type::Dict(Box::new(key), Box::new(value)),
            ),
            None => (Operation::SetLiteral, Type::Set(Box::new(key))),
        };
        Ok(builtin(op, args, ty, span))
    }

    pub(super) fn require_writable_record(
        &self,
        target: &Expr,
        receiver: Option<&HirExpr>,
    ) -> Result<(), Diagnostic> {
        if receiver.is_some_and(|r| matches!(r.ty, Type::SharedStruct(_))) {
            return Ok(());
        }
        match &target.kind {
            ExprKind::Name(name) => {
                let binding = self.resolve(name)?.ok_or_else(|| unknown(name))?;
                match binding.value {
                    BindingValue::Local { id, .. }
                        if self
                            .nested
                            .as_ref()
                            .is_some_and(|s| s.captured.contains(&id)) =>
                    {
                        Err(Diagnostic::new(
                            name.span,
                            "外側の変数が保持する値型のフィールドには代入できません".into(),
                        ))
                    }
                    BindingValue::Local { writable: true, .. } | BindingValue::Global(_) => Ok(()),
                    // A for-in record is a per-iteration copy. Only rebinding its name is forbidden.
                    BindingValue::Local { .. } if matches!(binding.ty, Type::Struct(_)) => Ok(()),
                    _ => Err(Diagnostic::new(
                        name.span,
                        "読み取り専用の値には代入できません".into(),
                    )),
                }
            }
            ExprKind::Member { target, .. } => {
                let parent = receiver.and_then(|r| {
                    if let HirExprKind::Call {
                        callee: Callee::Builtin(Operation::GetField),
                        args,
                    } = &r.kind
                    {
                        Some(&args[0])
                    } else {
                        None
                    }
                });
                self.require_writable_record(target, parent)
            }
            ExprKind::Index { .. } => Ok(()), // The container may be shared, including through a read-only binding.
            _ => Err(Diagnostic::new(
                target.span,
                "フィールドの代入先が必要です".into(),
            )),
        }
    }

    pub(super) fn writable_field(
        &self,
        target: &Expr,
        name: &Name,
    ) -> Result<(HirExpr, usize, Type), Diagnostic> {
        let mut receiver = self.receiver_value(target)?;
        let (index, ty) = self.field_type(&receiver, name, true)?;
        self.require_writable_record(target, Some(&receiver))?;
        Self::borrow_record(target, &mut receiver, true)?;
        Ok((receiver, index, ty))
    }

    pub(super) fn field_type(
        &self,
        receiver: &HirExpr,
        name: &Name,
        borrow: bool,
    ) -> Result<(usize, Type), Diagnostic> {
        if let Type::Standard(ty) = receiver.ty {
            if borrow {
                return Err(Diagnostic::new(
                    name.span,
                    "この標準型のフィールドには代入できません".into(),
                ));
            }
            let (index, (_, ty)) = ty
                .fields()
                .iter()
                .enumerate()
                .find(|(_, (field, _))| *field == name.text)
                .ok_or_else(|| unknown(name))?;
            return Ok((index, standard::language_type(*ty)));
        }
        let Some(id) = receiver.ty.record_nominal() else {
            return Err(Diagnostic::new(
                receiver.span,
                "フィールド参照には構造体が必要です".into(),
            ));
        };
        if borrow && let Some(method) = self.lookup_methods(id, name)? {
            if method.clone().next().unwrap().ast.property {
                return Err(Diagnostic::new(
                    name.span,
                    format!("プロパティ `{}` には代入できません", name.text),
                ));
            }
            return Err(Diagnostic::new(
                name.span,
                format!(
                    "メソッド `{}` は関数値にできません。括弧を付けて呼び出してください",
                    name.text
                ),
            ));
        }
        let (index, field) = self
            .world
            .field_declarations(id)
            .iter()
            .enumerate()
            .find(|(_, field)| field.name.text == name.text)
            .ok_or_else(|| unknown(name))?;
        self.check_member_access(id, name, field.private)?;
        Ok((index, generics::substitute(&field.ty, &id.arguments)))
    }

    // Rewrite the checked projections, without analyzing a target or an index twice.
    // Borrow operations return owning aliases after releasing the runtime's RefCell guard.
    pub(super) fn borrow_record(
        source: &Expr,
        receiver: &mut HirExpr,
        for_assignment: bool,
    ) -> Result<(), Diagnostic> {
        if matches!(receiver.ty, Type::SharedStruct(_)) {
            return Ok(());
        }
        if for_assignment
            && let ExprKind::Member { name, .. } = &source.kind
            && matches!(
                receiver.kind,
                HirExprKind::Call {
                    callee: Callee::Method(_),
                    ..
                }
            )
        {
            return Err(Diagnostic::new(
                name.span,
                "プロパティの戻り値はフィールドの代入先にできません".into(),
            ));
        }
        if let HirExprKind::Binary(BinaryOp::Coalesce, _, fallback) = &mut receiver.kind {
            // A coalesced receiver is a temporary, never a place. OptionalValue
            // copies the present payload; the fallback may only retain a binding.
            Self::detach_record_value(fallback);
        } else if let HirExprKind::Call {
            callee: Callee::Builtin(op),
            args,
        } = &mut receiver.kind
        {
            match (&source.kind, *op) {
                (ExprKind::Member { target, name }, Operation::GetField) => {
                    if matches!(args[0].ty, Type::Standard(_)) {
                        return Err(Diagnostic::new(
                            name.span,
                            "この標準型のフィールドには代入できません".into(),
                        ));
                    }
                    Self::borrow_record(target, &mut args[0], for_assignment)?;
                    *op = Operation::BorrowField;
                }
                (ExprKind::Index { .. }, Operation::Get) => *op = Operation::BorrowElement,
                _ => {}
            }
        }
        Ok(())
    }

    // A nested ?? can forward its last fallback, too. Field/index reads,
    // constructors and function returns already produce separate records.
    fn detach_record_value(value: &mut HirExpr) {
        let kind = match &mut value.kind {
            HirExprKind::Local(id) => HirExprKind::Local(*id),
            HirExprKind::Global(id) => HirExprKind::Global(*id),
            HirExprKind::Binary(BinaryOp::Coalesce, _, rhs) => {
                return Self::detach_record_value(rhs);
            }
            _ => return,
        };
        let binding = HirExpr {
            kind,
            span: value.span,
            ty: value.ty.clone(),
        };
        value.kind = HirExprKind::Call {
            callee: Callee::Builtin(Operation::CopyStruct),
            args: vec![binding],
        };
    }

    pub(super) fn known_shape(&self, expr: &HirExpr) -> Option<Vec<Option<i64>>> {
        match &expr.kind {
            HirExprKind::Local(id) => self.known_shapes.get(id).cloned(),
            HirExprKind::Call {
                callee: Callee::Builtin(Operation::ArrayLiteral),
                args,
            } => Some(vec![Some((args.len() - 1) as i64)]),
            HirExprKind::Call {
                callee: Callee::Builtin(Operation::ArrayFill),
                args,
            } => Some(
                args[2..]
                    .iter()
                    .map(|arg| flow::known_int(arg).filter(|&n| n >= 0))
                    .collect(),
            ),
            _ => None,
        }
    }

    pub(super) fn index(
        &self,
        target: &Expr,
        indices: &[Expr],
    ) -> Result<(HirExpr, Vec<HirExpr>, Type), Diagnostic> {
        let receiver = self.expression(target, false, None)?;
        if receiver.ty == Type::Standard(xb_abi::standard::PublicType::Json) {
            let [index] = indices else {
                return Err(Diagnostic::new(
                    target.span,
                    "JSON の添字を1つ指定してください".into(),
                ));
            };
            let mut index = self.expression(index, false, None)?;
            if index.ty == Type::Byte {
                promote(&mut index, &Type::Int);
            }
            if !matches!(index.ty, Type::Int | Type::String) {
                return Err(Diagnostic::new(
                    index.span,
                    "JSON の添字には int または str が必要です".into(),
                ));
            }
            let ty = receiver.ty.clone();
            return Ok((receiver, vec![index], ty));
        }
        if let Type::Dict(key, value) = &receiver.ty {
            let [index] = indices else {
                return Err(Diagnostic::new(
                    target.span,
                    "辞書にはキーを1つ指定してください".into(),
                ));
            };
            let index = self.typed(index, key.as_ref().clone())?;
            let value = value.as_ref().clone();
            return Ok((receiver, vec![index], value));
        }
        let (element, rank) = match &receiver.ty {
            Type::Array(element, rank) => (element.as_ref().clone(), *rank),
            Type::Bytes => (Type::Byte, 1),
            _ => {
                return Err(Diagnostic::new(
                    target.span,
                    "添字を使える値が必要です".into(),
                ));
            }
        };
        if indices.len() != rank {
            return Err(Diagnostic::new(
                target.span,
                format!("添字を {rank} 個指定してください"),
            ));
        }
        let shape = self.known_shape(&receiver);
        let mut resolved = Vec::with_capacity(indices.len());
        for (axis, index) in indices.iter().enumerate() {
            let index = self.typed(index, Type::Int)?;
            if let Some(value) = flow::known_int(&index) {
                let length = shape.as_ref().and_then(|dims| dims[axis]);
                if value < 0 {
                    return Err(out_of_bounds(index.span));
                }
                if length.is_some_and(|length| value >= length) {
                    if !matches!(receiver.kind, HirExprKind::Local(_)) {
                        return Err(out_of_bounds(index.span));
                    }
                    if matches!(self.shape_check.get(), ShapeCheck::Track) {
                        self.shape_check.set(ShapeCheck::OutOfBounds(index.span));
                    }
                }
            }
            resolved.push(index);
        }
        Ok((receiver, resolved, element))
    }

    pub(super) fn print(&self, args: &[Expr], span: Span) -> Result<HirStmt, Diagnostic> {
        let values = args
            .iter()
            .map(|expr| self.expression(expr, false, None))
            .collect::<Result<Vec<_>, _>>()?;
        if values.len() == 1 && matches!(values[0].ty, Type::Int | Type::Byte) {
            return Ok(HirStmt::Print(values.into_iter().next().unwrap()));
        }
        let mut args = Vec::with_capacity(values.len() * 2);
        for value in values {
            let tag = print_tag(&value.ty)
                .ok_or_else(|| Diagnostic::new(value.span, "表示できる型の値が必要です".into()))?;
            args.push(integer(tag, value.span));
            args.push(value);
        }
        Ok(HirStmt::Call(builtin(
            Operation::PrintValues,
            args,
            Type::Void,
            span,
        )))
    }

    pub(super) fn byte_value(&self, expr: &Expr) -> Result<HirExpr, Diagnostic> {
        let value = self.typed(expr, Type::Int)?;
        if let Some(number) = flow::known_int(&value)
            && u8::try_from(number).is_err()
        {
            return Err(Diagnostic::new(
                expr.span,
                "byte の値は 0 から 255 の範囲が必要です".into(),
            ));
        }
        Ok(builtin(
            Operation::ByteCast,
            vec![value],
            Type::Byte,
            expr.span,
        ))
    }

    fn array_search_operand(
        &self,
        element: &Type,
        expr: &Expr,
    ) -> Result<(Operation, HirExpr), Diagnostic> {
        use Operation::*;
        if matches!(element, Type::Int | Type::Byte) {
            let mut needle = self.expression(expr, false, None)?;
            if needle.ty == Type::Float {
                return Ok((ArrayContainsWordAsFloat, needle));
            }
            promote(&mut needle, &Type::Int);
            require_type(&needle, &Type::Int)?;
            return Ok((ArrayContainsWord, needle));
        }
        let op = match element {
            Type::Float => ArrayContainsFloat,
            Type::Bool | Type::Enum(_) => ArrayContainsWord,
            Type::String => ArrayContainsText,
            Type::Optional(_) if optional::optional_equality(element, element) == Some(true) => {
                ArrayContainsOptionalFloat
            }
            Type::Optional(_) if optional::optional_equality(element, element) == Some(false) => {
                ArrayContainsOptional
            }
            _ => {
                return Err(Diagnostic::new(
                    expr.span,
                    format!("`contains()` では要素型 `{element}` を等価比較できません"),
                ));
            }
        };
        Ok((op, self.typed(expr, element.clone())?))
    }

    pub(super) fn collection_builtin(
        &self,
        name: &Name,
        actual: &CallArguments,
        span: Span,
        expected: Option<&Type>,
    ) -> Result<Option<HirExpr>, Diagnostic> {
        let args = actual.values.as_slice();
        let wrong_arity = || {
            let expected = match name.text.as_str() {
                "array" => "2 個以上",
                "len" => "1 個または 2 個",
                "append" | "remove_at" | "get" | "contains" | "remove" | "add" | "union"
                | "intersection" => "2 個",
                "slice" => "3 個",
                _ => "1 個",
            };
            Diagnostic::new(
                span,
                format!(
                    "`{}` の引数の個数が不正です。必要な個数は {expected}、実際の個数は {} 個です",
                    name.text,
                    args.len()
                ),
            )
            .with_hint("関数リファレンスで引数の個数と順序を確認してください")
        };
        let result = match name.text.as_str() {
            "copy" => {
                let [target] = args else {
                    return Err(wrong_arity());
                };
                let target = self.expression(target, false, optional_payload(expected))?;
                if !matches!(
                    target.ty,
                    Type::Array(..) | Type::Bytes | Type::Dict(..) | Type::Set(_)
                ) {
                    return Err(Diagnostic::new(
                        target.span,
                        "`copy()` の引数には配列、`bytes`、`dict`、`set` のいずれかが必要です"
                            .into(),
                    ));
                }
                let ty = target.ty.clone();
                builtin(Operation::Copy, vec![target], ty, span)
            }
            "array" => {
                let [initial, dimensions @ ..] = args else {
                    return Err(wrong_arity());
                };
                if dimensions.is_empty() {
                    return Err(wrong_arity());
                }
                let hint = match optional_payload(expected) {
                    Some(Type::Array(element, rank)) if *rank == dimensions.len() => {
                        Some(element.as_ref())
                    }
                    _ => None,
                };
                let initial = self.expression(initial, false, hint)?;
                if matches!(initial.ty, Type::Void | Type::Null) {
                    return Err(Diagnostic::new(
                        initial.span,
                        "配列の初期値が必要です".into(),
                    ));
                }
                let element = initial.ty.clone();
                let mut resolved = vec![
                    integer(self.world.collection_storage_kind(&element).word(), span),
                    initial,
                ];
                for dim in dimensions {
                    resolved.push(self.typed(dim, Type::Int)?);
                }
                builtin(
                    Operation::ArrayFill,
                    resolved,
                    Type::Array(Box::new(element), dimensions.len()),
                    span,
                )
            }
            "byte" => {
                let [value] = args else {
                    return Err(wrong_arity());
                };
                builtin(
                    Operation::ByteCast,
                    vec![self.typed(value, Type::Int)?],
                    Type::Byte,
                    span,
                )
            }
            "encode" | "decode" => {
                let [value] = args else {
                    return Err(wrong_arity());
                };
                let (op, input, output) = if name.text == "encode" {
                    (Operation::Encode, Type::String, Type::Bytes)
                } else {
                    (Operation::Decode, Type::Bytes, Type::String)
                };
                builtin(op, vec![self.typed(value, input)?], output, span)
            }
            "slice" => {
                let [data, start, count] = args else {
                    return Err(wrong_arity());
                };
                builtin(
                    Operation::Slice,
                    vec![
                        self.typed(data, Type::Bytes)?,
                        self.typed(start, Type::Int)?,
                        self.typed(count, Type::Int)?,
                    ],
                    Type::Bytes,
                    span,
                )
            }
            "get" | "contains" | "remove" | "keys" | "values" | "add" | "union"
            | "intersection" => {
                let [target, tail @ ..] = args else {
                    return Err(wrong_arity());
                };
                let target = self.expression(target, false, None)?;
                if name.text == "contains" {
                    let second = match &target.ty {
                        Type::Dict(..) => Some("key"),
                        Type::Set(_) | Type::Array(_, 1) => Some("value"),
                        _ => None,
                    };
                    if let Some(second) = second {
                        argument_names::check(actual, &["target", second], None)?;
                    }
                }
                match (&target.ty, name.text.as_str(), tail) {
                    (Type::Array(ty, 1), "contains", [expr]) => {
                        let (op, needle) = self.array_search_operand(ty, expr)?;
                        builtin(op, vec![target, needle], Type::Bool, span)
                    }
                    (Type::Dict(key, value), "get", [expr]) => {
                        let key = self.typed(expr, key.as_ref().clone())?;
                        let ty = if matches!(**value, Type::Optional(_)) {
                            value.as_ref().clone()
                        } else {
                            Type::Optional(value.clone())
                        };
                        builtin(Operation::DictGet, vec![target, key], ty, span)
                    }
                    (Type::Dict(key, _), "contains" | "remove", [expr]) => {
                        let key = self.typed(expr, key.as_ref().clone())?;
                        let contains = name.text == "contains";
                        builtin(
                            if contains {
                                Operation::Contains
                            } else {
                                Operation::DictRemove
                            },
                            vec![target, key],
                            if contains { Type::Bool } else { Type::Void },
                            span,
                        )
                    }
                    (Type::Dict(key, value), "keys" | "values", []) => {
                        let keys = name.text == "keys";
                        let ty = Type::Array(if keys { key.clone() } else { value.clone() }, 1);
                        builtin(
                            if keys {
                                Operation::Keys
                            } else {
                                Operation::Values
                            },
                            vec![target],
                            ty,
                            span,
                        )
                    }
                    (Type::Set(ty), "add" | "contains", [expr]) => {
                        let value = self.typed(expr, ty.as_ref().clone())?;
                        let contains = name.text == "contains";
                        builtin(
                            if contains {
                                Operation::Contains
                            } else {
                                Operation::SetAdd
                            },
                            vec![target, value],
                            if contains { Type::Bool } else { Type::Void },
                            span,
                        )
                    }
                    (Type::Set(_), "union" | "intersection", [expr]) => {
                        let ty = target.ty.clone();
                        let other = self.typed(expr, ty.clone())?;
                        let op = if name.text == "union" {
                            Operation::Union
                        } else {
                            Operation::Intersection
                        };
                        builtin(op, vec![target, other], ty, span)
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            span,
                            format!("`{}` の引数の型または個数が不正です", name.text),
                        ));
                    }
                }
            }
            "sort" | "reverse" => {
                let [arg] = args else {
                    return Err(wrong_arity());
                };
                let target = self.expression(arg, false, None)?;
                let Type::Array(element, 1) = &target.ty else {
                    return Err(Diagnostic::new(arg.span, "一次元配列が必要です".into()));
                };
                let op =
                    if name.text == "reverse" {
                        Operation::ArrayReverse
                    } else {
                        match element.as_ref() {
                            Type::Int | Type::Byte => Operation::ArraySortWord,
                            Type::Float => Operation::ArraySortFloat,
                            Type::String => Operation::ArraySortText,
                            _ => return Err(Diagnostic::new(
                                arg.span,
                                "`sort()` の要素型には byte、int、float、str のいずれかが必要です"
                                    .into(),
                            )),
                        }
                    };
                builtin(op, vec![target], Type::Void, span)
            }
            "len" | "append" | "remove_at" => {
                let [target, tail @ ..] = args else {
                    return Err(wrong_arity());
                };
                let target = self.expression(target, false, None)?;
                let (element, rank) = match &target.ty {
                    Type::Dict(..) | Type::Set(_) if name.text == "len" && tail.is_empty() => {
                        return Ok(Some(builtin(Operation::Len, vec![target], Type::Int, span)));
                    }
                    Type::Bytes => {
                        let result = match (name.text.as_str(), tail) {
                            ("len", []) => builtin(Operation::Len, vec![target], Type::Int, span),
                            ("append", [value]) => builtin(
                                Operation::Append,
                                vec![target, self.byte_value(value)?],
                                Type::Void,
                                span,
                            ),
                            _ => return Err(wrong_arity()),
                        };
                        return Ok(Some(result));
                    }
                    Type::Array(element, rank) => (element.clone(), *rank),
                    _ => {
                        let message = if name.text == "len" && tail.is_empty() {
                            "`len()` の引数には配列、`bytes`、`dict`、`set` のいずれかが必要です"
                        } else {
                            "配列が必要です"
                        };
                        return Err(Diagnostic::new(target.span, message.into()));
                    }
                };
                match (name.text.as_str(), tail) {
                    ("len", []) => builtin(Operation::Len, vec![target], Type::Int, span),
                    ("len", [dimension]) => {
                        let dimension = self.typed(dimension, Type::Int)?;
                        builtin(
                            Operation::Dimension,
                            vec![target, dimension],
                            Type::Int,
                            span,
                        )
                    }
                    ("append" | "remove_at", [_]) if rank != 1 => {
                        return Err(Diagnostic::new(target.span, "一次元配列が必要です".into()));
                    }
                    ("append", [value]) => {
                        let value = self.typed(value, element.as_ref().clone())?;
                        builtin(Operation::Append, vec![target, value], Type::Void, span)
                    }
                    ("remove_at", [index]) => {
                        let index = self.typed(index, Type::Int)?;
                        builtin(Operation::Remove, vec![target, index], Type::Void, span)
                    }
                    _ => return Err(wrong_arity()),
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(result))
    }
}

fn optional_payload(ty: Option<&Type>) -> Option<&Type> {
    match ty {
        Some(Type::Optional(inner)) => Some(inner),
        _ => ty,
    }
}

pub(super) fn print_tag(ty: &Type) -> Option<i64> {
    match ty {
        Type::Int | Type::Byte => Some(xb_abi::PRINT_INT),
        Type::Bool => Some(xb_abi::PRINT_BOOL),
        Type::String => Some(xb_abi::PRINT_TEXT),
        Type::Null => Some(xb_abi::PRINT_NULL),
        Type::Float => Some(xb_abi::PRINT_FLOAT),
        Type::Optional(inner) => print_tag(inner).map(|tag| tag + xb_abi::PRINT_OPTIONAL),
        _ => None,
    }
}

pub(super) fn require_key(ty: &Type, span: Span) -> Result<(), Diagnostic> {
    if matches!(
        ty,
        Type::Int | Type::Bool | Type::Byte | Type::String | Type::Enum(_)
    ) {
        Ok(())
    } else {
        Err(Diagnostic::new(
            span,
            format!("型 `{ty}` は辞書キーや集合要素には使えません"),
        ))
    }
}

// Upper bounds learned from a local can become stale through an alias. Check
// them only after resolving the whole statement: a member read can be a call.
#[derive(Clone, Copy, Default)]
pub(super) enum ShapeCheck {
    #[default]
    Track,
    OutOfBounds(Span),
    Discard,
}

pub(super) fn out_of_bounds(span: Span) -> Diagnostic {
    Diagnostic::new(span, "添字が範囲外です".into())
}
