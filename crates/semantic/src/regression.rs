use super::*;
use xb_abi::standard::Module as StandardModule;

fn check(source: &str) -> Result<HirProgram, Diagnostic> {
    let program = xb_syntax::parse(source).unwrap();
    let imports = StandardModule::ALL
        .iter()
        .map(|&module| (module.name().to_owned(), ModuleId::for_standard(module)))
        .collect();
    analyze_project(
        &[Module {
            selected_imports: Vec::new(),
            program: &program,
            imports,
        }],
        &[ModuleId(0)],
    )
    .map_err(|error| error.diagnostic)
}

#[test]
fn http_options_reject_invalid_names_types_and_arity() {
    let compile = |args: &str| {
        check(&format!(
            "import http\nfunc main()\nlet options = http.request_options({args})\nendfunc"
        ))
    };
    for args in [
        r#"headers={"X": "one"}"#,
        r#"headers={"X": "one"}, timeout=1.0"#,
        r#"timeout=1.0, timeout={}"#,
    ] {
        let error = compile(args).unwrap_err();
        assert!(error.message.contains("引数名"), "{args}: {error:?}");
    }
    for args in [r#""slow""#, r#"1.0, {"X": 1}"#, r#"1.0, {}, {}"#] {
        assert!(compile(args).is_err(), "{args}");
    }
}

#[test]
fn http_request_options_fields_are_read_only() {
    let source = |statement: &str| {
        format!("import http\nfunc main()\nlet opts = http.request_options()\n{statement}\nendfunc")
    };
    for (statement, field) in [
        ("opts.timeout = 3.0", "timeout"),
        ("opts.timeout += 1.0", "timeout"),
        (r#"opts.headers = {"X": "one"}"#, "headers"),
    ] {
        let src = source(statement);
        let err = check(&src).unwrap_err();
        assert_eq!(&src[err.span.start..err.span.end], field);
        assert!(err.message.contains("代入できません"), "{err:?}");
    }
    assert!(check(&source("let old = http.default_options()")).is_err());
}

#[test]
fn explicit_argument_names_check_the_resolved_declaration() {
    let declarations = "func show(text: str, newline: bool = true)\nendfunc\n\
                        func pick(number: int)\nendfunc\nfunc pick(flag: bool)\nendfunc\n";
    let compile = |call: &str| {
        let source = format!("{declarations}func main()\n{call}\nendfunc");
        let result = check(&source);
        (source, result)
    };
    for call in [
        r#"show("ok", newline=false)"#,
        r#"show(text="ok", false)"#,
        r#"show(text="ok")"#,
        "pick(number=1)",
        "pick(flag=true)",
    ] {
        compile(call).1.unwrap();
    }
    for (call, wrong, expected, hint) in [
        (r#"show("ok", newlin=false)"#, "newlin", "newline", "省いて"),
        (
            r#"show(newline=false, text="ok")"#,
            "newline",
            "text",
            "2 番目",
        ),
        ("show(newline=false)", "newline", "text", "順番"),
        ("pick(number=true)", "number", "flag", "省いて"),
    ] {
        let (src, result) = compile(call);
        let err = result.unwrap_err();
        assert_eq!(&src[err.span.start..err.span.end], wrong);
        assert!(err.message.contains(&format!("`{expected}`")), "{err:?}");
        assert!(err.hint.unwrap().contains(hint));
    }
    let err = compile(r#"pick(number="foo")"#).1.unwrap_err();
    assert!(
        err.message.contains("型に一致する定義がありません"),
        "{err:?}"
    );
    let err = check(
        "func f(a:int,b:float)\nendfunc\nfunc f(x:float,y:int)\nendfunc\n\
                     func main()\nf(a=1,b=1)\nendfunc",
    )
    .unwrap_err();
    assert!(err.message.contains("曖昧"), "{err:?}");
}

#[test]
fn math_range_overloads_preserve_int_and_promote_mixed_numbers() {
    let check_line = |line: &str| check(&format!("import math\nfunc main()\n{line}\nendfunc"));
    for line in [
        "let a: int = math.min(1, 2)",
        "let a: int = math.max(1, 2)",
        "let a: int = math.clamp(0, 1, 2)",
        "let a: float = math.clamp(0, min=1.5, max=2)",
    ] {
        check_line(line).unwrap_or_else(|e| panic!("{line}: {e:?}"));
    }
    for line in [
        "let a: int = math.log(1)",
        "let a: int = math.min(1, 2.0)",
        "let a: int = math.max(1.0, 2)",
        "let a: int = math.clamp(0, 1, 2.0)",
        "print(math.max(true, false))",
        "print(math.clamp(1, 2))",
        "print(math.pow(2, true))",
        "print(math.atan2(x=1, y=0))",
    ] {
        assert!(check_line(line).is_err(), "{line}");
    }
}

#[test]
fn math_range_calls_check_nested_computations_once() {
    // Count semantic visits rather than relying on machine-dependent timings.
    // Check the same computation with nested calls, arithmetic, and a user call.
    let depth = 7;
    for wrapper in ["{}", "+({})", "({} + 0)", "identity({})", "int({})"] {
        let mut value = "7".to_owned();
        for n in 0..depth {
            let arg = wrapper.replace("{}", &value);
            value = match n % 3 {
                0 => format!("math.min({arg}, 8)"),
                1 => format!("math.max({arg}, 2)"),
                _ => format!("math.clamp({arg}, min=0, max=10)"),
            };
        }
        let src = format!(
            "import math\nfunc identity(x: int) -> int\nreturn x\nendfunc\nfunc main()\nlet value: int = {value}\nendfunc"
        );
        standard::STANDARD_CALL_COUNT.with(|count| count.set(0));
        check(&src).unwrap_or_else(|error| panic!("{wrapper}: {error:?}"));
        let visits = standard::STANDARD_CALL_COUNT.with(|count| count.get());
        assert_eq!(visits, depth, "{wrapper}: repeated nested type checks");
    }
}

#[test]
fn math_range_overloads_preserve_context_and_diagnostics() {
    let source = |line: &str| {
        format!(
            "import math\nfunc f(x: int) -> int\nreturn x\nendfunc\nfunc main()\n{line}\nendfunc"
        )
    };
    check(&source("let x: float = math.clamp(math.min(1, 2.5), 1, 3)")).unwrap();
    check(&source(
        "let x: int? = 1\nif x != null then\nprint(math.min(x, 2))\nendif",
    ))
    .unwrap();
    for e in [
        "math.min(byte(1), byte(2))",
        "math.max(byte(1), byte(2))",
        "math.clamp(byte(1), byte(0), byte(2))",
    ] {
        assert!(
            check(&source(&format!("print({e})")))
                .unwrap_err()
                .message
                .contains("曖昧")
        );
    }
    let src = source("print(math.max(math.min(wrong=1, b=2), 3))");
    let error = check(&src).unwrap_err();
    assert_eq!(&src[error.span.start..error.span.end], "wrong");
    // Function values use the expected type even in their diagnostics.
    let error = check(&source("print(math.min(f, 2))")).unwrap_err();
    let hint = error.hint.unwrap();
    assert!(
        hint.contains("必要な型は `int`") && hint.contains("必要な型は `float`"),
        "{hint}"
    );
    assert!(check(&source("print(math.max([], 2))")).is_err());
}

#[test]
fn named_calls_cover_standard_special_generic_and_struct_signatures() {
    let source = r#"import json
import string
import net
import test
struct Box[T]
value: T
endstruct
func identity[T](value: T) -> T
return value
endfunc
func read(s: net.TcpStream)
let data = net.tcp_read(stream=s, count=4)
endfunc
func main()
let box = Box[int](value=identity[int](value=2))
let text = format(pattern="{}{}", value=box.value, value=identity(value=3))
let obj = json.object()
json.set(target=obj, key="n", value=json.number(value=2))
let arr = json.parse(text="[0]")
json.set(target=arr, index=0, value=json.number(value=3))
let items = json.decode[int[]](text="[1,2]")
let encoded = json.encode(value=items)
let d: dict[str,int] = {"x":1}
let s: set[int] = {1}
test.assert(condition=contains(target=d, key="x"))
test.assert_equal(actual=contains(target=s,value=1), expected=true)
print(value=string.substr(text=text,start=0,count=1), value=int(value="3"))
endfunc"#;
    check(source).unwrap();
    for (before, after, expected) in [
        ("key=\"n\"", "index=\"n\"", "key"),
        ("index=0", "key=0", "index"),
        ("target=s,value=1", "target=s,key=1", "value"),
        ("text=text,start=0", "start=0,text=text", "text"),
        ("value=box.value", "typo=box.value", "value"),
    ] {
        let err = check(&source.replace(before, after)).unwrap_err();
        assert!(err.message.contains(&format!("`{expected}`")), "{err:?}");
    }
}

#[test]
fn indexed_and_local_function_values_reject_names_only_on_the_indirect_call() {
    let source = "func id(x: int) -> int\nreturn x\nendfunc\nfunc main()\n\
                  let f: func(int) -> int = id\nlet fs = [f]\n\
                  print(fs[0](id(x=1)))\nendfunc";
    check(source).unwrap();
    for target in ["f", "fs[0]"] {
        let bad = source.replace("fs[0](id(x=1))", &format!("{target}(x=id(x=1))"));
        let err = check(&bad).unwrap_err();
        assert_eq!(err.message, "関数値を呼び出すときは引数名を指定できません");
        let Some(xb_syntax::ArgumentNameError::Indirect(example)) = err.argument_name else {
            panic!("expected the indirect call's positional fix")
        };
        let (call, prefixes) = *example;
        assert_eq!(&bad[call.start..call.end], format!("{target}(x=id(x=1))"));
        assert_eq!(prefixes.len(), 1);
        let p = prefixes[0];
        assert_eq!(p.start, err.span.start);
        assert_eq!(&bad[p.start..p.end], "x=");
    }
}

#[test]
fn overloaded_outer_calls_preserve_only_a_shared_inner_name_error() {
    let source = "func id(x: int) -> int\nreturn x\nendfunc\n\
                  func outer(i: int)\nendfunc\nfunc outer(b: bool)\nendfunc\n\
                  func main()\nlet f: func(int) -> int = id\nouter(f(x=1))\nendfunc";
    let error = check(source).unwrap_err();
    assert_eq!(error.span.start, source.rfind("x=1").unwrap());
    assert_eq!(
        error.message,
        "関数値を呼び出すときは引数名を指定できません"
    );
    let Some(xb_syntax::ArgumentNameError::Indirect(example)) = error.argument_name else {
        panic!("missing positional fix")
    };
    assert_eq!(&source[example.0.start..example.0.end], "f(x=1)");
    check(&source.replace("f(x=1)", "f(1)")).unwrap();

    let direct = source.replace("f(x=1)", "id(typo=1)");
    let error = check(&direct).unwrap_err();
    assert_eq!(error.span.start, direct.find("typo=").unwrap());
    assert!(error.message.contains("`x`"));

    // First overload fails on the first argument; only the second sees the bad name.
    let split = source
        .replace("i: int", "i: int, j: int")
        .replace("b: bool", "b: bool, j: int")
        .replace("outer(f(x=1))", "outer(true, f(x=1))");
    let error = check(&split).unwrap_err();
    assert_eq!(error.span.start, split.rfind("outer(true").unwrap());
    assert!(error.message.contains("型に一致する定義がありません"));
}

#[test]
fn regex_names_only_check_a_type_correct_pattern_and_text() {
    for function in ["find", "is_match", "find_all", "split"] {
        let compile = |args: &str| {
            let source = format!("import regex\nfunc main()\nregex.{function}({args})\nendfunc");
            let error = check(&source).unwrap_err();
            (source[error.span.start..error.span.end].to_string(), error)
        };
        for (positional, named) in [
            ("1, 1", "text=1, pattern=1"),
            (
                r#"regex.compile("x"), 1"#,
                r#"text=regex.compile("x"), pattern=1"#,
            ),
        ] {
            let (position, plain) = compile(positional);
            let (named_position, named) = compile(named);
            assert_eq!(position, "1");
            assert_eq!(position, named_position);
            assert_eq!(plain.message, named.message);
            assert!(named.argument_name.is_none());
        }
        for pattern in [r#""x""#, r#"regex.compile("x")"#] {
            let (position, err) = compile(&format!(r#"text={pattern}, pattern="test""#));
            assert_eq!(position, "text");
            assert!(err.message.contains("1 番目の引数名は `pattern`"));
            assert!(err.hint.unwrap().contains("2 番目"));
        }
    }
}

#[test]
fn regex_patterns_preserve_argument_diagnostics() {
    for call in [
        r#"regex.is_match(42, "abc")"#,
        r#"regex.find("abc", 42)"#,
        r#"regex.find(regex.compile("abc"), 42)"#,
        r#"regex.compile(42)"#,
        r#"regex.replace("x", "abc", 42)"#,
        r#"regex.replace(regex.compile("x"), "abc", 42)"#,
        r#"regex.find_all(42, "abc")"#,
        r#"regex.split(regex.compile("x"), 42)"#,
    ] {
        let source = format!("import regex\nfunc main()\n{call}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains("必要な型は `str`"), "{error:?}");
        assert_eq!(error.span.start, source.find("42").unwrap());
    }
}

#[test]
fn struct_defaults_accept_all_arities_and_formatted_source() {
    let source = "struct Point\nx: float = 0.0\ny: float = x * 2\nendstruct\nstruct Mixed\nname: str\npoint: Point = Point()\nendstruct\nstruct Pair[T]\nfirst: T\nsecond: T = first\nvalues: T[] = [first, second]\nendstruct\nfunc make[T](value: T) -> Pair[T]\nreturn Pair[T](value)\nendfunc\nfunc main()\nlet a = Point()\nlet b = Point(30)\nlet c = Point(10, 20)\nlet d = Mixed(\"label\")\nlet e = Mixed(\"label\", c)\nlet f = Pair[int](42)\nlet g = Pair[str](\"text\", \"other\")\nlet h = make(true)\nendfunc\n";
    check(source).unwrap();
    check(&xb_syntax::format_source(source).unwrap()).unwrap();
}

#[test]
fn struct_field_names_diagnose_spelling_and_position_without_changing_arity_or_types() {
    let declarations = "struct Size\nwidth: int = 10\nheight: int = width * 2\nendstruct\n\
                        alias Extent = Size\nstruct Pair[T]\nfirst: T\nsecond: T\nendstruct\n";
    let source = |call: &str| format!("{declarations}func main()\nlet p = {call}\nendfunc");
    for call in [
        "Extent(width=1, 2)",
        "Size(1, height=2)",
        "Pair[int](first=1, second=2)",
    ] {
        check(&source(call)).unwrap();
    }
    for (call, wrong, expected, hint) in [
        ("Size(height=2)", "height", "width", "2 番目のフィールド"),
        (
            "Size(height=2, width=1)",
            "height",
            "width",
            "2 番目のフィールド",
        ),
        (
            "Extent(1, width=2)",
            "width",
            "height",
            "1 番目のフィールド",
        ),
        ("Pair[int](1, secnd=2)", "secnd", "second", "`second=`"),
    ] {
        let src = source(call);
        let error = check(&src).unwrap_err();
        assert_eq!(&src[error.span.start..error.span.end], wrong);
        assert_eq!(error.span.start, src.find(&format!("{wrong}=")).unwrap());
        assert!(
            error
                .message
                .contains(&format!("フィールド名は `{expected}`")),
            "{error:?}"
        );
        assert!(error.hint.unwrap().contains(hint));
    }
    let extra = check(&source("Size(1, 2, other=3)")).unwrap_err();
    assert!(extra.message.contains("3 番目のフィールドはありません"));
    assert!(extra.hint.unwrap().contains("2 個"));
    let repeated = check(&source("Size(1, 2, width=3)")).unwrap_err();
    assert!(repeated.hint.unwrap().contains("1 番目のフィールド"));
    for (named, positional) in [
        ("Size(width=true)", "Size(true)"),
        ("Pair[int](first=1)", "Pair[int](1)"),
        ("Pair(first=1, second=2)", "Pair(1, 2)"),
    ] {
        assert_eq!(
            check(&source(named)).unwrap_err().message,
            check(&source(positional)).unwrap_err().message
        );
    }
}

#[test]
fn struct_defaults_diagnose_invalid_declarations_and_calls_at_the_source() {
    for (definition, body, message, location) in [
        (
            "first: int\nlast: int = 2",
            "let p = Point()",
            "必要な個数は 1〜2",
            "Point()",
        ),
        (
            "first: int = 1",
            "let p = Point(1, 2)",
            "実際の個数は 2",
            "Point(1, 2)",
        ),
        (
            "first: int = 1",
            "let p = Point(true)",
            "必要な型は `int`",
            "true",
        ),
        (
            "first: int = true",
            "",
            "フィールド `first` の初期値",
            "true",
        ),
        (
            "first: int = 1\nlast: int",
            "",
            "初期値を持つフィールドは末尾",
            "last",
        ),
        (
            "first: int = missing",
            "",
            "未定義の名前です: missing",
            "missing",
        ),
        (
            "first: int = first",
            "",
            "自身や後続のフィールド",
            "first\nendstruct",
        ),
        (
            "first: int = last\nlast: int = 1",
            "",
            "自身や後続のフィールド",
            "last\nlast:",
        ),
    ] {
        let source =
            format!("struct Point\n{definition}\nendstruct\nfunc main()\n{body}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains(message), "{error:?}");
        assert_eq!(
            error.span.start,
            source.find(location).unwrap(),
            "{error:?}"
        );
        assert!(error.span.end > error.span.start);
    }
}

#[test]
fn struct_defaults_cannot_resolve_self_or_later_fields_as_globals() {
    for definition in ["value: int = value", "value: int = later\nlater: int = 1"] {
        let source = format!(
            "const value = 10\nconst later = 20\nstruct Item\n{definition}\nendstruct\nfunc main()\nendfunc\n"
        );
        assert!(
            check(&source)
                .unwrap_err()
                .message
                .contains("自身や後続のフィールド")
        );
    }
}

#[test]
fn generic_struct_defaults_are_checked_even_when_all_fields_are_supplied() {
    let source =
        "struct Box[T]\nvalue: T = true\nendstruct\nfunc main()\nlet b = Box[int](1)\nendfunc\n";
    let error = check(source).unwrap_err();
    assert!(error.message.contains("フィールド `value` の初期値"));
    assert!(error.message.contains("必要な型は `int`"));
    assert_eq!(error.span.start, source.find("true").unwrap());
}

#[test]
fn foreign_struct_default_diagnostics_use_the_declaring_module() {
    for generic in [false, true] {
        let (params, ty, arguments) = if generic {
            ("[T]", "T", "[int]")
        } else {
            ("", "int", "")
        };
        let entry = xb_syntax::parse(&format!(
            "import .values\nfunc main()\nlet p = values.Point{arguments}(1)\nendfunc\n"
        ))
        .unwrap();
        let source = format!("pub struct Point{params}\nvalue: {ty} = true\nendstruct\n");
        let library = xb_syntax::parse(&source).unwrap();
        let error = analyze_project(
            &[
                Module {
                    selected_imports: Vec::new(),
                    program: &entry,
                    imports: HashMap::from([("values".into(), ModuleId(1))]),
                },
                Module {
                    selected_imports: Vec::new(),
                    program: &library,
                    imports: HashMap::new(),
                },
            ],
            &[ModuleId(1), ModuleId(0)],
        )
        .unwrap_err();
        assert_eq!(error.module, ModuleId(1));
        assert_eq!(error.diagnostic.span.start, source.find("true").unwrap());
        assert!(
            error
                .diagnostic
                .message
                .contains("フィールド `value` の初期値")
        );
    }
}

#[test]
fn type_errors_explain_the_context_and_both_types() {
    for (definitions, body, context, expected, actual) in [
        (
            "",
            "let label: str = 1",
            "変数 `label` の初期値",
            "str",
            "int",
        ),
        (
            "",
            "let count = 1\ncount = true",
            "変数 `count` への代入",
            "int",
            "bool",
        ),
        (
            "func value() -> int\nreturn true\nendfunc\n",
            "",
            "戻り値",
            "int",
            "bool",
        ),
        (
            "func f(value: int)\nendfunc\n",
            "f(true)",
            "関数 `f`: 1 番目の引数",
            "int",
            "bool",
        ),
    ] {
        let source = format!("{definitions}func main()\n{body}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains(context), "{error:?}");
        assert!(
            error.message.contains(&format!("必要な型は `{expected}`")),
            "{error:?}"
        );
        assert!(
            error.message.contains(&format!("実際の型は `{actual}`")),
            "{error:?}"
        );
        assert!(error.hint.is_some());
    }
}

#[test]
fn arity_errors_show_required_ranges_and_actual_counts() {
    for (body, expected, actual) in [
        ("f()", "1〜2", 0),
        ("f(1, 2, 3)", "1〜2", 3),
        ("math.floor()", "1", 0),
        ("copy()", "1", 0),
    ] {
        let source = format!(
            "import math\nfunc f(first: int, second: int = 0)\nendfunc\nfunc main()\n{body}\nendfunc\n"
        );
        let error = check(&source).unwrap_err();
        assert!(
            error.message.contains(&format!("必要な個数は {expected}")),
            "{error:?}"
        );
        assert!(
            error.message.contains(&format!("実際の個数は {actual}")),
            "{error:?}"
        );
        assert!(error.hint.is_some());
    }
}

#[test]
fn rejected_overloads_keep_each_candidates_type_explanation() {
    let error = check("func f(value: int)\nendfunc\nfunc f(value: float)\nendfunc\nfunc main()\nf(true)\nendfunc\n").unwrap_err();
    let hint = error.hint.unwrap();
    assert!(hint.contains("必要な型は `int`、実際の型は `bool`"));
    assert!(hint.contains("必要な型は `float`、実際の型は `bool`"));
}

#[test]
fn function_value_mismatches_show_required_and_declared_signatures() {
    let error =
        check("func f(value: int)\nendfunc\nfunc main()\nlet callback: func(bool) = f\nendfunc\n")
            .unwrap_err();
    assert!(
        error.message.contains("必要な型は `func(bool)`"),
        "{error:?}"
    );
    assert!(
        error.message.contains("定義されている型は `func(int)`"),
        "{error:?}"
    );
    assert!(error.hint.is_some());
}

#[test]
fn copy_rejects_noncontainers_and_wrong_arity() {
    let prefix = "import files\nimport net\nenum Color\nRed\nendenum\nstruct Box\nvalue: int\nendstruct\nfunc action()\nendfunc\nfunc values() -> stream[int]\nyield 1\nendfunc\n";
    for (declaration, value) in [
        ("", "1"),
        ("", "1.5"),
        ("", "true"),
        ("", "byte(1)"),
        ("", "\"text\""),
        ("", "Color.Red"),
        ("", "Box(1)"),
        ("", "action"),
        ("", "values()"),
        ("", "files.open(\"unused\", \"rb\")"),
        ("", "net.tcp_connect(\"localhost\", 1234)"),
        ("", "net.tcp_listen(\"localhost\", 1234)"),
        ("", "net.udp_bind(\"localhost\", 1234)"),
        ("let optional: int[]? = null\n", "optional"),
        ("", "null"),
    ] {
        let source = format!("{prefix}func main()\n{declaration}copy({value})\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert_eq!(
            error.message, "`copy()` の引数には配列、`bytes`、`dict`、`set` のいずれかが必要です",
            "{value}: {error:?}"
        );
        assert_eq!(&source[error.span.start..error.span.end], value);
    }
    for call in ["copy()", "copy([1], [2])"] {
        let source = format!("func main()\n{call}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains("`copy` の引数の個数が不正です"));
        assert!(error.hint.is_some());
        assert_eq!(&source[error.span.start..error.span.end], call);
    }
}

#[test]
fn copy_preserves_container_types_and_respects_user_functions() {
    check(
        "alias Numbers = int[]\nfunc duplicate[T](value: T) -> T\nreturn copy(value)\nendfunc\nfunc main()\nlet a: Numbers = duplicate([1])\nlet b: int[,] = copy(array(0, 2, 3))\nlet c: dict[str, int] = copy({})\nlet d: set[str] = copy({})\nlet e: int[] = copy([])\nlet f: bytes = duplicate(b\"\")\nlet optional: int[]? = [1]\nif optional != null then\nlet g = copy(optional)\nendif\nendfunc\n",
    )
    .unwrap();
    check("func copy(value: int) -> int\nreturn value\nendfunc\nfunc main()\nlet n = copy(1)\nendfunc\n").unwrap();
    let error = check("func main()\nlet value: str[] = copy([1])\nendfunc\n").unwrap_err();
    assert!(error.message.contains("型が一致しません"));
}

#[test]
fn overload_diagnostics_keep_single_candidate_errors_and_competing_candidate_spans() {
    for (definitions, call, message, marked) in [
        (
            "func f(x: int)\nendfunc",
            "f(true)",
            "必要な型は `int`、実際の型は `bool`",
            "true",
        ),
        (
            "func f(x: int)\nendfunc",
            "f(missing)",
            "未定義の名前です: missing",
            "missing",
        ),
        (
            "func f(x: int)\nendfunc",
            "f()",
            "必要な個数は 1 個、実際の個数は 0 個",
            "f()",
        ),
        (
            "func f(x: int)\nendfunc\nfunc f(x: float)\nendfunc",
            "f(true)",
            "関数 `f` の引数の型に一致する定義がありません",
            "f(true)",
        ),
        (
            "func f(x: int)\nendfunc\nfunc f(x: float)\nendfunc",
            "f(byte(1))",
            "オーバーロードの解決が曖昧です",
            "f",
        ),
        (
            "func f(x: int, y: float)\nendfunc\nfunc f(x: float, y: int)\nendfunc",
            "f(1, 1)",
            "オーバーロードの解決が曖昧です",
            "f",
        ),
        (
            "func f(x: int, y: int = 0)\nendfunc\nfunc f(x: int, y: bool = false)\nendfunc",
            "f(1)",
            "オーバーロードの解決が曖昧です",
            "f",
        ),
        (
            "func f(x: int[])\nendfunc\nfunc f(x: str[])\nendfunc",
            "f([])",
            "オーバーロードの解決が曖昧です",
            "f",
        ),
        (
            "",
            "math.floor(true)",
            "必要な型は `float`、実際の型は `bool`",
            "true",
        ),
        (
            "",
            "math.floor(missing)",
            "未定義の名前です: missing",
            "missing",
        ),
        (
            "",
            "math.abs(true)",
            "標準関数 `math.abs` の引数の型に一致する定義がありません",
            "math.abs(true)",
        ),
        (
            "",
            "math.abs(byte(1))",
            "オーバーロードの解決が曖昧です",
            "math.abs(byte(1))",
        ),
        (
            "",
            "math.abs()",
            "必要な個数は 1 個、実際の個数は 0 個",
            "math.abs()",
        ),
        ("", "math.unknown()", "未定義の名前です: unknown", "unknown"),
    ] {
        let source = format!("import math\nfunc main()\n{call}\nendfunc\n{definitions}\n");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains(message), "{call}: {error:?}");
        let start = source.find(call).unwrap() + call.find(marked).unwrap();
        assert_eq!(
            error.span,
            Span {
                start,
                end: start + marked.len()
            },
            "{call}: {error:?}"
        );
    }
}

// Each statement body has independent coverage, including both branches and the
// try body, catch body, and finally body. These tests exercise the analyses that
// consume the shared traversal rather than reproducing its dispatch table.
const BLOCKS: &[(&str, &str)] = &[
    ("if true then\n", "\nendif"),
    ("if false then\nelse\n", "\nendif"),
    ("if false then\nelseif true then\n", "\nendif"),
    (
        "if false then\nelseif false then\nelseif true then\n",
        "\nendif",
    ),
    ("while false\n", "\nendwhile"),
    ("for i = 1 to 1\n", "\nnext"),
    ("for i in [1]\n", "\nnext"),
    (
        "with resource = files.open(\"unused\", \"r\")\n",
        "\nendwith",
    ),
    ("try\n", "\ncatch error: Error\nendtry"),
    ("try\ncatch error: Error\n", "\nendtry"),
    ("try\nfinally\n", "\nendtry"),
    ("switch 1\ncase 1\n", "\nendswitch"),
    ("switch 1\ncase else\n", "\nendswitch"),
];

#[test]
fn finds_yield_in_every_statement_body_and_reports_its_span() {
    for (before, after) in BLOCKS {
        let source = format!("import files\nfunc main()\n{before}yield 1{after}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert!(
            error.message.contains("`yield` を含む関数"),
            "{before}: {error:?}"
        );
        assert_eq!(&source[error.span.start..error.span.end], "yield 1");
    }
}

#[test]
fn yield_search_stops_at_the_first_yield_in_source_order() {
    let source = "func main()\ntry\nyield 1\ncatch error: Error\nyield 2\nfinally\nyield 3\nendtry\nyield 4\nendfunc\n";
    let error = check(source).unwrap_err();
    assert_eq!(&source[error.span.start..error.span.end], "yield 1");
}

#[test]
fn resolves_named_types_and_specializes_generic_annotations_in_every_body() {
    for (before, after) in BLOCKS {
        let source = format!(
            "import files\nalias Count = int\nfunc main()\n{before}let count: Count = 1{after}\nuse_value(1)\nendfunc\nfunc use_value[T](value: T)\n{before}let copy: T = value{after}\nendfunc\n"
        );
        check(&source).unwrap_or_else(|error| panic!("{before}: {error:?}"));

        let source =
            format!("import files\nfunc main()\n{before}let count: Missing = 1{after}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert_eq!(error.message, "未定義の名前です: Missing", "{before}");
        assert_eq!(&source[error.span.start..error.span.end], "Missing");
    }
}

#[test]
fn resolves_and_specializes_catch_types_before_their_bodies() {
    check("func main()\nrecover(ValueError(\"error\"))\nendfunc\nfunc recover[E](error: E)\ntry\nthrow error\ncatch caught: E\nlet copy: E = caught\nendtry\nendfunc\n").unwrap();
    for (body, expected) in [
        (
            "try\nlet x: First = 1\ncatch error: Second\nendtry",
            "First",
        ),
        (
            "try\ncatch error: First\nlet x: Second = 1\nendtry",
            "First",
        ),
        (
            "try\ncatch error: Error\nlet x: First = 1\nfinally\nlet y: Second = 1\nendtry",
            "First",
        ),
    ] {
        let source = format!("func main()\n{body}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert_eq!(error.message, format!("未定義の名前です: {expected}"));
        assert_eq!(&source[error.span.start..error.span.end], expected);
    }
}

#[test]
fn nested_writes_invalidate_optional_narrowing_before_loop_analysis() {
    for (before, after) in BLOCKS {
        let source = format!(
            "import files\nfunc main()\nendfunc\nfunc f(flag: bool)\nlet value: int? = 1\nif value != null then\nwhile flag\nlet unsafe_value: int = value\n{before}value = null{after}\nendwhile\nendif\nendfunc\n"
        );
        let error = check(&source).unwrap_err();
        assert_eq!(
            error.message,
            "変数 `unsafe_value` の初期値: 型が一致しません。必要な型は `int`、実際の型は `int?` です",
            "{before}: {error:?}"
        );
        let expected = source.find("= value\n").unwrap() + 2;
        assert_eq!(
            error.span,
            Span {
                start: expected,
                end: expected + "value".len()
            },
            "{before}"
        );
    }
}

#[test]
fn explicit_and_inferred_types_keep_nested_shapes_and_nominal_identity() {
    let definitions = "
import json
alias Count = int
enum Flag
    Ready
endenum
struct Box[T]
    value: T
endstruct
func identity[T](value: T) -> T
    let copy: T = value
    return copy
endfunc
func number(value: Count) -> Count
    return value
endfunc
func consume(value: Count)
endfunc
func numbers() -> stream[Count]
    yield 1
endfunc
";
    for (ty, value) in [
        ("Count[]", "[1]"),
        ("Count[,]", "array(1, 2, 3)"),
        ("Count?", "null"),
        ("Count?[]", "[null, 1]"),
        ("Count[]?", "[1]"),
        ("set[Count]", "{1}"),
        ("dict[str, Count[]]", "{\"a\": [1]}"),
        ("stream[Count]", "numbers()"),
        ("func(Count) -> Count", "number"),
        ("func(Count)", "consume"),
        ("Box[Count[]]", "Box[Count[]]([1])"),
        ("Flag", "Flag.Ready"),
        ("json.Json", "json.number(1)"),
        ("ValueError", "ValueError(\"error\")"),
        ("bool", "true"),
        ("byte", "byte(255)"),
        ("str", "\"text\""),
        ("bytes", "b\"data\""),
        ("float", "1.5"),
    ] {
        let source = format!(
            "{definitions}\nfunc main()\nlet value: {ty} = identity[{ty}]({value})\nlet inferred: {ty} = identity(value)\nendfunc\n"
        );
        check(&source).unwrap_or_else(|error| panic!("{ty}: {error:?}"));
    }
}

#[test]
fn substitutes_parameters_in_container_and_function_signatures() {
    for (ty, value) in [
        ("T[,]", "array(1, 2, 2)"),
        ("T[]?", "[1]"),
        ("T?[]", "[null, 1]"),
        ("dict[str, T[]]", "{\"key\": [1]}"),
        ("set[T]", "{1}"),
        ("stream[T]", "numbers()"),
        ("func(T) -> T", "number"),
        ("func(T)", "consume"),
        ("Box[T[]]", "Box[int[]]([1])"),
    ] {
        let concrete = ty.replace('T', "int");
        let source = format!(
            "struct Box[T]\nvalue: T\nendstruct\nfunc number(x: int) -> int\nreturn x\nendfunc\nfunc consume(x: int)\nendfunc\nfunc numbers() -> stream[int]\nyield 1\nendfunc\nfunc roundtrip[T](value: {ty}) -> {ty}\nlet copy: {ty} = value\nreturn copy\nendfunc\nfunc main()\nlet explicit: {concrete} = roundtrip[int]({value})\nlet inferred: {concrete} = roundtrip(explicit)\nendfunc\n"
        );
        check(&source).unwrap_or_else(|error| panic!("{ty}: {error:?}"));
    }
}

#[test]
fn invalid_nested_types_keep_declaration_and_call_diagnostic_positions() {
    for (body, message, marked) in [
        (
            "let bad: (int?)? = null",
            "Optional 型を二重にできません",
            "bad",
        ),
        (
            "let bad: dict[float, int] = {}",
            "型 `float` は辞書キーや集合要素には使えません",
            "bad",
        ),
        (
            "let bad: set[int[]] = {}",
            "型 `int[]` は辞書キーや集合要素には使えません",
            "bad",
        ),
        (
            "let bad = empty[(int?)?]()",
            "Optional 型を二重にできません",
            "empty[(int?)?]()",
        ),
        (
            "let bad = empty[dict[float, int]]()",
            "型 `float` は辞書キーや集合要素には使えません",
            "empty[dict[float, int]]()",
        ),
        (
            "let bad = empty[func(int) -> set[float]]()",
            "型 `float` は辞書キーや集合要素には使えません",
            "empty[func(int) -> set[float]]()",
        ),
        (
            "let bad = optional[int?](null)",
            "Optional 型を二重にできません",
            "optional[int?](null)",
        ),
    ] {
        let source = format!(
            "func empty[T]() -> T[]\nreturn []\nendfunc\nfunc optional[T](value: T) -> T?\nreturn value\nendfunc\nfunc main()\n{body}\nendfunc\n"
        );
        let error = check(&source).unwrap_err();
        assert_eq!(error.message, message, "{body}");
        assert_eq!(&source[error.span.start..error.span.end], marked, "{body}");
    }
}

#[test]
fn generic_keys_are_checked_after_substitution() {
    let definitions = "func pair[K](key: K) -> dict[K, int]\nreturn {key: 1}\nendfunc\nfunc singleton[K](key: K) -> set[K]\nreturn {key}\nendfunc\n";
    for value in ["1", "true", "byte(2)", "\"text\""] {
        let source =
            format!("{definitions}\nfunc main()\npair({value})\nsingleton({value})\nendfunc");
        check(&source).unwrap();
    }
    for call in ["pair(1.5)", "singleton([1])"] {
        let source = format!("{definitions}\nfunc main()\n{call}\nendfunc");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains("辞書キーや集合要素"), "{error:?}");
        assert_eq!(&source[error.span.start..error.span.end], call);
    }
}

#[test]
fn nested_type_errors_preserve_resolution_and_validation_order() {
    for (body, expected, marked) in [
        (
            "let bad: dict[float, Missing] = {}",
            "未定義の名前です: Missing",
            "Missing",
        ),
        (
            "empty[dict[float, Missing]]()",
            "未定義の名前です: Missing",
            "Missing",
        ),
        (
            "empty[func(First) -> Second]()",
            "未定義の名前です: First",
            "First",
        ),
        (
            "let value: int? = null\npair(1.5, value)",
            "型 `float` は辞書キーや集合要素には使えません",
            "pair(1.5, value)",
        ),
    ] {
        let source = format!(
            "func empty[T]() -> T[]\nreturn []\nendfunc\nfunc pair[K, V](key: K, value: V) -> dict[K, V?]\nreturn {{key: value}}\nendfunc\nfunc main()\n{body}\nendfunc\n"
        );
        let error = check(&source).unwrap_err();
        assert_eq!(error.message, expected, "{body}");
        assert_eq!(&source[error.span.start..error.span.end], marked, "{body}");
    }
}

#[test]
fn elseif_checks_unreachable_conditions_bodies_and_sibling_scopes() {
    for (body, expected, token) in [
        (
            "if true then\nelseif 1 then\nendif",
            "必要な型は `bool`",
            "1 then",
        ),
        (
            "if true then\nelseif false then\nlet bad: int = true\nendif",
            "必要な型は `int`",
            "true\nendif",
        ),
        (
            "if true then\nlet branch_local = 1\nelseif branch_local == 1 then\nendif",
            "未定義の名前です: branch_local",
            "branch_local ==",
        ),
        (
            "if false then\nelseif true then\nlet branch_local = 1\nelseif false then\nprint(branch_local)\nendif",
            "未定義の名前です: branch_local",
            "branch_local)",
        ),
        (
            "if false then\nelseif true then\nlet branch_local = 1\nelse\nprint(branch_local)\nendif",
            "未定義の名前です: branch_local",
            "branch_local)",
        ),
        (
            "if false then\nelseif true then\nlet branch_local = 1\nendif\nprint(branch_local)",
            "未定義の名前です: branch_local",
            "branch_local)",
        ),
    ] {
        let source = format!("func main()\n{body}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains(expected), "{error:?}");
        assert_eq!(error.span.start, source.find(token).unwrap(), "{error:?}");
    }
    check("func main()\nif false then\nlet local = 1\nelseif true then\nlet local = false\nelse\nlet local = \"text\"\nendif\nendfunc\n").unwrap();
}

#[test]
fn elseif_optional_facts_match_nested_if_else() {
    for (body, accepted) in [
        (
            "if x == null then\nreturn\nelseif x > 0 then\nlet n: int = x\nelseif flag then\nlet n: int = x\nelse\nlet n: int = x\nendif\nlet n: int = x",
            true,
        ),
        (
            "if flag then\nreturn\nelseif x != null then\nlet n: int = x\nelse\nreturn\nendif\nlet n: int = x",
            true,
        ),
        (
            "if flag then\nx = null\nelseif x == null then\nreturn\nelse\nlet n: int = x\nendif\nlet n: int = x",
            false,
        ),
        (
            "if x != null then\nelseif flag then\nlet n: int = x\nendif",
            false,
        ),
        (
            "if flag then\nelseif x != null then\nx = null\nlet n: int = x\nendif",
            false,
        ),
        (
            "if x == null then\nreturn\nelseif false then\nreturn\nendif\nlet n: int = x",
            true,
        ),
        // A suffix that cannot fall through must not erase the first branch's facts.
        (
            "if x != null then\nelseif true then\nreturn\nelse\nreturn\nendif\nlet n: int = x",
            true,
        ),
        // Unreachable writes do not erase facts from reachable branches.
        (
            "if x == null then\nreturn\nendif\nif false then\nx = null\nendif\nlet n: int = x",
            true,
        ),
        (
            "if x == null then\nreturn\nendif\nif true then\nelse\nx = null\nendif\nlet n: int = x",
            true,
        ),
        (
            "if x == null then\nreturn\nendif\nif flag then\nelseif false then\nx = null\nendif\nlet n: int = x",
            true,
        ),
        (
            "if x == null then\nreturn\nendif\nif flag then\nelseif true then\nelse\nx = null\nendif\nlet n: int = x",
            true,
        ),
        (
            "if x == null then\nreturn\nendif\nif flag then\nelseif false then\nx = null\nreturn\nendif\nlet n: int = x",
            true,
        ),
        (
            "if x == null then\nreturn\nendif\nif flag then\nelseif true then\nreturn\nelse\nx = null\nendif\nlet n: int = x",
            true,
        ),
        (
            "if x == null then\nreturn\nendif\nif flag then\nelseif not flag then\nx = null\nendif\nlet n: int = x",
            false,
        ),
    ] {
        let mut count = 0;
        let mut nested = String::new();
        for line in body.lines() {
            if let Some(condition) = line.strip_prefix("elseif ") {
                count += 1;
                nested.push_str(&format!("else\nif {condition}\n"));
            } else {
                if line == "endif" {
                    nested.push_str(&"endif\n".repeat(count));
                }
                nested.push_str(line);
                nested.push('\n');
            }
        }
        let program = |body: &str| {
            format!("func main()\nendfunc\nfunc f(x: int?, flag: bool)\n{body}\nendfunc\n")
        };
        let result = check(&program(body));
        let reference = check(&program(&nested));
        assert_eq!(result.is_ok(), accepted, "{body}: {result:?}");
        assert_eq!(result.is_ok(), reference.is_ok(), "{body}");
        if let (Err(actual), Err(expected)) = (result, reference) {
            assert_eq!(actual.message, expected.message, "{body}");
        }
    }
}

#[test]
fn constant_conditions_select_only_reachable_optional_facts() {
    for (condition, known) in [
        ("true", true),
        ("false", false),
        ("not false", true),
        ("not true", false),
        ("true and not false", true),
        ("false or not true", false),
        ("false and flag", false),
        ("true or flag", true),
        ("true == not false", true),
        ("false != false", false),
        ("-1 + 2 < 3", true),
        ("1 + 2 >= 4", false),
        ("1 <= 1", true),
        ("2 > 3", false),
        ("ALWAYS", true),
        ("NEVER", false),
    ] {
        // Each branch must be selected independently of whether its sibling
        // preserves or invalidates the incoming non-null fact.
        for (yes, no) in [("", "x = null"), ("x = null", "")] {
            let accepted = if known { yes } else { no }.is_empty();
            for body in [
                format!("if {condition} then\n{yes}\nelse\n{no}\nendif"),
                format!("if flag then\nelseif {condition} then\n{yes}\nelse\n{no}\nendif"),
                format!("if flag then\nelse\nif {condition} then\n{yes}\nelse\n{no}\nendif\nendif"),
            ] {
                let source = format!(
                    "const ALWAYS = true\nconst NEVER = false\nfunc main()\nendfunc\nfunc f(x: int?, flag: bool)\nif x == null then\nreturn\nendif\n{body}\nlet n: int = x\nendfunc\n"
                );
                let result = check(&source);
                assert_eq!(result.is_ok(), accepted, "{source}: {result:?}");
                if let Err(error) = result {
                    assert!(error.message.contains("実際の型は `int?`"), "{error:?}");
                }
            }
        }
    }
    // Facts established inside the selected branch also reach the join.
    for body in [
        "if true then\nif x == null then\nreturn\nendif\nelse\nx = null\nendif",
        "if false then\nx = null\nelseif x == null then\nreturn\nelseif true then\nelse\nx = null\nendif",
        "if false then\nx = null\nelse\nif x == null then\nreturn\nelse\nif true then\nelse\nx = null\nendif\nendif\nendif",
    ] {
        let source =
            format!("func main()\nendfunc\nfunc f(x: int?)\n{body}\nlet n: int = x\nendfunc\n");
        check(&source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn optional_facts_exclude_exiting_paths_but_include_reachable_writes() {
    for exit in [
        "return",
        "throw ValueError(\"stop\")",
        "break",
        "continue",
        "system.exit(0)",
    ] {
        for body in [
            format!("if flag then\nx = null\n{exit}\nelseif false then\nx = null\nendif"),
            format!("if flag then\nx = null\n{exit}\nelseif true then\nelse\nx = null\nendif"),
            format!("if flag then\nx = null\n{exit}\nelse\nif false then\nx = null\nendif\nendif"),
        ] {
            let source = format!(
                "import system\nfunc main()\nendfunc\nfunc f(x: int?, flag: bool)\nwhile flag\nif x == null then\nreturn\nendif\n{body}\nlet n: int = x\nendwhile\nendfunc\n"
            );
            check(&source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
        }
    }
    for body in [
        "if flag then\nx = null\nendif",
        "if false then\nelseif flag then\nx = null\nendif",
        "if flag then\nelseif true then\nx = null\nendif",
        "if flag then\nreturn\nelseif false then\nelse\nx = null\nendif",
    ] {
        let source = format!(
            "func main()\nendfunc\nfunc f(x: int?, flag: bool)\nif x == null then\nreturn\nendif\n{body}\nlet n: int = x\nendfunc\n"
        );
        let error = check(&source).unwrap_err();
        assert!(
            error.message.contains("実際の型は `int?`"),
            "{source}: {error:?}"
        );
    }
}

#[test]
fn unreachable_conditions_and_bodies_are_still_checked() {
    for (invalid, expected) in [
        ("if 1 then\nendif", "必要な型は `bool`、実際の型は `int`"),
        ("print(missing)", "未定義の名前です: missing"),
        ("let n: int = false", "必要な型は `int`、実際の型は `bool`"),
    ] {
        for body in [
            format!("if false then\n{invalid}\nendif"),
            format!("if true then\nelseif false then\n{invalid}\nendif"),
            format!("if true then\nelse\n{invalid}\nendif"),
        ] {
            let source = format!("func main()\n{body}\nendfunc\n");
            let error = check(&source).unwrap_err();
            assert!(error.message.contains(expected), "{source}: {error:?}");
        }
    }
    for (condition, expected) in [
        ("1", "必要な型は `bool`、実際の型は `int`"),
        ("missing", "未定義の名前です: missing"),
        ("true and 1", "型"),
    ] {
        let source =
            format!("func main()\nif true then\nelseif {condition} then\nendif\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains(expected), "{source}: {error:?}");
        assert!(
            error.span.start >= source.find("elseif ").unwrap() + 7,
            "{error:?}"
        );
    }
}

#[test]
fn elseif_return_analysis_matches_nested_branches() {
    for (body, accepted) in [
        (
            "if flag then\nreturn 1\nelseif not flag then\nreturn 2\nelse\nreturn 3\nendif",
            true,
        ),
        (
            "if flag then\nreturn 1\nelseif true then\nreturn 2\nendif",
            true,
        ),
        (
            "if flag then\nreturn 1\nelseif false then\nreturn 2\nendif",
            false,
        ),
        (
            "if flag then\nelseif true then\nreturn 2\nelse\nreturn 3\nendif",
            false,
        ),
    ] {
        let source = format!("func main()\nendfunc\nfunc f(flag: bool) -> int\n{body}\nendfunc\n");
        assert_eq!(check(&source).is_ok(), accepted, "{source}");
    }
}

#[test]
fn continue_diagnostics_point_to_the_jump_and_enforce_finally_boundaries() {
    for (body, expected) in [
        ("continue", "`continue` はループ内でのみ使えます"),
        (
            "switch 1\ncase 1\ncontinue\nendswitch",
            "`continue` はループ内でのみ使えます",
        ),
        (
            "while true\ntry\nfinally\ncontinue\nendtry\nendwhile",
            "`finally` の外へ `continue` できません",
        ),
        (
            "for i = 1 to 2\ntry\nfinally\ncontinue\nendtry\nnext",
            "`finally` の外へ `continue` できません",
        ),
        (
            "for value in [1]\ntry\nfinally\ncontinue\nendtry\nnext",
            "`finally` の外へ `continue` できません",
        ),
        (
            "while true\ntry\nfinally\nwhile true\ntry\nfinally\ncontinue\nendtry\nendwhile\nendtry\nendwhile",
            "`finally` の外へ `continue` できません",
        ),
    ] {
        let source = format!("func main()\n{body}\nendfunc\n");
        let error = check(&source).unwrap_err();
        assert_eq!(error.message, expected, "{source}");
        assert_eq!(error.span.start, source.find("continue").unwrap());
        assert_eq!(&source[error.span.start..error.span.end], "continue");
    }
    for body in [
        "try\nfinally\nwhile false\ncontinue\nendwhile\nendtry",
        "try\nfinally\nfor i = 1 to 2\ncontinue\nnext\nendtry",
        "try\nfinally\nfor item in [1]\ncontinue\nnext\nendtry",
        "while false\nswitch 1\ncase 1\ncontinue\nendswitch\nendwhile",
        "while false\ntry\ncontinue\ncatch e\ncontinue\nfinally\nprint(1)\nendtry\nendwhile",
    ] {
        check(&format!("func main()\n{body}\nendfunc\n")).unwrap();
    }
    let error = check("func main()\nwhile false\ncontinue\nprint(missing)\nendwhile\nendfunc\n")
        .unwrap_err();
    assert_eq!(error.message, "未定義の名前です: missing");
}

#[test]
fn continue_return_analysis_distinguishes_next_iteration_from_loop_exit() {
    for (body, accepted) in [
        ("for i = 1 to 1\ncontinue\nnext", false),
        ("for i = 1 to 1\ncontinue\nnext\nreturn 1", true),
        (
            "for i = 1 to 1\nif flag then\ncontinue\nelse\nreturn 1\nendif\nnext",
            false,
        ),
        (
            "for i = 1 to 1\ntry\ncontinue\nfinally\nprint(1)\nendtry\nnext",
            false,
        ),
        (
            "for i = 1 to 1\ntry\ncontinue\nfinally\nthrow ValueError(\"cancel\")\nendtry\nnext",
            true,
        ),
        ("while true\ncontinue\nendwhile", true),
        ("while true\ncontinue\nbreak\nendwhile", true),
        (
            "while true\nif flag then\ncontinue\nelse\nreturn 1\nendif\nendwhile",
            true,
        ),
        (
            "while true\nfor i = 1 to 1\ncontinue\nnext\nbreak\nendwhile",
            false,
        ),
        ("for i = 1 to 1\nwhile true\ncontinue\nendwhile\nnext", true),
        ("for item in [1]\ncontinue\nnext", false),
        (
            "for i = 1 to 1\nswitch 1\ncase 1\ncontinue\nendswitch\nnext",
            false,
        ),
    ] {
        let source = format!("func main()\nendfunc\nfunc f(flag: bool) -> int\n{body}\nendfunc\n");
        let result = check(&source);
        assert_eq!(result.is_ok(), accepted, "{source}: {result:?}");
    }
}

#[test]
fn continue_paths_do_not_contribute_optional_facts_to_breaks_or_following_statements() {
    for body in [
        "while flag\nif x == null then\ncontinue\nendif\nlet n: int = x\nendwhile",
        "for i = 1 to 2\nif x == null then\ncontinue\nendif\nlet n: int = x\nnext",
        "for item in [1, 2]\nif x == null then\ncontinue\nendif\nlet n: int = x\nnext",
        "while x == null\ncontinue\nendwhile\nlet n: int = x",
        "while true\nif x == null then\ncontinue\nendif\nbreak\nendwhile\nlet n: int = x",
    ] {
        let source =
            format!("func main()\nendfunc\nfunc f(x: int?, flag: bool)\n{body}\nendfunc\n");
        check(&source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
    let source = "func main()\nendfunc\nfunc f(x: int?)\nfor i = 1 to 2\nif x == null then\ncontinue\nendif\nnext\nlet n: int = x\nendfunc\n";
    let error = check(source).unwrap_err();
    assert!(error.message.contains("実際の型は `int?`"));
}

#[test]
fn typed_json_rejects_unsupported_types_and_wrong_call_shapes() {
    for (body, message) in [
        (
            r#"json.decode[dict[str, int]]("{}")"#,
            "JSON への型付き変換",
        ),
        (r#"json.decode[int[,]]("[]")"#, "JSON への型付き変換"),
        (r#"json.decode[Bad]("{}")"#, "JSON への型付き変換"),
        (r#"json.encode(b"bytes")"#, "JSON への型付き変換"),
        (r#"json.encode(json.parse("1"))"#, "JSON への型付き変換"),
        (r#"json.encode[int](1)"#, "型は引数の値から"),
        (r#"json.decode("1")"#, "型引数が1つ"),
        (r#"json.decode[int, str]("1")"#, "型引数が1つ"),
        (r#"json.decode[int](7)"#, "必要な型は `str`"),
    ] {
        let source = format!(
            "import json\nstruct Bad\nfield: bytes?\nendstruct\nfunc main()\n{body}\nendfunc\n"
        );
        let error = check(&source).unwrap_err();
        assert!(error.message.contains(message), "{body}: {error:?}");
    }
}

#[test]
fn recursive_json_helpers_are_shared_but_expanding_generics_stop() {
    let src = "import json\nstruct Node\nchildren: Node[]\nendstruct\nfunc main()\nlet tree = json.decode[Node](\"{}\")\njson.encode(tree)\nendfunc\n";
    let once = check(src).unwrap();
    let twice =
        check(&src.replace("json.encode(tree)", "json.encode(tree)\njson.encode(tree)")).unwrap();
    assert_eq!(once.functions.len(), twice.functions.len());
    let growing = "import json\nstruct Node[T]\nchildren: Node[T[]][]\nendstruct\nfunc main()\njson.decode[Node[int]](\"{}\")\nendfunc\n";
    assert!(check(growing).unwrap_err().message.contains("具体化が上限"));
}

#[test]
fn private_members_use_the_declaring_type_not_the_module_or_alias() {
    let header = "struct Vault\nprivate code: int = 7\nprivate func read() -> int\nreturn self.code\nendfunc\nfunc read_other(other: Vault) -> int\nreturn other.read()\nendfunc\nendstruct\nalias Alias = Vault\n";
    for (body, token) in [
        ("let a = Alias()\nprint(a.code)", "code"),
        ("let a = Vault()\na.code = 1", "code"),
        ("let a = Vault()\na.code += 1", "code"),
        ("let a = Alias()\na.read()", "read"),
        ("let a = Vault()\nlet refval = a.read", "read"),
    ] {
        let src = format!("{header}func main()\n{body}\nendfunc");
        let err = check(&src).unwrap_err();
        assert!(err.message.contains("非公開"), "{err:?}");
        assert_eq!(&src[err.span.start..err.span.end], token);
    }
    for stmt in ["return a.code", "return a.read()"] {
        let src = format!(
            "{header}struct Other\na: Alias\nfunc check(a: Alias) -> int\n{stmt}\nendfunc\nendstruct\nfunc main()\nendfunc"
        );
        assert!(check(&src).unwrap_err().message.contains("非公開"));
    }
    check(&format!(
        "{header}func main()\nlet a = Alias()\nprint(a.read_other(a))\nendfunc"
    ))
    .unwrap();
}

#[test]
fn private_fields_are_not_constructor_parameters_even_inside_methods() {
    let record = "struct S\nfirst: int\nprivate secret: int = first + 1\nlast: int = secret + 4\n";
    for (call, want) in [
        ("S(1, secret=2)", "非公開"),
        ("S(1, 2, 3)", "個数"),
        ("S(last=1)", "フィールド名"),
    ] {
        for src in [
            format!("{record}endstruct\nfunc main()\nlet a = {call}\nendfunc"),
            format!(
                "{record}func make() -> S\nreturn {call}\nendfunc\nendstruct\nfunc main()\nendfunc"
            ),
        ] {
            assert!(check(&src).unwrap_err().message.contains(want), "{call}");
        }
    }
    for field in ["int", "int?"] {
        let src = format!(
            "struct S\nprivate missing: {field}\nx: int = 8\nendstruct\nfunc main()\nlet s = S()\nendfunc"
        );
        assert!(check(&src).unwrap_err().message.contains("既定値がない"));
    }
    for fields in ["private x: int = 1\ny: int", "x: int = 1\nprivate y: int"] {
        let src = format!("struct S\n{fields}\nendstruct\nfunc main()\nendfunc");
        assert!(check(&src).unwrap_err().message.contains("末尾"));
    }
    let src = "const after = 88\nstruct S\nprivate before: int = after\nafter: int = 1\nendstruct\nfunc main()\nlet s = S(2)\nendfunc";
    assert!(check(src).unwrap_err().message.contains("後続"));
}

#[test]
fn aliased_direct_creation_preserves_public_positions_and_private_diagnostics() {
    let decl = "struct Pair[T]\nfirst: T\nprivate hidden: int = 7\nlast: int = 9\nendstruct\nalias Item = Pair[int]\n";
    let source = |args: &str| format!("{decl}func main()\nlet x = Item({args})\nendfunc");
    for args in ["first=1", "first=1, last=2", "1, last=2"] {
        check(&source(args)).unwrap();
    }
    for (args, token, message) in [
        ("hidden=1", "hidden", "非公開フィールド"),
        ("1, 2, hidden=3", "hidden", "非公開フィールド"),
        ("last=1, hidden=2", "hidden", "非公開フィールド"),
        ("last=1", "last", "1 番目のフィールド名は `first`"),
        (
            "first=1, unknown=2",
            "unknown",
            "2 番目のフィールド名は `last`",
        ),
        (
            "first=1, last=2, extra=3",
            "extra",
            "3 番目のフィールドはありません",
        ),
    ] {
        let src = source(args);
        let err = check(&src).unwrap_err();
        assert!(err.message.contains(message), "{args}: {err:?}");
        assert_eq!(&src[err.span.start..err.span.end], token);
    }
}

#[test]
fn typed_json_rejects_private_fields_even_without_values_to_visit() {
    let header = "import json\nstruct Secret[T]\nprivate hidden: T? = null\nendstruct\nalias Hidden = Secret[int]\nstruct Outer\nrows: Hidden?[]\nendstruct\n";
    for ty in ["Hidden", "Hidden?", "Hidden?[]", "Outer", "Outer[]"] {
        for code in [
            format!("let v = json.decode[{ty}](\"null\")"),
            format!("let v: {ty}[] = []\nprint(json.encode(v))"),
        ] {
            let src = format!("{header}func main()\n{code}\nendfunc");
            let e = check(&src).unwrap_err();
            assert!(e.message.contains("非公開フィールド"), "{ty}: {e:?}");
        }
    }
}

#[test]
fn nested_declarations_are_lexical_and_not_first_class() {
    let wrap = |body: &str| format!("import test\nfunc main()\n{body}\nendfunc");
    let f = "func helper()\nendfunc";
    for (src, message) in [
        (wrap(&format!("helper()\n{f}")),"helper"),
        (format!("func holder()\n{f}\nendfunc\nfunc main()\nhelper()\nendfunc"),"helper"),
        (wrap(&format!("{f}\nlet h = helper")), "関数値"),
        (wrap(&format!("{f}\ntest.assert_throws[ValueError](helper)")), "関数値"),
        (format!("func get() -> func()\n{f}\nreturn helper\nendfunc\nfunc main()\nendfunc"), "関数値"),
        (wrap("let x = 1\nfunc f()\nx += 1\nendfunc"),"読み取り専用"),
        ("func f(x: int)\nfunc g()\nx = 0\nendfunc\nendfunc\nfunc main()\nendfunc".into(),"読み取り専用"),
        ("struct Box\nx: int\nendstruct\nfunc main()\nlet b = Box(1)\nfunc f()\nb.x = 0\nendfunc\nendfunc".into(),"代入できません"),
        (wrap("func identity[T](x: T) -> T\nreturn x\nendfunc"),"独自の型パラメータ"),
        (wrap(&format!("let helper = 1\n{f}")),"重複"),
        (wrap(&format!("{f}\n{f}")),"重複"),
        ("struct A\nx: int\ninit()\nself.x = 1\nfunc g() -> int\nreturn self.x\nendfunc\nendinit\nendstruct\nfunc main()\nendfunc".into(),"初期化中"),
    ] {
        let error=check(&src).unwrap_err();
        assert!(error.message.contains(message),"{src}: {error:?}");
        assert!(error.span.end>error.span.start,"{src}: {error:?}");
    }
    for src in [
        wrap("if true then\nfunc helper()\nendfunc\nendif"),
        wrap("pub func helper()\nendfunc"),
    ] {
        assert!(xb_syntax::parse(&src).is_err(), "{src}");
    }
}

#[test]
fn nested_parameter_abi_contains_only_captures_and_forwards_by_identity() {
    let src = "func main()\nlet fee=10\nlet untouched=[7]\nfunc read_fee() -> int\nreturn fee\nendfunc\nfunc relay(fee:int) -> int\nreturn read_fee() + fee\nendfunc\nprint(relay(999))\nendfunc";
    let program = check(src).unwrap();
    let f = &program.functions;
    assert_eq!(
        f.iter().map(|f| f.parameter_count).collect::<Vec<_>>(),
        [0, 1, 2, 0]
    );
    assert!(f[1].managed_parameters.is_empty());
    assert!(f[2].managed_parameters.is_empty());
    assert!(
        matches!(&f[2].statements[..],[HirStmt::Return(Some(HirExpr{kind:HirExprKind::Binary(_,left,_),..}))] if matches!(&left.kind,HirExprKind::Call{callee:Callee::Direct(FunctionId(1)),args} if matches!(&args[..],[HirExpr{kind:HirExprKind::Local(LocalId(1)),..}])))
    );
    let formatted = xb_syntax::format_source(
        "func main()\nfunc plus(x:int) -> int\nreturn x+1\nendfunc\nprint(plus(2))\nendfunc\n",
    )
    .unwrap();
    assert!(formatted.contains("    func plus(x: int) -> int\n        return x + 1\n    endfunc"));
}

#[test]
fn nested_explicit_type_arguments_are_not_value_reads() {
    let src = r#"struct Box
n:int
endstruct
func ident[T](v:T)->T
return v
endfunc
func mk()->Box
return Box(7)
endfunc
func main()
func Box()->int
return 2
endfunc
let b=ident[Box](mk())
print(b.n)
endfunc"#;
    check(src).unwrap();
    // The same spelling in array indexing really is a value expression.
    let indexed = src.replace("let b=ident[Box](mk())\nprint(b.n)", "let callbacks: (func()->Box)[]=[mk]\nlet b=callbacks[Box]()\nprint(b.n)");
    assert!(check(&indexed).unwrap_err().message.contains("関数値"));
}

#[test]
fn generic_contract_proof_uses_lexical_result_types_without_guessing_an_overload() {
    let src = r#"struct Gate implements ContextManager[int], Closeable
n:int
func enter()->int
return self.n
endfunc
func exit()
endfunc
func close()
endfunc
func is_closed()->bool
return false
endfunc
endstruct
func closed[T:Closeable](v:T)->bool
return is_closed(v)
endfunc
func outer[T](v:T)
func make(x:int)->Gate
return Gate(x)
endfunc
func make(x:str)->Gate
return Gate(7)
endfunc
with result=make(7)
print(result)
endwith
print(closed(make(v)))
endfunc
func main()
outer(1)
outer("test")
endfunc"#;
    check(src).unwrap();
    let invalid = src.replace("make(x:str)->Gate\nreturn Gate(7)", "make(x:str)->int\nreturn 7");
    assert!(check(&invalid).unwrap_err().message.contains("保証できません"));
}

#[test]
fn indexed_callbacks_shadow_generic_declarations_without_becoming_type_applications() {
    let src = r#"func pick[T](value:T)->T
return value
endfunc
func plus(n:int)->int
return n+1
endfunc
func main()
let first=pick[int](value=7)
let pick: (func(int)->int)[]=[plus]
let slot=0
print(pick[slot](first))
endfunc"#;
    check(src).unwrap();
    for (valid, invalid, message, location) in [
        (
            "pick[int](value=7)",
            "pick[1+2](value=7)",
            "角括弧には型引数が必要です",
            "pick[1+2](value=7)",
        ),
        (
            "pick[slot](first)",
            "pick[slot](n=first)",
            "関数値を呼び出すときは引数名を指定できません",
            "n",
        ),
    ] {
        let bad = src.replace(valid, invalid);
        let e = check(&bad).unwrap_err();
        assert_eq!(e.message, message);
        assert_eq!(&bad[e.span.start..e.span.end], location);
    }
}

#[test]
fn array_order_rejects_unsupported_shapes_types_and_names() {
    for body in [
        "sort([true])", "sort([Shade.Red])", "sort([[1]])", "sort(array(3, 2, 4))",
        "let a: int?[] = [1, null]\nsort(a)", "sort([Entry(1)])", "sort(1)",
        "reverse(array(0, 2, 2))", "reverse(encode(\"x\"))", "reverse(1)",
        "sort([1], 2)", "reverse()", "let result = sort([1])", "let result = reverse([1])",
        "let b = contains(array(1, 2, 2), 1)", "let b = contains([[1]], [1])",
        "let b = contains([Entry(1)], Entry(1))", "let b = contains([encode(\"x\")], encode(\"x\"))",
        "let b = contains([Shade.Red], 0)", "let b = contains([Shade.Red], Other.Red)",
        "let b = contains([true], 1)", "let b = contains([1], true)", "let b = contains([1], null)",
        "let a: Entry?[] = [null]\nlet b = contains(a, null)",
        "let b = contains([1], key=1)", "sort(values=[1])", "reverse(values=[1])",
        "let b = contains({\"x\": 1}, value=\"x\")", "let b = contains({1}, key=1)",
        "let b = \"a\" < \"b\"",
    ] {
        let src = format!("enum Shade\nRed\nendenum\nenum Other\nRed\nendenum\nstruct Entry\nn: int\nendstruct\nfunc main()\n{body}\nendfunc");
        assert!(check(&src).is_err(), "{body}");
    }
}
