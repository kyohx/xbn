use super::*;
use serde_json::{Value, json};
use xb_abi::library::symbol;
use xb_syntax::{Item, parse};

fn metadata(source: &str) -> Value {
    let json = encode("sample", &parse(source).unwrap()).unwrap();
    serde_json::from_slice(&json).unwrap()
}
fn bad(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap();
    let err = decode("sample", &bytes).unwrap_err();
    assert!(symbols("sample", &bytes).is_err());
    err
}
#[test]
fn producer_consumer_roundtrip_preserves_layout_defaults_methods_and_public_overload_order() {
    let source = r#"import datetime
func hiddenFunction()
endfunc
pub enum Step
    First = 3
    Next = First + 7
endenum
pub alias Values = int[]
pub interface Readable
    func read() -> int
endinterface
pub struct Meter implements Readable
    value: int
    private offset: int = 42
    init(value: int, initial: int = 101)
        self.value = value
        self.offset = initial
    endinit
    func read() -> int
        return self.value + self.offset
    endfunc
    property func reading() -> int
        return self.value
    endfunc
    private func hiddenMethod()
    endfunc
    func add(n: int = 101)
    endfunc
endstruct
pub func lookup(value: Meter, data: Values, fallback: int = 101) -> int?
    return value.read()
endfunc
func lookup(n: bool) -> str
    return "hidden implementation"
endfunc
pub func lookup(value: str) -> str
    return value
endfunc
pub func date() -> datetime.DateTime
endfunc
"#;
    let bytes = encode_with_thread_safety("sample", &parse(source).unwrap(), |owner, f, o| {
        owner.is_empty() && f == "lookup" && o == 1
    })
    .unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    for hidden in [
        "hiddenFunction",
        "hiddenMethod",
        "hidden implementation",
        "101",
        "self.offset",
    ] {
        assert!(!text.contains(hidden), "leaked {hidden}");
    }
    let expected = symbols("sample", &bytes).unwrap();
    for (kind, owner, name, ord, arity) in [
        ("i", "", "", 0, 0),
        ("d", "", "", 0, 0),
        ("f", "", "lookup", 0, 2),
        ("f", "", "lookup", 0, 3),
        ("f", "", "lookup", 1, 1),
        ("m", "Meter", "add", 0, 0),
        ("m", "Meter", "add", 0, 1),
        ("m", "Meter", "reading", 0, 0),
        ("c", "Meter", "", 0, 1),
        ("c", "Meter", "", 0, 2),
    ] {
        assert!(expected.contains(&symbol("sample", kind, owner, name, ord, arity)));
    }
    let dto: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(dto["functions"][1]["thread_safe"], true);
    let prog = decode("sample", &bytes).unwrap();
    let rec = prog
        .items
        .iter()
        .find_map(|item| match item {
            Item::Struct {
                fields,
                methods,
                constructor: Some(c),
                implements,
                ..
            } => Some((fields, methods, c, implements)),
            _ => None,
        })
        .unwrap();
    assert!(rec.0[1].private && rec.0[1].default.is_some());
    assert_eq!(rec.0[1].name.text, "offset");
    assert!(rec.1.iter().any(|f| f.name.text == "reading" && f.property));
    assert!(rec.1.iter().all(|f| f.statements.is_empty()));
    assert!(rec.2.body.statements.is_empty());
    assert_ne!(rec.0[0].name.span, rec.2.body.params[0].name.span);
    assert_eq!(rec.3[0].name.text, "Readable");
    assert!(
        prog.items
            .iter()
            .any(|i| matches!(i,Item::Import(m) if m.name.text=="datetime"))
    );
    assert_eq!(
        dto["enums"][0]["members"],
        json!([["First", 3], ["Next", 10]])
    );
    // Regenerating from reconstructed declarations preserves identity, layout
    // and the complete native symbol set (eligibility is supplied separately).
    assert_eq!(
        bytes,
        encode_with_thread_safety("sample", &prog, |o, n, i| o.is_empty()
            && n == "lookup"
            && i == 1)
        .unwrap()
    );
}
#[test]
fn exported_conformance_keeps_nominal_identity() {
    let contracts = "interface Closeable\n    func close()\n    func is_closed() -> bool\nendinterface\ninterface ContextManager[T]\n    func enter() -> T\n    func exit()\nendinterface\n";
    let record =
        "pub struct Marker implements Closeable, ContextManager[int]\n    flag: bool\nendstruct\n";
    let builtin = metadata(record);
    assert_eq!(
        builtin["structs"][0]["implements"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let private = metadata(&format!("{contracts}{record}"));
    assert_eq!(private["structs"][0]["implements"], json!([]));
    let public = metadata(
        "pub interface Closeable\n    func read() -> int\nendinterface\npub struct Marker implements Closeable\n    n: int\nendstruct\n",
    );
    assert_eq!(public["interfaces"][0]["name"], "Closeable");
    assert_eq!(public["structs"][0]["implements"][0]["name"], "Closeable");
}
#[test]
fn direct_constructor_only_exports_callable_arities() {
    let v = metadata(
        "pub struct Plain\nx: int\nendstruct\npub struct Locked\nprivate y: int\nendstruct\npub struct Open\nx: int\nprivate y: int = 2\nz: int = 3\nendstruct\n",
    );
    assert_eq!(v["structs"][0]["constructor_symbols"], json!([]));
    assert_eq!(v["structs"][1]["constructor_symbols"], json!([]));
    assert_eq!(
        v["structs"][2]["constructor_symbols"],
        json!([
            symbol("sample", "c", "Open", "", 0, 1),
            symbol("sample", "c", "Open", "", 0, 2)
        ])
    );
}
#[test]
fn reconstructs_nested_composite_types_without_reparsing_expressions() {
    let source = "pub func f(a: (func(int) -> int)?, b: func(int) -> int?, c: dict[str, int[,]], d: set[int], e: stream[byte])\nendfunc\n";
    let p = parse(source).unwrap();
    let bytes = encode("sample", &p).unwrap();
    let decoded = decode("sample", &bytes).unwrap();
    let (Item::Function(a), Item::Function(b)) = (&p.items[0], &decoded.items[0]) else {
        panic!()
    };
    assert_eq!(
        a.params.iter().map(|p| &p.ty).collect::<Vec<_>>(),
        b.params.iter().map(|p| &p.ty).collect::<Vec<_>>()
    );
    assert_ne!(b.params[0].ty, b.params[1].ty);
}
#[test]
fn public_generics_private_types_and_unknown_qualified_types_cannot_escape() {
    for s in [
        "pub func f[T](x: T)\nendfunc\n",
        "pub struct Box[T]\nx: T\nendstruct\n",
        "struct Hidden\nx: int\nendstruct\npub func f(x: Hidden)\nendfunc\n",
        "pub func f(x: local.Missing)\nendfunc\n",
        "import .files\npub func f(x: files.File)\nendfunc\n",
        "pub func f(x: Foo[int])\nendfunc\n",
        "pub interface Readable\nfunc read(incr: int = 1) -> int\nendinterface\n",
        "pub struct Closed implements Hidden\na: int\nendstruct\n",
    ] {
        assert!(encode("sample", &parse(s).unwrap()).is_err(), "{s}");
    }
    // Private source-only generics are never inspected at the API boundary.
    assert!(encode("sample", &parse("func inner[T](x: T)\nendfunc\n").unwrap()).is_ok());
}
#[test]
fn malformed_schema_symbols_and_declaration_collisions_rejected() {
    let v = metadata("pub func ping(x: int = 1) -> int\nreturn x\nendfunc\n");
    for (pointer, replacement) in [
        ("/module", json!("other")),
        ("/init", json!("-lfoo")),
        ("/cleanup", v["init"].clone()),
        ("/functions/0/name", json!("func")),
        ("/functions/0/symbols", json!([])),
        (
            "/functions/0/symbols/1",
            v["functions"][0]["symbols"][0].clone(),
        ),
        (
            "/functions/0/params/0/type",
            json!({"dict":["float","int"]}),
        ),
        ("/functions/0/params/0/type", json!({"array":["int",0]})),
        (
            "/functions/0/params/0/type",
            json!({"optional":{"optional":"int"}}),
        ),
        ("/functions/0/params/0/type", json!("files.NoSuchType")),
        (
            "/functions/0/params/0/type",
            json!({"array":["int",1],"other":true}),
        ),
        ("/functions/0/params/0/private", json!(true)),
        ("/functions/0/property", json!(true)),
        ("/functions/0/params/0/type", json!("Unknown")),
    ] {
        let mut copy = v.clone();
        *copy.pointer_mut(pointer).unwrap() = replacement;
        bad(&copy);
    }
    let mut copy = v.clone();
    copy["functions"][0]["body"] = json!("unexpected");
    bad(&copy);
    let mut copy = v.clone();
    copy["functions"]
        .as_array_mut()
        .unwrap()
        .push(v["functions"][0].clone());
    bad(&copy);
    let mut copy = v.clone();
    copy["aliases"] = json!([{"name":"ping","type":"int"}]);
    bad(&copy);
    let text = v
        .to_string()
        .replace("\"module\":", "\"module\":\"sample\",\"module\":");
    assert!(decode("sample", text.as_bytes()).is_err());
}
#[test]
fn legacy_scalar_metadata_defaults_and_limits() {
    let v = metadata("pub func run(x: int) -> bool\nendfunc\n");
    let mut compact = json!({"module":"sample","init":v["init"],"cleanup":v["cleanup"],"functions":[{"name":"run","params":[{"name":"x","type":"int"}],"result":"bool","symbols":v["functions"][0]["symbols"]}]});
    assert!(decode("sample", compact.to_string().as_bytes()).is_ok());
    compact["aliases"] = json!([{"name":"A","type":"B"},{"name":"B","type":"A"}]);
    assert!(bad(&compact).contains("type expansion"));
    let mut copy = v.clone();
    copy["structs"] = json!([{"name":"SelfRecord","fields":[{"name":"child","type":"SelfRecord"}],"constructor_symbols":[]}]);
    assert!(bad(&copy).contains("recursive"));
    assert!(decode("sample", &vec![b' '; MAX_BYTES + 1]).is_err());
}
