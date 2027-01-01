//! Contract visibility and call selection are checked even before a caller supplies a type.
use super::*;

const DECLS: &str = "interface Left
func write(amount: int = 7) -> int
endinterface
interface Right
func write(count: int = 8) -> int
endinterface
struct Log implements Left, Right
n: int
func write(actual: int = 9) -> int
self.n += actual
return self.n
endfunc
func write(actual: str) -> str
return actual
endfunc
func extra() -> int
return 0
endfunc
endstruct
";

fn lower(decls: &str, extra: &str, main: &str) -> Result<HirProgram, Diagnostic> {
    analyze(&xb_syntax::parse(&format!(
        "{decls}{extra}func main()\n{main}\nendfunc"
    ))?)
}

#[test]
fn two_contracts_and_the_concrete_type_keep_separate_call_apis() {
    let witness = "func pair[A: Left, B: Right](left: A, right: B, concrete: Log)
print(left.write(amount=1), right.write(count=2), concrete.write(actual=3))
print(left.write(), right.write(), concrete.write())
endfunc
";
    let one = "let log=Log(0)\npair(log,log,log)";
    let twice = format!("{one}\npair[Log, Log](log,log,log)");
    let baseline = lower(DECLS, witness, one).unwrap();
    assert_eq!(
        baseline.functions.len(),
        lower(DECLS, witness, &twice).unwrap().functions.len(),
        "inference and explicit type arguments must share specializations"
    );
    for bad in [
        witness.replace("amount=1", "actual=1"),
        witness.replace("count=2", "amount=2"),
        witness.replace("actual=3", "amount=3"),
        witness.replace("left.write()", "left.write(\"str\")"),
        witness.replace("left.write()", "left.extra()"),
        witness.replace("left.write()", "left.n"),
        witness.replace("left.write()", "left.write"),
    ] {
        let e = lower(DECLS, &bad, "").unwrap_err();
        assert!(e.span.start < e.span.end, "{bad}: {e:?}");
    }
}

#[test]
fn constraint_forwarding_requires_the_same_declaration() {
    let read = "func pass[X: Left](x:X) -> int\nreturn x.write()\nendfunc\n";
    let f = |bound: &str| {
        format!("{read}func outer[Y: {bound}](y:Y) -> int\nreturn pass(y)\nendfunc\n")
    };
    lower(DECLS, &f("Left"), "print(outer(Log(0)))").unwrap();
    // The concrete Log implements both, but Right alone does not promise Left.
    let e = lower(DECLS, &f("Right"), "print(outer(Log(0)))").unwrap_err();
    assert!(e.span.start < e.span.end);
}

#[test]
fn default_omission_depends_on_the_contract_not_its_implementation() {
    let calls = "func use_log[T: Left](log:T) -> int\nreturn log.write()\nendfunc\n";
    let required_impl = DECLS.replace("actual: int = 9", "actual: int");
    lower(&required_impl, calls, "print(use_log(Log(0)))").unwrap();
    assert!(lower(&required_impl, "", "print(Log(0).write())").is_err());
    let required_contract = DECLS.replace("amount: int = 7", "amount: int");
    assert!(lower(&required_contract, calls, "").is_err());
    lower(&required_contract, "", "print(Log(0).write())").unwrap();
}

#[test]
fn declared_bound_survives_generic_struct_fields_and_forwarded_values() {
    let decls = "struct Bucket[T: Left]\nitem: T\nfunc amount() -> int\nreturn self.item.write(amount=2)\nendfunc\nendstruct\nfunc use_bucket[T:Left](v:T) -> int\nlet b=Bucket[T](v)\nreturn b.amount()\nendfunc\n";
    lower(DECLS, decls, "print(use_bucket(Log(0)))").unwrap();
    let bad = decls.replace(
        "return self.item.write(amount=2)",
        "return self.item.extra()",
    );
    assert!(lower(DECLS, &bad, "").is_err());
}

#[test]
fn specializing_an_unbounded_template_does_not_grant_an_interface() {
    let need = "func need[T:Left](x:T) -> int\nreturn x.write()\nendfunc\n";
    for call in [
        "return need(v)",
        "return need[X](v)",
        "let alias_v=v\nreturn need(alias_v)",
        "let values=[v]\nreturn need(values[0])",
    ] {
        let f = format!("{need}func delegate[X](v:X) -> int\n{call}\nendfunc\n");
        for main in ["", "print(delegate(Log(0)))"] {
            let e = lower(DECLS, &f, main).unwrap_err();
            assert!(e.span.start < e.span.end, "{call}: {e:?}");
        }
    }
    // Existing templates may perform numeric operations once X is known. This
    // is unrelated to the following call, whose argument has concrete type Log.
    let good = format!(
        "{need}func numeric[X](v:X, known:Log) -> int\nlet n=v+1\nprint(n)\nreturn need(known)\nendfunc\n"
    );
    lower(DECLS, &good, "print(numeric(12,Log(0)))").unwrap();
    let not_forwarded =
        format!("{need}func named[X](v:X) -> int\nlet known=Log(1)\nreturn need(known)\nendfunc\n");
    lower(DECLS, &not_forwarded, "print(named(Log(0)))").unwrap();
}

#[test]
fn forwarding_uses_only_bounded_slots_and_checks_defaults_and_deep_results() {
    let need = "func need[T:Left](x:T, count:int) -> int\nreturn x.write(count)\nendfunc\n";
    let identity = "func id[A](v:A)->A\nreturn v\nendfunc\n";
    let bad_default =
        format!("{need}func delegate[A](x:A, n:int=need(x,0)) -> int\nreturn n\nendfunc\n");
    assert!(lower(DECLS, &bad_default, "").is_err());
    let bad_deep = format!(
        "{need}{identity}func delegate[A](x:A) -> int\nlet copy=[id(id(x))]\nreturn need(copy[0],0)\nendfunc\n"
    );
    assert!(lower(DECLS, &bad_deep, "print(delegate(Log(0)))").is_err());
    let good = format!("{need}func numeric[A](n:A) -> int\nreturn need(Log(1),n+1)\nendfunc\n");
    lower(DECLS, &good, "print(numeric(2))").unwrap();
    let optional = format!(
        "{need}func typed[A](n:A, x:Log?) -> int\nif x!=null then\nreturn need(x,2)\nendif\nreturn 0\nendfunc\n"
    );
    lower(DECLS, &optional, "print(typed(3,Log(1)))").unwrap();
}

#[test]
fn explicit_initializer_field_defaults_require_the_owners_bound() {
    let need = "func tag[T: Left]() -> int\nreturn 7\nendfunc\n";
    for ctor in ["", "init()\nendinit\n"] {
        let source = |bound: &str| {
            format!("{need}struct Box[T{bound}]\ncount:int=tag[T]()\n{ctor}endstruct\n")
        };
        for main in ["", "print(Box[Log]().count)"] {
            let err = lower(DECLS, &source(""), main).unwrap_err();
            assert!(err.message.contains("Left"), "{err:?}");
            lower(DECLS, &source(": Left"), main).unwrap();
        }
    }
    // Defaults see earlier fields, not same-named init parameters.
    let source = "func need[X:Left](v:X) -> int\nreturn v.write()\nendfunc\nstruct Box[T]\na:Log=Log(0)\nb:int=need(a)\ninit(a:T)\nendinit\nendstruct\n";
    lower(DECLS, source, "print(Box[int](4).b)").unwrap();
}

#[test]
fn every_explicit_type_argument_must_support_its_nested_bounds() {
    let prefix =
        "struct Box[T: Left]\nx:T\nendstruct\nfunc ignore[A,B:Left]() -> int\nreturn 4\nendfunc\n";
    for ty in ["Box[T]", "Box[T][]", "dict[str,Box[T]]"] {
        let source = |bound: &str| {
            format!("{prefix}func f[T{bound}]() -> int\nreturn ignore[{ty},Log]()\nendfunc\n")
        };
        for main in ["", "print(f[Log]())"] {
            let e = lower(DECLS, &source(""), main).unwrap_err();
            assert!(e.message.contains("Left"), "{ty}: {e:?}");
            lower(DECLS, &source(": Left"), main).unwrap();
        }
    }
}

#[test]
fn symbolic_arguments_do_not_erase_known_constructor_or_factory_results() {
    let prefix = "func read[T:Left](x:T) -> int\nreturn x.write()\nendfunc\nfunc factory(n:int)->Log\nreturn Log(n)\nendfunc\n";
    for make in ["Log(n+1)", "factory(n+1)"] {
        for call in [
            format!("return read({make})"),
            format!("let known={make}\nreturn read(known)"),
            format!("return read[Log]({make})"),
        ] {
            let source = format!("{prefix}func run[X](n:X)->int\n{call}\nendfunc\n");
            lower(DECLS, &source, "print(run(3))").unwrap();
            assert!(lower(DECLS, &source, "print(run(false))").is_err());
        }
    }
}

#[test]
fn type_evidence_survives_composed_expressions_in_legacy_templates() {
    let decls = format!("import json\n{DECLS}");
    let lower_json =
        |declarations: &str, extra: &str, main: &str| -> Result<HirProgram, Diagnostic> {
            let program = xb_syntax::parse(&format!(
                "{declarations}{extra}func main()\n{main}\nendfunc"
            ))?;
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
            .map_err(|e| e.diagnostic)
        };
    // The result types are fixed before specialization even when n+1 is not.
    let prefix = "struct Holder
item:Log
func make(n:int)->Log
return Log(n)
endfunc
endstruct
func read[T:Left](x:T)->int
return x.write()
endfunc
func factory(n:int)->Holder
return Holder(Log(n))
endfunc
func rows(n:int)->Log[]
return [Log(n)]
endfunc
func maybe(n:int)->Log?
return Log(n)
endfunc
func own[T](x:T)->T
return x
endfunc
func text(n:int)->str
return \"{\\\"n\\\":3}\"
endfunc
";
    for make in [
        "factory(n+1).item",
        "factory(3).make(n+1)",
        "factory(n+1).make(3)",
        "[Log(n+1)][0]",
        "rows(n+1)[0]",
        "rows(3)[n+1]",
        "{\"key\":Log(n+1)}[\"key\"]",
        "{n+1:Log(1)}[3]",
        "(maybe(n+1) ?? Log(3))",
        "own(Log(n+1))",
        "own(factory(n+1)).item",
        "json.decode[Log](text(n+1))",
    ] {
        for call in [
            format!("return read({make})"),
            format!("let value={make}\nreturn read(value)"),
            format!("return read[Log]({make})"),
        ] {
            let src = format!("{prefix}func via[X](n:X)->int\n{call}\nendfunc\n");
            lower_json(&decls, &src, "print(via(0))").unwrap_or_else(|e| panic!("{make}: {e:?}"));
        }
    }
    let iter = format!(
        "{prefix}func via[X](n:X)->int\nfor row in rows(n+1)\nprint(read(row))\nnext\nreturn 0\nendfunc\n"
    );
    lower_json(&decls, &iter, "print(via(3))").unwrap();
    for val in ["n", "[n][0]", "{\"k\":n}[\"k\"]", "own(n)"] {
        let src = format!("{prefix}func via[X](n:X)->int\nreturn read({val})\nendfunc\n");
        assert!(
            lower_json(&decls, &src, "print(via(Log(1)))").is_err(),
            "{val}"
        );
    }
}

#[test]
fn bounded_inference_requires_consistent_evidence_in_every_argument() {
    let prefix = "func pair[T:Left](a:T,b:T)->int\nreturn a.write()\nendfunc\n";
    for (call, valid) in [
        ("pair(known,v)", false),
        ("pair(v,known)", false),
        ("pair(known,known)", true),
        ("pair(v,v)", false),
        ("pair[Log](known,v)", true), // Explicit type is concrete; arguments are checked upon specialization.
    ] {
        let src =
            format!("{prefix}func via[X](v:X)->int\nlet known=Log(0)\nreturn {call}\nendfunc\n");
        assert_eq!(
            lower(DECLS, &src, "print(via(Log(1)))").is_ok(),
            valid,
            "{call}"
        );
        if !call.eq("pair(known,known)") {
            assert!(lower(DECLS, &src, "print(via(1))").is_err(), "{call}");
        }
    }
    for (params, call) in [
        ("a:T,b:T[]", "pair(known,[v])"),
        ("a:T[],b:T", "pair([v],known)"),
    ] {
        let src = format!(
            "func pair[T:Left]({params})->int\nreturn 1\nendfunc\nfunc via[X](v:X)->int\nlet known=Log(0)\nreturn {call}\nendfunc\n"
        );
        assert!(lower(DECLS, &src, "print(via(Log(1)))").is_err(), "{call}");
    }
}

#[test]
fn only_known_incompatible_overloads_are_excluded_from_type_evidence() {
    let prefix = "struct No
value:int
endstruct
struct Factory
func make(n:int,a:str)->Log
return Log(n)
endfunc
func make(n:int,a:int)->No
return No(n)
endfunc
endstruct
func read[T:Left](v:T)->int
return v.write()
endfunc
func make(n:int,a:str)->Log
return Log(n)
endfunc
func make(n:int,a:int)->No
return No(n)
endfunc
func text(n:int)->str
return \"ok\"
endfunc
";
    for target in ["make", "Factory().make"] {
        for arg in ["\"ok\"", "text(n+1)", "known"] {
            let source = format!(
                "{prefix}func via[X](n:X)->int\nlet known=\"ok\"\nreturn read({target}(n+1,{arg}))\nendfunc\n"
            );
            lower(DECLS, &source, "print(via(3))").unwrap();
            assert!(lower(DECLS, &source, "print(via(false))").is_err());
        }
        for arg in ["1", "true", "n"] {
            let source =
                format!("{prefix}func via[X](n:X)->int\nreturn read({target}(1,{arg}))\nendfunc\n");
            // A still-unknown argument may select either overload. It does
            // not determine the result, even for a fitting specialization.
            assert!(
                lower(DECLS, &source, "print(via(\"ok\"))").is_err(),
                "{target} {arg}"
            );
        }
    }
    // Implicit conversions remain candidates when a deferred argument prevents
    // the real resolver from choosing between them.
    let ambiguous = "struct No\nvalue:int\nendstruct\nfunc make(n:int,a:float)->Log\nreturn Log(n)\nendfunc\nfunc make(n:float,a:int)->No\nreturn No(int(n))\nendfunc\nfunc read[T:Left](v:T)->int\nreturn v.write()\nendfunc\nfunc via[X](n:X)->int\nreturn read(make(n+1,1))\nendfunc\n";
    assert!(lower(DECLS, ambiguous, "print(via(3))").is_err());
    let converted = "struct No\nvalue:int\nendstruct\nfunc make(n:int,a:float)->Log\nreturn Log(n)\nendfunc\nfunc make(n:int,a:str)->No\nreturn No(n)\nendfunc\nfunc read[T:Left](v:T)->int\nreturn v.write()\nendfunc\nfunc via[X](n:X)->int\nreturn read(make(n+1,1))\nendfunc\n";
    lower(DECLS, converted, "print(via(3))").unwrap();
}

const RESOURCE: &str = "struct S implements Closeable
closed:bool
func close()
self.closed=true
endfunc
func is_closed()->bool
return self.closed
endfunc
endstruct
";

#[test]
fn builtin_closeable_requires_its_own_declaration_and_public_signatures() {
    let use_s = "print(is_closed(S(false)))";
    lower(RESOURCE, "", use_s).unwrap();
    for wrong in [
        RESOURCE.replace(" implements Closeable", ""),
        format!(
            "interface Closeable\nfunc close()\nfunc is_closed()->bool\nendinterface\n{RESOURCE}"
        ),
        RESOURCE.replace("func close()", "private func close()"),
        RESOURCE.replace("func is_closed()", "private func is_closed()"),
        RESOURCE.replace("func is_closed()->bool", "func is_closed(x:int=0)->bool"),
        RESOURCE.replace("func close()", "func other()"),
    ] {
        assert!(lower(&wrong, "", use_s).is_err(), "{wrong}");
    }
    lower(
        "interface Closeable\nfunc close()\nfunc is_closed()->bool\nendinterface\n",
        RESOURCE,
        "S(false).close()",
    )
    .unwrap();
    assert!(
        lower(
            RESOURCE,
            "func test[T:Closeable](v:T)\nprint(v.missing())\nendfunc\n",
            ""
        )
        .is_err()
    );
    assert!(
        lower(
            RESOURCE,
            "func accept[T:Closeable](v:T)\nv.close()\nendfunc\n",
            "accept(1)"
        )
        .is_err()
    );
    assert!(lower(RESOURCE, "", "with v=S(false)\nendwith").is_err());
    let partial = RESOURCE.replace(
        "closed:bool",
        "closed:bool\ninit()\nprint(is_closed(self))\nself.closed=true\nendinit",
    );
    assert!(lower(&partial, "", "").is_err());
}

#[test]
fn forwarding_from_standard_calls_uses_only_guaranteed_result_types() {
    use xb_abi::standard::Module as Std;
    let check = |extra: &str, body: &str, main: &str| {
        let program = xb_syntax::parse(&format!(
            "import files\nimport net\nimport regex\nimport math\n\
             func query[T:Closeable](v:T)->bool\nreturn is_closed(v)\nendfunc\n\
             {extra}func relay[X](v:X)->bool\n{body}\nendfunc\nfunc main()\n{main}\nendfunc"
        ))?;
        analyze_project(
            &[Module {
                selected_imports: Vec::new(),
                program: &program,
                imports: [Std::Files, Std::Net, Std::Regex, Std::Math]
                    .into_iter()
                    .map(|m| (m.name().into(), ModuleId::for_standard(m)))
                    .collect(),
            }],
            &[ModuleId(0)],
        )
        .map_err(|e| e.diagnostic)
    };
    for (expr, arg) in [
        (r#"files.open("data",mode=v)"#, r#""rb""#),
        (r#"net.tcp_listen("localhost",v)"#, "0"),
        (r#"net.tcp_connect("localhost",v)"#, "80"),
        (r#"net.udp_bind("localhost",v)"#, "0"),
    ] {
        for body in [
            format!("return query({expr})"),
            format!("let handle={expr}\nreturn query(handle)"),
        ] {
            check("", &body, &format!("print(relay({arg}))")).unwrap();
            // The ABI's result is evidence, not permission to skip argument checks.
            assert!(check("", &body, "print(relay(false))").is_err());
        }
    }
    for bad in [
        "files.open(4,v)",
        "files.open(v)",
        "files.missing(v)",
        "files.read_text(v)",
        "v",
    ] {
        assert!(
            check("", &format!("return query({bad})"), "").is_err(),
            "{bad}"
        );
    }
    // Overloaded is_match returns bool for both pattern types.
    let factory = "func choose(x:bool)->files.File\nreturn files.open(\"data\",\"rb\")\nendfunc\n\
                   func choose(x:str)->int\nreturn 1\nendfunc\n";
    check(
        factory,
        "return query(choose(regex.is_match(v,\"s\")))",
        "print(relay(\"s\"),relay(regex.compile(\"s\")))",
    )
    .unwrap();
    // abs has different return types. Neither overload may be silently picked
    // to prove the contract, even when a particular specialization would fit.
    for (resource_arg, other_arg, input) in [("int", "float", "1"), ("float", "int", "1.5")] {
        let factory = format!(
            "func choose(x:{resource_arg})->files.File\nreturn files.open(\"data\",\"rb\")\nendfunc\n\
                               func choose(x:{other_arg})->int\nreturn 1\nendfunc\n"
        );
        assert!(
            check(
                &factory,
                "return query(choose(math.abs(v)))",
                &format!("print(relay({input}))")
            )
            .is_err()
        );
    }
}

#[test]
fn contract_defaults_are_checked_for_each_concrete_type_even_without_a_call() {
    let make = |t: &str| {
        format!(
            "interface I[E]\nfunc put(v:E=7)\nendinterface\nstruct S implements I[{t}]\nfunc put(x:{t})\nendfunc\nendstruct\n"
        )
    };
    lower(&make("int"), "", "").unwrap();
    assert!(lower(&make("str"), "", "").is_err());
    // No implementing struct: even a concrete type argument in a bound must be checked.
    assert!(
        lower(
            "interface I[E]\nfunc put(v:E=7)\nendinterface\n",
            "func use_it[S:I[str]](s:S)\nendfunc\n",
            ""
        )
        .is_err()
    );
}

#[test]
fn contract_defaults_cannot_acquire_a_bound_from_future_implementation() {
    let decl = "interface Read\nfunc count() -> int\nendinterface\nfunc bound[P:Read](p:P)->int\nreturn p.count()\nendfunc\n";
    let bad = "interface Uses[T]\nfunc run(v:T,n:int=bound(v))\nendinterface\n";
    assert!(lower(decl, bad, "").is_err());
    assert!(
        lower(
            "interface Uses[T]\nfunc run(v:T=self)\nendinterface\n",
            "",
            ""
        )
        .is_err()
    );
}

const MANAGER: &str = "struct Manager implements ContextManager[int]
n:int
func enter()->int
return self.n
endfunc
func exit()
self.n=0
endfunc
endstruct
";

#[test]
fn context_manager_checks_nominal_signature_and_bound_type() {
    let f = "func use[R,M:ContextManager[R]](m:M)->R\nwith v=m\nreturn v\nendwith\nendfunc\n";
    lower(MANAGER, f, "let n:int=use(Manager(4))\nprint(n)").unwrap();
    for bad in [
        MANAGER.replace(" implements ContextManager[int]", ""),
        MANAGER.replace("int]", "str]"),
        MANAGER.replace("ContextManager[int]", "ContextManager"),
        MANAGER.replace("ContextManager[int]", "ContextManager[int, str]"),
        MANAGER.replace("func enter()", "private func enter()"),
        MANAGER.replace("func exit()", "func exit(unused:int=0)"),
        format!(
            "interface ContextManager[T]\nfunc enter()->T\nfunc exit()\nendinterface\n{MANAGER}"
        ),
    ] {
        assert!(
            lower(&bad, "", "with n=Manager(4)\nprint(n)\nendwith").is_err(),
            "{bad}"
        );
    }
    let stream = "func values() -> stream[int]\nyield 1\nendfunc\n";
    assert!(lower("", stream, "with v=values()\nendwith").is_err());
    for unbound in [
        "func use[M](m:M)\nwith v=m\nendwith\nendfunc\n",
        "func use[M](m:M)\nlet saved=m\nif true then\nwith v=saved\nendwith\nendif\nendfunc\n",
    ] {
        // The unused template may later receive a native handle.
        lower("", unbound, "").unwrap();
        let error = lower(MANAGER, unbound, "use(Manager(4))").unwrap_err();
        assert!(error.message.contains("ContextManager"), "{error:?}");
    }
}

#[test]
fn unconstrained_with_keeps_only_legacy_native_specializations() {
    use xb_abi::standard::Module as Std;
    let check = |ty: &str| {
        let program = xb_syntax::parse(&format!(
            "import files\nimport net\n{MANAGER}func use[M](m:M)\nlet saved=m\nwith h=saved\nwith again=h\nendwith\nendwith\nendfunc\nfunc relay[T](value:T)\nuse(value)\nendfunc\nfunc apply(h:{ty})\nrelay(h)\nendfunc\nfunc main()\nendfunc"
        ))?;
        analyze_project(
            &[Module {
                selected_imports: Vec::new(),
                program: &program,
                imports: [Std::Files, Std::Net]
                    .into_iter()
                    .map(|m| (m.name().into(), ModuleId::for_standard(m)))
                    .collect(),
            }],
            &[ModuleId(0)],
        )
        .map_err(|e| e.diagnostic)
    };
    for ty in [
        "files.File",
        "net.TcpStream",
        "net.TcpListener",
        "net.UdpSocket",
    ] {
        check(ty).unwrap_or_else(|e| panic!("{ty}: {e:?}"));
    }
    for ty in ["Manager", "int", "stream[int]"] {
        assert!(
            check(ty).unwrap_err().message.contains("ContextManager"),
            "{ty}"
        );
    }
}

#[test]
fn standard_handle_contract_infers_its_own_type_not_an_arbitrary_result() {
    use xb_abi::standard::Module as Std;
    let check = |main: &str| {
        let program = xb_syntax::parse(&format!(
            "import files\nimport net\nfunc use[R,M:ContextManager[R]](m:M)->R\nlet v=m.enter()\nm.exit()\nreturn v\nendfunc\nfunc main()\n{main}\nendfunc"
        ))?;
        analyze_project(
            &[Module {
                selected_imports: Vec::new(),
                program: &program,
                imports: [Std::Files, Std::Net]
                    .into_iter()
                    .map(|m| (m.name().into(), ModuleId::for_standard(m)))
                    .collect(),
            }],
            &[ModuleId(0)],
        )
        .map_err(|e| e.diagnostic)
    };
    let file = "let f=files.open(\"none\", \"rb\")\n";
    check(&format!("{file}let same:files.File=use(f)\nsame.exit()")).unwrap();
    for bad in [
        "let wrong:net.TcpStream=use(f)",
        "let wrong=use[int, files.File](f)",
        "f.enter(1)",
        "f.exit(0)",
    ] {
        assert!(check(&format!("{file}{bad}")).is_err(), "{bad}");
    }
}
