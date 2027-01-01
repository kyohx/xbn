use crate::lexer::{Kind, Token, lex, lex_with_nesting};
use crate::limits::{self, Limit, MAX_AST_DEPTH, MAX_NESTING};
use crate::{
    ArgumentName, BinaryOp, CallArguments, Case, Catch, Comparison, Constructor, ContractRef,
    Declaration, Diagnostic, Expr, ExprKind, Function, IfBranch, InterpolationPart, Item, Name,
    Parameter, Program, Span, Stmt, StmtKind, Type, UnaryOp,
};

pub fn parse(source: &str) -> Result<Program, Diagnostic> {
    // Debug parser frames are larger than release frames. Do not depend on the
    // caller's stack (Windows executables may have only 1 MiB by default).
    limits::check_source(source)?;
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("xbn-parser".into())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, || {
                Parser {
                    source,
                    tokens: lex(source)?,
                    cursor: 0,
                    nesting: 0,
                    ast_base: 2,
                }
                .program()
            })
            .map_err(|error| {
                Diagnostic::new(
                    Span { start: 0, end: 0 },
                    format!("解析用スレッドを作成できません: {error}"),
                )
            })?;
        match worker.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

struct Parser<'source> {
    source: &'source str,
    tokens: Vec<Token>,
    cursor: usize,
    nesting: usize,
    ast_base: usize,
}

impl Parser<'_> {
    fn nested<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<T, Diagnostic> {
        if self.nesting == MAX_NESTING {
            return Err(Limit::Nesting.diagnostic(self.current().span));
        }
        self.nesting += 1;
        let result = parse(self);
        self.nesting -= 1;
        result
    }

    // Reserve the new AST parent before descending into any of its children.
    fn child<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<T, Diagnostic> {
        if self.ast_base + 1 >= MAX_AST_DEPTH {
            return Err(Limit::AstDepth.diagnostic(self.current().span));
        }
        self.ast_base += 1;
        let result = parse(self);
        self.ast_base -= 1;
        result
    }

    fn expr(&self, span: Span, kind: ExprKind) -> Result<Expr, Diagnostic> {
        limits::check_expr(&kind, self.ast_base, span)?;
        Ok(Expr { span, kind })
    }

    fn program(&mut self) -> Result<Program, Diagnostic> {
        self.skip_newlines();
        let start = self.current().span;
        let mut items = Vec::new();
        let mut end = start;
        while self.current().kind != Kind::Eof {
            let item = match self.current().kind {
                Kind::Import => {
                    self.import_items(&mut items)?;
                    end = self.tokens[self.cursor - 1].span;
                    if self.current().kind != Kind::Eof {
                        self.line_end()?;
                    }
                    continue;
                }
                Kind::Let | Kind::Const => Item::Declaration(self.declaration()?),
                Kind::Struct => self.struct_item()?,
                Kind::Enum => self.enum_item()?,
                Kind::Alias => self.alias()?,
                Kind::Pub if self.tokens[self.cursor + 1].kind == Kind::Alias => self.alias()?,
                Kind::Pub if self.tokens[self.cursor + 1].kind == Kind::Enum => self.enum_item()?,
                Kind::Pub if self.tokens[self.cursor + 1].kind == Kind::Struct => {
                    self.struct_item()?
                }
                Kind::Ident if self.at_word("interface") => self.interface_item()?,
                Kind::Pub if self.word_at(self.cursor + 1, "interface") => self.interface_item()?,
                Kind::Func | Kind::Pub => Item::Function(self.function()?),
                _ => return Err(self.expected("トップレベル宣言")),
            };
            items.push(item);
            end = self.tokens[self.cursor - 1].span;
            if self.current().kind != Kind::Eof {
                self.line_end()?;
            }
        }
        Ok(Program {
            span: start.through(end),
            items,
        })
    }

    fn import_items(&mut self, items: &mut Vec<Item>) -> Result<(), Diagnostic> {
        let keyword_end = self.current().span.end;
        self.cursor += 1;
        let grouped = self.take(Kind::LeftParen);
        if grouped && !self.source.as_bytes().get(keyword_end)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
        {
            return Err(Diagnostic::new(self.tokens[self.cursor - 1].span,
                "`import` と `(` の間には空白が必要です".into()));
        }
        let mut first = true;
        loop {
            items.push(Item::Import(
                self.import_item((first && !grouped).then_some(keyword_end))?,
            ));
            first = false;
            if !self.take(Kind::Comma) || (grouped && self.current().kind == Kind::RightParen) {
                break;
            }
        }
        if grouped {
            self.expect(Kind::RightParen, "`)`")?;
        }
        Ok(())
    }

    fn import_item(&mut self, keyword_end: Option<usize>) -> Result<crate::Import, Diagnostic> {
        use crate::ImportSelection;
        let kind = if self.take(Kind::Dot) {
            let dot = self.tokens[self.cursor - 1].span;
            if let Some(keyword_end) = keyword_end
                && !self
                    .source
                    .as_bytes()
                    .get(keyword_end)
                    .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
            {
                return Err(
                    Diagnostic::new(dot, "`import` と `.` の間には空白が必要です".into())
                        .with_hint("`import .名前` と書いてください"),
                );
            }
            if self.current().kind == Kind::Dot {
                return Err(Diagnostic::new(
                    self.current().span,
                    "複数のドットによる import の階層指定は未対応です".into(),
                )
                .with_hint("ローカルモジュールは `import .名前` と書いてください"));
            }
            if self.current().kind == Kind::Ident && self.current().span.start != dot.end {
                return Err(Diagnostic::new(
                    self.current().span,
                    "`.` とモジュール名の間に空白やコメントは書けません".into(),
                )
                .with_hint("`import .名前` と書いてください"));
            }
            crate::ImportKind::Local
        } else {
            crate::ImportKind::Standard
        };
        let name = self.name()?;
        let selection = if self.take(Kind::LeftBracket) {
            let selected = if self.take(Kind::Star) {
                ImportSelection::All(self.tokens[self.cursor - 1].span)
            } else {
                let mut names = vec![self.member_name()?];
                while self.take(Kind::Comma) && self.current().kind != Kind::RightBracket {
                    names.push(self.member_name()?);
                }
                ImportSelection::Names(names)
            };
            self.expect(Kind::RightBracket, "`]`")?;
            selected
        } else {
            ImportSelection::Module
        };
        Ok(crate::Import {
            name,
            kind,
            selection,
        })
    }

    fn alias(&mut self) -> Result<Item, Diagnostic> {
        let public = self.take(Kind::Pub);
        self.expect(Kind::Alias, "`alias`")?;
        let name = self.name()?;
        self.expect(Kind::Equal, "`=`")?;
        Ok(Item::Alias {
            name,
            public,
            ty: self.ty()?,
        })
    }

    // The three contextual words keep their old meaning as ordinary names outside
    // the declaration positions that introduce interfaces.
    fn word_at(&self, cursor: usize, word: &str) -> bool {
        self.tokens
            .get(cursor)
            .is_some_and(|token| token.kind == Kind::Ident && self.text(*token) == word)
    }

    fn at_word(&self, word: &str) -> bool {
        self.word_at(self.cursor, word)
    }

    fn interface_item(&mut self) -> Result<Item, Diagnostic> {
        let public = self.take(Kind::Pub);
        let opening = self.current().span;
        self.cursor += 1; // interface
        let name = self.name()?;
        let (type_params, constraints) = self.type_params()?;
        if let Some(bound) = constraints.iter().flatten().next() {
            return Err(Diagnostic::new(
                bound.span,
                "インターフェース自身の型パラメータには型制約を指定できません".into(),
            ));
        }
        self.line_end()?;
        let mut methods = Vec::new();
        while !self.at_word("endinterface") {
            match self.current().kind {
                Kind::Eof => {
                    return Err(self.expected("`endinterface`").with_related(Some(opening)));
                }
                Kind::Func => methods.push(self.child(|p| {
                    let method = p.function_signature()?;
                    if let Some(first) = method.type_params.first() {
                        return Err(Diagnostic::new(
                            first.span,
                            "契約のメソッドに型パラメータは指定できません".into(),
                        ));
                    }
                    Ok(method)
                })?),
                _ => {
                    return Err(Diagnostic::new(
                        self.current().span,
                        "インターフェース内には `func` のシグネチャだけを書いてください".into(),
                    ));
                }
            }
            self.line_end()?;
        }
        self.cursor += 1; // endinterface
        Ok(Item::Interface {
            name,
            public,
            type_params,
            methods,
        })
    }

    // Store the normalized qualified spelling, not intervening trivia.
    fn contract_name(&mut self) -> Result<ContractRef, Diagnostic> {
        let mut name = self.name()?;
        if self.take(Kind::Dot) {
            let member = self.name()?;
            name.text.push('.');
            name.text.push_str(&member.text);
            name.span = name.span.through(member.span);
        }
        let arguments = if self.take(Kind::LeftBracket) {
            if self.current().kind == Kind::RightBracket {
                return Err(self.expected("型"));
            }
            self.list_until(Kind::RightBracket, "`]`", |parser| parser.child(Self::ty))?
        } else {
            Vec::new()
        };
        Ok(ContractRef { name, arguments })
    }

    fn struct_item(&mut self) -> Result<Item, Diagnostic> {
        let public = self.take(Kind::Pub);
        self.expect(Kind::Struct, "`struct`")?;
        let name = self.name()?;
        let (type_params, constraints) = self.type_params()?;
        let mut implements = Vec::new();
        if self.at_word("implements") {
            if !type_params.is_empty() {
                return Err(Diagnostic::new(
                    self.current().span,
                    "ジェネリック構造体には `implements` を指定できません".into(),
                ));
            }
            self.cursor += 1;
            loop {
                implements.push(self.contract_name()?);
                if !self.take(Kind::Comma) {
                    break;
                }
            }
        }
        self.line_end()?;
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        let mut constructor = None;
        while !self.take(Kind::EndStruct) {
            if self.current().kind == Kind::Eof {
                return Err(self
                    .expected("`endstruct`")
                    .with_related(self.opening(Kind::EndStruct)));
            }
            // Keep `private` contextual: `private: int` still names a public field.
            let token = self.current();
            let private = token.kind == Kind::Ident
                && self.text(token) == "private"
                && self.tokens[self.cursor + 1].kind != Kind::Colon;
            if private {
                self.cursor += 1;
            }
            let token = self.current();
            let property = token.kind == Kind::Ident
                && self.text(token) == "property"
                && self.tokens[self.cursor + 1].kind == Kind::Func;
            if token.kind == Kind::Ident
                && self.text(token) == "init"
                && self.tokens[self.cursor + 1].kind != Kind::Colon
            {
                if private || constructor.is_some() {
                    return Err(Diagnostic::new(
                        token.span,
                        if private {
                            "コンストラクターに修飾子は指定できません"
                        } else {
                            "コンストラクターは構造体に1つだけ宣言できます"
                        }
                        .into(),
                    ));
                }
                constructor = Some(Box::new(self.child(Self::constructor)?));
                self.line_end()?;
                continue;
            }
            if token.kind == Kind::Ident
                && self.text(token) == "constructor"
                && self.tokens[self.cursor + 1].kind == Kind::LeftParen
            {
                return Err(Diagnostic::new(
                    token.span,
                    "コンストラクターは `init(...) … endinit` と宣言してください".into(),
                ));
            }
            if token.kind == Kind::Func || property {
                if property {
                    self.cursor += 1;
                }
                let mut method = self.child(Self::function)?;
                method.property = property;
                method.private = private;
                methods.push(method);
                self.line_end()?;
                continue;
            }
            if token.kind == Kind::Pub {
                return Err(Diagnostic::new(
                    token.span,
                    "`pub` は構造体のメンバーに指定できません".into(),
                ));
            }
            if token.kind == Kind::Ident
                && self.tokens[self.cursor + 1].kind != Kind::Colon
                && matches!(self.text(token), "static" | "property" | "private")
            {
                return Err(Diagnostic::new(
                    token.span,
                    format!("構造体内の `{}` 宣言には対応していません", self.text(token)),
                ));
            }
            if !methods.is_empty() || constructor.is_some() {
                return Err(Diagnostic::new(
                    token.span,
                    "フィールドはすべてのメソッドより前に宣言してください".into(),
                ));
            }
            let name = self.name()?;
            self.expect(Kind::Colon, "`:`")?;
            let ty = self.ty()?;
            let default = self
                .take(Kind::Equal)
                .then(|| self.expression(0))
                .transpose()?;
            fields.push(Parameter {
                private,
                name,
                ty,
                default,
            });
            self.line_end()?;
        }
        Ok(Item::Struct {
            name,
            type_params,
            constraints,
            implements,
            public,
            fields,
            methods,
            constructor,
        })
    }

    fn enum_item(&mut self) -> Result<Item, Diagnostic> {
        let public = self.take(Kind::Pub);
        self.expect(Kind::Enum, "`enum`")?;
        let name = self.name()?;
        self.line_end()?;
        let mut members = Vec::new();
        while !self.take(Kind::EndEnum) {
            if self.current().kind == Kind::Eof {
                return Err(self
                    .expected("`endenum`")
                    .with_related(self.opening(Kind::EndEnum)));
            }
            let name = self.name()?;
            let value = self
                .take(Kind::Equal)
                .then(|| self.expression(0))
                .transpose()?;
            members.push((name, value));
            self.line_end()?;
        }
        Ok(Item::Enum {
            name,
            public,
            members,
        })
    }

    fn function(&mut self) -> Result<Function, Diagnostic> {
        let mut function = self.function_signature()?;
        self.line_end()?;
        function.statements = self.nested(|p| p.body_inner(&[Kind::EndFunc], true))?;
        self.expect(Kind::EndFunc, "`endfunc`")?;
        Ok(function)
    }

    fn function_signature(&mut self) -> Result<Function, Diagnostic> {
        let public = self.take(Kind::Pub);
        self.expect(Kind::Func, "`func`")?;
        let name = self.name()?;
        let (type_params, constraints) = self.type_params()?;
        let params = self.parameters()?;
        let result = self.take(Kind::Arrow).then(|| self.ty()).transpose()?;
        Ok(Function {
            private: false,
            property: false,
            name,
            type_params,
            constraints,
            public,
            params,
            result,
            statements: Vec::new(),
        })
    }

    fn parameters(&mut self) -> Result<Vec<Parameter>, Diagnostic> {
        self.parenthesized_list(|parser| {
            let name = parser.name()?;
            parser.expect(Kind::Colon, "`:`")?;
            let ty = parser.ty()?;
            let default = parser
                .take(Kind::Equal)
                .then(|| parser.expression(0))
                .transpose()?;
            Ok(Parameter {
                private: false,
                name,
                ty,
                default,
            })
        })
    }

    fn constructor(&mut self) -> Result<Constructor, Diagnostic> {
        let name = self.name()?;
        if self.current().kind != Kind::LeftParen {
            return Err(Diagnostic::new(
                self.current().span,
                "コンストラクターに名前は指定できません。init(引数) と書いてください".into(),
            ));
        }
        let params = self.parameters()?;
        if self.current().kind == Kind::Arrow {
            return Err(Diagnostic::new(
                self.current().span,
                "コンストラクターに戻り値型は指定できません".into(),
            ));
        }
        self.line_end()?;
        // Both keywords are contextual: existing functions/fields may use these names.
        self.nested(|p| {
            let mut statements = Vec::new();
            loop {
                let t = p.current();
                if t.kind == Kind::Ident
                    && p.text(t) == "endinit"
                    && matches!(p.tokens[p.cursor + 1].kind, Kind::Newline | Kind::Eof)
                {
                    p.cursor += 1;
                    return Ok(Constructor {
                        end: t.span,
                        body: Function {
                            name,
                            params,
                            statements,
                            type_params: vec![],
                            constraints: vec![],
                            result: None,
                            public: false,
                            private: false,
                            property: false,
                        },
                    });
                }
                let old_end = t.kind == Kind::Ident
                    && p.text(t) == "endconstructor"
                    && matches!(p.tokens[p.cursor + 1].kind, Kind::Newline | Kind::Eof);
                if old_end
                    || t.kind == Kind::Eof
                    || t.kind == Kind::EndStruct
                    || is_block_end(t.kind)
                {
                    return Err(p.expected("`endinit`").with_related(Some(name.span)));
                }
                statements.push(p.body_statement(true)?);
                p.line_end()?;
            }
        })
    }

    fn type_params(&mut self) -> Result<(Vec<Name>, Vec<Option<ContractRef>>), Diagnostic> {
        let mut params = Vec::new();
        let mut constraints = Vec::new();
        if self.take(Kind::LeftBracket) {
            loop {
                params.push(self.name()?);
                if self.take(Kind::Colon) {
                    let bound = self.contract_name()?;
                    // Most declarations need no separate allocation for bounds.
                    constraints.resize(params.len() - 1, None);
                    constraints.push(Some(bound));
                }
                if !self.take(Kind::Comma) {
                    break;
                }
            }
            self.expect(Kind::RightBracket, "`]`")?;
            if !constraints.is_empty() {
                constraints.resize(params.len(), None);
            }
        }
        Ok((params, constraints))
    }

    fn call_arguments(
        &mut self,
        mut value: impl FnMut(&mut Self) -> Result<Expr, Diagnostic>,
    ) -> Result<CallArguments, Diagnostic> {
        let mut names = Vec::new();
        let mut index = 0;
        let values = self.parenthesized_list(|parser| {
            // Only the top level of an actual argument accepts a name prefix.
            // A few standard parameters (e.g. net.tcp_read's stream) are type keywords.
            if parser
                .tokens
                .get(parser.cursor + 1)
                .is_some_and(|token| token.kind == Kind::Equal)
                && matches!(parser.current().kind, Kind::Ident | Kind::Stream)
            {
                let name = parser.member_name()?;
                let equal = parser.expect(Kind::Equal, "`=`")?.span;
                names.push(ArgumentName { index, name, equal });
            }
            index += 1;
            value(parser)
        })?;
        Ok(CallArguments { values, names })
    }

    fn parenthesized_list<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<Vec<T>, Diagnostic> {
        self.expect(Kind::LeftParen, "`(`")?;
        self.list_until(Kind::RightParen, "`)`", &mut item)
    }

    fn list_until<T>(
        &mut self,
        end: Kind,
        label: &str,
        item: impl FnMut(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<Vec<T>, Diagnostic> {
        self.nested(|parser| parser.list_until_inner(end, label, item))
    }

    fn list_until_inner<T>(
        &mut self,
        end: Kind,
        label: &str,
        mut item: impl FnMut(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<Vec<T>, Diagnostic> {
        let mut items = Vec::new();
        if !self.take(end) {
            loop {
                if self.current().kind == Kind::Eof {
                    return Err(self.expected(label).with_related(self.opening(end)));
                }
                items.push(item(self)?);
                if !self.take(Kind::Comma) {
                    break;
                }
            }
            self.expect(end, label)?;
        }
        Ok(items)
    }

    fn ty(&mut self) -> Result<Type, Diagnostic> {
        let shared = self.take(Kind::BitAnd);
        let mut ty = if self.take(Kind::Int) {
            Type::Int
        } else if self.take(Kind::Float) {
            Type::Float
        } else if self.take(Kind::Bool) {
            Type::Bool
        } else if self.take(Kind::Str) {
            Type::String
        } else if self.take(Kind::Byte) {
            Type::Byte
        } else if self.take(Kind::Bytes) {
            Type::Bytes
        } else if matches!(self.current().kind, Kind::Dict | Kind::Set) {
            let dict = self.take(Kind::Dict);
            if !dict {
                self.expect(Kind::Set, "`set`")?;
            }
            self.expect(Kind::LeftBracket, "`[`")?;
            self.nested(|parser| {
                let key = Box::new(parser.child(Self::ty)?);
                let ty = if dict {
                    parser.expect(Kind::Comma, "`,`")?;
                    Type::Dict(key, Box::new(parser.child(Self::ty)?))
                } else {
                    Type::Set(key)
                };
                parser.expect(Kind::RightBracket, "`]`")?;
                Ok(ty)
            })?
        } else if self.take(Kind::Stream) {
            self.expect(Kind::LeftBracket, "`[`")?;
            let element = self.nested(|parser| parser.child(Self::ty))?;
            self.expect(Kind::RightBracket, "`]`")?;
            Type::Stream(Box::new(element))
        } else if self.take(Kind::Func) {
            let params = self.parenthesized_list(|parser| parser.child(Self::ty))?;
            let result = self
                .take(Kind::Arrow)
                .then(|| self.nested(|parser| parser.child(Self::ty)).map(Box::new))
                .transpose()?;
            Type::Function(params, result)
        } else if self.take(Kind::LeftParen) {
            let ty = self.nested(Self::ty)?;
            self.expect(Kind::RightParen, "`)`")?;
            ty
        } else if self.current().kind == Kind::Ident {
            let first = self.name()?;
            let (module, name) = if self.take(Kind::Dot) {
                (Some(first), self.name()?)
            } else {
                (None, first)
            };
            let arguments = if self.current().kind == Kind::LeftBracket
                && !matches!(
                    self.tokens[self.cursor + 1].kind,
                    Kind::RightBracket | Kind::Comma
                ) {
                self.cursor += 1;
                self.list_until(Kind::RightBracket, "`]`", |parser| parser.child(Self::ty))?
            } else {
                Vec::new()
            };
            Type::Named {
                module,
                name,
                arguments,
            }
        } else {
            return Err(self.expected("型"));
        };
        if shared {
            ty = Type::SharedStruct(Box::new(ty));
        }
        loop {
            if self.take(Kind::Question) {
                limits::check_type(&ty, self.ast_base + 1, self.current().span)?;
                ty = Type::Optional(Box::new(ty));
                continue;
            }
            if !self.take(Kind::LeftBracket) {
                break;
            }
            let rank = self.nested(|parser| {
                let mut rank = 1;
                while parser.take(Kind::Comma) {
                    rank += 1;
                }
                parser.expect(Kind::RightBracket, "`]`")?;
                Ok(rank)
            })?;
            limits::check_type(&ty, self.ast_base + 1, self.current().span)?;
            ty = Type::Array(Box::new(ty), rank);
        }
        limits::check_type(&ty, self.ast_base, self.current().span)?;
        Ok(ty)
    }

    fn declaration(&mut self) -> Result<Declaration, Diagnostic> {
        let constant = self.current().kind == Kind::Const;
        self.cursor += 1;
        let name = self.name()?;
        let annotation = self.take(Kind::Colon).then(|| self.ty()).transpose()?;
        self.expect(Kind::Equal, "`=`")?;
        Ok(Declaration {
            name,
            annotation,
            value: self.assigned_value()?,
            constant,
        })
    }

    fn body(&mut self, stops: &[Kind]) -> Result<Vec<Stmt>, Diagnostic> {
        self.nested(|parser| parser.body_inner(stops, false))
    }

    fn body_inner(&mut self, stops: &[Kind], functions: bool) -> Result<Vec<Stmt>, Diagnostic> {
        let mut statements = Vec::new();
        while self.current().kind != Kind::Eof && !stops.contains(&self.current().kind) {
            if is_block_end(self.current().kind) {
                break;
            }
            statements.push(self.body_statement(functions)?);
            self.line_end()?;
        }
        Ok(statements)
    }

    fn body_statement(&mut self, functions: bool) -> Result<Stmt, Diagnostic> {
        let token = self.current();
        if token.kind == Kind::Pub {
            return Err(Diagnostic::new(
                token.span,
                "関数内の宣言には pub を指定できません".into(),
            ));
        }
        if token.kind != Kind::Func {
            return self.statement();
        }
        if !functions {
            return Err(Diagnostic::new(
                token.span,
                "関数内関数は関数本体の直下に宣言してください".into(),
            ));
        }
        let f = self.child(Self::function)?;
        Ok(Stmt {
            span: token.span.through(self.tokens[self.cursor - 1].span),
            kind: StmtKind::NestedFunction(Box::new(f)),
        })
    }

    fn statement(&mut self) -> Result<Stmt, Diagnostic> {
        if self.ast_base >= MAX_AST_DEPTH {
            return Err(Limit::AstDepth.diagnostic(self.current().span));
        }
        self.ast_base += 1;
        let result = self.statement_inner();
        self.ast_base -= 1;
        result
    }

    fn statement_inner(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.current().span;
        let kind = match self.current().kind {
            Kind::Let | Kind::Const => StmtKind::Declare(self.declaration()?),
            Kind::Ident | Kind::Byte | Kind::Str | Kind::LeftParen | Kind::BitAnd => {
                let expr = self.expression(0)?;
                let operator = match self.current().kind {
                    Kind::PlusEqual => Some(BinaryOp::Add),
                    Kind::MinusEqual => Some(BinaryOp::Subtract),
                    Kind::StarEqual => Some(BinaryOp::Multiply),
                    Kind::SlashEqual => Some(BinaryOp::Divide),
                    _ => None,
                };
                let assign = if operator.is_some() {
                    self.cursor += 1;
                    true
                } else {
                    self.take(Kind::Equal)
                };
                if assign {
                    StmtKind::Assign {
                        target: expr,
                        value: self.assigned_value()?,
                        operator,
                    }
                } else if matches!(
                    expr.kind,
                    ExprKind::Call { .. } | ExprKind::SharedStruct(_) | ExprKind::Member { .. }
                ) {
                    StmtKind::Call(expr)
                } else {
                    return Err(Diagnostic::new(
                        expr.span,
                        "代入または呼び出し文が必要です".into(),
                    ));
                }
            }
            Kind::Throw => {
                self.cursor += 1;
                StmtKind::Throw(self.expression(0)?)
            }
            Kind::Try => self.try_statement()?,
            Kind::With => {
                self.cursor += 1;
                let name = self.name()?;
                self.expect(Kind::Equal, "`=`")?;
                let resource = self.expression(0)?;
                self.line_end()?;
                let body = self.body(&[Kind::EndWith])?;
                self.expect(Kind::EndWith, "`endwith`")?;
                StmtKind::With {
                    name,
                    resource,
                    body,
                }
            }
            Kind::Yield => {
                self.cursor += 1;
                StmtKind::Yield(self.expression(0)?)
            }
            Kind::Return => {
                self.cursor += 1;
                let value = (!matches!(self.current().kind, Kind::Newline | Kind::Eof))
                    .then(|| self.expression(0))
                    .transpose()?;
                StmtKind::Return(value)
            }
            Kind::Print => {
                self.cursor += 1;
                StmtKind::Print(self.call_arguments(|parser| parser.expression(0))?)
            }
            Kind::If => {
                let mut branches = Vec::new();
                loop {
                    self.cursor += 1;
                    let condition = self.expression(0)?;
                    self.expect(Kind::Then, "`then`")?;
                    self.line_end()?;
                    let body = self.body(&[Kind::ElseIf, Kind::Else, Kind::EndIf])?;
                    branches.push(IfBranch { condition, body });
                    if self.current().kind != Kind::ElseIf {
                        break;
                    }
                }
                let else_body = if self.take(Kind::Else) {
                    self.line_end()?;
                    self.body(&[Kind::EndIf])?
                } else {
                    Vec::new()
                };
                self.expect(Kind::EndIf, "`endif`")?;
                StmtKind::If {
                    branches,
                    else_body,
                }
            }
            Kind::While => {
                self.cursor += 1;
                let condition = self.expression(0)?;
                self.line_end()?;
                let body = self.body(&[Kind::EndWhile])?;
                self.expect(Kind::EndWhile, "`endwhile`")?;
                StmtKind::While { condition, body }
            }
            Kind::For => {
                self.cursor += 1;
                let name = self.name()?;
                if self.take(Kind::In) {
                    let iterable = self.expression(0)?;
                    self.line_end()?;
                    let body = self.body(&[Kind::Next])?;
                    self.expect(Kind::Next, "`next`")?;
                    StmtKind::ForIn {
                        name,
                        iterable,
                        body,
                    }
                } else {
                    self.expect(Kind::Equal, "`=`")?;
                    let start = self.expression(0)?;
                    self.expect(Kind::To, "`to`")?;
                    let end = self.expression(0)?;
                    let step = self
                        .take(Kind::Step)
                        .then(|| self.expression(0))
                        .transpose()?;
                    self.line_end()?;
                    let body = self.body(&[Kind::Next])?;
                    self.expect(Kind::Next, "`next`")?;
                    StmtKind::For {
                        name,
                        start,
                        end,
                        step,
                        body,
                    }
                }
            }
            Kind::Break => {
                self.cursor += 1;
                StmtKind::Break
            }
            Kind::Continue => {
                self.cursor += 1;
                StmtKind::Continue
            }
            Kind::Switch => self.switch_statement()?,
            _ => return Err(self.expected("文")),
        };
        Ok(Stmt {
            span: start.through(self.tokens[self.cursor - 1].span),
            kind,
        })
    }

    fn try_statement(&mut self) -> Result<StmtKind, Diagnostic> {
        self.expect(Kind::Try, "`try`")?;
        self.line_end()?;
        let delimiters = [Kind::Catch, Kind::Finally, Kind::EndTry];
        let body = self.body(&delimiters)?;
        let mut catches = Vec::new();
        while self.take(Kind::Catch) {
            let name = self.name()?;
            let ty = self.take(Kind::Colon).then(|| self.ty()).transpose()?;
            self.line_end()?;
            catches.push(Catch {
                name,
                ty,
                body: self.body(&delimiters)?,
            });
        }
        let finally = if self.take(Kind::Finally) {
            self.line_end()?;
            Some(self.body(&[Kind::EndTry])?)
        } else {
            None
        };
        if catches.is_empty() && finally.is_none() {
            return Err(self.expected("`catch` または `finally`"));
        }
        self.expect(Kind::EndTry, "`endtry`")?;
        Ok(StmtKind::Try {
            body,
            catches,
            finally,
        })
    }

    fn switch_statement(&mut self) -> Result<StmtKind, Diagnostic> {
        self.expect(Kind::Switch, "`switch`")?;
        let target = self.expression(0)?;
        self.line_end()?;
        let mut cases = Vec::new();
        let mut fallback = Vec::new();
        while self.take(Kind::Case) {
            if self.take(Kind::Else) {
                self.line_end()?;
                fallback = self.body(&[Kind::Case, Kind::EndSwitch])?;
                break;
            }
            let mut candidates = vec![self.expression(0)?];
            while self.take(Kind::Comma) {
                candidates.push(self.expression(0)?);
            }
            self.line_end()?;
            let body = self.body(&[Kind::Case, Kind::EndSwitch])?;
            cases.push(Case { candidates, body });
        }
        self.expect(Kind::EndSwitch, "`endswitch`")?;
        Ok(StmtKind::Switch {
            target,
            cases,
            fallback,
        })
    }

    fn expression(&mut self, min_bp: u8) -> Result<Expr, Diagnostic> {
        let mut lhs = self.prefix()?;
        loop {
            let start = lhs.span;
            if matches!(
                self.current().kind,
                Kind::LeftParen | Kind::Dot | Kind::LeftBracket
            ) {
                limits::check_expr(&lhs.kind, self.ast_base + 1, start)?;
            }
            let kind = if self.current().kind == Kind::LeftParen {
                let args =
                    self.call_arguments(|parser| parser.child(|parser| parser.expression(0)))?;
                ExprKind::Call {
                    target: Box::new(lhs),
                    args,
                }
            } else if self.take(Kind::Dot) {
                ExprKind::Member {
                    target: Box::new(lhs),
                    name: self.member_name()?,
                }
            } else if self.take(Kind::LeftBracket) {
                let checkpoint = self.cursor;
                let types = match self
                    .list_until(Kind::RightBracket, "`]`", |parser| parser.child(Self::ty))
                {
                    Ok(types) => Some(types),
                    Err(error) if error.limit.is_some() => return Err(error),
                    Err(_) => None,
                };
                let type_end = self.cursor;
                self.cursor = checkpoint;
                let indices = match self.list_until(Kind::RightBracket, "`]`", |parser| {
                    parser.child(|parser| parser.expression(0))
                }) {
                    Ok(indices) => indices,
                    Err(_) if types.is_some() => {
                        self.cursor = type_end;
                        Vec::new()
                    }
                    Err(error) => return Err(error),
                };
                ExprKind::Index {
                    target: Box::new(lhs),
                    indices,
                    type_args: types,
                }
            } else {
                break;
            };
            lhs = self.expr(start.through(self.tokens[self.cursor - 1].span), kind)?;
        }
        let mut compared = false;
        while let Some((op, bp)) = infix(self.current().kind) {
            if bp < min_bp {
                break;
            }
            if matches!(op, BinaryOp::Compare(_)) {
                if compared {
                    return Err(Diagnostic::new(
                        self.current().span,
                        "比較演算子は連鎖できません".into(),
                    ));
                }
                compared = true;
            }
            self.cursor += 1;
            limits::check_expr(&lhs.kind, self.ast_base + 1, lhs.span)?;
            let rhs = self.nested(|parser| {
                parser.child(|parser| {
                    parser.expression(
                        bp + u8::from(!matches!(op, BinaryOp::Coalesce | BinaryOp::Power)),
                    )
                })
            })?;
            lhs = self.expr(
                lhs.span.through(rhs.span),
                ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
            )?;
        }
        Ok(lhs)
    }

    fn prefix(&mut self) -> Result<Expr, Diagnostic> {
        let token = self.current();
        let kind = match token.kind {
            Kind::Null => {
                self.cursor += 1;
                ExprKind::Null
            }
            Kind::BitAnd => {
                self.cursor += 1;
                let first = self.name()?;
                let mut target = self.expr(first.span, ExprKind::Name(first))?;
                if self.take(Kind::Dot) {
                    let name = self.name()?;
                    target = self.expr(
                        target.span.through(name.span),
                        ExprKind::Member {
                            target: Box::new(target),
                            name,
                        },
                    )?;
                }
                if self.take(Kind::LeftBracket) {
                    let types = self
                        .list_until(Kind::RightBracket, "`]`", |parser| parser.child(Self::ty))?;
                    target = self.expr(
                        target.span.through(self.tokens[self.cursor - 1].span),
                        ExprKind::Index {
                            target: Box::new(target),
                            indices: Vec::new(),
                            type_args: Some(types),
                        },
                    )?;
                }
                let args =
                    self.call_arguments(|parser| parser.child(|parser| parser.expression(0)))?;
                let span = token.span.through(self.tokens[self.cursor - 1].span);
                let call = self.expr(
                    target.span.through(span),
                    ExprKind::Call {
                        target: Box::new(target),
                        args,
                    },
                )?;
                return self.expr(span, ExprKind::SharedStruct(Box::new(call)));
            }
            Kind::Plus | Kind::Minus | Kind::Not | Kind::BitNot => {
                self.cursor += 1;
                let operand = self.current();
                if token.kind == Kind::Minus
                    && operand.kind == Kind::Integer
                    && self.text(operand).trim_start_matches('0') == "9223372036854775808"
                {
                    self.cursor += 1;
                    return Ok(
                        self.expr(token.span.through(operand.span), ExprKind::Int(i64::MIN))?
                    );
                }
                let expr = self.nested(|parser| parser.child(|parser| parser.expression(10)))?;
                if token.kind == Kind::Plus {
                    return self.expr(
                        token.span.through(expr.span),
                        ExprKind::Unary(UnaryOp::Positive, Box::new(expr)),
                    );
                }
                let operator = match token.kind {
                    Kind::Minus => UnaryOp::Negate,
                    Kind::BitNot => UnaryOp::BitNot,
                    _ => UnaryOp::Not,
                };
                return self.expr(
                    token.span.through(expr.span),
                    ExprKind::Unary(operator, Box::new(expr)),
                );
            }
            Kind::InterpolatedLiteral => {
                self.cursor += 1;
                ExprKind::Interpolated(self.interpolation(token)?)
            }
            Kind::TextLiteral | Kind::BytesLiteral => {
                self.cursor += 1;
                let source = self.text(token);
                if token.kind == Kind::BytesLiteral {
                    ExprKind::Bytes(
                        decode_literal(&source[2..source.len() - 1], true)
                            .ok_or_else(|| invalid_literal(token))?,
                    )
                } else if source.starts_with("\"\"\"") {
                    ExprKind::String(source[3..source.len() - 3].to_owned())
                } else {
                    let value = decode_literal(&source[1..source.len() - 1], false)
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                        .ok_or_else(|| invalid_literal(token))?;
                    ExprKind::String(value)
                }
            }
            Kind::Byte | Kind::Int | Kind::Float | Kind::Bool | Kind::Str => {
                ExprKind::Name(self.member_name()?)
            }
            Kind::LeftBrace => {
                self.cursor += 1;
                let items = self.list_until(Kind::RightBrace, "`}`", |parser| {
                    let first = parser.child(|parser| parser.expression(0))?;
                    let second = parser
                        .take(Kind::Colon)
                        .then(|| parser.child(|parser| parser.expression(0)))
                        .transpose()?;
                    Ok((first, second))
                })?;
                return self.expr(
                    token.span.through(self.tokens[self.cursor - 1].span),
                    ExprKind::Braces(items),
                );
            }
            Kind::LeftBracket => {
                self.cursor += 1;
                let items = self.list_until(Kind::RightBracket, "`]`", |parser| {
                    parser.child(|parser| parser.expression(0))
                })?;
                return self.expr(
                    token.span.through(self.tokens[self.cursor - 1].span),
                    ExprKind::Array(items),
                );
            }
            Kind::Decimal => {
                self.cursor += 1;
                let number = self
                    .text(token)
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| {
                        Diagnostic::new(token.span, "float リテラルが不正または範囲外です".into())
                    })?;
                ExprKind::Float(number.to_bits())
            }
            Kind::Integer => {
                self.cursor += 1;
                let value = self.text(token).parse().map_err(|_| {
                    Diagnostic::new(token.span, "整数リテラルが int の範囲を超えています".into())
                })?;
                ExprKind::Int(value)
            }
            Kind::True | Kind::False => {
                self.cursor += 1;
                ExprKind::Bool(token.kind == Kind::True)
            }
            Kind::Ident => ExprKind::Name(self.name()?),
            Kind::LeftParen => {
                self.cursor += 1;
                let mut expr = self.nested(|parser| parser.expression(0))?;
                let end = self.expect(Kind::RightParen, "`)`")?;
                expr.span = token.span.through(end.span);
                return Ok(expr);
            }
            _ => return Err(self.expected("式")),
        };
        self.expr(token.span, kind)
    }

    fn interpolation(&mut self, token: Token) -> Result<Vec<InterpolationPart>, Diagnostic> {
        let start = token.span.start + 2;
        let end = token.span.end - 1;
        let mut chars = self.source[start..end]
            .char_indices()
            .map(|(index, ch)| (start + index, ch))
            .peekable();
        let mut parts = Vec::new();
        let mut chunk = String::new();
        let push_text =
            |parts: &mut Vec<InterpolationPart>, chunk: &mut String| -> Result<(), Diagnostic> {
                if !chunk.is_empty() {
                    let value = decode_literal(chunk, false)
                        .and_then(|value| String::from_utf8(value).ok())
                        .ok_or_else(|| invalid_literal(token))?;
                    parts.push(InterpolationPart::Text(value));
                    chunk.clear();
                }
                Ok(())
            };
        while let Some((index, ch)) = chars.next() {
            match ch {
                '\\' => {
                    chunk.push(ch);
                    let (_, escaped) = chars.next().ok_or_else(|| invalid_literal(token))?;
                    chunk.push(escaped);
                    if escaped == 'u' && chars.next_if(|(_, ch)| *ch == '{').is_some() {
                        chunk.push('{');
                        loop {
                            let (_, ch) = chars.next().ok_or_else(|| invalid_literal(token))?;
                            chunk.push(ch);
                            if ch == '}' {
                                break;
                            }
                        }
                    }
                }
                '{' | '}' if chars.next_if(|(_, next)| ch == *next).is_some() => chunk.push(ch),
                '}' => {
                    return Err(Diagnostic::new(
                        Span {
                            start: index,
                            end: index + 1,
                        },
                        "`}` を表示するには `}}` と書いてください".into(),
                    ));
                }
                '{' => {
                    push_text(&mut parts, &mut chunk)?;
                    let field = index + 1;
                    if self.nesting == MAX_NESTING {
                        return Err(Limit::Nesting.diagnostic(Span {
                            start: field,
                            end: field,
                        }));
                    }
                    let nesting = self.nesting + 1;
                    let close =
                        crate::lexer::interpolation_end(self.source, field, true, self.nesting)?;
                    let mut tokens = lex_with_nesting(&self.source[field..close], nesting)
                        .map_err(|mut error| {
                            error.span.start += field;
                            error.span.end += field;
                            error
                        })?;
                    for token in &mut tokens {
                        token.span.start += field;
                        token.span.end += field;
                    }
                    let mut parser = Parser {
                        source: self.source,
                        tokens,
                        cursor: 0,
                        nesting,
                        ast_base: self.ast_base + 1,
                    };
                    let expr = parser.expression(0)?;
                    let format = if parser.take(Kind::Colon) {
                        self.source[parser.tokens[parser.cursor - 1].span.end..close].to_string()
                    } else {
                        parser.expect(Kind::Eof, "補間式の終わり")?;
                        String::new()
                    };
                    parts.push(InterpolationPart::Value { expr, format });
                    while chars.next_if(|(offset, _)| *offset <= close).is_some() {}
                }
                _ => chunk.push(ch),
            }
        }
        push_text(&mut parts, &mut chunk)?;
        Ok(parts)
    }

    fn member_name(&mut self) -> Result<Name, Diagnostic> {
        let token = self.current();
        if matches!(
            token.kind,
            Kind::Int
                | Kind::Float
                | Kind::Bool
                | Kind::Byte
                | Kind::Str
                | Kind::Bytes
                | Kind::Null
                | Kind::Set
                | Kind::Dict
                | Kind::Stream
        ) {
            self.cursor += 1;
            return Ok(Name {
                span: token.span,
                text: self.text(token).into(),
            });
        }
        self.name()
    }

    fn name(&mut self) -> Result<Name, Diagnostic> {
        let token = self.expect(Kind::Ident, "名前")?;
        Ok(Name {
            span: token.span,
            text: self.text(token).to_owned(),
        })
    }

    fn current(&self) -> Token {
        self.tokens[self.cursor]
    }

    fn take(&mut self, kind: Kind) -> bool {
        if self.current().kind != kind {
            return false;
        }
        if kind != Kind::Eof {
            self.cursor += 1;
        }
        true
    }

    fn line_end(&mut self) -> Result<(), Diagnostic> {
        self.expect(Kind::Newline, "改行")?;
        self.skip_newlines();
        Ok(())
    }

    fn skip_newlines(&mut self) {
        while self.take(Kind::Newline) {}
    }

    fn expect(&mut self, kind: Kind, label: &str) -> Result<Token, Diagnostic> {
        let token = self.current();
        self.take(kind)
            .then_some(token)
            .ok_or_else(|| self.expected(label).with_related(self.opening(kind)))
    }

    fn expected(&self, label: &str) -> Diagnostic {
        let token = self.current();
        let found = match token.kind {
            Kind::Eof => "ファイルの終わり".to_owned(),
            Kind::Newline => "改行".to_owned(),
            _ => format!("`{}`", self.text(token).escape_debug()),
        };
        let hint = match label {
            "式" => {
                "数値、文字列、変数名、関数呼び出しなど、値を表す式を書いてください".to_owned()
            }
            "名前" => "名前には半角英字か `_` を先頭に使い、予約語と区別してください".to_owned(),
            "改行" => {
                "文ごとに改行してください。閉じ括弧や終了キーワードの不足も確認してください"
                    .to_owned()
            }
            "トップレベル宣言" => {
                "実行する処理は `func main()` と `endfunc` の間に書いてください".to_owned()
            }
            "型" => "`int`、`str`、定義した型名など、値に対応する型を書いてください".to_owned(),
            _ => format!(
                "この位置に {label} を書いてください。括弧やブロックの対応も確認してください"
            ),
        };
        Diagnostic::new(
            token.span,
            format!("{label}が必要です。見つかったのは {found} です"),
        )
        .with_hint(hint)
    }

    fn assigned_value(&mut self) -> Result<Expr, Diagnostic> {
        if matches!(self.current().kind, Kind::Newline | Kind::Eof)
            || is_block_end(self.current().kind)
        {
            let operator = self.tokens[self.cursor - 1];
            return Err(Diagnostic::new(
                Span {
                    start: operator.span.end,
                    end: operator.span.end,
                },
                format!("`{}` の後に代入する値がありません", self.text(operator)),
            )
            .with_hint("代入記号の後に、数値、文字列、変数名などの値を表す式を書いてください"));
        }
        self.expression(0)
    }

    fn opening(&self, closing: Kind) -> Option<Span> {
        let mut stack = Vec::new();
        for (index, token) in self.tokens[..self.cursor].iter().enumerate() {
            let end = match token.kind {
                Kind::LeftParen => Some(Kind::RightParen),
                Kind::LeftBracket => Some(Kind::RightBracket),
                Kind::LeftBrace => Some(Kind::RightBrace),
                Kind::Func
                    if self
                        .tokens
                        .get(index + 1)
                        .is_some_and(|next| next.kind == Kind::Ident) =>
                {
                    Some(Kind::EndFunc)
                }
                Kind::If => Some(Kind::EndIf),
                Kind::While => Some(Kind::EndWhile),
                Kind::For => Some(Kind::Next),
                Kind::Try => Some(Kind::EndTry),
                Kind::With => Some(Kind::EndWith),
                Kind::Switch => Some(Kind::EndSwitch),
                Kind::Struct => Some(Kind::EndStruct),
                Kind::Enum => Some(Kind::EndEnum),
                _ => None,
            };
            if let Some(end) = end {
                stack.push((end, token.span));
            } else if stack.last().is_some_and(|(end, _)| *end == token.kind) {
                stack.pop();
            }
        }
        stack
            .into_iter()
            .rev()
            .find_map(|(end, span)| (end == closing).then_some(span))
    }

    fn text(&self, token: Token) -> &str {
        &self.source[token.span.start..token.span.end]
    }
}

fn is_block_end(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::EndFunc
            | Kind::EndIf
            | Kind::Else
            | Kind::ElseIf
            | Kind::EndWhile
            | Kind::Next
            | Kind::Catch
            | Kind::Finally
            | Kind::EndTry
            | Kind::EndWith
            | Kind::Case
            | Kind::EndSwitch
    )
}

fn invalid_literal(token: Token) -> Diagnostic {
    Diagnostic::new(token.span, "文字列リテラルのエスケープが不正です".into()).with_hint(
        r"エスケープのつづりを確認してください。改行は `\n`、タブは `\t`、バックスラッシュは `\\` と書きます",
    )
}

fn decode_literal(source: &str, bytes: bool) -> Option<Vec<u8>> {
    let mut value = Vec::new();
    let mut chars = source.chars();
    while let Some(ch) = chars.next() {
        let ch = if ch == '\\' {
            match chars.next()? {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '"' => '"',
                '\\' => '\\',
                'x' if bytes => {
                    let hi = chars.next()?.to_digit(16)?;
                    let lo = chars.next()?.to_digit(16)?;
                    value.push((hi * 16 + lo) as u8);
                    continue;
                }
                'u' if !bytes && chars.next()? == '{' => {
                    let mut number = 0u32;
                    let mut digits = 0;
                    loop {
                        let digit = chars.next()?;
                        if digit == '}' {
                            break;
                        }
                        digits += 1;
                        if digits > 6 {
                            return None;
                        }
                        number = number * 16 + digit.to_digit(16)?;
                    }
                    if digits == 0 {
                        return None;
                    }
                    char::from_u32(number)?
                }
                _ => return None,
            }
        } else {
            ch
        };
        if bytes && !ch.is_ascii() {
            return None;
        }
        value.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
    }
    Some(value)
}

fn infix(kind: Kind) -> Option<(BinaryOp, u8)> {
    let comparison = match kind {
        Kind::Coalesce => return Some((BinaryOp::Coalesce, 0)),
        Kind::Plus => return Some((BinaryOp::Add, 8)),
        Kind::Minus => return Some((BinaryOp::Subtract, 8)),
        Kind::Star => return Some((BinaryOp::Multiply, 9)),
        Kind::Slash => return Some((BinaryOp::Divide, 9)),
        Kind::IntegerDivide => return Some((BinaryOp::IntegerDivide, 9)),
        Kind::Remainder => return Some((BinaryOp::Remainder, 9)),
        Kind::Power => return Some((BinaryOp::Power, 11)),
        Kind::BitOr => return Some((BinaryOp::BitOr, 4)),
        Kind::BitXor => return Some((BinaryOp::BitXor, 5)),
        Kind::BitAnd => return Some((BinaryOp::BitAnd, 6)),
        Kind::ShiftLeft => return Some((BinaryOp::ShiftLeft, 7)),
        Kind::ShiftRight => return Some((BinaryOp::ShiftRight, 7)),
        Kind::Or => return Some((BinaryOp::Or, 1)),
        Kind::And => return Some((BinaryOp::And, 2)),
        Kind::EqualEqual => Comparison::Equal,
        Kind::NotEqual => Comparison::NotEqual,
        Kind::Less => Comparison::Less,
        Kind::LessEqual => Comparison::LessEqual,
        Kind::Greater => Comparison::Greater,
        Kind::GreaterEqual => Comparison::GreaterEqual,
        _ => return None,
    };
    Some((BinaryOp::Compare(comparison), 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_contract_names_with_spans_and_keeps_bounds_aligned() {
        let source = "pub interface A\nfunc x(v: int = 7) -> int\nendinterface\nstruct S implements A, m . A\nendstruct\nfunc f[P, T: m.A, U, V: A, W](x: T)\nendfunc\nstruct Holder[T: m.A]\nvalue: T\nendstruct\n";
        let program = parse(source).unwrap();
        let Item::Interface {
            public, methods, ..
        } = &program.items[0]
        else {
            panic!()
        };
        assert!(*public);
        assert_eq!(methods.len(), 1);
        assert!(methods[0].params[0].default.is_some());
        assert!(methods[0].statements.is_empty());
        let Item::Struct { implements, .. } = &program.items[1] else {
            panic!()
        };
        assert_eq!(implements[0].text, "A");
        assert_eq!(implements[1].text, "m.A");
        assert_eq!(
            &source[implements[1].span.start..implements[1].span.end],
            "m . A"
        );
        let Item::Function(f) = &program.items[2] else {
            panic!()
        };
        assert_eq!(
            f.constraints
                .iter()
                .map(|c| c.as_ref().map(|n| n.text.as_str()))
                .collect::<Vec<_>>(),
            [None, Some("m.A"), None, Some("A"), None]
        );
        let Item::Struct { constraints, .. } = &program.items[3] else {
            panic!()
        };
        assert_eq!(constraints[0].as_ref().unwrap().text, "m.A");
    }

    #[test]
    fn parses_generic_interfaces_and_nested_contract_arguments() {
        let source = "pub interface Pair[A, B]\nfunc put(value: A, other: B)\nendinterface\nstruct S implements api.Pair[int[], dict[str, int?]], api.Pair[str, int]\nendstruct\nfunc f[T, S: api.Pair[T, dict[str, T]]](receiver: S, value: T)\nendfunc\nstruct Holder[T, S: api.Pair[T, str]]\nvalue: S\nendstruct\n";
        let program = parse(source).unwrap();
        let Item::Interface {
            type_params,
            methods,
            ..
        } = &program.items[0]
        else {
            panic!()
        };
        assert_eq!(
            type_params
                .iter()
                .map(|name| name.text.as_str())
                .collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(methods[0].params[0].ty.to_string(), "A");
        let Item::Struct { implements, .. } = &program.items[1] else {
            panic!()
        };
        assert_eq!(implements.len(), 2);
        assert_eq!(implements[0].text, "api.Pair");
        assert_eq!(
            implements[0].arguments,
            [
                Type::Array(Box::new(Type::Int), 1),
                Type::Dict(
                    Box::new(Type::String),
                    Box::new(Type::Optional(Box::new(Type::Int)))
                ),
            ]
        );
        assert_eq!(implements[1].arguments, [Type::String, Type::Int]);
        let Item::Function(function) = &program.items[2] else {
            panic!()
        };
        assert!(function.constraints[0].is_none());
        let bound = function.constraints[1].as_ref().unwrap();
        assert_eq!(bound.text, "api.Pair");
        assert_eq!(
            bound
                .arguments
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["T", "dict[str, T]"]
        );
        let Item::Struct { constraints, .. } = &program.items[3] else {
            panic!()
        };
        assert!(constraints[0].is_none());
        let bound = constraints[1].as_ref().unwrap();
        assert_eq!(bound.arguments[1], Type::String);
    }

    #[test]
    fn rejects_bodies_fields_modifiers_and_unsupported_contract_forms() {
        for source in [
            "interface A\nf: int\nendinterface",
            "interface A\nfunc f()\nreturn\nendfunc\nendinterface",
            "interface A\nprivate func f()\nendinterface",
            "interface A\npub func f()\nendinterface",
            "interface A[T: B]\nendinterface",
            "interface A[]\nendinterface",
            "interface A\nfunc f[T](x: T)\nendinterface",
            "struct S[T] implements A\nendstruct",
            "struct S implements A[]\nendstruct",
            "struct S implements A[int][], B\nendstruct",
            "struct S implements m.\nendstruct",
            "func f[T: A & B]()\nendfunc",
            "func f[T: A[]]()\nendfunc",
            "interface A\nfunc f() -> int\n",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }

    #[test]
    fn import_groups_preserve_order_and_selection() {
        use crate::ImportSelection;
        let source =
            "import (math, .sample [first,\n second,], .other[*],)\nimport string[trim], gc";
        let program = parse(source).unwrap();
        let imports = program
            .items
            .iter()
            .map(|item| {
                let Item::Import(import) = item else { panic!() };
                import
            })
            .collect::<Vec<_>>();
        assert_eq!(
            imports
                .iter()
                .map(|i| i.name.text.as_str())
                .collect::<Vec<_>>(),
            ["math", "sample", "other", "string", "gc"]
        );
        assert!(matches!(imports[0].selection, ImportSelection::Module));
        assert!(
            matches!(&imports[1].selection, ImportSelection::Names(names) if names.iter().map(|n| n.text.as_str()).collect::<Vec<_>>() == ["first", "second"])
        );
        assert!(matches!(imports[2].selection, ImportSelection::All(_)));
        assert_eq!(imports[1].kind, crate::ImportKind::Local);
        for invalid in [
            "import ()",
            "import(math)",
            "import math[]",
            "import (math,,)",
            "import math[* , PI]",
            "import math[PI,*]",
            "import math[PI][E]",
            "import (math,(gc))",
            "import math,",
            "import math,\ngc",
            "import math. PI",
            "import math[[PI]]",
        ] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn import_kinds_preserve_module_names_and_positions() {
        let source = "import string\nimport .sample\nimport /* local */ .other\n";
        let program = parse(source).unwrap();
        for (item, (text, kind)) in program.items.iter().zip([
            ("string", crate::ImportKind::Standard),
            ("sample", crate::ImportKind::Local),
            ("other", crate::ImportKind::Local),
        ]) {
            let Item::Import(import) = item else {
                panic!("expected import")
            };
            assert_eq!(import.name.text, text);
            assert_eq!(import.kind, kind);
            assert_eq!(&source[import.name.span.start..import.name.span.end], text);
        }
    }

    #[test]
    fn local_import_spacing_requires_a_gap_before_the_dot_and_none_after_it() {
        for (source, token, message) in [
            ("import.sample\n", ".", "`import` と `.` の間には空白が必要"),
            (
                "import. sample\n",
                ".",
                "`import` と `.` の間には空白が必要",
            ),
            (
                "import . sample\n",
                "sample",
                "モジュール名の間に空白やコメント",
            ),
            (
                "import .\tsample\n",
                "sample",
                "モジュール名の間に空白やコメント",
            ),
            (
                "import ./* name */sample\n",
                "sample",
                "モジュール名の間に空白やコメント",
            ),
            (
                "import/* module */ .sample\n",
                ".sample",
                "`import` と `.` の間には空白が必要",
            ),
        ] {
            let error = parse(source).unwrap_err();
            assert!(error.message.contains(message), "{error:?}");
            assert_eq!(error.span.start, source.find(token).unwrap(), "{error:?}");
        }
        for source in [
            "import .sample\n",
            "import   .sample\n",
            "import\t.sample\n",
        ] {
            assert!(parse(source).is_ok());
        }
    }

    #[test]
    fn imports_reject_missing_names_and_unsupported_hierarchy() {
        for (source, token, message) in [
            ("import\n", "\n", "名前"),
            ("import .\n", "\n", "名前"),
            ("import ..sample\n", ".sample", "階層指定は未対応"),
            ("import ...sample\n", "..sample", "階層指定は未対応"),
            ("import ..\n", ".\n", "階層指定は未対応"),
            ("import .sample.child\n", ".child", "改行"),
        ] {
            let error = parse(source).unwrap_err();
            assert!(error.message.contains(message), "{error:?}");
            assert_eq!(error.span.start, source.find(token).unwrap(), "{error:?}");
        }
    }

    #[test]
    fn struct_fields_require_types_and_nonempty_initializers() {
        for (field, message) in [("value = 1", "`:`"), ("value: int =", "式")] {
            let source = format!("struct Item\n{field}\nendstruct\n");
            let error = parse(&source).unwrap_err();
            assert!(error.message.contains(message), "{error:?}");
            assert!(error.span.start >= source.find("value").unwrap());
        }
        let program = parse("struct Item\nfirst: int\nlast: int = 1\nendstruct\n").unwrap();
        let Item::Struct { fields, .. } = &program.items[0] else {
            panic!("expected struct")
        };
        assert!(fields[0].default.is_none());
        assert!(matches!(
            fields[1].default.as_ref().unwrap().kind,
            ExprKind::Int(1)
        ));
    }

    fn main_body(program: &Program) -> &[Stmt] {
        match &program.items[0] {
            Item::Function(function) => &function.statements,
            _ => panic!("expected function"),
        }
    }

    #[test]
    fn parses_continue_as_a_standalone_statement_and_reserves_its_name() {
        let source = "func main()\nwhile true\ncontinue\nendwhile\nendfunc\n";
        let program = parse(source).unwrap();
        let StmtKind::While { body, .. } = &main_body(&program)[0].kind else {
            panic!("expected while");
        };
        assert!(matches!(body[0].kind, StmtKind::Continue));
        assert_eq!(&source[body[0].span.start..body[0].span.end], "continue");
        for source in [
            "let continue = 1\n",
            "func continue()\nendfunc\n",
            "alias continue = int\n",
        ] {
            let error = parse(source).unwrap_err();
            assert_eq!(&source[error.span.start..error.span.end], "continue");
            assert!(error.message.contains("名前"));
        }
        for suffix in ["1", "outer", "()"] {
            let source = format!("func main()\ncontinue {suffix}\nendfunc\n");
            let error = parse(&source).unwrap_err();
            assert!(error.message.contains("改行"));
            assert_eq!(error.span.start, source.rfind(suffix).unwrap());
        }
    }

    #[test]
    fn parses_sibling_elseif_branches_and_nested_ifs() {
        for count in [0, 1, 3] {
            for fallback in ["", "else\nprint(9)\n"] {
                let source = format!(
                    "func main()\nif true then\nif false then\nendif\n{}{fallback}endif\nendfunc\n",
                    "elseif false then\nprint(1)\n".repeat(count)
                );
                let program = parse(&source).unwrap();
                let StmtKind::If {
                    branches,
                    else_body,
                } = &main_body(&program)[0].kind
                else {
                    panic!("expected if");
                };
                assert_eq!(branches.len(), count + 1);
                assert_eq!(else_body.len(), usize::from(!fallback.is_empty()));
                assert!(matches!(branches[0].body[0].kind, StmtKind::If { .. }));
                for branch in &branches[1..] {
                    assert_eq!(
                        &source[branch.condition.span.start..branch.condition.span.end],
                        "false"
                    );
                    assert_eq!(branch.body.len(), 1);
                }
            }
        }
    }

    #[test]
    fn rejects_misplaced_or_incomplete_elseif_with_positions() {
        for (source, token, expected) in [
            ("elseif true then\n", "elseif", "トップレベル宣言"),
            (
                "func main()\nelseif true then\nendfunc\n",
                "elseif",
                "`endfunc`",
            ),
            (
                "func main()\nif false then\nelseif true\nendif\nendfunc\n",
                "\nendif",
                "`then`",
            ),
            (
                "func main()\nif false then\nelseif then\nendif\nendfunc\n",
                "then\nendif",
                "式",
            ),
            (
                "func main()\nif false then\nelseif true then\nendfunc\n",
                "endfunc",
                "`endif`",
            ),
            (
                "func main()\nif false then\nelseif true then\n",
                "",
                "`endif`",
            ),
            (
                "func main()\nif false then\nelse\nelseif true then\nendif\nendfunc\n",
                "elseif",
                "`endif`",
            ),
            (
                "func main()\nif false then\nelseif true then\nelse\nelse\nendif\nendfunc\n",
                "else\nendif",
                "`endif`",
            ),
        ] {
            let error = parse(source).unwrap_err();
            assert!(error.message.contains(expected), "{source}: {error:?}");
            let position = if token.is_empty() {
                source.len()
            } else {
                source.find(token).unwrap()
            };
            assert_eq!(error.span.start, position, "{source}: {error:?}");
            assert!(error.hint.is_some());
            assert_eq!(error.limit, None);
        }
        for source in [
            "let elseif = 1\n",
            "func elseif()\nendfunc\n",
            "alias elseif = int\n",
        ] {
            let error = parse(source).unwrap_err();
            assert_eq!(&source[error.span.start..error.span.end], "elseif");
            assert!(error.message.contains("名前"));
        }
    }

    #[test]
    fn parens_associativity_and_spans() {
        let source = "func main()\r\n  print(1 + 2 + (3 + 4))\r\nendfunc\n";
        let program = parse(source).unwrap();
        let StmtKind::Print(args) = &main_body(&program)[0].kind else {
            panic!("expected print")
        };
        let ExprKind::Binary(BinaryOp::Add, lhs, rhs) = &args.values[0].kind else {
            panic!("expected addition")
        };
        assert!(matches!(lhs.kind, ExprKind::Binary(BinaryOp::Add, ..)));
        assert!(matches!(rhs.kind, ExprKind::Binary(BinaryOp::Add, ..)));
        assert_eq!(&source[rhs.span.start..rhs.span.end], "(3 + 4)");
        assert_eq!(program.span.end, source.len() - 1);
    }

    #[test]
    fn rejects_bad_syntax_and_out_of_range_integer() {
        let source = "func main()\nprint(9223372036854775808)\nendfunc";
        let error = parse(source).unwrap_err();
        assert_eq!(
            &source[error.span.start..error.span.end],
            "9223372036854775808"
        );
        assert!(parse("func main()\nprint(1\nendfunc").is_err());
        assert!(parse("func main()").is_err());
        assert!(parse("func main()\nendfunc print(1)").is_err());
        assert!(parse("func main()\nprint(1) print(2)\nendfunc").is_err());
        assert!(parse("func main()\nlet x = true == false == true\nendfunc").is_err());
    }

    #[test]
    fn marks_the_entire_invalid_utf8_character() {
        let source = "func main()\nあ\nendfunc";
        let error = parse(source).unwrap_err();
        assert_eq!(&source[error.span.start..error.span.end], "あ");
    }

    #[test]
    fn missing_assignment_values_point_just_after_the_operator() {
        for body in ["let value: int =", "let value = 1\nvalue +="] {
            let source = format!("func main()\n{body}\nendfunc\n");
            let error = parse(&source).unwrap_err();
            assert!(error.message.contains("の後に代入する値がありません"));
            assert_eq!(error.span.start, source.rfind('=').unwrap() + 1);
            assert_eq!(error.span.start, error.span.end);
            assert!(error.hint.as_ref().unwrap().contains("値を表す式"));
        }
    }

    #[test]
    fn expected_tokens_show_the_actual_input_and_matching_opening() {
        for (source, required, found, opening) in [
            ("func main()\nprint(1\nendfunc\n", "`)`", "`endfunc`", "("),
            (
                "func main()\nif true then\nprint(1)\nendfunc\n",
                "`endif`",
                "`endfunc`",
                "if",
            ),
            ("func main()\n", "`endfunc`", "ファイルの終わり", "func"),
            (
                "struct Data\nvalue: int\n",
                "`endstruct`",
                "ファイルの終わり",
                "struct",
            ),
            ("enum Color\nRed\n", "`endenum`", "ファイルの終わり", "enum"),
            (
                "func main()\nlet op: func(int) -> int = helper\n",
                "`endfunc`",
                "ファイルの終わり",
                "func",
            ),
        ] {
            let error = parse(source).unwrap_err();
            assert!(error.message.contains(required), "{error:?}");
            assert!(error.message.contains(found), "{error:?}");
            let related = error.related.expect("matching opening");
            assert_eq!(&source[related.start..related.end], opening);
            if opening == "(" {
                assert_eq!(related.start, source.find("print(").unwrap() + 5);
            }
            assert!(error.hint.is_some());
        }
    }

    #[test]
    fn lexical_and_expression_errors_offer_specific_guidance() {
        for (source, message) in [
            ("func main()\nprint(@)\nendfunc", "使用できない文字"),
            (
                "func main()\nprint(\"open)\nendfunc",
                "文字列リテラルを閉じて",
            ),
            ("/* open", "ブロックコメント"),
            ("func main()\nprint(\"\\q\")\nendfunc", "エスケープ"),
            ("func main()\nprint(*)\nendfunc", "見つかったのは `*`"),
        ] {
            let error = parse(source).unwrap_err();
            assert!(error.message.contains(message), "{error:?}");
            assert!(error.hint.is_some(), "{error:?}");
        }
    }

    #[test]
    fn invalid_escape_hints_spell_escapes_without_control_characters() {
        for literal in [r#""\q""#, r#"b"\q""#, r#"f"\q{1}""#] {
            let source = format!("func main()\nprint({literal})\nendfunc\n");
            let error = parse(&source).unwrap_err();
            assert!(error.message.contains("エスケープ"), "{error:?}");
            let hint = error.hint.unwrap();
            assert!(!hint.chars().any(char::is_control), "{literal}: {hint:?}");
            assert!(hint.contains(r"\n"), "{literal}: {hint:?}");
            assert!(hint.contains(r"\t"), "{literal}: {hint:?}");
            assert!(hint.contains(r"\\"), "{literal}: {hint:?}");
        }
        assert!(parse("func main()\nprint(\"\\\\q\")\nendfunc\n").is_ok());
    }

    #[test]
    fn comment_newlines_follow_parenthesis_depth() {
        let source =
            "/*見出し*/\nfunc main() ' 開始\nprint(1) /* (\n */ print(2 /* /*\n */\n + 3)\nendfunc";
        assert_eq!(main_body(&parse(source).unwrap()).len(), 2);
        assert!(parse("func main()\nlet x = 1 /*\n*/ + 2\nendfunc").is_err());
        let source = "func main()\n/* 閉じていない";
        let error = parse(source).unwrap_err();
        assert_eq!(&source[error.span.start..error.span.end], "/*");
    }
}
