use super::*;
use xb_abi::format::Style;
use xb_syntax::InterpolationPart;

impl Analyzer<'_, '_> {
    pub(super) fn interpolation(
        &self,
        parts: &[InterpolationPart],
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        let mut args = Vec::new();
        for part in parts {
            match part {
                InterpolationPart::Text(text) => push_text(&mut args, text, span),
                InterpolationPart::Value { expr, format } => {
                    self.push_formatted(&mut args, expr, format)?
                }
            }
        }
        Ok(collections::builtin(
            Operation::Format,
            args,
            Type::String,
            span,
        ))
    }

    pub(super) fn format_call(&self, args: &[Expr], span: Span) -> Result<HirExpr, Diagnostic> {
        let [pattern, values @ ..] = args else {
            return Err(Diagnostic::new(
                span,
                "`format()` には書式文字列が必要です".into(),
            ));
        };
        let pattern = self.expression(pattern, true, Some(&Type::String))?;
        require_type(&pattern, &Type::String)?;
        let ConstantValue::Text(template) = evaluate_constant(&pattern)? else {
            unreachable!()
        };
        let template = std::str::from_utf8(&template).expect("a string constant is UTF-8");
        let malformed =
            || Diagnostic::new(pattern.span, "書式文字列の置換フィールドが不正です".into());
        let wrong_arity = || {
            Diagnostic::new(
                span,
                "書式の置換フィールド数と引数の個数が一致しません".into(),
            )
        };
        let mut args = Vec::new();
        let mut text = String::new();
        let mut chars = template.chars().peekable();
        let mut values = values.iter();
        while let Some(ch) = chars.next() {
            match ch {
                '{' | '}' if chars.next_if_eq(&ch).is_some() => text.push(ch),
                '}' => return Err(malformed()),
                '{' => {
                    if !text.is_empty() {
                        push_text(&mut args, &text, span);
                        text.clear();
                    }
                    let mut field = String::new();
                    while chars.peek().is_some_and(|&ch| ch != '}') {
                        field.push(chars.next().unwrap());
                    }
                    if chars.next().is_none() {
                        return Err(malformed());
                    }
                    let format = if field.is_empty() {
                        ""
                    } else {
                        field.strip_prefix(':').ok_or_else(malformed)?
                    };
                    self.push_formatted(&mut args, values.next().ok_or_else(wrong_arity)?, format)?;
                }
                _ => text.push(ch),
            }
        }
        if values.next().is_some() {
            return Err(wrong_arity());
        }
        if !text.is_empty() {
            push_text(&mut args, &text, span);
        }
        Ok(collections::builtin(
            Operation::Format,
            args,
            Type::String,
            span,
        ))
    }

    fn push_formatted(
        &self,
        args: &mut Vec<HirExpr>,
        expr: &Expr,
        format: &str,
    ) -> Result<(), Diagnostic> {
        let value = self.expression(expr, false, None)?;
        let layout = matches!(value.ty, Type::Array(..) | Type::Struct(_))
            .then(|| self.debug_layout(&value.ty, &mut 256, 0));
        let tag = if layout.is_some() {
            xb_abi::PRINT_DEBUG
        } else {
            collections::print_tag(&value.ty).ok_or_else(|| {
                Diagnostic::new(expr.span, format!("{} を書式化できません", value.ty))
            })?
        };
        if !Style::parse(format).is_some_and(|style| style.accepts(tag)) {
            return Err(Diagnostic::new(
                expr.span,
                format!("書式 `{format}` は {} に使用できません", value.ty),
            ));
        }
        push_part(args, format, tag, value, layout.as_deref());
        Ok(())
    }

    // Layouts describe erased runtime values, including scalar types in arrays.
    fn debug_layout(&self, ty: &Type, budget: &mut usize, depth: usize) -> String {
        if depth >= 32 || *budget == 0 {
            return "_".into();
        }
        *budget -= 1;
        match ty {
            Type::Array(element, _) => {
                format!("[{}]", self.debug_layout(element, budget, depth + 1))
            }
            Type::Optional(inner) => format!("?{}", self.debug_layout(inner, budget, depth + 1)),
            Type::Struct(id) => {
                let fields = self
                    .world
                    .field_declarations(id)
                    .iter()
                    .map(|field| {
                        // Empty names reserve a physical slot without exposing its
                        // name or descending into its (possibly recursive) layout.
                        if field.private {
                            return ":_".into();
                        }
                        let ty = generics::substitute(&field.ty, &id.arguments);
                        format!(
                            "{}:{}",
                            field.name.text,
                            self.debug_layout(&ty, budget, depth + 1)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{{{}:{fields}}}", id.name)
            }
            Type::Int | Type::Byte | Type::Enum(_) => "i".into(),
            Type::Float => "f".into(),
            Type::Bool => "b".into(),
            Type::String => "s".into(),
            _ => "_".into(),
        }
    }
}

fn push_text(args: &mut Vec<HirExpr>, text: &str, span: Span) {
    push_part(
        args,
        "",
        xb_abi::PRINT_TEXT,
        collections::literal(text.as_bytes(), Type::String, span),
        None,
    );
}

fn push_part(
    args: &mut Vec<HirExpr>,
    format: &str,
    tag: i64,
    value: HirExpr,
    layout: Option<&str>,
) {
    let span = value.span;
    args.push(collections::literal(format.as_bytes(), Type::String, span));
    args.push(collections::integer(tag, span));
    args.push(value);
    args.push(if let Some(layout) = layout {
        collections::literal(layout.as_bytes(), Type::String, span)
    } else {
        collections::integer(0, span)
    });
}
