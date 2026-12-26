use super::*;

fn declarations(sources: &[&str]) -> Result<InterfaceContracts, ProjectDiagnostic> {
    let programs: Vec<_> = sources
        .iter()
        .map(|s| xb_syntax::parse(s).unwrap())
        .collect();
    let modules: Vec<_> = programs
        .iter()
        .map(|program| Module {
            program,
            imports: ["left", "right"]
                .iter()
                .zip(1..sources.len())
                .map(|(name, i)| (name.to_string(), ModuleId(i)))
                .collect(),
        })
        .collect();
    resolve(&modules).map(|(_, c)| c)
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
    assert_eq!(contracts.method_impl((0, 0), (1, 1), 0), Some(1));
    assert_eq!(contracts.method_impl((0, 0), (1, 1), 1), Some(0));
    assert_eq!(contracts.method_impl((0, 0), (2, 0), 0), Some(1));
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
