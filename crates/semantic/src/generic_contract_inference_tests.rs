//! Contract inference never replaces types obtained from actual arguments.
use crate::{Diagnostic, HirProgram, analyze};

const DECLS: &str = "
interface Sink[T]
    func put(value: T)
endinterface
interface Source[T]
    func take() -> T
endinterface
struct Counter implements Sink[int], Source[int]
    value: int
    func put(x: int)
        self.value = x
    endfunc
    func take() -> int
        return self.value
    endfunc
endstruct
struct Dual implements Sink[int], Sink[str]
    value: int
    func put(x: int)
        self.value = x
    endfunc
    func put(x: str)
        print(x)
    endfunc
endstruct
";

fn lower(decls: &str, funcs: &str, body: &str) -> Result<HirProgram, Diagnostic> {
    analyze(&xb_syntax::parse(&format!(
        "{DECLS}\n{decls}\n{funcs}\nfunc main()\n{body}\nendfunc\n"
    ))?)
}

#[test]
fn declared_contract_infers_only_missing_types() {
    let funcs = "func read[T, S: Source[T]](s: S) -> T
return s.take()
endfunc
func put[T, S: Sink[T]](s:S, value:T)
s.put(value)
endfunc
func reverse[T, S: Sink[T]](value:T, s:S)
s.put(value)
endfunc";
    let first = "let c=Counter(7)\nprint(read(c))\nput(c, 8)\nreverse(9,c)";
    let inferred = lower("", funcs, first).unwrap();
    let both = format!(
        "{first}\nprint(read[int,Counter](c))\nput[int,Counter](c,8)\nreverse[int,Counter](9,c)"
    );
    assert_eq!(
        inferred.functions.len(),
        lower("", funcs, &both).unwrap().functions.len()
    );
    for bad in [
        "put(Counter(0), \"str\")",
        "reverse(\"str\", Counter(0))",
        "put[str,Counter](Counter(0),\"str\")",
        "put(Counter(0), 1.0)",
    ] {
        let e = lower("", funcs, bad).unwrap_err();
        assert!(!e.message.is_empty(), "{bad}: {e:?}");
    }
}

#[test]
fn ambiguous_contract_requires_explicit_argument_even_if_result_type_is_known() {
    let funcs = "func accept[T,S:Sink[T]](s:S)
endfunc
func accept_known[T,S:Sink[T]](s:S, value:T)
s.put(value)
endfunc";
    let e = lower("", funcs, "accept(Dual(0))").unwrap_err();
    assert!(
        e.message.contains("曖昧")
            && e.message.contains("Sink[int]")
            && e.message.contains("Sink[str]"),
        "{e:?}"
    );
    lower("", funcs, "accept[int,Dual](Dual(0))\naccept[str,Dual](Dual(0))\naccept_known(Dual(0),1)\naccept_known(Dual(0),\"str\")").unwrap();
    let e = lower("", funcs, "accept_known(Dual(0),true)").unwrap_err();
    assert!(!e.message.is_empty());
    let funcs = "func result[T,S:Sink[T]](s:S, fallback:T = 1) -> T
return fallback
endfunc";
    assert!(lower("", funcs, "let value:int=result(Dual(0))").is_err());
}

#[test]
fn multiple_contracts_intersect_candidates() {
    let funcs = "func select_type[T, S:Sink[T], R:Source[T]](s:S,r:R) -> T
return r.take()
endfunc
func select_reverse[T,R:Source[T],S:Sink[T]](r:R,s:S) -> T
return r.take()
endfunc";
    lower(
        "",
        funcs,
        "let x:int=select_type(Dual(0),Counter(7))\nlet y:int=select_reverse(Counter(7),Dual(0))",
    )
    .unwrap();
    // Matching receivers aren't enough when the inferred type conflicts.
    let extra = "struct Words implements Source[str]
value:str
func take() -> str
return self.value
endfunc
endstruct";
    assert!(lower(extra, funcs, "print(select_type(Counter(0),Words(\"s\")))").is_err());
}

#[test]
fn forwarding_matches_caller_type_arguments_not_concrete_implementation() {
    let funcs = "func accept[T,S:Sink[T]](s:S)
endfunc
func pass[U,R:Sink[U]](r:R)
accept(r)
endfunc
func constrained[R:Sink[int]](r:R)
accept(r)
endfunc";
    lower(
        "",
        funcs,
        "pass[int,Dual](Dual(0))\npass[str,Dual](Dual(0))\nconstrained(Dual(0))",
    )
    .unwrap();
    for bad in [
        "func invalid[R:Sink[str]](r:R)\naccept[int,R](r)\nendfunc",
        "func invalid[R](r:R)\naccept(r)\nendfunc",
        "func invalid[R](r:R)\naccept[int,R](r)\nendfunc",
    ] {
        assert!(lower("", &format!("{funcs}\n{bad}"), "").is_err(), "{bad}");
    }
}

#[test]
fn nested_contract_arguments_and_constrained_structure() {
    let extra = "interface Nested[T]
func put(value: T[])
endinterface
struct IntArraySink implements Nested[int]
value:int
func put(values: int[])
self.value = values[0]
endfunc
endstruct
struct Holder[T,S:Nested[T]]
value:S
func write(values:T[])
self.value.put(values)
endfunc
endstruct";
    let funcs = "func pass[T,S:Nested[T]](s:S)
endfunc
func unwrap[T,S:Nested[T]](holder:Holder[T,S])
pass(holder.value)
endfunc";
    lower(extra, funcs, "pass(IntArraySink(0))\nlet h=Holder[int,IntArraySink](IntArraySink(0))\nunwrap(h)\nh.write([1])").unwrap();
    assert!(
        lower(
            extra,
            funcs,
            "let h=Holder[str,IntArraySink](IntArraySink(0))"
        )
        .is_err()
    );
}

#[test]
fn wide_contract_inference_has_a_bounded_search_and_an_explicit_escape() {
    // Each receiver supplies one distinct, initially unknown parameter.
    // Explicit arguments bypass the search and must still be accepted.
    let count = 80;
    let params = (0..count)
        .flat_map(|i| [format!("T{i}"), format!("S{i}:Sink[T{i}]")])
        .collect::<Vec<_>>()
        .join(",");
    let values = (0..count)
        .map(|i| format!("v{i}:S{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let actual = vec!["Counter(0)"; count].join(",");
    let funcs = format!("func wide[{params}]({values})\nendfunc");
    let e = lower("", &funcs, &format!("wide({actual})")).unwrap_err();
    assert!(e.message.contains("推論候補が多すぎます"), "{e:?}");
    let explicit = vec!["int,Counter"; count].join(",");
    lower("", &funcs, &format!("wide[{explicit}]({actual})")).unwrap();
}

const PUT: &str = "func put[T,S:Sink[T]](s:S, value:T)\ns.put(value)\nendfunc";

#[test]
fn conversions_in_unconstrained_callers_prove_their_result_not_their_operand() {
    let dual = "Dual(0)";
    for (expr, arg, receiver) in [
        ("int(v)", "\"7\"", dual),
        ("str(v)", "7", dual),
        ("int(float(v))", "\"7\"", dual),
        ("byte(v)", "7", "ByteSink()"),
        ("bool(v)", "1", "BoolSink()"),
        ("float(v)", "1", "FloatSink()"),
    ] {
        let decls = [
            ("ByteSink", "byte"),
            ("BoolSink", "bool"),
            ("FloatSink", "float"),
        ]
        .iter()
        .map(|(name, ty)| {
            format!("struct {name} implements Sink[{ty}]\nfunc put(v:{ty})\nendfunc\nendstruct")
        })
        .collect::<Vec<_>>()
        .join("\n");
        let f = format!("{PUT}\nfunc send[V](v:V)\nput({receiver},{expr})\nendfunc");
        lower(&decls, &f, &format!("send({arg})")).unwrap_or_else(|e| panic!("{expr}: {e:?}"));
    }
    let checked = |expr: &str, decls: &str, main: &str| {
        lower(
            decls,
            &format!("{PUT}\nfunc send[V](v:V)\nput(Counter(0),{expr})\nendfunc"),
            main,
        )
    };
    assert!(checked("v", "", "").is_err()); // The template itself has no guarantee.
    assert!(checked("str(v)", "", "").is_err());
    assert!(checked("int(v)", "", "send(Counter(0))").is_err()); // Verify on specialization.
    // A function-valued local has its own result, not that of the builtin.
    let f = format!(
        "{PUT}\nfunc show(v:int)->str\nreturn str(v)\nendfunc\nfunc send[V](v:V)\nlet convert=show\nput(Counter(0),convert(v))\nendfunc"
    );
    let e = lower("", &f, "").unwrap_err();
    assert!(e.message.contains("Sink[str]"), "{e:?}");
    // Source names of scalar conversions are reserved, so rebinding is a syntax error.
    let e = lower("", "", "let int=1").unwrap_err();
    assert!(e.message.contains("名前"), "{e:?}");
}

#[test]
fn optional_forwarding_uses_only_facts_on_reachable_paths() {
    let check = |code: &str, arg: &str| {
        lower(
            "",
            &format!("{PUT}\nfunc send[V](n:int?,v:V)\n{code}\nendfunc"),
            arg,
        )
    };
    let call = "put(Counter(0),n)";
    for body in [
        format!("if n != null then\n{call}\nendif"),
        format!("if n == null then\nreturn\nendif\n{call}"),
        format!("if n == null then\nfor i=1 to 1\nreturn\nnext\nendif\n{call}"),
        format!("if n == null then\nswitch 1\ncase 1\nreturn\nendswitch\nendif\n{call}"),
        format!("if n == null then\ntry\nreturn\nfinally\nprint(0)\nendtry\nendif\n{call}"),
        format!("if n == null then\nwhile true\nreturn\nendwhile\nendif\n{call}"),
        format!("while n != null\n{call}\nbreak\nendwhile"),
        "let other:int?=1\nput(Counter(0),other)".into(),
        "let other:int?=int(v)\nput(Counter(0),other)".into(),
    ] {
        check(&body, "send(7,3)\nsend(null,3)").unwrap_or_else(|e| panic!("{body}: {e:?}"));
    }
    for body in [
        call.into(),
        format!("if n != null then\nn=null\n{call}\nendif"),
        format!("if n == null then\nfor i=2 to 1\nreturn\nnext\nendif\n{call}"),
        format!("if n == null then\nswitch 2\ncase 1\nreturn\nendswitch\nendif\n{call}"),
        format!("if n == null then\nwhile true\nbreak\nendwhile\nendif\n{call}"),
        format!("if n != null then\nlet n:int?=null\n{call}\nendif"),
    ] {
        let e = check(&body, "").unwrap_err();
        assert!(e.message.contains("Sink[int?]"), "{body}: {e:?}");
    }
    let decl = "struct Nullable implements Sink[int?]\nfunc put(n:int?)\nendfunc\nendstruct";
    lower(
        decl,
        &format!("{PUT}\nfunc send[V](n:int?,v:V)\nput(Nullable(),n)\nendfunc"),
        "send(null,0)",
    )
    .unwrap();
}

#[test]
fn ambiguous_nominal_type_arguments_are_distinguishable_in_the_diagnostic() {
    use crate::{Module, ModuleId, analyze_project};
    let check = |call: &str| {
        let main = xb_syntax::parse(&format!("import .left\nimport .right\ninterface Marker[T]\nendinterface\nstruct Both implements Marker[left.Item], Marker[right.Item]\nendstruct\nfunc choose[T,S:Marker[T]](s:S)\nendfunc\nfunc main()\n{call}\nendfunc")).unwrap();
        let item = xb_syntax::parse("pub struct Item\nvalue:int\nendstruct").unwrap();
        analyze_project(
            &[
                Module {
                    selected_imports: Vec::new(),
                    program: &main,
                    imports: [("left".into(), ModuleId(1)), ("right".into(), ModuleId(2))].into(),
                },
                Module {
                    selected_imports: Vec::new(),
                    program: &item,
                    imports: Default::default(),
                },
                Module {
                    selected_imports: Vec::new(),
                    program: &item,
                    imports: Default::default(),
                },
            ],
            &[ModuleId(1), ModuleId(2), ModuleId(0)],
        )
        .map_err(|e| e.diagnostic)
    };
    let e = check("choose(Both())").unwrap_err();
    assert!(
        e.message.contains("Marker[left.Item]") && e.message.contains("Marker[right.Item]"),
        "{e:?}"
    );
    check("choose[left.Item,Both](Both())\nchoose[right.Item,Both](Both())").unwrap();
}

/// Compare a deferred expression's fixed result against the ordinary checker
/// resolving a concrete invocation. An annotation must not be required merely
/// to infer the same contract argument.
fn fixed_forward(
    expr: &str,
    result: &str,
    argument: &str,
    prefix: &str,
    declarations: &str,
    typed: bool,
) -> Result<HirProgram, Diagnostic> {
    let source = format!(
        "{prefix}\ninterface Mark[T]\nendinterface\n\
         struct Marked implements Mark[{result}]\nendstruct\n\
         func consume[T,R:Mark[T]](r:R,v:T)->int\nreturn 1\nendfunc\n\
         {declarations}\nfunc project[V](v:V)->int\n{}\nendfunc\n\
         func main()\nprint(project({argument}))\nendfunc",
        if typed {
            format!("let r:{result}={expr}\nreturn consume(Marked(),r)")
        } else {
            format!("return consume(Marked(),{expr})")
        }
    );
    analyze(&xb_syntax::parse(&source)?)
}

#[test]
fn every_fixed_operator_and_unqualified_builtin_result_can_prove_an_inferred_contract() {
    let closed = "struct Closed implements Closeable\nfunc close()\nendfunc\nfunc is_closed()->bool\nreturn true\nendfunc\nendstruct";
    for (expr, result, arg) in [
        ("v == 1", "bool", "3"),
        ("v != 1", "bool", "3"),
        ("v < 1", "bool", "3"),
        ("v <= 1", "bool", "3"),
        ("v > 1", "bool", "3"),
        ("v >= 1", "bool", "3"),
        ("v and true", "bool", "true"),
        ("v or false", "bool", "true"),
        ("not v", "bool", "true"),
        ("~v", "int", "3"),
        ("v // 1", "int", "3"),
        ("v % 1", "int", "3"),
        ("v & 1", "int", "3"),
        ("v | 1", "int", "3"),
        ("v ^ 1", "int", "3"),
        ("v << 1", "int", "3"),
        ("v >> 1", "int", "3"),
        ("v / 1", "float", "3"),
        ("f\"{v}\"", "str", "3"),
        ("format(\"{}\",v)", "str", "3"),
        ("format(\"{}:{}\",v,1)", "str", "3"),
        ("len(v)", "int", "[2]"),
        ("len(v,1)", "int", "[[2]]"),
        ("contains(v,1)", "bool", "{1,2}"),
        ("contains(v,key=1)", "bool", "{1:2}"),
        ("contains(v,value=1)", "bool", "{1,2}"),
        ("encode(v)", "bytes", "\"a\""),
        ("slice(v,0,1)", "bytes", "b\"a\""),
        ("decode(v)", "str", "b\"a\""),
        ("input(v)", "str", "\"x\""),
        ("input()", "str", "0"),
        ("read_line()", "str?", "0"),
        ("int(v)", "int", "\"3\""),
        ("float(v)", "float", "\"3\""),
        ("str(v)", "str", "3"),
        ("bool(v)", "bool", "3"),
        ("byte(v)", "byte", "3"),
        ("is_closed(v)", "bool", "Closed()"),
        ("f\"{int(v)}\"", "str", "\"3\""),
        ("f\"{len(v)}\"", "str", "[1,2]"),
        ("format(\"{}\",int(v))", "str", "\"3\""),
        ("len(encode(f\"{v}\"))", "int", "3"),
    ] {
        for typed in [false, true] {
            fixed_forward(expr, result, arg, "", closed, typed)
                .unwrap_or_else(|e| panic!("{expr}, {typed}: {e:?}"));
        }
    }
    for kind in xb_abi::ExceptionKind::ALL {
        let expr = format!("{}(v)", kind.name());
        fixed_forward(&expr, kind.name(), "\"message\"", "", "", false)
            .unwrap_or_else(|e| panic!("{expr}: {e:?}"));
    }
}

#[test]
fn a_fixed_result_does_not_waive_concrete_type_arity_or_name_checks() {
    let mimic = "struct Mimic\nfunc close()\nendfunc\nfunc is_closed()->bool\nreturn true\nendfunc\nendstruct";
    let wrong_contract = format!(
        "interface Closeable\nfunc close()\nfunc is_closed()->bool\nendinterface\n{}",
        mimic.replace("struct Mimic", "struct Mimic implements Closeable")
    );
    for (expr, result, arg, decl) in [
        ("v // 1", "int", "\"str\"", ""),
        ("v / 1", "float", "false", ""),
        ("v and true", "bool", "3", ""),
        ("v < 1", "bool", "\"x\"", ""),
        ("not v", "bool", "3", ""),
        ("len(v)", "int", "3", ""),
        ("len(v,1,2)", "int", "[2]", ""),
        ("len(target=v)", "int", "[2]", ""),
        ("contains(v,key=1)", "bool", "{2,3}", ""),
        ("slice(v,0)", "bytes", "b\"a\"", ""),
        ("decode(v)", "str", "3", ""),
        ("format(\"{}\",v,0)", "str", "3", ""),
        ("format(v,1)", "str", "\"{}\"", ""),
        ("format(\"{:d}\",v)", "str", "\"x\"", ""),
        ("ValueError(v)", "ValueError", "3", ""),
        ("is_closed(v)", "bool", "Mimic()", mimic),
        ("is_closed(v)", "bool", "Mimic()", wrong_contract.as_str()),
    ] {
        for typed in [false, true] {
            assert!(
                fixed_forward(expr, result, arg, "", decl, typed).is_err(),
                "{expr}: {typed}"
            );
        }
    }
}

#[test]
fn type_dependent_results_and_shadowed_builtins_are_not_replaced_by_fixed_evidence() {
    for (expr, result, arg) in [
        ("v", "int", "3"),
        ("+v", "int", "3"),
        ("-v", "int", "3"),
        ("v+1", "int", "3"),
        ("v-1", "int", "3"),
        ("v*1", "int", "3"),
        ("v**1", "int", "3"),
        ("v+\"x\"", "str", "\"a\""),
        ("copy(v)", "int[]", "[1,2]"),
        ("array(v,2)", "int[]", "1"),
        ("get(v,1)", "int?", "{1:2}"),
        ("keys(v)", "int[]", "{1:2}"),
        ("values(v)", "int[]", "{1:2}"),
        ("union(v,{1})", "set[int]", "{1,2}"),
        ("intersection(v,{1})", "set[int]", "{1,2}"),
    ] {
        assert!(
            fixed_forward(expr, result, arg, "", "", false).is_err(),
            "{expr}"
        );
        // A local annotation is an ordinary explicit constraint on successful
        // instantiations, not a permission to infer the result of an expression.
        fixed_forward(expr, result, arg, "", "", true).unwrap_or_else(|e| panic!("{expr}: {e:?}"));
    }
    let shadow_closed = "func is_closed(x:int)->str\nreturn str(x)\nendfunc";
    fixed_forward("is_closed(v)", "str", "3", "", shadow_closed, false).unwrap();
    assert!(fixed_forward("is_closed(v)", "bool", "3", "", shadow_closed, false).is_err());
    assert!(fixed_forward("len(1)", "int", "3", "", "", false).is_err());
    let shadow = "func len(x:int)->str\nreturn str(x)\nendfunc";
    fixed_forward("len(v)", "str", "3", "", shadow, false).unwrap();
    assert!(fixed_forward("len(v)", "int", "3", "", shadow, false).is_err());
    let ambiguous = format!("{shadow}\nfunc len(x:str)->int\nreturn 3\nendfunc");
    assert!(fixed_forward("len(v)", "str", "3", "", &ambiguous, false).is_err());
    let local = format!(
        "{PUT}\nfunc show(v:int)->str\nreturn str(v)\nendfunc\nfunc send[V](v:V)\nlet len=show\nput(Counter(0),len(v))\nendfunc"
    );
    assert!(
        lower("", &local, "")
            .unwrap_err()
            .message
            .contains("Sink[str]")
    );
    let local = local.replace("Counter(0)", "Dual(0)");
    lower("", &local, "send(3)").unwrap();
}

#[test]
fn typed_json_results_and_abi_overloads_keep_their_distinct_inference_rules() {
    use crate::{Module, ModuleId, analyze_project};
    use xb_abi::standard::Module as Std;
    let check = |expr: &str, result: &str, arg: &str| {
        let source = format!(
            "import json\nimport math\nimport regex\n\
            interface Mark[T]\nendinterface\nstruct Marked implements Mark[{result}]\nendstruct\n\
            func consume[T,R:Mark[T]](r:R,v:T)->int\nreturn 1\nendfunc\n\
            func project[V](v:V)->int\nreturn consume(Marked(),{expr})\nendfunc\n\
            func main()\nprint(project({arg}))\nendfunc"
        );
        let program = xb_syntax::parse(&source).unwrap();
        analyze_project(
            &[Module {
                selected_imports: Vec::new(),
                program: &program,
                imports: [Std::Json, Std::Math, Std::Regex]
                    .into_iter()
                    .map(|m| (m.name().into(), ModuleId::for_standard(m)))
                    .collect(),
            }],
            &[ModuleId(0)],
        )
        .map_err(|e| e.diagnostic)
    };
    for (expr, result, arg) in [
        ("json.encode(v)", "str", "3"),
        ("json.encode(value=v)", "str", "3"),
        ("json.decode[int](v)", "int", "\"3\""),
        ("regex.is_match(v,\"x\")", "bool", "\"x\""),
        ("math.sqrt(v)", "float", "4"),
    ] {
        check(expr, result, arg).unwrap_or_else(|e| panic!("{expr}: {e:?}"));
    }
    for (expr, result, arg) in [
        ("json.encode(v,1)", "str", "3"),
        ("json.encode[int](v)", "str", "3"),
        ("json.encode(v)", "str", "b\"abc\""),
        ("json.decode[int](data=v)", "int", "\"3\""),
        ("json.decode[int](v)", "int", "3"),
        ("math.abs(v)", "int", "3"),
    ] {
        assert!(check(expr, result, arg).is_err(), "{expr}");
    }
}

#[test]
fn module_and_shadowing_receiver_supply_different_contract_evidence() {
    use crate::{Module, ModuleId, analyze_project};
    let util = xb_syntax::parse("pub func make[T](value:T)->int\nreturn 1\nendfunc").unwrap();
    let check = |shadow: &str, term: &str, result: &str| {
        let source = format!(
            "import .util\ninterface Mark[T]\nendinterface\nstruct Marker implements Mark[{result}]\nendstruct\n\
            struct Maker\nfunc make(value:int)->str\nreturn str(value)\nendfunc\nendstruct\n\
            func prove[T,M:Mark[T]](m:M,v:T)\nendfunc\nfunc wrap[V](v:V)\n{shadow}\nprove(Marker(), {term})\nendfunc\n\
            func main()\nwrap(3)\nendfunc"
        );
        let program = xb_syntax::parse(&source).unwrap();
        analyze_project(
            &[
                Module {
                    selected_imports: Vec::new(),
                    program: &program,
                    imports: [("util".into(), ModuleId(1))].into(),
                },
                Module {
                    selected_imports: Vec::new(),
                    program: &util,
                    imports: Default::default(),
                },
            ],
            &[ModuleId(1), ModuleId(0)],
        )
        .map_err(|e| e.diagnostic)
    };
    for (shadow, term, right, wrong) in [
        ("", "util.make[V](value=v)", "int", "str"),
        ("let util=Maker()", "util.make(value=v)", "str", "int"),
    ] {
        check(shadow, term, right).unwrap_or_else(|e| panic!("{term}: {e:?}"));
        let error = check(shadow, term, wrong).unwrap_err();
        assert!(error.message.contains("Mark["), "{term}: {error:?}");
    }
}
