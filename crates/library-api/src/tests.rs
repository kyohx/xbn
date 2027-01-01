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
#[test]
fn registered_native_methods_keep_reference_identity_and_exact_symbols() {
    let source = r#"pub struct Point
    x: int
endstruct
pub struct Counter implements Closeable, ContextManager[Counter]
    func close()
    endfunc
    func is_closed() -> bool
    endfunc
    func enter() -> Counter
    endfunc
    func exit()
    endfunc
    func add(delta: int) -> Counter
    endfunc
    func point(values: int[]) -> Point
    endfunc
endstruct
pub func open() -> Counter
endfunc"#;
    let refs = vec!["Counter".to_owned()];
    let p = xb_syntax::parse(source).unwrap();
    let bytes = encode_native_with_references("words", &p, |_, _, _| false, &refs).unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(metadata["native_ref_abi"], "opaque_v1");
    assert_eq!(metadata["native_method_abi"], "methods_v1");
    assert_eq!(metadata["native_return_abi"], "record_v1");
    assert_eq!(metadata["native_value_abi"], "read_only_v1");
    let (program, symbols) = decode_with_symbols("words", &bytes).unwrap();
    let native = program
        .items
        .iter()
        .find_map(|item| {
            if let xb_syntax::Item::NativeReference {
                name,
                methods,
                implements,
            } = item
            {
                Some((name, methods, implements))
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(native.0.text, "Counter");
    assert_eq!(native.1.len(), 6);
    assert_eq!(native.2.len(), 2);
    assert!(symbols.contains(&xb_abi::library::symbol(
        "words", "m", "Counter", "point", 0, 1
    )));
    assert!(
        !symbols
            .iter()
            .any(|s| s == &xb_abi::library::symbol("words", "c", "Counter", "", 0, 0))
    );

    let bad = |alter: fn(&mut serde_json::Value)| {
        let mut m = metadata.clone();
        alter(&mut m);
        assert!(
            decode("words", &serde_json::to_vec(&m).unwrap()).is_err(),
            "{m}"
        );
    };
    bad(|m| {
        m.as_object_mut().unwrap().remove("native_method_abi");
    });
    bad(|m| m["native_method_abi"] = "methods_v999".into());
    bad(|m| m["native_methods"] = serde_json::json!([]));
    bad(|m| m["native_methods"][0]["name"] = "Other".into());
    bad(|m| m["native_methods"][0]["methods"][0]["thread_safe"] = true.into());
    bad(|m| m["native_methods"][0]["methods"][0]["symbols"] = serde_json::json!([]));
    bad(|m| m["native_methods"][0]["methods"][1]["result"] = "int".into());
    bad(|m| m["native_methods"][0]["implements"][0]["name"] = "Other".into());
    bad(|m| m["native_methods"][0]["methods"][4]["params"][0]["has_default"] = true.into());

    let legacy = xb_syntax::parse("pub func open() -> Counter\nendfunc").unwrap();
    let old = encode_native_with_references("words", &legacy, |_, _, _| false, &refs).unwrap();
    let old: serde_json::Value = serde_json::from_slice(&old).unwrap();
    assert!(old.get("native_method_abi").is_none() && old.get("native_methods").is_none());
}

#[test]
fn rejects_invalid_native_method_declarations_before_publishing() {
    let refs = vec!["Counter".to_owned()];
    for source in [
        "pub struct Counter\n    x: int\n    func get()->int\n    endfunc\nendstruct",
        "pub struct Counter implements Closeable\n    func close()\n    endfunc\nendstruct",
        "pub struct Counter implements ContextManager[int]\n    func enter()->Counter\n    endfunc\n    func exit()\n    endfunc\nendstruct",
        "pub struct Counter\n    func add(v:int=1)\n    endfunc\nendstruct",
        "pub struct Counter\n    func add(v:Counter[])\n    endfunc\nendstruct",
        "pub struct Counter\n    func add(v:int)\n    endfunc\n    func add(v:str)\n    endfunc\nendstruct",
        "pub struct Counter\n    private func get()->int\n    endfunc\nendstruct",
        "pub struct Counter\n    func get()->int\n        return 1\n    endfunc\nendstruct",
        "pub struct Counter\n    property func get()->int\n    endfunc\nendstruct",
        "pub struct Counter implements Other\n    func get()->int\n    endfunc\nendstruct",
    ] {
        let parsed = xb_syntax::parse(source).unwrap();
        assert!(
            encode_native_with_references("words", &parsed, |_, _, _| false, &refs).is_err(),
            "{source}"
        );
    }
    let args = (0..2048)
        .map(|i| format!("p{i}:int"))
        .collect::<Vec<_>>()
        .join(",");
    let huge = xb_syntax::parse(&format!(
        "pub struct Counter\nfunc large({args})\nendfunc\nendstruct"
    ))
    .unwrap();
    assert!(
        encode_native_with_references("words", &huge, |_, _, _| false, &refs)
            .unwrap_err()
            .contains("fixed-size")
    );
}

#[test]
fn native_stream_marker_and_elements_are_validated() {
    let parsed = xb_syntax::parse(
        "pub func numbers() -> stream[int?]\nendfunc\npub func rows() -> stream[dict[str,int?[]]]\nendfunc",
    ).unwrap();
    let bytes = encode_native("words", &parsed, |_, _, _| false).unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(metadata["native_stream_abi"], "pull_v1");
    assert_eq!(metadata["native_value_abi"], "read_only_v1");
    let (declarations, symbols) = decode_with_symbols("words", &bytes).unwrap();
    assert_eq!(declarations.items.len(), 2);
    assert!(
        matches!(&declarations.items[0], xb_syntax::Item::Function(f)
        if matches!(f.result, Some(xb_syntax::Type::Stream(_))))
    );
    assert!(symbols.contains(&xb_abi::library::symbol("words", "f", "", "rows", 0, 0)));

    let bad = |alter: fn(&mut serde_json::Value)| {
        let mut data = metadata.clone();
        alter(&mut data);
        assert!(
            decode("words", &serde_json::to_vec(&data).unwrap()).is_err(),
            "{data}"
        );
    };
    bad(|m| {
        m.as_object_mut().unwrap().remove("native_stream_abi");
    });
    bad(|m| {
        m.as_object_mut().unwrap().remove("native_value_abi");
    });
    bad(|m| m["native_stream_abi"] = "pull_v999".into());
    bad(|m| m["functions"][0]["thread_safe"] = true.into());
    bad(|m| m["functions"][0]["result"] = serde_json::json!({"stream":{"set":"int"}}));
    bad(|m| m["functions"][0]["result"] = serde_json::json!({"stream":{"stream":"int"}}));
    bad(|m| {
        m["functions"][0]["result"] = "int".into();
        m["functions"][1]["result"] = "int".into();
    });

    // A scalar-only native stream needs no value-copy ABI. Omitting its
    // marker is a valid ordinary XBN declaration but never matches the
    // original archive's signature.
    let simple = xb_syntax::parse("pub func values() -> stream[int]\nendfunc").unwrap();
    let native = encode_native("words", &simple, |_, _, _| false).unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&native).unwrap();
    assert_eq!(value["native_stream_abi"], "pull_v1");
    assert!(value.get("native_value_abi").is_none());
    value.as_object_mut().unwrap().remove("native_stream_abi");
    let altered = serde_json::to_vec(&value).unwrap();
    assert!(decode("words", &altered).is_ok());
    let markers = std::collections::BTreeSet::from([signature_marker("words", &native)]);
    assert!(verify_signature("words", &altered, &markers).is_err());
    let ordinary = encode("words", &simple).unwrap();
    assert_eq!(
        altered,
        serde_json::to_vec(&serde_json::from_slice::<serde_json::Value>(&ordinary).unwrap())
            .unwrap()
    );
}

#[test]
fn native_streams_are_direct_owned_returns_only() {
    let types = [
        "pub func consume(source:stream[int]) -> int\nendfunc",
        "pub func consume(source:stream[int][])\nendfunc",
        "pub func make() -> stream[int]?\nendfunc",
        "pub func make() -> stream[stream[int]]\nendfunc",
        "pub func make() -> stream[set[int]]\nendfunc",
        "pub func make() -> stream[dict[float,int]]\nendfunc",
        "pub struct P\n    x:int\nendstruct\npub func make()->stream[P]\nendfunc",
        "pub struct P\n    source:stream[int]\nendstruct",
    ];
    for source in types {
        let parsed = xb_syntax::parse(source).unwrap();
        assert!(
            encode_native("words", &parsed, |_, _, _| false).is_err(),
            "{source}"
        );
    }
    let opaque = xb_syntax::parse("pub func make()->stream[Counter]\nendfunc").unwrap();
    assert!(
        encode_native_with_references("words", &opaque, |_, _, _| false, &["Counter".into()])
            .is_err()
    );
    let direct = xb_syntax::parse("pub func seq()->stream[int]\nendfunc").unwrap();
    assert!(encode_native("words", &direct, |_, _, _| true).is_err());
}

#[test]
fn shared_structure_reference_cannot_cross_public_package_api() {
    for declaration in [
        "pub func get() -> &Cell\nendfunc\n",
        "pub func put(value: &Cell[])\nendfunc\n",
        "pub alias Handle = &Cell\n",
        "pub struct Wrapper\n private item: &Cell?\nendstruct\n",
    ] {
        let source = format!("pub struct Cell\n value:int\nendstruct\n{declaration}");
        let program = xb_syntax::parse(&source).unwrap();
        assert!(crate::encode("sample", &program).unwrap_err().contains("shared structure references"), "{declaration}");
    }
}

#[test]
fn selected_standard_type_names_keep_the_same_wire_api() {
    let qualified = parse("import datetime\npub alias Dates = datetime.Date[]\npub func when() -> datetime.DateTime?\nendfunc").unwrap();
    let selected = parse("import datetime[Date, DateTime]\npub alias Dates = Date[]\npub func when() -> DateTime?\nendfunc").unwrap();
    assert_eq!(
        encode("sample", &qualified).unwrap(),
        encode("sample", &selected).unwrap()
    );
}
