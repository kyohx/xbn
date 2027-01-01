use super::*;

fn check(source: &str) -> Result<HirProgram, Diagnostic> {
    let program = xb_syntax::parse(source)?;
    analyze_project(
        &[Module {
            selected_imports: Vec::new(),
            program: &program,
            imports: HashMap::from([(
                "json".into(),
                ModuleId::for_standard(xb_abi::standard::Module::Json),
            )]),
        }],
        &[ModuleId(0)],
    )
    .map_err(|error| error.diagnostic)
}

fn example(body: &str) -> String {
    format!(
        r#"import json
struct Counter
    value: int
    private hidden: int = 0

    func bump()
        self.value += 1
    endfunc

    property func number() -> int
        return self.value
    endfunc
endstruct

struct Other
    value: int
endstruct

alias Handle = &Counter
func make() -> Counter
    return Counter(1)
endfunc

func main()
    let v = Counter(1)
    let r = &Counter(1)
    {body}
endfunc
"#
    )
}

#[test]
fn refuses_non_structures_addresses_and_implicit_conversions() {
    for (body, reason) in [
        ("let x: &int = 1", "構造体"),
        ("let x: &Handle = r", "構造体"),
        ("let x = &v", "`(`"),
        ("let x = &make()", "構造体"),
        ("let x: Counter = r", "型"),
        ("let x: &Counter = v", "型"),
        ("let x: &Counter = null", "型"),
        ("let x: &Other = r", "型"),
        ("let x: &Counter = &Other(1)", "型"),
        ("let x = &Counter(hidden=1)", "非公開"),
        ("r.hidden = 1", "非公開"),
        ("r.number = 1", "代入できません"),
        ("let x = r == r", "型"),
        ("let x = r != v", "型"),
        ("let x: set[&Counter] = {r}", "型"),
        ("let x: dict[&Counter,int] = {r:1}", "型"),
        ("print(r)", "表示"),
        ("let x = f\"{r}\"", "書式"),
        ("let x = json.encode(r)", "JSON"),
        ("let x = json.decode[&Counter](\"{}\")", "JSON"),
        ("let x = copy(r)", "copy"),
    ] {
        let error = check(&example(body)).unwrap_err();
        assert!(error.message.contains(reason), "{body}: {error:?}");
    }
}

#[test]
fn complete_initialization_is_checked_before_creation() {
    for (body, message) in [
        ("self.x = 1", "初期化"),
        ("self.y = self.x\nself.x = 1", "未初期化"),
        ("let leaked = &Holder(self)\nself.x = 1\nself.y = 2", "self"),
    ] {
        let program = format!(
            "struct Pair\n x:int\n y:int\n init()\n {body}\n endinit\nendstruct\nstruct Holder\n value:Pair\nendstruct\nfunc main()\nlet r = &Pair()\nendfunc\n"
        );
        let error = check(&program).unwrap_err();
        assert!(error.message.contains(message), "{body}: {error:?}");
    }
}

#[test]
fn distinct_module_declarations_do_not_unify() {
    let a = xb_syntax::parse("pub struct Cell\n value:int\nendstruct\n").unwrap();
    let main = xb_syntax::parse(
        "import .a\nimport .b\nfunc main()\nlet a: &a.Cell = &b.Cell(1)\nendfunc\n",
    )
    .unwrap();
    let result = analyze_project(
        &[
            Module {
                selected_imports: Vec::new(),
                program: &main,
                imports: HashMap::from([("a".into(), ModuleId(1)), ("b".into(), ModuleId(2))]),
            },
            Module {
                selected_imports: Vec::new(),
                program: &a,
                imports: HashMap::new(),
            },
            Module {
                selected_imports: Vec::new(),
                program: &a,
                imports: HashMap::new(),
            },
        ],
        &[ModuleId(1), ModuleId(2), ModuleId(0)],
    );
    assert!(result.is_err());
}
