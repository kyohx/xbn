use super::*;

fn check(src: &str) -> Result<(), Diagnostic> {
    let p = xb_syntax::parse(src)?;
    check_project(
        &[Module {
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
        "struct Box\n{fields}\nconstructor({signature})\n{body}\nendconstructor\nendstruct\nfunc main()\n{main}\nendfunc\n"
    )
}
#[test]
fn constructor_grammar_formatting_and_existing_identifiers() {
    let src = program("n:int", "v:int=2", "self.n=v", "let box=Box(v=5)");
    let formatted = xb_syntax::format_source(&src).unwrap();
    assert!(
        formatted.contains("    constructor(v: int = 2)\n        self.n = v\n    endconstructor\n")
    );
    assert_eq!(xb_syntax::format_source(&formatted).unwrap(), formatted);
    check(&formatted).unwrap();
    let old = "struct X\nconstructor: int\nendconstructor: int\nendstruct\nfunc constructor() -> int\nreturn 3\nendfunc\nfunc main()\nprint(X(1,2).endconstructor, constructor())\nendfunc";
    check(old).unwrap();
    assert_eq!(
        xb_syntax::format_source(old).unwrap(),
        xb_syntax::format_source(&xb_syntax::format_source(old).unwrap()).unwrap()
    );
    for (bad, keyword) in [
        ("constructor ctor()", "名前"),
        ("constructor() -> Box", "戻り値型"),
        ("private constructor()", "修飾子"),
        ("pub constructor()", "pub"),
        ("static constructor()", "static"),
        ("constructor()\nendconstructor\nconstructor()", "1つ"),
    ] {
        fails(
            &format!("struct Box\n{bad}\nendconstructor\nendstruct\nfunc main()\nendfunc"),
            keyword,
        );
    }
    fails(
        &program("n: int", "", "self.n=1", "").replace("Box\n", "Box[T]\n"),
        "ジェネリック",
    );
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
    assert!(analyze(&p).unwrap_err().message.contains("実行にはまだ"));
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
        "pub struct Public\nprivate n:int\nconstructor(v:int)\nself.n=v\nendconstructor\nendstruct",
    )
    .unwrap();
    let check_foreign = |main: &str| {
        let p = xb_syntax::parse(main).unwrap();
        check_project(
            &[
                Module {
                    program: &p,
                    imports: HashMap::from([("lib".into(), ModuleId(1))]),
                },
                Module {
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
