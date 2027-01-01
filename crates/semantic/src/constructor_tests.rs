use super::*;

fn check(src: &str) -> Result<(), Diagnostic> {
    let p = xb_syntax::parse(src)?;
    check_project(
        &[Module {
            selected_imports: Vec::new(),
            program: &p,
            imports: p
                .items
                .iter()
                .filter_map(|item| match item {
                    xb_syntax::Item::Import(i) if i.kind == xb_syntax::ImportKind::Standard => {
                        let m = xb_abi::standard::Module::named(&i.name.text)?;
                        Some((i.name.text.clone(), ModuleId::for_standard(m)))
                    }
                    _ => None,
                })
                .collect(),
        }],
        &[ModuleId(0)],
    )
    .map_err(|err| err.diagnostic)
}
fn fails(src: &str, want: &str) {
    let err = check(src).unwrap_err();
    assert!(
        err.message.contains(want),
        "{src}: {err:?}; expected {want}"
    );
    assert!(
        err.span.start < err.span.end && err.span.end <= src.len(),
        "{err:?}"
    );
}
fn program(fields: &str, signature: &str, body: &str, main: &str) -> String {
    format!(
        "struct Box\n{fields}\ninit({signature})\n{body}\nendinit\nendstruct\nfunc main()\n{main}\nendfunc\n"
    )
}
#[test]
fn constructor_grammar_formatting_and_existing_identifiers() {
    let src = program("n:int", "v:int=2", "self.n=v", "let box=Box(v=5)");
    let formatted = xb_syntax::format_source(&src).unwrap();
    assert!(formatted.contains("    init(v: int = 2)\n        self.n = v\n    endinit\n"));
    assert_eq!(xb_syntax::format_source(&formatted).unwrap(), formatted);
    check(&formatted).unwrap();
    let old = "struct X\nconstructor: int\nendconstructor: int\nendstruct\nfunc constructor() -> int\nreturn 3\nendfunc\nfunc main()\nprint(X(1,2).endconstructor, constructor())\nendfunc";
    check(old).unwrap();
    assert_eq!(
        xb_syntax::format_source(old).unwrap(),
        xb_syntax::format_source(&xb_syntax::format_source(old).unwrap()).unwrap()
    );
    // Using these names in expressions, including at statement start, must not
    // open or close a block. Ordinary methods named init are not constructors.
    let names = r#"func init() -> int
return 3
endfunc
func endinit()
endfunc
struct X
init: int
endinit: int
init(endinit: int)
self.init = init()
self.endinit = endinit
endinit
func init_value() -> int
return self.init
endfunc
endstruct
struct Y
x: int
func init()
endinit()
endfunc
endstruct
func main()
let endinit = X(endinit=2)
let init = Y(7)
init.init()
print(endinit.init_value(), endinit.endinit)
endfunc"#;
    check(names).unwrap();
    let names = xb_syntax::format_source(names).unwrap();
    assert_eq!(xb_syntax::format_source(&names).unwrap(), names);
    let body_call = program("n:int", "", "endinit()\nself.n=1", "");
    let body_call = format!("func endinit()\nendfunc\n{body_call}");
    check(&body_call).unwrap();
    assert!(
        xb_syntax::format_source(&body_call)
            .unwrap()
            .contains("        endinit()\n")
    );
    fails("init()\nendinit\nfunc main()\nendfunc", "トップレベル");
    fails(
        "struct X\nconstructor()\nendconstructor\nendstruct",
        "init(...)",
    );
    for end in ["endfunc", "endconstructor", "endstruct"] {
        fails(&format!("struct X\ninit()\n{end}\nendstruct"), "endinit");
    }
    for (bad, keyword) in [
        ("init ctor()", "名前"),
        ("init() -> Box", "戻り値型"),
        ("private init()", "修飾子"),
        ("pub init()", "pub"),
        ("static init()", "static"),
        ("init()\nendinit\ninit()", "1つ"),
    ] {
        fails(
            &format!("struct Box\n{bad}\nendinit\nendstruct\nfunc main()\nendfunc"),
            keyword,
        );
    }
}
#[test]
fn calls_use_parameters_not_physical_slots_including_alias_and_foreign_types() {
    let src = program(
        "private n:int",
        "v:int,k:int=v+1",
        "self.n=k",
        "let a=Box(v=2)\nlet b=Box(3,k=4)",
    );
    check(&src).unwrap();
    let p = xb_syntax::parse(&src).unwrap();
    analyze(&p).unwrap();
    for (change, want) in [
        ("Box(n=2)", "引数名"),
        ("Box()", "引数"),
        ("Box(false)", "必要な型"),
        ("Box(k=2,v=3)", "引数名"),
    ] {
        fails(&src.replace("Box(v=2)", change), want);
    }
    let mut aliased = src.replace("func main()", "alias Other = Box\nfunc main()");
    aliased = aliased.replace("Box(v=2)", "Other(v=2)");
    check(&aliased).unwrap();
    fails(&aliased.replace("Other(v=2)", "Other(n=2)"), "引数名");
    for (signature, want) in [
        ("v:int=self.n", "self"),
        ("v:int=0,k:int", "末尾"),
        ("v:int,v:int", "重複"),
        ("self:int", "self"),
    ] {
        fails(&program("n:int", signature, "self.n=1", ""), want);
    }
    let lib = xb_syntax::parse(
        "pub struct Public\nprivate n:int\ninit(v:int)\nself.n=v\nendinit\nendstruct",
    )
    .unwrap();
    let check_foreign = |main: &str| {
        let p = xb_syntax::parse(main).unwrap();
        check_project(
            &[
                Module {
                    selected_imports: Vec::new(),
                    program: &p,
                    imports: HashMap::from([("lib".into(), ModuleId(1))]),
                },
                Module {
                    selected_imports: Vec::new(),
                    program: &lib,
                    imports: HashMap::new(),
                },
            ],
            &[ModuleId(1), ModuleId(0)],
        )
    };
    check_foreign("import .lib\nfunc main()\nlet a=lib.Public(v=2)\nendfunc").unwrap();
    assert!(check_foreign("import .lib\nfunc main()\nlet a=lib.Public(n=2)\nendfunc").is_err());
}
#[test]
fn defaults_are_checked_in_field_scope_before_constructor_parameters_or_body() {
    let src = program(
        "width:int=10\nheight:int=width*2",
        "width:int",
        "self.width=width",
        "let s=Box(30)",
    );
    check(&src).unwrap();
    for (decl, want) in [
        ("width:int\nheight:int=width*2", "width"),
        ("width:int=height\nheight:int=1", "height"),
        ("width:int=v", "v"),
    ] {
        fails(&program(decl, "v:int", "self.width=v", ""), want);
    }
    let global = "let width=100\n";
    fails(
        &format!(
            "{global}{}",
            program("width:int\nheight:int=width*2", "v:int", "self.width=v", "")
        ),
        "width",
    );
    check(&program("n:int?\nlabel:str=\"a\"", "", "self.n=null", "")).unwrap();
    fails(&program("n:int?", "", "", ""), "未初期化");
}
#[test]
fn all_normal_edges_need_all_fields_and_finally_can_complete_a_return() {
    for body in [
        "if yes then\nself.n=1\nelse\nself.n=2\nendif",
        "while true\nif yes then\ncontinue\nendif\nself.n=1\nbreak\nendwhile",
        "for i=1 to 1\nself.n=1\ncontinue\nnext",
        "try\nreturn\nfinally\nself.n=1\nendtry",
        "try\nif yes then\nreturn\nendif\nthrow ValueError(\"bad\")\ncatch problem: ValueError\nreturn\nfinally\nself.n=1\nendtry",
        "try\nself.n=1\nthrow ValueError(\"bad\")\ncatch problem: ValueError\nself.n+=1\nendtry",
        "if yes then\nthrow ValueError(\"bad\")\nelse\nself.n=2\nendif",
        "while true\ntry\nbreak\nfinally\nself.n=1\nendtry\nendwhile",
        "switch yes\ncase true\nself.n=1\ncase else\nself.n=2\nendswitch",
    ] {
        check(&program("n:int", "yes:bool", body, "")).unwrap_or_else(|e| panic!("{body}: {e:?}"));
    }
    for body in [
        "if yes then\nself.n=1\nendif",
        "self.n+=1",
        "self.n=self.n+1",
        "while yes\nself.n=1\nendwhile",
        "while true\nif yes then\nbreak\nendif\nself.n=1\nbreak\nendwhile",
        "for i=2 to 1\nself.n=3\nnext",
        "try\nreturn\nfinally\nif yes then\nself.n=1\nendif\nendtry",
        "try\nthrow ValueError(\"bad\")\ncatch problem: ValueError\nprint(self.n)\nendtry",
        "try\nself.n=int(\"maybe\")\ncatch problem: ValueError\nendtry",
        "try\nreturn\nfinally\nself.n+=1\nendtry",
        "if yes then\nreturn\nendif\nself.n=1",
    ] {
        fails(
            &program("n:int", "yes:bool", body, ""),
            "未初期化のフィールド",
        );
    }
    check(&format!(
        "import system\n{}",
        program("n:int", "", "system.exit(0)", "")
    ))
    .unwrap();
}
#[test]
fn indexed_places_throw_in_evaluation_order_before_the_replacement() {
    // Even a replacement that never returns cannot hide an earlier bad index.
    for (ty, place, rhs) in [
        ("int[]", "items[i]", "1 // 0"),
        ("int[,]", "items[i, i]", "1 // 0"),
        ("int[][]", "items[i][i]", "1 // 0"),
        ("bytes", "items[i]", "byte(1 // 0)"),
    ] {
        let params = format!("items: {ty}, i: int");
        let body = format!("try\n{place} = {rhs}\ncatch e: IndexError\nendtry");
        fails(&program("n:int", &params, &body, ""), "未初期化");
        for init in ["self.n=5", "finally\nself.n=5"] {
            let good = body.replace("endtry", &format!("{init}\nendtry"));
            check(&program("n:int", &params, &good, "")).unwrap();
        }
    }
    // A dict insert has no pre-read. A compound dict assignment has one.
    let dict_params = "items: dict[int, int], i: int";
    let body = "try\nitems[i] = 1 // 0\ncatch e: KeyError\nendtry";
    check(&program("n:int", dict_params, body, "")).unwrap();
    fails(
        &program("n:int", dict_params, &body.replace("] =", "] +="), ""),
        "未初期化",
    );
    // An exception in the index expression itself precedes the bounds check.
    check(&program(
        "n:int",
        "items:int[]",
        "try\nitems[1 // 0] = 0\ncatch e: IndexError\nendtry",
        "",
    ))
    .unwrap();
    // A compound array write checks bounds, not dict membership.
    check(&program(
        "n:int",
        "items:int[], i:int",
        &body.replace("] =", "] +="),
        "",
    ))
    .unwrap();
}

#[test]
fn self_cannot_escape_even_after_initialization_and_nested_fields_require_a_value() {
    for (body, want) in [
        ("self=Box(0)", "全体"),
        ("let x=self", "持ち出せません"),
        ("take(self)", "持ち出せません"),
        ("self.m()", "初期化中"),
        ("print(self.p)", "初期化中"),
        ("return 3", "return"),
        ("yield 1", "yield"),
    ] {
        let src=program("n:int","v:int",&format!("self.n=v\n{body}"),"").replace("endstruct","func m()\nendfunc\nproperty func p() -> int\nreturn self.n\nendfunc\nendstruct\nfunc take(b:Box)\nendfunc");
        fails(&src, want);
    }
    let prefix = "struct Child\nx:int\nendstruct\n";
    fails(
        &format!("{prefix}{}", program("c:Child", "", "self.c.x=1", "")),
        "未初期化のフィールド",
    );
    check(&format!(
        "{prefix}{}",
        program("c:Child", "", "self.c=Child(1)\nself.c.x=2", "")
    ))
    .unwrap();
    let lib = "import json\n";
    let src = program("n:int = 2", "", "", "let x=json.decode[Box](\"{}\")");
    fails(&format!("{lib}{src}"), "JSON");
}

#[test]
fn exit_signal_is_not_a_catch_but_an_invalid_code_is() {
    let input = |body| format!("import system\n{}", program("n:int", "code:int", body, ""));
    fails(&input("system.exit(0, now=1)"), "必要な型は `bool`");
    for body in [
        "try\nsystem.exit(0, now=true)\nfinally\nprint(self.n)\nendtry",
        "try\nsystem.exit(code, true)\ncatch e:ValueError\nself.n=1\nendtry",
        "try\nsystem.exit(0)\ncatch e:ValueError\nprint(self.n)\nendtry",
        "try\nsystem.exit(255)\ncatch e:Error\nprint(self.n)\nendtry",
        "try\nsystem.exit(code)\ncatch e:ValueError\nself.n=1\nendtry",
        "try\nsystem.exit(-1)\ncatch e:OverflowError\nprint(self.n)\nendtry",
    ] {
        check(&input(body)).unwrap_or_else(|err| panic!("{body}: {err:?}"));
    }
    for body in [
        "try\nsystem.exit(256, true)\ncatch e:ValueError\nprint(self.n)\nendtry",
        "try\nsystem.exit(code, true)\ncatch e:ValueError\nreturn\nendtry",
        "try\nsystem.exit(0, false)\nfinally\nprint(self.n)\nendtry",
        "try\nsystem.exit(0, code == 0)\nfinally\nprint(self.n)\nendtry",
        "try\nsystem.exit(256)\ncatch e:ValueError\nprint(self.n)\nendtry",
        "try\nsystem.exit(code)\ncatch e:ValueError\nreturn\nendtry",
        "try\nsystem.exit(0)\nfinally\nprint(self.n)\nendtry",
    ] {
        fails(&input(body), "未初期化のフィールド");
    }
}

#[test]
fn switch_uses_only_reachable_values_for_constructor_paths() {
    let run = |prefix, params, body| format!("{prefix}\n{}", program("n:int", params, body, ""));
    for src in [
        run(
            "",
            "b: bool",
            "switch b\ncase false\nself.n=1\ncase true\nself.n=2\ncase else\nprint(self.n)\nendswitch",
        ),
        run(
            "",
            "",
            "switch 2*3==6\ncase false\nprint(self.n)\ncase true\nself.n=2\nendswitch",
        ),
        run(
            "enum E\nA=3\nB=8\nendenum",
            "v:E",
            "switch v\ncase E.B\nself.n=1\ncase E.A\nself.n=2\nendswitch",
        ),
        run(
            "import datetime",
            "v:datetime.Zone",
            "switch v\ncase datetime.Zone.Utc, datetime.Zone.Local\nself.n=1\nendswitch",
        ),
        run("", "", "switch -0.0\ncase 0.0\nself.n=1\nendswitch"),
        run(
            "",
            "",
            "switch 0.0/0.0\ncase 0.0/0.0\nprint(self.n)\ncase else\nself.n=1\nendswitch",
        ),
    ] {
        check(&src).unwrap_or_else(|err| panic!("{src}: {err:?}"));
    }
    for src in [
        run("", "b:bool", "switch b\ncase true\nself.n=1\nendswitch"),
        run(
            "enum E\nA=3\nB=8\nendenum",
            "v:E",
            "switch v\ncase E.A\nself.n=2\nendswitch",
        ),
        run("", "v:int?", "switch v ?? 3\ncase 3\nself.n=2\nendswitch"),
    ] {
        fails(&src, "未初期化のフィールド");
    }
}

#[test]
fn typed_arithmetic_routes_only_possible_exceptions_to_handlers() {
    for (op, catch, passes) in [
        ("v+1", "ValueError", true),
        ("v+1", "OverflowError", false),
        ("v+1", "Error", false),
        ("v//d", "ValueError", true),
        ("v//d", "ZeroDivisionError", false),
        ("v//d", "OverflowError", false),
        ("v//2", "ZeroDivisionError", true),
        ("v%d", "OverflowError", true),
        ("v<<d", "ValueError", false),
        ("v<<1", "ValueError", true),
    ] {
        let src = program(
            "n:int",
            "v:int,d:int",
            &format!("try\nself.n={op}\ncatch e:{catch}\nendtry"),
            "",
        );
        if passes {
            check(&src).unwrap_or_else(|err| panic!("{op}, {catch}: {err:?}"));
        } else {
            fails(&src, "未初期化のフィールド");
        }
    }
    let src = program(
        "n:int",
        "b:bool",
        "try\nif false and self.n==0 then\nreturn\nendif\nself.n=1\ncatch e:ValueError\nendtry",
        "",
    );
    check(&src).unwrap();
    let src = format!(
        "func f() -> int\nthrow ValueError(\"v\")\nendfunc\n{}",
        program(
            "n:int",
            "",
            "try\nself.n=f()\ncatch e:ValueError\nendtry",
            ""
        )
    );
    fails(&src, "未初期化のフィールド");
}

#[test]
fn assigning_module_globals_can_throw_before_the_next_field_write() {
    let input = |body| {
        format!(
            "let first=Box()\nlet later=1\n{}",
            program("n:int", "", body, "")
        )
    };
    for body in [
        "try\nlater=2\nself.n=1\ncatch e:ValueError\nendtry",
        "try\nlater=2\nself.n=1\ncatch e:Error\nprint(self.n)\nendtry",
    ] {
        fails(&input(body), "未初期化のフィールド");
    }
    for body in [
        "try\nlater=2\nself.n=1\ncatch e:ValueError\nself.n=3\nendtry",
        "try\nlater=2\ncatch e:ValueError\nreturn\nfinally\nself.n=3\nendtry",
        "try\nlater=2\nself.n=1\ncatch e:FileError\nendtry",
        "try\nlet local=2\nself.n=local\ncatch e:ValueError\nendtry",
    ] {
        check(&input(body)).unwrap_or_else(|err| panic!("{body}: {err:?}"));
    }
}

#[test]
fn explicit_throws_distinguish_construction_from_dynamic_base_type() {
    for (expr, handler, accepted) in [
        ("Error(\"bad\")", "ValueError", true),
        ("ValueError(\"bad\")", "OverflowError", false), // creating the message may fail
        ("ValueError(\"bad\")", "ZeroDivisionError", true),
        ("Error(\"bad\")", "Error", false),
        ("arg", "ValueError", false),
        ("child", "ZeroDivisionError", true),
        ("child", "Error", false),
    ] {
        let body = format!("try\nthrow {expr}\ncatch e:{handler}\nreturn\nendtry");
        let src = program("n:int", "arg:Error,child:ValueError", &body, "");
        if accepted {
            check(&src).unwrap();
        } else {
            fails(&src, "未初期化のフィールド");
        }
    }
}

#[test]
fn must_throw_prunes_only_the_normal_expression_edge() {
    for (expr, kind) in [
        ("1 // 0", "ZeroDivisionError"),
        ("num % (3-3)", "ZeroDivisionError"),
        ("9223372036854775807 + 1", "OverflowError"),
        ("num << 64", "ValueError"),
        ("num ** -1", "ValueError"),
        ("(1 // 0) + self.n", "ZeroDivisionError"),
        ("true and (1 // 0 == 0)", "ZeroDivisionError"),
    ] {
        let src = program(
            "n:int",
            "num:int",
            &format!("try\nlet v={expr}\ncatch e:{kind}\nself.n=1\nfinally\nlet ok=0\nendtry"),
            "",
        );
        check(&src).unwrap_or_else(|e| panic!("{expr}: {e:?}"));
    }
    for body in [
        "try\nwhile 1 // 0 > 0\nprint(self.n)\nendwhile\ncatch e:ZeroDivisionError\nself.n=1\nendtry",
        "try\nlet values=[1]\nvalues[0] += (1//0)\ncatch e:ZeroDivisionError\nself.n=1\nendtry",
        "try\nlet pair=[1//0,self.n]\ncatch e:ZeroDivisionError\nself.n=1\nendtry",
    ] {
        check(&program("n:int", "", body, "")).unwrap_or_else(|e| panic!("{body}: {e:?}"));
    }
    for expr in [
        "1 // num",
        "1 // 2",
        "flag and (1 // 0 == 0)",
        "false and (1 // 0 == 0)",
        "optional ?? (1 // 0)",
    ] {
        let body = format!("try\nlet v={expr}\ncatch e:ZeroDivisionError\nself.n=1\nendtry");
        fails(
            &program("n:int", "num:int,flag:bool,optional:int?", &body, ""),
            "未初期化のフィールド",
        );
    }
    fails(
        &program(
            "n:int",
            "",
            "try\nlet v=self.n+(1//0)\nfinally\nself.n=1\nendtry",
            "",
        ),
        "未初期化のフィールド",
    );
    fails(
        &program(
            "n:int",
            "",
            "try\nlet v=1//0\nfinally\nprint(self.n)\nendtry",
            "",
        ),
        "未初期化のフィールド",
    );
}

#[test]
fn nested_constructor_calls_produce_executable_hir() {
    let input = |main: &str| {
        format!(
            "struct Other\nval:int\ninit()\nself.val=1\nendinit\nendstruct\nstruct Existing\nval:int\nendstruct\n{}",
            program("n:int", "v:Other=Other()", "self.n=Other().val", main)
        )
    };
    let src = input("print(Existing(34).val)");
    check(&src).unwrap();
    analyze(&xb_syntax::parse(&src).unwrap()).unwrap();
    fails(&src.replace("Other().val", "Other().typo"), "typo");
    for main in ["print(Other().val)", "print(Box().n)"] {
        let src = input(main);
        check(&src).unwrap();
        analyze(&xb_syntax::parse(&src).unwrap()).unwrap();
    }
}

#[test]
fn json_cannot_bypass_constructors_through_another_record_or_container() {
    let root = "import json\nstruct Validated\nvalue:int\ninit(v:int)\nself.value=v\nendinit\nendstruct\nstruct Outer\nitems:Validated?[]\nendstruct\n";
    for ty in [
        "Validated",
        "Validated?",
        "Validated[]",
        "Validated?[]",
        "Outer",
    ] {
        let src = format!("{root}func main()\nlet unused=json.decode[{ty}](\"{{}}\")\nendfunc");
        fails(&src, "JSON から直接生成できません");
    }
    for value in ["Validated(1)", "Outer([])"] {
        check(&format!(
            "{root}func main()\nprint(json.encode({value}))\nendfunc"
        ))
        .unwrap();
    }
}
