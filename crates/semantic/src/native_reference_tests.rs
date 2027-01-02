//! Type-check imported opaque SDK references without requiring a native linker.
use super::*;

fn sdk() -> Program {
    sdk_from(
        r#"pub func open() -> Session
endfunc
pub func consume(value: Session)
endfunc
pub func different() -> Other
endfunc
pub func lookalike() -> Lookalike
endfunc
pub struct Session implements Closeable, ContextManager[Session]
    func measure(delta: int) -> int
    endfunc
    func chain() -> Session
    endfunc
    func apply(other: Session)
    endfunc
    func enter() -> Session
    endfunc
    func exit()
    endfunc
    func close()
    endfunc
    func is_closed() -> bool
    endfunc
endstruct
pub struct Other implements Closeable
    func close()
    endfunc
    func is_closed() -> bool
    endfunc
endstruct
pub struct Lookalike
    func close()
    endfunc
    func is_closed() -> bool
    endfunc
endstruct
"#,
    )
}

fn sdk_from(source: &str) -> Program {
    let mut program = xb_syntax::parse(source).unwrap();
    for item in &mut program.items {
        if let xb_syntax::Item::Struct {
            name,
            methods,
            implements,
            ..
        } = item
        {
            *item = xb_syntax::Item::NativeReference {
                name: name.clone(),
                methods: std::mem::take(methods),
                implements: std::mem::take(implements),
            };
        }
    }
    program
}

fn check(source: &str) -> Result<HirProgram, Diagnostic> {
    check_with_sdk(source, sdk(), sdk())
}

fn check_with_sdk(source: &str, a: Program, b: Program) -> Result<HirProgram, Diagnostic> {
    let program = xb_syntax::parse(source).unwrap();
    analyze_linked_project(
        &[
            Module {
                selected_imports: Vec::new(),
                program: &program,
                imports: HashMap::from([
                    ("alpha".into(), ModuleId(1)),
                    ("beta".into(), ModuleId(2)),
                    (
                        "json".into(),
                        ModuleId::for_standard(xb_abi::standard::Module::Json),
                    ),
                ]),
            },
            Module {
                selected_imports: Vec::new(),
                program: &a,
                imports: HashMap::new(),
            },
            Module {
                selected_imports: Vec::new(),
                program: &b,
                imports: HashMap::new(),
            },
        ],
        &[ModuleId(1), ModuleId(2), ModuleId(0)],
        false,
        &LibraryPlan {
            thread_safe_symbols: Default::default(),
            imports: HashMap::from([(1, "alpha".into()), (2, "beta".into())]),
            export: None,
        },
    )
    .map(|(hir, _)| hir)
    .map_err(|error| error.diagnostic)
}

#[test]
fn reference_types_are_managed_and_nominal() {
    let id = xb_syntax::Nominal {
        module: 1,
        item: 3,
        arguments: vec![],
        name: "Session".into(),
    };
    let ty = Type::NativeReference(id.clone());
    assert!(ty.is_managed());
    assert_eq!(ty.storage_kind(), StorageKind::Reference);
    assert_ne!(ty, Type::Struct(id.clone()));
    assert_ne!(
        ty,
        Type::NativeReference(xb_syntax::Nominal { module: 2, ..id })
    );
}

#[test]
fn native_references_flow_through_xbn_values() {
    check(
        r#"import alpha
import beta
alias Handle = alpha.Session
struct Holder
    session: Handle
endstruct
func identity[T](value: T) -> T
    return value
endfunc
func roundtrip(value: Handle) -> Handle
    return value
endfunc
func main()
    let first: Handle = alpha.open()
    let other = first
    let values: Handle[] = [first, other]
    append(values, first)
    let dictionary: dict[str, Handle] = {"x": values[0]}
    let optional: Handle? = dictionary["x"]
    let holder = Holder(first)
    let moved = holder
    alpha.consume(other)
    alpha.consume(roundtrip(moved.session))
    alpha.consume(identity[alpha.Session](values[1]))
    alpha.consume(identity(optional ?? alpha.open()))
    beta.consume(beta.open())
endfunc
"#,
    )
    .unwrap();
}

#[test]
fn native_references_reject_construction_and_wrong_types() {
    let prefix = "import alpha\nimport beta\nimport json\n                  alias Handle = alpha.Session\n                  struct Holder\nvalue: Handle\nendstruct\n                  func main()\nlet a = alpha.open()\n";
    for body in [
        "let value = alpha.Session()",
        "let value = Handle()",
        "let value: alpha.Session[int] = a",
        "let value: alpha.Session = 1",
        "let value = int(a)",
        "alpha.consume(beta.open())",
        "alpha.consume(alpha.different())",
        "let value: Handle = beta.open()",
        "let values: Handle[] = [beta.open()]",
        "let value: Handle? = beta.open()",
        "let holder = Holder(beta.open())",
        "let value = a.nonexistent",
        "let value = json.encode(a)",
        "let value = json.decode[Handle](\"{}\")",
        "let value = json.encode(Holder(a))",
        "let value = json.decode[Holder](\"{}\")",
        "let value: dict[Handle,int] = {}",
        "let value: set[Handle] = {}",
    ] {
        let source = format!("{prefix}{body}\nendfunc\n");
        assert!(check(&source).is_err(), "{body}");
    }
    let error = check(&format!("{prefix}let value = alpha.Session()\nendfunc\n")).unwrap_err();
    assert!(error.message.contains("直接生成できません"), "{error:?}");
    let error = check(&format!(
        "{prefix}let value: Handle = beta.open()\nendfunc\n"
    ))
    .unwrap_err();
    assert!(
        error.message.contains("定義元のモジュールが異なります"),
        "{error:?}"
    );
}

#[test]
fn imported_native_type_declarations_do_not_exist_in_source_syntax() {
    for source in ["pub native reference Session\n", "pub native_ref Session\n"] {
        assert!(xb_syntax::parse(source).is_err(), "{source}");
    }
}

#[test]
fn native_methods_use_reference_receivers_and_static_symbols() {
    let hir = check(
        r#"import alpha
import beta
struct Holder
    session: alpha.Session
endstruct
func identity[T](value: T) -> T
    return value
endfunc
func main()
    let a = alpha.open()
    let h = Holder(a)
    let values = [a]
    let optional: alpha.Session? = a
    let result = alpha.open().chain().measure(delta=2)
    let result2 = h.session.measure(1)
    let result3 = values[0].chain().measure(1)
    if optional != null then
        let result4 = optional.chain().measure(2)
    endif
    let result5 = (optional ?? a).measure(3)
    identity(a).apply(a.chain())
    let result6 = beta.open().measure(1)
endfunc
"#,
    )
    .unwrap();
    for (module, owner, name, arity, returns) in [
        ("alpha", "Session", "measure", 1, true),
        ("alpha", "Session", "chain", 0, true),
        ("alpha", "Session", "apply", 1, false),
        ("beta", "Session", "measure", 1, true),
    ] {
        let symbol = xb_abi::library::symbol(module, "m", owner, name, 0, arity);
        let (&id, _) = hir
            .libraries
            .imports
            .iter()
            .find(|(_, s)| *s == &symbol)
            .unwrap();
        // The implicit receiver occupies one additional ABI slot.
        assert_eq!(hir.functions[id].parameter_count, arity + 1);
        assert_eq!(hir.functions[id].returns_value, returns);
    }
}

#[test]
fn native_contracts_support_generic_dispatch_and_with() {
    check(
        r#"import alpha
func check_closed[T:Closeable](resource: T) -> bool
    return is_closed(resource)
endfunc
func close_it[T:Closeable](resource: T)
    resource.close()
endfunc
func managed[R,M:ContextManager[R]](manager: M) -> R
    with value=manager
        return value
    endwith
endfunc
func main()
    let a = alpha.open()
    let state = is_closed(a)
    let state2 = check_closed(a)
    let state3 = a.is_closed()
    close_it(a)
    with b=alpha.open()
        let result = b.measure(2)
    endwith
    let result = managed(alpha.open())
    let n = result.measure(3)
    close_it(alpha.different())
endfunc
"#,
    )
    .unwrap();
}

#[test]
fn native_method_and_contract_misuse_is_rejected() {
    let prefix = "import alpha\nimport beta\nfunc main()\nlet a = alpha.open()\n";
    for body in [
        "a.measure(flag=1)",
        "a.measure()",
        "a.measure(true)",
        "a.unknown()",
        "a.apply(beta.open())",
        "a.apply(alpha.different())",
        "let method = a.measure",
        "let n = alpha.open().measure(1).measure(2)",
        "with resource=alpha.different()\nendwith",
        "with resource=alpha.lookalike()\nendwith",
        "let state = is_closed(alpha.lookalike())",
    ] {
        assert!(
            check(&format!("{prefix}{body}\nendfunc\n")).is_err(),
            "{body}"
        );
    }
}

#[test]
fn decoded_native_contract_signatures_are_checked() {
    for sdk in [
        "pub struct Session implements Closeable\nfunc close()\nendfunc\nendstruct",
        "pub struct Session implements ContextManager[Session]\nfunc enter()->int\nendfunc\nfunc exit()\nendfunc\nendstruct",
        "pub struct Session\nfunc f(x:int)\nendfunc\nfunc f(x:bool)\nendfunc\nendstruct",
        "pub struct Session\nfunc f(x:int=1)\nendfunc\nendstruct",
        "interface Own\nfunc f()\nendinterface\npub struct Session implements Own\nfunc f()\nendfunc\nendstruct",
    ] {
        let result = check_with_sdk(
            "import alpha\nfunc main()\nendfunc",
            sdk_from(sdk),
            self::sdk(),
        );
        assert!(result.is_err(), "{sdk}");
    }
}
