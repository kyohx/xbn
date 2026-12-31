//! Type-check imported opaque SDK references without requiring a native linker.
use super::*;

fn sdk() -> Program {
    let mut program = xb_syntax::parse(
        "pub func open() -> Session\nendfunc\n\
         pub func consume(value: Session)\nendfunc\n\
         pub func different() -> Other\nendfunc\n",
    )
    .unwrap();
    for text in ["Session", "Other"] {
        program.items.push(xb_syntax::Item::NativeReference {
            name: Name {
                text: text.into(),
                span: Span { start: 0, end: 0 },
            },
        });
    }
    program
}

fn check(source: &str) -> Result<HirProgram, Diagnostic> {
    let program = xb_syntax::parse(source).unwrap();
    let a = sdk();
    let b = sdk();
    analyze_linked_project(
        &[
            Module {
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
                program: &a,
                imports: HashMap::new(),
            },
            Module {
                program: &b,
                imports: HashMap::new(),
            },
        ],
        &[ModuleId(1), ModuleId(2), ModuleId(0)],
        false,
        &LibraryPlan {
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
