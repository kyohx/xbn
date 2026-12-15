use xb_abi::{Operation, standard};
use xb_middle::{CallTarget, Terminator, lower};
use xb_semantic::{Module, ModuleId, analyze_project};

#[test]
fn only_fresh_json_values_request_a_move() {
    for (body, words) in [
        (r#"json.append(a, json.parse("[]"))"#, 3),
        ("json.append(a, a)", 2),
        ("json.append(a, other)", 2),
        ("a[0] = other[0]", 4),
        (r#"a["k"] = other["k"]"#, 4),
        (r#"json.set(a, "k", json.string("s"))"#, 4),
        ("a[0] = other", 3),
        (r#"a["k"] = a"#, 3),
    ] {
        let source = format!(
            "import json\nfunc main()\nlet a = json.array()\nlet other = json.array()\n{body}\nendfunc"
        );
        let program = xb_syntax::parse(&source).unwrap();
        let json = ModuleId::for_standard(standard::Module::Json);
        let module = Module {
            program: &program,
            imports: [("json".into(), json)].into(),
        };
        let mir = lower(&analyze_project(&[module], &[ModuleId(0)]).unwrap());
        assert!(mir.functions[0].blocks.iter().any(|block| matches!(
                &block.terminator,
                Some(Terminator::Call {
                    target: CallTarget::Runtime(Operation::JsonAppend | Operation::JsonSetIndex | Operation::JsonSetKey),
                    args,
                    ..
                }) if args.len() == words
            )), "{body}");
    }
}
