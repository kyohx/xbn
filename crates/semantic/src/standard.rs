use super::*;
use xb_abi::standard::{Module, PublicType, Type as ApiType};

pub(super) fn language_type(ty: ApiType) -> Type {
    match ty {
        ApiType::Void => Type::Void,
        ApiType::Int => Type::Int,
        ApiType::Float => Type::Float,
        ApiType::Bool => Type::Bool,
        ApiType::String => Type::String,
        ApiType::OptionalString => Type::Optional(Box::new(Type::String)),
        ApiType::OptionalInt => Type::Optional(Box::new(Type::Int)),
        ApiType::Bytes => Type::Bytes,
        ApiType::Strings => Type::Array(Box::new(Type::String), 1),
        ApiType::StringDict => Type::Dict(Box::new(Type::String), Box::new(Type::String)),
        ApiType::StringArraysDict => Type::Dict(
            Box::new(Type::String),
            Box::new(language_type(ApiType::Strings)),
        ),
        ApiType::Public(ty) => Type::Standard(ty),
    }
}

impl Analyzer<'_, '_> {
    pub(super) fn standard_call(
        &self,
        module: Module,
        name: &Name,
        args: &[Expr],
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        let mut entries = module.functions(&name.text).peekable();
        if entries.peek().is_none() {
            return Err(unknown(name));
        }
        let mut matches = Vec::new();
        for entry in entries.filter(|entry| entry.parameters.len() == args.len()) {
            let result = args
                .iter()
                .zip(entry.parameters)
                .map(|(arg, &parameter)| {
                    let ty = language_type(parameter);
                    let mut value = self.expression(arg, false, Some(&ty))?;
                    let converted = value.ty != ty;
                    promote(&mut value, &ty);
                    require_type(&value, &ty)?;
                    Ok((value, converted))
                })
                .collect::<Result<Vec<_>, Diagnostic>>();
            matches.push((entry, result));
        }
        if matches.len() == 1 {
            let (entry, values) = matches.pop().unwrap();
            return Ok(collections::builtin(
                entry.operation,
                values?.into_iter().map(|(value, _)| value).collect(),
                language_type(entry.result),
                span,
            ));
        }
        let mut resolved = matches
            .into_iter()
            .filter_map(|(entry, values)| {
                values.ok().map(|values| {
                    let (args, ranks): (Vec<_>, Vec<_>) = values.into_iter().unzip();
                    (entry, args, ranks)
                })
            })
            .collect::<Vec<_>>();
        let mut best = resolved
            .iter()
            .enumerate()
            .filter(|(index, (_, _, ranks))| {
                !resolved
                    .iter()
                    .enumerate()
                    .any(|(other, (_, _, other_ranks))| {
                        index != &other && preferred(other_ranks, args.len(), ranks, args.len())
                    })
            });
        let Some((index, _)) = best.next() else {
            return Err(Diagnostic {
                span,
                message: "引数の個数と型に一致する標準関数がありません".into(),
            });
        };
        if best.next().is_some() {
            return Err(ambiguous(span));
        }
        let (entry, args, _) = resolved.swap_remove(index);
        Ok(collections::builtin(
            entry.operation,
            args,
            language_type(entry.result),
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
                    return Err(Diagnostic {
                        span,
                        message: "`is_closed()` には引数が1つ必要です".into(),
                    });
                };
                let value = self.expression(value, false, None)?;
                use PublicType::{File, TcpListener, TcpStream, UdpSocket};
                if !matches!(
                    value.ty,
                    Type::Stream(_) | Type::Standard(File | TcpStream | TcpListener | UdpSocket)
                ) {
                    return Err(Diagnostic {
                        span: value.span,
                        message: format!(
                            "`is_closed()` にはストリーム、ファイルハンドル、ソケットのいずれかが必要です。引数の型は `{}` です",
                            value.ty
                        ),
                    });
                }
                return Ok(Some(collections::builtin(
                    Operation::IsClosed,
                    vec![value],
                    Type::Bool,
                    span,
                )));
            }
            "input" if args.len() <= 1 => (Operation::Input, Type::String),
            "read_line" if args.is_empty() => {
                (Operation::ReadLine, Type::Optional(Box::new(Type::String)))
            }
            "input" | "read_line" => {
                return Err(Diagnostic {
                    span,
                    message: "コンソール入力関数の引数の個数が不正です".into(),
                });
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
            return Err(Diagnostic {
                span,
                message: "変換には引数が1つ必要です".into(),
            });
        };
        let mut value = self.expression(arg, false, None)?;
        let (op, ty) = match (name.text.as_str(), &value.ty) {
            ("int", Type::Int | Type::Byte) => {
                promote(&mut value, &Type::Int);
                return Ok(value);
            }
            ("int", Type::Float | Type::String) => (Operation::IntCast, Type::Int),
            ("float", Type::Float | Type::Int | Type::Byte) => {
                promote(&mut value, &Type::Float);
                return Ok(value);
            }
            ("float", Type::String) => (Operation::FloatCast, Type::Float),
            ("bool", Type::Bool) | ("str", Type::String) => return Ok(value),
            ("bool", Type::Int | Type::Byte | Type::Float | Type::String | Type::Array(..)) => {
                (Operation::BoolCast, Type::Bool)
            }
            ("str", _) if collections::print_tag(&value.ty).is_some() => {
                (Operation::StrCast, Type::String)
            }
            _ => {
                return Err(Diagnostic {
                    span,
                    message: format!("{} を `{}()` で変換できません", value.ty, name.text),
                });
            }
        };
        let tag = collections::print_tag(&value.ty).unwrap_or(xb_abi::PRINT_ARRAY);
        Ok(collections::builtin(
            op,
            vec![value, collections::integer(tag, span)],
            ty,
            span,
        ))
    }
}
