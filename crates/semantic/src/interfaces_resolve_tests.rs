use super::*;

fn declarations(sources: &[&str]) -> Result<InterfaceContracts, ProjectDiagnostic> {
    let programs: Vec<_> = sources
        .iter()
        .map(|s| xb_syntax::parse(s).unwrap())
        .collect();
    let modules: Vec<_> = programs
        .iter()
        .map(|program| Module {
            selected_imports: Vec::new(),
            program,
            imports: ["left", "right"]
                .iter()
                .zip(1..sources.len())
                .map(|(name, i)| (name.to_string(), ModuleId(i)))
                .collect(),
        })
        .collect();
    resolve(&modules, &crate::project::imports::resolve(&modules)?).map(|(_, c)| c)
}

#[test]
fn exact_method_matching_expands_aliases_and_uses_contract_identity() {
    let left = "pub alias Amount = int\npub interface Consumer\nfunc put(value: Amount = 7)\nfunc put(value: str)\nendinterface";
    let right = "pub interface Consumer\nfunc put(value: int)\nendinterface";
    let input = |implements: &str| {
        format!(
            "struct Record implements {implements}\nfunc put(string_value: str)\nendfunc\nfunc put(number: left.Amount = 9)\nendfunc\nendstruct\nstruct Box[T: right.Consumer]\nvalue: T\nendstruct\nalias TestBox = Box[Record]"
        )
    };
    let both = input("left.Consumer, right.Consumer");
    let contracts = declarations(&[&both, left, right]).unwrap();
    assert_eq!(
        contracts.method_impl((0, 0), &Contract::plain((1, 1)), 0),
        Some(1)
    );
    assert_eq!(
        contracts.method_impl((0, 0), &Contract::plain((1, 1)), 1),
        Some(0)
    );
    assert_eq!(
        contracts.method_impl((0, 0), &Contract::plain((2, 0)), 0),
        Some(1)
    );
    for (body, expected) in [
        (input("left.Consumer"), "実装していません"),
        (input("right.Consumer, right.Consumer"), "重複"),
    ] {
        let err = declarations(&[&body, left, right]).unwrap_err();
        assert!(err.diagnostic.message.contains(expected), "{err:?}");
        assert_ne!(err.diagnostic.span.start, err.diagnostic.span.end);
    }
}

#[test]
fn no_structural_conformance_or_implicit_parameter_conversion() {
    let contract = "interface Writer\nfunc put(value: int) -> str\nendinterface\n";
    for head in [
        "private func put(value: int) -> str",
        "func put(value: float) -> str",
        "func put(value: int, extra: int = 0) -> str",
        "func put(value: int) -> int",
        "func write(value: int) -> str",
    ] {
        let src = format!("{contract}struct S implements Writer\n{head}\nendfunc\nendstruct");
        let err = declarations(&[&src]).unwrap_err();
        assert!(
            err.diagnostic.message.contains("put(int) -> str"),
            "{err:?}"
        );
        assert_eq!(
            &src[err.diagnostic.span.start..err.diagnostic.span.end],
            "Writer"
        );
    }
    let src = format!(
        "{contract}struct S\nfunc put(n: int) -> str\nendfunc\nendstruct\nstruct Holder[T: Writer]\nfield: T\nendstruct\nalias No = Holder[S]"
    );
    assert!(
        declarations(&[&src])
            .unwrap_err()
            .diagnostic
            .message
            .contains("実装していません")
    );
}

#[test]
fn contract_visibility_cannot_escape_through_aliases_and_nested_signatures() {
    let project = "func main()\nendfunc";
    for sig in [
        "func m(x: dict[str,Alias[]])",
        "func m() -> func(int) -> Alias",
    ] {
        let foreign = format!(
            "struct Local\nx: int\nendstruct\npub alias Alias = Local\npub interface Engine\n{sig}\nendinterface"
        );
        let err = declarations(&[project, &foreign]).unwrap_err();
        assert_eq!(err.module, ModuleId(1));
        assert!(
            err.diagnostic.message.contains("非公開型 `Local`"),
            "{err:?}"
        );
    }
    for item in [
        "pub func f[T: Hidden](x:T)\nendfunc",
        "pub struct S[T: Hidden]\nx:T\nendstruct",
    ] {
        let src = format!("interface Hidden\nendinterface\n{item}");
        assert!(
            declarations(&[&src])
                .unwrap_err()
                .diagnostic
                .message
                .contains("非公開")
        );
    }
    let err = declarations(&[
        "func f[T: left.Hidden](x:T)\nendfunc",
        "interface Hidden\nendinterface",
    ])
    .unwrap_err();
    assert!(err.diagnostic.message.contains("非公開"));
}

#[test]
fn declaration_type_arguments_must_prove_inner_bounds_even_without_calls() {
    let decl =
        "interface Show\nfunc show()\nendinterface\nstruct Holder[T: Show]\nvalue: T\nendstruct\n";
    let yes = format!("{decl}struct Pair[U, T: Show]\nh: Holder[T]?\nendstruct");
    declarations(&[&yes]).unwrap();
    for code in [
        "struct Pair[U,T: Show]\nh: Holder[U]?\nendstruct",
        "func read[T](x: Holder[T][])\nendfunc",
        "func main()\nlet xs: Holder[int][] = []\nendfunc",
        "alias Wrong = Holder[str]",
        "func f[T: Show](x: func(int) -> Show)\nendfunc",
        "func f() -> Show?\nendfunc",
        "struct S\nfield: Show[]\nendstruct",
    ] {
        let source = format!("{decl}{code}");
        let error = declarations(&[&source]).unwrap_err();
        assert!(
            error.diagnostic.span.start < error.diagnostic.span.end,
            "{error:?}"
        );
        assert!(
            error.diagnostic.message.contains("実装していません")
                || error.diagnostic.message.contains("値の型"),
            "{error:?}"
        );
    }
}

#[test]
fn generic_contracts_substitute_normalized_arguments_and_keep_declaration_identity() {
    let left = "pub alias Amount = int\npub interface Consumer[T]\nfunc put(value: T[]) -> T\nendinterface";
    let right = "pub interface Consumer[T]\nfunc put(value: T[]) -> T\nendinterface";
    let src = |contracts: &str| {
        format!(
            "struct Record implements {contracts}\nfunc put(value: str[]) -> str\nendfunc\nfunc put(value: int[]) -> int\nendfunc\nendstruct"
        )
    };
    let both = src("left.Consumer[left.Amount], left.Consumer[str], right.Consumer[int]");
    let contracts = declarations(&[&both, left, right]).unwrap();
    let contract = |decl, ty| Contract {
        decl,
        arguments: vec![ty],
    };
    assert_eq!(
        contracts.method_impl((0, 0), &contract((1, 1), Type::Int), 0),
        Some(1)
    );
    assert_eq!(
        contracts.method_impl((0, 0), &contract((1, 1), Type::String), 0),
        Some(0)
    );
    assert_eq!(
        contracts.method_impl((0, 0), &contract((2, 0), Type::Int), 0),
        Some(1)
    );
    assert_eq!(
        contracts.method_impl((0, 0), &contract((2, 0), Type::String), 0),
        None
    );
    for (value, expected) in [
        ("left.Consumer[int], left.Consumer[left.Amount]", "重複"),
        ("left.Consumer[float]", "実装していません"),
        ("left.Consumer", "型引数"),
        ("left.Consumer[int,str]", "型引数"),
        ("Closeable[int]", "型引数"),
    ] {
        let err = declarations(&[&src(value), left, right]).unwrap_err();
        assert!(err.diagnostic.message.contains(expected), "{err:?}");
    }
}

#[test]
fn generic_bounds_substitute_in_struct_annotations_and_forwarded_types() {
    let decl = "interface Sink[T]\nfunc put(value: T)\nendinterface\nstruct IntSink implements Sink[int]\nfunc put(n: int)\nendfunc\nendstruct\nstruct Holder[T,S: Sink[T]]\nvalue: S\nendstruct\n";
    for code in [
        "alias OK = Holder[int,IntSink]",
        "struct Forward[T,S: Sink[T]]\nvalue: Holder[T,S]\nendstruct",
        "func f[T,S: Sink[T]](value: Holder[T,S])\nendfunc",
    ] {
        declarations(&[&format!("{decl}{code}")]).unwrap();
    }
    for code in [
        "alias Wrong = Holder[str,IntSink]",
        "struct Wrong[T,S: Sink[int]]\nvalue: Holder[T,S]\nendstruct",
        "struct Wrong[T,S: Sink[T]]\nvalue: Holder[int,S]\nendstruct",
        "struct Wrong[T,S]\nvalue: Holder[T,S]\nendstruct",
        "func f[S: Sink](value:S)\nendfunc",
        "func f[S: Sink[int,str]](value:S)\nendfunc",
        "func f[S: Sink[int]](value: Sink[int])\nendfunc",
    ] {
        assert!(declarations(&[&format!("{decl}{code}")]).is_err(), "{code}");
    }
}

#[test]
fn generic_contract_arguments_validate_nested_bounds_and_public_visibility() {
    let decl = "interface Sink[T]\nfunc put(value: T)\nendinterface\ninterface Show\nendinterface\nstruct Holder[T: Show]\nvalue:T\nendstruct\n";
    declarations(&[&format!(
        "{decl}func f[T: Show,S: Sink[Holder[T]]](s:S)\nendfunc"
    )])
    .unwrap();
    for code in [
        "func f[T,S: Sink[Holder[T]]](s:S)\nendfunc",
        "struct S implements Sink[Holder[int]]\nendstruct",
        "func f[T,S: Sink[Holder[int]]](s:S)\nendfunc",
    ] {
        let err = declarations(&[&format!("{decl}{code}")]).unwrap_err();
        assert!(
            err.diagnostic.message.contains("実装していません"),
            "{err:?}"
        );
    }
    let decl = "struct Hidden\nvalue: int\nendstruct\npub alias Alias = Hidden\npub interface Public[T]\nfunc put(value: T)\nendinterface\n";
    for code in [
        "pub struct Item implements Public[Hidden]\nfunc put(v: Hidden)\nendfunc\nendstruct",
        "pub func f[S: Public[Hidden]](s:S)\nendfunc",
        "pub struct Box[S: Public[Alias[]]]\ns:S\nendstruct",
    ] {
        let err = declarations(&[&format!("{decl}{code}")]).unwrap_err();
        assert!(err.diagnostic.message.contains("非公開型"), "{err:?}");
    }
}

#[test]
fn public_struct_can_implement_a_private_local_contract() {
    let source = "struct Hidden\nvalue: int\nendstruct\ninterface Local[T]\nfunc use_it(v: T)\nendinterface\npub struct Item implements Local[Hidden]\nfunc use_it(v: Hidden)\nendfunc\nendstruct";
    declarations(&[source]).unwrap();
}

#[test]
fn bound_instantiation_checks_signature_types_even_if_unused() {
    let prefix = "interface Index[K]\nfunc m(v: dict[K,int])\nendinterface\n";
    declarations(&[&format!("{prefix}func f[K,S: Index[K]](s:S)\nendfunc")]).unwrap();
    assert!(declarations(&[&format!("{prefix}func f[S: Index[float]](s:S)\nendfunc")]).is_err());
    let duplicate = "interface Sink[T,U]\nfunc put(t:T)\nfunc put(u:U)\nendinterface\nfunc f[T,S: Sink[T,T]](s:S)\nendfunc";
    let err = declarations(&[duplicate]).unwrap_err();
    assert!(err.diagnostic.message.contains("重複"), "{err:?}");
}
