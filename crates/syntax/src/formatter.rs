use crate::lexer::{Kind, lex_for_format};
use crate::limits::{Limit, MAX_SOURCE_BYTES};
use crate::{Diagnostic, parse};

/// Formats a single syntactically valid source file without resolving imports.
pub fn format_source(source: &str) -> Result<String, Diagnostic> {
    let program = parse(source)?;
    let mut boundaries = program
        .items
        .iter()
        .filter_map(|item| match item {
            crate::Item::Struct {
                constructor: Some(c),
                ..
            } => Some([(c.body.name.span.start, true), (c.end.start, false)]),
            _ => None,
        })
        .flatten()
        .peekable();
    let mut formatter = Formatter {
        output: String::with_capacity(source.len()),
        statement_start: true,
        line_start: true,
        ..Formatter::default()
    };
    let mut end = 0;
    for token in lex_for_format(source)? {
        formatter.whitespace(&source[end..token.span.start]);
        if token.kind != Kind::Eof {
            let boundary = boundaries
                .next_if(|(offset, _)| *offset == token.span.start)
                .map(|(_, opens)| opens);
            formatter.token(
                token.kind,
                &source[token.span.start..token.span.end],
                boundary,
            );
        }
        if formatter.output.len() > MAX_SOURCE_BYTES {
            return Err(Limit::FormattedBytes.diagnostic(token.span));
        }
        end = token.span.end;
    }
    Ok(formatter.output)
}

#[derive(Default)]
struct Formatter {
    output: String,
    block_depth: usize,
    line_depth: usize,
    delimiter_depth: usize,
    switch_has_case: Vec<bool>,
    statement_start: bool,
    line_start: bool,
    previous: Option<Kind>,
    previous_prefix: bool,
    method_prefix: bool,
    in_interface: bool,
    argument_start: bool,
    after_argument_equal: bool,
    after_comment: bool,
}

impl Formatter {
    fn whitespace(&mut self, text: &str) {
        for (index, _) in text.match_indices('\n') {
            if text[..index].ends_with('\r') {
                self.output.push('\r');
            }
            self.output.push('\n');
            self.line_start = true;
            self.after_comment = false;
            if self.delimiter_depth == 0 {
                self.statement_start = true;
            }
        }
    }

    fn token(&mut self, kind: Kind, text: &str, constructor: Option<bool>) {
        let comment = matches!(kind, Kind::LineComment | Kind::BlockComment);
        let method_prefix = kind == Kind::Ident
            && ((self.statement_start && matches!(text, "property" | "private"))
                || (self.method_prefix && text == "property"));
        let opens_interface = kind == Kind::Ident
            && text == "interface"
            && self.block_depth == 0
            && (self.statement_start || self.previous == Some(Kind::Pub));
        if self.statement_start && !comment {
            if self.in_interface && kind == Kind::Ident && text == "endinterface" {
                self.block_depth -= 1;
                self.in_interface = false;
            }
            if constructor == Some(false) {
                self.block_depth -= 1;
            }
            self.start_statement(kind);
            if constructor == Some(true) {
                self.block_depth += 1;
            }
        }

        let closes_delimiter = matches!(
            kind,
            Kind::RightParen | Kind::RightBracket | Kind::RightBrace
        );
        if closes_delimiter {
            self.delimiter_depth -= 1;
        }
        let prefix = matches!(kind, Kind::Plus | Kind::Minus | Kind::BitNot | Kind::BitAnd)
            && !self.previous.is_some_and(ends_expression);

        let argument_equal = kind == Kind::Equal && self.argument_start;
        if self.line_start {
            let depth = if self.statement_start {
                self.block_depth
            } else {
                self.line_depth
            };
            for _ in 0..depth + self.delimiter_depth {
                self.output.push_str("    ");
            }
        } else if comment
            || self.after_comment
            || (!argument_equal
                && !self.after_argument_equal
                && self
                    .previous
                    .is_some_and(|previous| needs_space(previous, kind, self.previous_prefix)))
        {
            self.output.push(' ');
        }
        self.output.push_str(text);
        self.line_start = false;
        self.after_comment = comment;
        if comment {
            // A block comment can end a statement while still sharing its final
            // physical line with the first token of the next statement.
            if kind == Kind::BlockComment && self.delimiter_depth == 0 && text.contains('\n') {
                self.statement_start = true;
            }
            return;
        }

        if opens_interface {
            self.in_interface = true;
            self.block_depth += 1;
        }
        if (self.previous == Some(Kind::Pub)
            && matches!(kind, Kind::Func | Kind::Struct | Kind::Enum))
            || (kind == Kind::Func && self.previous == Some(Kind::Ident) && self.method_prefix)
        {
            self.block_depth += 1;
        }
        if matches!(kind, Kind::LeftParen | Kind::LeftBracket | Kind::LeftBrace) {
            self.delimiter_depth += 1;
        }
        self.argument_start = matches!(kind, Kind::Ident | Kind::Stream)
            && matches!(self.previous, Some(Kind::Comma | Kind::LeftParen));
        self.after_argument_equal = argument_equal;
        self.previous = Some(kind);
        self.method_prefix = method_prefix;
        self.previous_prefix = prefix;
    }

    fn start_statement(&mut self, kind: Kind) {
        use Kind::*;

        match kind {
            EndFunc | EndStruct | EndEnum | EndIf | EndWhile | Next | EndTry | EndWith | Else
            | ElseIf | Catch | Finally => self.block_depth -= 1,
            Case => {
                let has_case = self.switch_has_case.last_mut().expect("case inside switch");
                self.block_depth -= usize::from(*has_case);
                *has_case = true;
            }
            EndSwitch => {
                let has_case = self.switch_has_case.pop().expect("end of switch");
                self.block_depth -= 1 + usize::from(has_case);
            }
            _ => {}
        }
        self.line_depth = self.block_depth;
        match kind {
            // Contract signatures do not open a function body.
            Func if self.in_interface => {}
            Func | Struct | Enum | If | Else | ElseIf | While | For | Try | Catch | Finally
            | With | Case => {
                self.block_depth += 1;
            }
            Switch => {
                self.block_depth += 1;
                self.switch_has_case.push(false);
            }
            _ => {}
        }
        self.statement_start = false;
        self.previous = None;
        self.argument_start = false;
        self.after_argument_equal = false;
    }
}

fn ends_expression(kind: Kind) -> bool {
    use Kind::*;
    matches!(
        kind,
        Ident
            | Integer
            | Decimal
            | TextLiteral
            | BytesLiteral
            | InterpolatedLiteral
            | True
            | False
            | Null
            | RightParen
            | RightBracket
            | RightBrace
            | Int
            | Float
            | Bool
            | Byte
            | Str
            | Bytes
            | Dict
            | Set
            | Stream
    )
}

fn needs_space(previous: Kind, next: Kind, previous_prefix: bool) -> bool {
    use Kind::*;

    match (previous, next) {
        (Import | Comma, Dot) => true,
        (Question, Question) => true,
        (_, RightParen | RightBracket | RightBrace | Comma | Colon | Dot | Question)
        | (LeftParen | LeftBracket | LeftBrace | Dot, _) => false,
        (Comma, _) => true,
        (_, LeftParen) if ends_expression(previous) || matches!(previous, Func | Print) => false,
        (_, LeftBracket) if ends_expression(previous) || previous == Question => false,
        _ => !previous_prefix,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    #[test]
    fn formats_grouped_and_selective_imports() {
        assert_format(
            "import  ( math, .sample [first,\nsecond,],\n .other[*],\n)\nimport string[trim],gc\n",
            "import (math, .sample[first,\n        second,],\n    .other[*],\n)\nimport string[trim], gc\n",
        );
    }

    #[test]
    fn separates_shared_reference_prefix_from_bit_and() {
        assert_format(
            "func main()\nlet node:&Cell?=& Cell(1)\nlet nodes:&Cell[]=[&Cell(2)]\nprint(6&3)\nendfunc\n",
            "func main()\n    let node: &Cell? = &Cell(1)\n    let nodes: &Cell[] = [&Cell(2)]\n    print(6 & 3)\nendfunc\n",
        );
    }

    #[test]
    fn separates_argument_names_from_assignments_defaults_and_equality() {
        assert_format(
            "func f(x:int=0)\nx=f(x = -1)\nprint(value = f(x=x==1))\nendfunc\n",
            "func f(x: int = 0)\n    x = f(x=-1)\n    print(value=f(x=x == 1))\nendfunc\n",
        );
        assert_format(
            "func main()\nnet.tcp_read(stream = socket,count = 1)\nendfunc\n",
            "func main()\n    net.tcp_read(stream=socket, count=1)\nendfunc\n",
        );
    }

    #[test]
    fn formats_field_names_in_plain_and_qualified_generic_construction() {
        assert_format(
            "func main()\nlet p=Point(1,y = -2)\nlet q=m.Pair[int](first = p.x,second=p.y)\nendfunc\n",
            "func main()\n    let p = Point(1, y=-2)\n    let q = m.Pair[int](first=p.x, second=p.y)\nendfunc\n",
        );
    }

    #[test]
    fn formats_local_imports_without_changing_member_access() {
        assert_format(
            "import   string\r\nimport   .sample ' local\r\nimport /* module */ .other\r\nfunc main()\r\nprint(sample . value())\r\nendfunc\r\n",
            "import string\r\nimport .sample ' local\r\nimport /* module */ .other\r\nfunc main()\r\n    print(sample.value())\r\nendfunc\r\n",
        );
    }

    #[test]
    fn preserves_struct_field_defaults_and_their_expressions() {
        assert_format(
            "pub struct Pair[T]\r\nfirst:T\r\nsecond:T=first ' copy\r\nitems:T[]=[first,second]\r\nendstruct\r\n",
            "pub struct Pair[T]\r\n    first: T\r\n    second: T = first ' copy\r\n    items: T[] = [first, second]\r\nendstruct\r\n",
        );
    }

    fn assert_format(source: &str, expected: &str) {
        let formatted = format_source(source).unwrap();
        assert_eq!(formatted, expected);
        assert_eq!(format_source(&formatted).unwrap(), formatted);
        let tokens = |text: &str| {
            lex(text)
                .unwrap()
                .into_iter()
                .map(|token| {
                    (
                        token.kind,
                        text[token.span.start..token.span.end].to_owned(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(tokens(source), tokens(&formatted));
    }

    #[test]
    fn indents_blocks_and_normalizes_horizontal_spacing() {
        let source = concat!(
            "pub alias Name=str\n",
            "pub struct Box[T]\n\tvalue : T\nendstruct\n",
            "pub /* exported */ func main ( )\n",
            "switch (1+2)\ncase 3,4\n",
            "try\nif not false then\nprint (+1- -2)\nelse\nprint (0)\nendif\n",
            "catch e:Error\nthrow e\nfinally\nwith file=open()\nprint (file)\nendwith\nendtry\n",
            "case else\nprint (2)\nendswitch\nendfunc\n"
        );
        let expected = concat!(
            "pub alias Name = str\n",
            "pub struct Box[T]\n    value: T\nendstruct\n",
            "pub /* exported */ func main()\n",
            "    switch (1 + 2)\n        case 3, 4\n",
            "            try\n                if not false then\n",
            "                    print(+1 - -2)\n                else\n",
            "                    print(0)\n                endif\n",
            "            catch e: Error\n                throw e\n",
            "            finally\n                with file = open()\n                    print(file)\n                endwith\n            endtry\n",
            "        case else\n            print(2)\n    endswitch\nendfunc\n"
        );
        assert_format(source, expected);
    }

    #[test]
    fn aligns_elseif_and_preserves_comments_literals_and_newlines() {
        let source = concat!(
            "func main ( )\nif false then ' 先頭  \nprint(\" elseif \" )\n",
            "elseif (\ntrue /* 条件 */\n) then\n",
            "if false then\nprint(b\"a b\")\nelseif true then\n",
            "print(f\" value {1+2} \" )\nelse\nprint(255)\nendif\n",
            "elseif false then /* 本体\n  コメント */\n",
            "print(\"\"\"\n\t本文  \n \"\"\")\nelse\nprint(0)\nendif\nendfunc\n"
        );
        let expected = concat!(
            "func main()\n    if false then ' 先頭  \n        print(\" elseif \")\n",
            "    elseif (\n        true /* 条件 */\n    ) then\n",
            "        if false then\n            print(b\"a b\")\n        elseif true then\n",
            "            print(f\" value {1+2} \")\n        else\n            print(255)\n        endif\n",
            "    elseif false then /* 本体\n  コメント */\n",
            "        print(\"\"\"\n\t本文  \n \"\"\")\n    else\n        print(0)\n    endif\nendfunc\n"
        );
        for newline in ["\n", "\r\n"] {
            assert_format(
                &source.replace('\n', newline),
                &expected.replace('\n', newline),
            );
        }
    }

    #[test]
    fn preserves_continue_in_all_loop_forms_with_comments_and_newlines() {
        let source = concat!(
            "func main ( )\nwhile true\ncontinue ' 次へ  \nendwhile\n",
            "for i=1 to 3\nif i==2 then\ncontinue /* skip */\nendif\nnext\n",
            "for item in [1,2]\ncontinue\nnext\nendfunc\n"
        );
        let expected = concat!(
            "func main()\n    while true\n        continue ' 次へ  \n    endwhile\n",
            "    for i = 1 to 3\n        if i == 2 then\n            continue /* skip */\n        endif\n    next\n",
            "    for item in [1, 2]\n        continue\n    next\nendfunc\n"
        );
        for newline in ["\n", "\r\n"] {
            assert_format(
                &source.replace('\n', newline),
                &expected.replace('\n', newline),
            );
        }
    }

    #[test]
    fn formats_stream_types_and_yield() {
        assert_format(
            "func numbers ( )->stream [int]\nyield -1\nendfunc\n",
            "func numbers() -> stream[int]\n    yield -1\nendfunc\n",
        );
    }

    #[test]
    fn formats_contextual_property_declarations_not_fields_or_calls_named_property() {
        assert_format(
            "struct S\nproperty:int\nproperty /* unit */ func read ( ) ->int\nreturn self . property\nendfunc\nendstruct\nfunc main()\nlet s=S(2)\ns.read\nprint(s.read())\nendfunc\n",
            "struct S\n    property: int\n    property /* unit */ func read() -> int\n        return self.property\n    endfunc\nendstruct\nfunc main()\n    let s = S(2)\n    s.read\n    print(s.read())\nendfunc\n",
        );
    }

    #[test]
    fn formats_private_members_without_reserving_the_field_name_private() {
        assert_format(
            "struct S\nprivate:int\nprivate n:int=0\nprivate /* detail */ func read()->int\nreturn self.n\nendfunc\nendstruct\n",
            "struct S\n    private: int\n    private n: int = 0\n    private /* detail */ func read() -> int\n        return self.n\n    endfunc\nendstruct\n",
        );
    }

    #[test]
    fn formats_methods_inside_structs() {
        assert_format(
            "pub struct Boxed\nn:int\nfunc add(x:int)\nself.n+=x\nendfunc\nendstruct\n",
            "pub struct Boxed\n    n: int\n    func add(x: int)\n        self.n += x\n    endfunc\nendstruct\n",
        );
    }

    #[test]
    fn formats_interfaces_without_indenting_each_signature_as_a_body() {
        assert_format(
            "pub /* api */ interface Named\nfunc label( )->str\nfunc put( value:int =3,other:int=value )\nendinterface\nstruct S implements m . Named ,Other\nfunc put(x:int)\nendfunc\nendstruct\nfunc use_it[T : m . Named,U](v:T,u:U)\nendfunc\n",
            "pub /* api */ interface Named\n    func label() -> str\n    func put(value: int = 3, other: int = value)\nendinterface\nstruct S implements m.Named, Other\n    func put(x: int)\n    endfunc\nendstruct\nfunc use_it[T: m.Named, U](v: T, u: U)\nendfunc\n",
        );
        // Outside declaration positions the new words remain ordinary names.
        assert_format(
            "func interface(endinterface:int,implements:int)\ninterface(endinterface,implements)\nendfunc\n",
            "func interface(endinterface: int, implements: int)\n    interface(endinterface, implements)\nendfunc\n",
        );
    }

    #[test]
    fn formats_generic_contracts() {
        assert_format(
            "pub interface Sink[ T , U ]\nfunc put(x:T,y:U = 7)\nendinterface\nstruct Counter implements api . Sink[int ,int]\nfunc put(x:int,y:int)\nendfunc\nendstruct\nfunc use_it[T,U,S : api . Sink[T,U]](s:S)\nendfunc\n",
            "pub interface Sink[T, U]\n    func put(x: T, y: U = 7)\nendinterface\nstruct Counter implements api.Sink[int, int]\n    func put(x: int, y: int)\n    endfunc\nendstruct\nfunc use_it[T, U, S: api.Sink[T, U]](s: S)\nendfunc\n",
        );
    }

    #[test]
    fn preserves_comment_and_literal_contents_and_line_endings() {
        let source = concat!(
            "func main()\r\n  ' 字句はそのまま  \r\n",
            "let text=\"\"\"\r\n\t本文  \r\n \"\"\"\r\n",
            "let total=(\r\n  1 /* 内部\r\n  コメント */\r\n+2\r\n)\r\n",
            "print(f\" total {total+1} \",b\"a b\")/* 外部\r\n  コメント */print(text)\r\n",
            "\t\r\nendfunc"
        );
        let expected = concat!(
            "func main()\r\n    ' 字句はそのまま  \r\n",
            "    let text = \"\"\"\r\n\t本文  \r\n \"\"\"\r\n",
            "    let total = (\r\n        1 /* 内部\r\n  コメント */\r\n",
            "        + 2\r\n    )\r\n",
            "    print(f\" total {total+1} \", b\"a b\") /* 外部\r\n  コメント */ print(text)\r\n",
            "\r\nendfunc"
        );
        assert_format(source, expected);
    }
}
