use super::*;
use cranelift_object::object::{Object, ObjectSymbol};
use std::collections::HashMap;
use xb_semantic::{LibraryPlan, Module, ModuleId};

fn symbols(mir: &MirProgram) -> (Vec<String>, Vec<String>) {
    let bytes = emit_object(mir).unwrap();
    let file = object::File::parse(&*bytes).unwrap();
    let mut imports = vec![];
    let mut exports = vec![];
    for s in file.symbols().filter(|s| s.is_global()) {
        let raw = s.name().unwrap();
        let name = if cfg!(target_os = "macos") {
            raw.strip_prefix('_').unwrap_or(raw)
        } else {
            raw
        };
        (if s.is_undefined() {
            &mut imports
        } else {
            &mut exports
        })
        .push(name.into());
    }
    (imports, exports)
}

#[test]
fn separate_objects_agree_on_public_symbols_and_cleanup() {
    let source = xb_syntax::parse(
        r#"
let counter = [12]
pub struct Box
    visible: int
    private seed: int = 4
    func get(extra: int = 0) -> int
        return self.seed + self.visible + extra
    endfunc
endstruct
pub func read() -> int
    return counter[0]
endfunc
func hidden() -> int
    return 1
endfunc
"#,
    )
    .unwrap();
    let module = Module {
        selected_imports: Vec::new(),
        program: &source,
        imports: HashMap::new(),
    };
    let plan = LibraryPlan {
        thread_safe_symbols: Default::default(),
        export: Some("demo".into()),
        imports: HashMap::new(),
    };
    let (hir, _) =
        xb_semantic::analyze_linked_project(&[module], &[ModuleId(0)], false, &plan).unwrap();
    let generated = xb_middle::lower(&hir);
    let cleanup = generated.libraries.cleanup.unwrap().0;
    assert_ne!(cleanup, generated.entry.0);
    assert!(
        generated.functions[cleanup]
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|i| matches!(i, Instruction::ReleaseGlobal { .. }))
    );
    let (imports, exports) = symbols(&generated);
    assert!(!exports.iter().any(|s| s == "main" || s.contains("hidden")));
    assert!(!imports.iter().any(|s| s.starts_with("xbn1_")));
    assert!(exports.contains(&"xbn1_4_demo_c_3_Box_0__0_1".into()));
    assert!(!exports.contains(&"xbn1_4_demo_c_3_Box_0__0_2".into()));
    // Body-free API declarations with placeholder defaults must not be lowered.
    let api = xb_syntax::parse(
        r#"
pub struct Box
    visible: int
    private seed: int = null
    func get(extra: int = null) -> int
    endfunc
endstruct
pub func read() -> int
endfunc
"#,
    )
    .unwrap();
    let client = xb_syntax::parse(
        "import demo\nfunc main()\nlet b=demo.Box(8)\nprint(b.get(),demo.read())\nendfunc",
    )
    .unwrap();
    let modules = [
        Module {
            selected_imports: Vec::new(),
            program: &client,
            imports: HashMap::from([("demo".into(), ModuleId(1))]),
        },
        Module {
            selected_imports: Vec::new(),
            program: &api,
            imports: HashMap::new(),
        },
    ];
    let plan = LibraryPlan {
        thread_safe_symbols: Default::default(),
        export: None,
        imports: HashMap::from([(1, "demo".into())]),
    };
    let (hir, _) =
        xb_semantic::analyze_linked_project(&modules, &[ModuleId(1), ModuleId(0)], false, &plan)
            .unwrap();
    let (imports, app_exports) = symbols(&xb_middle::lower(&hir));
    assert_eq!(app_exports.iter().filter(|s| *s == "main").count(), 1);
    let wanted = imports
        .iter()
        .filter(|s| s.starts_with("xbn1_"))
        .collect::<std::collections::BTreeSet<_>>();
    let provided = exports
        .iter()
        .filter(|s| s.starts_with("xbn1_"))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(wanted, provided);
}
