use super::*;
use xb_abi::standard::{Module, PublicType, Type as ApiType};

pub(super) fn language_type(ty: ApiType) -> Type {
    match ty {
        ApiType::Void => Type::Void,
        ApiType::Int => Type::Int,
        ApiType::Float => Type::Float,
        ApiType::Bool => Type::Bool,
        ApiType::String => Type::String,
        ApiType::StringStream => Type::Stream(Box::new(Type::String)),
        ApiType::OptionalString => Type::Optional(Box::new(Type::String)),
        ApiType::OptionalInt => Type::Optional(Box::new(Type::Int)),
        ApiType::Bytes => Type::Bytes,
        ApiType::Strings => Type::Array(Box::new(Type::String), 1),
        ApiType::StringDict => Type::Dict(Box::new(Type::String), Box::new(Type::String)),
        ApiType::StringArraysDict => Type::Dict(
            Box::new(Type::String),
            Box::new(language_type(ApiType::Strings)),
        ),
        ApiType::Public(ty) => public_type(ty),
    }
}

pub(super) fn public_type(ty: PublicType) -> Type {
    if ty.enum_members().is_some() {
        // Use the same word representation and nominal type rules as source enums.
        Type::Enum(xb_syntax::Nominal {
            module: ModuleId::for_standard(ty.module()).0,
            item: ty as usize,
            arguments: Vec::new(),
            name: ty.name().into(),
        })
    } else {
        Type::Standard(ty)
    }
}

/// Fixed result of a valid unqualified builtin call at this arity. This
/// describes the result, not admissibility of the argument types or names.
pub(super) fn fixed_builtin_result(name: &str, arity: usize) -> Option<Type> {
    Some(match (name, arity) {
        ("int", 1) | ("len", 1 | 2) => Type::Int,
        ("str" | "decode", 1) | ("input", 0 | 1) => Type::String,
        ("float", 1) => Type::Float,
        ("bool" | "is_closed", 1) | ("contains", 2) => Type::Bool,
        ("byte", 1) => Type::Byte,
        ("encode", 1) | ("slice", 3) => Type::Bytes,
        ("format", 1..) => Type::String,
        ("read_line", 0) => Type::Optional(Box::new(Type::String)),
        // copy, array, get, keys, values, union and intersection depend on
        // operand types; mutating operations have no result to forward.
        _ => return None,
    })
}

#[cfg(test)]
thread_local! {
    pub(super) static STANDARD_CALL_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Analyzer<'_, '_> {
    // Only expressions whose checker ignores the enclosing parameter type can
    // be shared. In particular, keep names and collection literals contextual.
    fn independent_math_argument(&self, arg: &Expr) -> bool {
        match &arg.kind {
            ExprKind::Unary(..) | ExprKind::Binary(..) | ExprKind::Index { .. } => true,
            ExprKind::Call { target, args } => {
                overload::member_call_argument(arg)
                    || self.call_target(target).is_ok_and(|head| {
                        let CallTarget::Named(named) = head else {
                            return true;
                        };
                        !matches!(
                            named.dispatch(self, Check::Concrete),
                            Dispatch::BuiltinFallback
                        ) || fixed_builtin_result(&named.name.text, args.values.len()).is_some()
                    })
            }
            _ => false,
        }
    }

    pub(super) fn standard_call(
        &self,
        module: Module,
        name: &Name,
        actual: &CallArguments,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        #[cfg(test)]
        STANDARD_CALL_COUNT.with(|count| count.set(count.get() + 1));
        let args = actual.values.as_slice();
        let mut entries = module.functions(&name.text).peekable();
        if entries.peek().is_none() {
            return Err(unknown(name));
        }
        let entries: Vec<_> = entries.collect();
        let mut eligible = entries
            .iter()
            .copied()
            .filter(|entry| entry.parameters.len() == args.len())
            .peekable();
        let Some(first) = eligible.next() else {
            return Err(argument_count(
                span,
                &format!("{}.{}", module.name(), name.text),
                args.len(),
                entries
                    .iter()
                    .map(|entry| (entry.parameters.len(), entry.parameters.len())),
            ));
        };
        if !actual.names.is_empty() && eligible.peek().is_none() {
            argument_names::check(actual, first.parameter_names, None)?;
        }
        // Both regex overloads have the same operation and result. Check the
        // pattern once and preserve the original argument diagnostics.
        let entry = first;
        if matches!(
            entry.operation,
            Operation::RegexIsMatch
                | Operation::RegexFind
                | Operation::RegexFindAll
                | Operation::RegexReplace
                | Operation::RegexSplit
        ) {
            let mut values = Vec::with_capacity(args.len());
            for (index, arg) in args.iter().enumerate() {
                let context = |error: Diagnostic| {
                    error.in_context(format!("関数 `{}.{name}`", module.name(), name = name.text))
                };
                let value = self
                    .expression(arg, false, Some(&Type::String))
                    .map_err(context)?;
                if index != 0 || value.ty != Type::Standard(PublicType::Regex) {
                    require_type(&value, &Type::String).map_err(|error| {
                        context(error.in_context(format!("{} 番目の引数", index + 1)))
                    })?;
                }
                values.push(value);
            }
            // The pattern type now identifies the signature. Never replace a type
            // error with a name error for an overload that would not be selected.
            if !actual.names.is_empty() {
                let selected = std::iter::once(first)
                    .chain(eligible)
                    .find(|candidate| language_type(candidate.parameters[0]) == values[0].ty)
                    .expect("regex overload for the checked pattern type");
                argument_names::check(actual, selected.parameter_names, None)?;
            }
            return Ok(collections::builtin(
                entry.operation,
                values,
                language_type(entry.result),
                span,
            ));
        }
        // The range overloads differ only in their numeric parameter types.
        // Keep unpromoted values here, then rank/promote each candidate as usual.
        let mut cache = if matches!(
            first.operation,
            Operation::MathMinInt | Operation::MathMaxInt | Operation::MathClampInt
        ) && eligible.peek().is_some()
            && args.iter().any(|arg| self.independent_math_argument(arg))
        {
            vec![None; args.len()]
        } else {
            Vec::new()
        };
        let resolved = overload::resolve(
            std::iter::once(first).chain(eligible),
            |entry| {
                let parameters = entry.parameters.iter().copied().map(language_type);
                Ok(overload::Match {
                    candidate: entry,
                    arguments: self
                        .check_overload_arguments(args, parameters, &mut cache, |arg| {
                            self.independent_math_argument(arg)
                        })
                        .map_err(|error| {
                            error.in_context(format!("関数 `{}.{}`", module.name(), name.text))
                        })?,
                    arity: entry.parameters.len(),
                })
            },
            || {
                Diagnostic::new(
                    span,
                    format!(
                        "標準関数 `{}.{}` の引数の型に一致する定義がありません",
                        module.name(),
                        name.text
                    ),
                )
                .with_hint("標準ライブラリの関数リファレンスで、引数の型を確認してください")
            },
            span,
        )?;
        argument_names::check(actual, resolved.candidate.parameter_names, None)?;
        Ok(collections::builtin(
            resolved.candidate.operation,
            resolved.arguments.values,
            language_type(resolved.candidate.result),
            span,
        ))
    }

    pub(super) fn standard_builtin(
        &self,
        name: &Name,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<HirExpr>, Diagnostic> {
        let (op, ty) = match name.text.as_str() {
            "int" | "float" | "bool" | "str" => {
                return self.cast_builtin(name, args, span).map(Some);
            }
            "is_closed" => {
                let [value] = args else {
                    return Err(Diagnostic::new(
                        span,
                        "`is_closed()` には引数が1つ必要です".into(),
                    ));
                };
                let source = value;
                let receiver = self.receiver_value(source)?;
                if matches!(receiver.ty, Type::Stream(_))
                    || closeable::close_op(&receiver.ty).is_some()
                {
                    return Ok(Some(collections::builtin(
                        closeable::is_closed_op(&receiver.ty),
                        vec![receiver],
                        Type::Bool,
                        span,
                    )));
                }
                let conforms = match &receiver.ty {
                    ty if ty.member_nominal().is_some() => self
                        .world
                        .contracts
                        .implements_closeable(ty.member_nominal().unwrap()),
                    Type::Param(_) => {
                        self.receiver_contract(&receiver.ty, name)?
                            == Some(types::Contract::plain(closeable::ID))
                    }
                    _ => false,
                };
                if !conforms {
                    return Err(Diagnostic::new(
                        source.span,
                        format!(
                            "`is_closed()` には Closeable を実装した値またはストリームが必要です。引数の型は `{}` です",
                            receiver.ty
                        ),
                    ));
                }
                let signatures = self
                    .world
                    .contract_methods(closeable::ID, name)
                    .expect("predeclared Closeable method");
                return self
                    .method_call(
                        source,
                        receiver,
                        name,
                        signatures,
                        Some(types::Contract::plain(closeable::ID)),
                        &CallArguments::default(),
                        span,
                    )
                    .map(Some);
            }
            "input" if args.len() <= 1 => (Operation::Input, Type::String),
            "read_line" if args.is_empty() => {
                (Operation::ReadLine, Type::Optional(Box::new(Type::String)))
            }
            "input" | "read_line" => {
                return Err(Diagnostic::new(
                    span,
                    "コンソール入力関数の引数の個数が不正です".into(),
                ));
            }
            _ => return Ok(None),
        };
        let args = args
            .iter()
            .map(|expr| self.typed(expr, Type::String))
            .collect::<Result<_, _>>()?;
        Ok(Some(collections::builtin(op, args, ty, span)))
    }

    fn cast_builtin(&self, name: &Name, args: &[Expr], span: Span) -> Result<HirExpr, Diagnostic> {
        let [arg] = args else {
            return Err(Diagnostic::new(span, "変換には引数が1つ必要です".into()));
        };
        let mut value = self.expression(arg, false, None)?;
        let op = match (name.text.as_str(), &value.ty) {
            ("int", Type::Int | Type::Byte) => {
                promote(&mut value, &Type::Int);
                return Ok(value);
            }
            ("int", Type::Float | Type::String) => Operation::IntCast,
            ("float", Type::Float | Type::Int | Type::Byte) => {
                promote(&mut value, &Type::Float);
                return Ok(value);
            }
            ("float", Type::String) => Operation::FloatCast,
            ("bool", Type::Bool) | ("str", Type::String) => return Ok(value),
            ("bool", Type::Int | Type::Byte | Type::Float | Type::String | Type::Array(..)) => {
                Operation::BoolCast
            }
            ("str", _) if collections::print_tag(&value.ty).is_some() => Operation::StrCast,
            _ => {
                return Err(Diagnostic::new(
                    span,
                    format!("{} を `{}()` で変換できません", value.ty, name.text),
                ));
            }
        };
        let ty = fixed_builtin_result(&name.text, args.len()).expect("scalar conversion");
        let tag = collections::print_tag(&value.ty).unwrap_or(xb_abi::PRINT_ARRAY);
        Ok(collections::builtin(
            op,
            vec![value, collections::integer(tag, span)],
            ty,
            span,
        ))
    }
}
