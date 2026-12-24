use super::*;

fn lower(src: &str) -> Result<HirProgram, Diagnostic> {
    analyze(&xb_syntax::parse(src)?)
}

const MODEL: &str = "struct Box[T]
private item:T
constructor(v:T)
self.item=v
endconstructor
func put(v:T)
self.item=v
endfunc
property func value()->T
return self.item
endfunc
endstruct
alias Integers = Box[int]
";

fn program(body: &str) -> String {
    format!("{MODEL}func main()\n{body}\nendfunc")
}

#[test]
fn aliases_share_the_same_specializations_and_type_arguments_do_not_mix() {
    let once = "let a=Box[int](1)\na.put(2)\nprint(a.value)";
    let again = "let b=Integers(4)\nb.put(5)\nprint(b.value())";
    let ints = lower(&program(once)).unwrap().functions.len();
    assert_eq!(
        lower(&program(&format!("{once}\n{again}")))
            .unwrap()
            .functions
            .len(),
        ints
    );
    let strings = "let c=Box[str](\"a\")\nc.put(\"b\")\nprint(c.value)";
    assert_eq!(
        lower(&program(&format!("{once}\n{strings}")))
            .unwrap()
            .functions
            .len(),
        ints + 3
    );
    for (bad, message) in [
        ("let b=Box[int](\"x\")", "必要な型"),
        ("let b=Box[int](1)\nb.put(\"x\")", "必要な型"),
        ("let b=Box[int](1)\nlet s:str=b.value", "必要な型"),
        ("let b=Box[int](1)\nprint(b.item)", "非公開"),
        ("let b=Box[int](item=1)", "引数名"),
    ] {
        let err = lower(&program(bad)).unwrap_err();
        assert!(err.message.contains(message), "{bad}: {err:?}");
    }
}

#[test]
fn concrete_aliases_and_bound_type_parameters_are_not_type_constructors() {
    let header = format!(
        "{MODEL}struct Pair[T]\nitem:T\nendstruct\nalias Numbers=Pair[int]\nfunc id[T](v:T)->T\nreturn v\nendfunc\n"
    );
    let check =
        |extra: &str, body: &str| lower(&format!("{header}{extra}func main()\n{body}\nendfunc"));
    check(
        "",
        "let b=id[Integers](Integers(1))\nlet p=id[Pair[str]](Pair[str](\"s\"))\nlet n=Numbers(2)",
    )
    .unwrap();
    for (extra, body, name) in [
        ("", "let b=Integers[str](\"s\")", "Integers"),
        ("", "let b=Integers[int](1)", "Integers"),
        ("", "let p=Numbers[str](\"s\")", "Numbers"),
        ("", "let b=id[Integers[str]](Box[str](\"s\"))", "Integers"),
        ("", "let p:Numbers[str]=Pair[str](\"s\")", "Numbers"),
        (
            "func bad[T](v:T)->str\nreturn id[T[str]](Box[str](\"s\")).value\nendfunc\n",
            "print(bad[Integers](Integers(1)))",
            "T",
        ),
    ] {
        let err = check(extra, body).unwrap_err();
        assert!(
            err.message.contains(&format!("具体型を指す `{name}`")),
            "{err:?}"
        );
    }
}

#[test]
fn every_concrete_constructor_checks_its_normal_exits_including_optional_fields() {
    let p = |body: &str| {
        format!(
            "struct Box[T]\nprivate item:T?\nconstructor(v:T,fail:bool)\n{body}\nendconstructor\nendstruct\nfunc main()\nlet a=Box[int](2,false)\nlet b=Box[str](\"ok\",true)\nendfunc"
        )
    };
    let paths = "try\ntry\nself.item=v\nreturn\nfinally\nif fail then\nthrow ValueError(\"bad\")\nendif\nendtry\ncatch e:ValueError\nself.item=null\nendtry";
    lower(&p(paths)).unwrap();
    let caught = "try\nif fail then\nthrow ValueError(\"bad\")\nendif\nself.item=v\ncatch e:ValueError\nself.item=null\nendtry";
    lower(&p(caught)).unwrap();
    for bad in [
        caught.replace("self.item=null", "return"),
        paths
            .replace("self.item=v\nreturn", "return")
            .replace("endif\nendtry", "endif\nself.item=v\nendtry")
            .replace("self.item=null", "return"),
        "if fail then\nself.item=v\nendif".into(),
        "let stop=false and self.item==null\nreturn".into(),
    ] {
        let err = lower(&p(&bad)).unwrap_err();
        assert!(err.message.contains("未初期化"), "{bad}: {err:?}");
    }
}

#[test]
fn concrete_signature_and_each_body_are_checked_per_type() {
    let src = "struct Read[T]\nvalue:T\nfunc fetch()->int\nreturn self.value\nendfunc\nendstruct\nfunc main()\nprint(Read[int](2).fetch())\nendfunc";
    lower(src).unwrap();
    let invalid = src.replace(
        "print(Read[int](2).fetch())",
        "print(Read[int](2).fetch())\nprint(Read[str](\"x\").fetch())",
    );
    assert!(lower(&invalid).unwrap_err().message.contains("必要な型"));
    let nested_optional = "struct Box[T]\ninner:T?\nconstructor()\nself.inner=null\nendconstructor\nendstruct\nfunc main()\nlet a=Box[int?]()\nendfunc";
    assert!(lower(nested_optional).unwrap_err().message.contains("二重"));
}

#[test]
fn an_earlier_safe_instantiation_does_not_mask_an_uninitialized_exception_path() {
    // Negating a float cannot raise XBN OverflowError; negating i64::MIN can.
    let header = "struct Box[T]\nprivate item:T\nconstructor(v:T)\ntry\nlet x=-v\nself.item=v\ncatch e:OverflowError\nreturn\nendtry\nendconstructor\nendstruct\nfunc main()\n";
    let float = "let a=Box[float](1.5)";
    let int = "let b=Box[int](3)";
    lower(&format!("{header}{float}\nendfunc")).unwrap();
    for calls in [
        int.into(),
        format!("{float}\n{int}"),
        format!("{int}\n{float}"),
    ] {
        let err = lower(&format!("{header}{calls}\nendfunc")).unwrap_err();
        assert!(
            err.message.contains("未初期化のフィールド `item`"),
            "{err:?}"
        );
        lower(&format!("{header}{calls}\nendfunc").replace(
            "catch e:OverflowError\nreturn",
            "catch e:OverflowError\nself.item=v\nreturn",
        ))
        .unwrap();
    }
}
