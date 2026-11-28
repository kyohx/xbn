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
            program: &program,
            imports,
        }],
        &[ModuleId(0)],
    )
    .map_err(|error| error.diagnostic)
}

#[test]
fn overload_diagnostics_keep_single_candidate_errors_and_competing_candidate_spans() {
    for (definitions, call, message, marked) in [
        (
            "func f(x: int)\nendfunc",
            "f(true)",
            "`int` 型の式が必要です",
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
            "引数の個数に一致する関数がありません",
            "f()",
        ),
        (
            "func f(x: int)\nendfunc\nfunc f(x: float)\nendfunc",
            "f(true)",
            "引数の型に一致する関数がありません",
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
        ("", "math.floor(true)", "`float` 型の式が必要です", "true"),
        (
            "",
            "math.floor(missing)",
            "未定義の名前です: missing",
            "missing",
        ),
        (
            "",
            "math.abs(true)",
            "引数の個数と型に一致する標準関数がありません",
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
            "引数の個数と型に一致する標準関数がありません",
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
            error.message, "`int` 型の式が必要です",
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
