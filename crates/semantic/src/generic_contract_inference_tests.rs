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
