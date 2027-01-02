//! Host-side generators for library authors. Not a dependency of an XBN program.
use std::{collections::BTreeSet, env, fmt::Write, fs, path::Path};
use xb_syntax::{Item, Type};
mod copies;
mod native_refs;
mod records;
mod streams;

/// Generate the C wrappers and their metadata from one declaration file.
#[derive(Default)]
pub struct Bindings {
    module: String,
    thread_safe: BTreeSet<String>,
    references: BTreeSet<String>,
    initialize: Option<String>,
    finalize: Option<String>,
}

impl Bindings {
    pub fn new(module: &str) -> Self {
        Self {
            module: module.into(),
            ..Self::default()
        }
    }
    /// Opt in only after auditing the implementation and all dependencies.
    pub fn thread_safe(mut self, name: &str) -> Self {
        self.thread_safe.insert(name.into());
        self
    }
    /// Register a Rust-owned type, referenced by name in the API declaration.
    /// The consumer sees an opaque nominal reference, never the Rust layout.
    pub fn reference_type(mut self, name: &str) -> Self {
        self.references.insert(name.into());
        self
    }

    /// Optional private Rust `fn() -> Result<(), Error>` called at module startup.
    pub fn initialize(mut self, name: &str) -> Self {
        self.initialize = Some(name.into());
        self
    }
    /// Optional private Rust `fn() -> Result<(), Error>` called at normal shutdown.
    pub fn finalize(mut self, name: &str) -> Self {
        self.finalize = Some(name.into());
        self
    }

    /// Invoke from the publisher's build.rs. Set XBN_SDK_METADATA_DIR to copy
    /// the metadata to a known build directory for the packaging step.
    pub fn generate(&self, declarations: impl AsRef<Path>) -> Result<(), String> {
        let path = declarations.as_ref();
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rerun-if-env-changed=XBN_SDK_METADATA_DIR");
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (wrappers, api) = self.render(&text)?;
        let out =
            env::var_os("OUT_DIR").ok_or("generate must be called by a Cargo build script")?;
        let out = Path::new(&out);
        fs::write(out.join("xbn_exports.rs"), wrappers).map_err(|e| e.to_string())?;
        fs::write(out.join("api.json"), &api).map_err(|e| e.to_string())?;
        if let Some(dir) = env::var_os("XBN_SDK_METADATA_DIR") {
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            fs::write(
                Path::new(&dir).join(format!("{}.api.json", self.module)),
                api,
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn render(&self, source: &str) -> Result<(String, Vec<u8>), String> {
        let mut program = xb_syntax::parse(source)
            .map_err(|e| format!("byte {}: {}", e.span.start, e.message))?;
        // Validation of XBN module names/lengths and serialized ABI declarations
        // belongs to the same encoder/decoder used by the consumer compiler.
        let reference_names = self.references.iter().cloned().collect::<Vec<_>>();
        let references = native_refs::References::new(&reference_names)?;
        let api = xb_library_api::encode_native_with_references(
            &self.module,
            &program,
            |owner, name, _| owner.is_empty() && self.thread_safe.contains(name),
            &reference_names,
        )?;
        // The encoder validated the public, method-only declarations of
        // registered references. Keep them distinct from projected data
        // records while generating their Rust callbacks.
        for item in &mut program.items {
            if let Item::Struct {
                name,
                methods,
                implements,
                ..
            } = item
                && self.references.contains(&name.text)
            {
                *item = Item::NativeReference {
                    name: name.clone(),
                    methods: std::mem::take(methods),
                    implements: std::mem::take(implements),
                };
            }
        }
        let mut declared = BTreeSet::new();
        let mut wrappers = String::from(
            "#[cfg(panic = \"abort\")] compile_error!(\"XBN native libraries require panic=unwind\");\nmod __xbn_generated_exports {\nuse ::xb_library_sdk::boundary as abi;\n",
        );
        let records = records::Records::new(&program);
        let copies = copies::Copies::new(&program);
        let types = records.render(&program, &copies)?;
        if !types.is_empty() {
            wrappers.push_str("unsafe extern \"C\" { fn xbn_sdk_v1_new_record(fields: *const abi::Field<'_>, len: usize) -> i64; }\n");
        }
        if copies.enabled() {
            wrappers.push_str("unsafe extern \"C\" { fn xbn_sdk_v1_read_copy(word: i64, schema: *const u8, schema_len: usize, receive: unsafe extern \"C\" fn(*mut ::core::ffi::c_void, *const u8, usize) -> i32, ctx: *mut ::core::ffi::c_void) -> i32; fn xbn_sdk_v1_new_copy(schema: *const u8, schema_len: usize, data: *const u8, data_len: usize, out: *mut i64) -> i32; fn xbn_sdk_v1_view_info(word: i64, kind:u32, out:*mut abi::Info)->i32; fn xbn_sdk_v1_view_at(word:i64,kind:u32,index:usize,out:*mut abi::Slot)->i32; fn xbn_sdk_v1_view_dim(word:i64,index:usize,out:*mut usize)->i32; fn xbn_sdk_v1_view_entry(word:i64,index:usize,key:*mut abi::Slot,value:*mut abi::Slot)->i32; fn xbn_sdk_v1_view_lookup(word:i64,key:*const abi::Field<'_>,value:*mut abi::Slot)->i32; }\nconst VIEW_SERVICES:abi::ViewServices=abi::ViewServices{info:xbn_sdk_v1_view_info,at:xbn_sdk_v1_view_at,dim:xbn_sdk_v1_view_dim,entry:xbn_sdk_v1_view_entry,lookup:xbn_sdk_v1_view_lookup,snapshot:xbn_sdk_v1_read_copy};\n");
        }
        let has_methods = program
            .items
            .iter()
            .any(|i| matches!(i, Item::NativeReference { .. }));
        references.declarations(&mut wrappers, has_methods);
        let has_streams = streams::enabled(&program);
        if has_streams {
            streams::declarations(&mut wrappers);
        }
        if !types.is_empty() || copies.enabled() || !references.is_empty() || has_streams {
            wrappers.push_str("unsafe extern \"C\" { fn xbn_sdk_v1_drop_record(word: i64); }\n");
        }
        let mut exports = Vec::new();
        for (index, item) in program.items.iter().enumerate() {
            match item {
                Item::Function(f) => exports.push((index.to_string(), None, f)),
                Item::Struct { .. } => {}
                Item::NativeReference {
                    name,
                    methods,
                    implements,
                } => {
                    for (j, f) in methods.iter().enumerate() {
                        exports.push((
                            format!("{index}_{j}"),
                            Some((name, implements.as_slice())),
                            f,
                        ));
                    }
                }
                _ => {
                    return Err("Rust SDK: expected a public function or struct declaration".into());
                }
            }
        }
        for (index, owner, f) in exports {
            let name = &f.name.text;
            let callback = rust_name(name)?;
            if (owner.is_none() && !f.public)
                || !f.statements.is_empty()
                || !f.type_params.is_empty()
                || !f.constraints.is_empty()
            {
                return Err(format!(
                    "{name}: expected a public, non-generic function without a body"
                ));
            }
            if owner.is_none() && !declared.insert(name.clone()) {
                return Err(format!("{name}: Rust SDK does not support overloads"));
            }
            let mut signature = String::new();
            let mut args = Vec::new();
            let view_args = f.params.iter().any(|p| copies.view_argument(&p.ty));
            let native_args =
                owner.is_some() || f.params.iter().any(|p| references.find(&p.ty).is_some());
            if let Some((receiver, _)) = owner {
                signature.push_str(", receiver: i64");
                args.push(
                    references
                        .named(&receiver.text)
                        .expect("validated receiver")
                        .argument("receiver"),
                );
            }
            let mut names = BTreeSet::new();
            for (i, arg) in f.params.iter().enumerate() {
                if !names.insert(&arg.name.text) || arg.default.is_some() {
                    return Err(format!(
                        "{name}: duplicate or defaulted argument is not supported by Rust SDK"
                    ));
                }
                write!(signature, ", arg{i}: i64").unwrap();
                let a = format!("arg{i}");
                args.push(match &arg.ty {
                    ty if let Some(reference) = references.find(ty) => reference.argument(&a),
                    ty if copies.view_argument(ty) => {
                        let rust = copies.view_type(ty,"super::xbn_views::","super::xbn_types::","'_")?;
                        let decode = copies.view_decode(ty,"super::xbn_views::","super::xbn_types::")?;
                        let storage=copies.storage(ty)?;
                        format!("{{ let d=abi::ViewDecoder::root(ctx,{a},{storage}); let typed: {rust} =({decode})?; typed }}")
                    }
                    Type::Int => a,
                    Type::Bool => format!("abi::boolean({a})?"),
                    Type::Byte => format!("abi::byte({a})?"),
                    Type::Float => format!("f64::from_bits({a} as u64)"),
                    Type::String if view_args || native_args => format!("abi::string({a})?"),
                    Type::String => format!("unsafe {{ abi::string({a})? }}"),
                    Type::Bytes if native_args => format!("abi::bytes({a})?"),
                    Type::Bytes => format!("unsafe {{ abi::bytes({a})? }}"),
                    ty => return Err(format!("{name}: unsupported native argument type {ty}")),
                });
            }
            let record_ty;
            let copy_output;
            let alias_result = owner.is_some()
                && f.result
                    .as_ref()
                    .is_some_and(|t| references.find(t).is_some());
            let (rust, output) = match f.result.as_ref().unwrap_or(&Type::Void) {
                Type::Int => ("i64", "value"),
                Type::Byte => ("u8", "i64::from(value)"),
                Type::Bool => ("bool", "i64::from(value)"),
                Type::Float => ("f64", "value.to_bits() as i64"),
                Type::String => ("String", "unsafe { abi::return_string(value) }"),
                Type::Bytes => ("Vec<u8>", "unsafe { abi::return_bytes(value) }"),
                Type::Void => ("()", "{ let () = value; 0 }"),
                ty if let Some(reference) = references.find(ty) => {
                    record_ty = if alias_result {
                        reference.method_result_type()
                    } else {
                        reference.result_type()
                    };
                    copy_output = if alias_result {
                        reference.publish_method()
                    } else {
                        reference.publish()
                    };
                    (&*record_ty, &*copy_output)
                }
                ty if copies.result(ty) => {
                    record_ty = copies.rust_type(ty, "super::xbn_types::")?;
                    copy_output = copies.result_adapter(ty)?;
                    (&*record_ty, &*copy_output)
                }
                Type::Stream(element) => {
                    (record_ty, copy_output) =
                        streams::result(&mut wrappers, &copies, &index, element)?;
                    (&*record_ty, &*copy_output)
                }
                ty if let Some(record) = records.name(ty) => {
                    record_ty = format!("super::xbn_types::{}", records::rust_name(record));
                    (
                        &*record_ty,
                        "{ let pending = { let mut fields = ::std::vec::Vec::new(); value.__xbn_fields(&mut fields); unsafe { abi::return_record(&fields, xbn_sdk_v1_new_record, xbn_sdk_v1_drop_record)? } }; ::std::mem::drop(value); unsafe { pending.publish() } }",
                    )
                }
                ty => return Err(format!("{name}: unsupported native return type {ty}")),
            };
            let (kind, owner_name) = owner
                .map(|(n, _)| ("m", n.text.as_str()))
                .unwrap_or(("f", ""));
            let symbol =
                xb_abi::library::symbol(&self.module, kind, owner_name, name, 0, f.params.len());
            let args = args.join(", ");
            let callback = if let Some((owner, _)) = owner {
                let receiver = rust_name(&owner.text)?;
                format!("super::{receiver}::{callback}({args})")
            } else {
                format!("super::{callback}({args})")
            };
            // A returned alias must become a rooted XBN owner before the
            // call-scoped Rust reference expires, including when the callback
            // also takes borrowed value views.
            if alias_result {
                let result = format!("{{ let value: {rust} = {callback}?; Ok({output}) }}");
                let inner = if view_args {
                    format!("abi::with_views(VIEW_SERVICES, |ctx| {result})")
                } else {
                    result
                };
                writeln!(wrappers, "#[unsafe(export_name = {symbol:?})]\nunsafe extern \"C\" fn wrapper_{index}(env: i64{signature}, out: *mut i64) -> i32 {{\n    let call = || -> Result<i64, ::xb_library_sdk::Error> {{ unsafe {{ abi::with_native_refs(|native_scope| {inner}) }} }};\n    unsafe {{ abi::invoke(env, out, call) }}\n}}").unwrap();
                continue;
            }
            let invoke = if native_args {
                let inner = if view_args {
                    format!("abi::with_views(VIEW_SERVICES, |ctx| {callback})")
                } else {
                    callback
                };
                format!("unsafe {{ abi::with_native_refs(|native_scope| {inner}) }}")
            } else if view_args {
                format!("unsafe {{ abi::with_views(VIEW_SERVICES, |ctx| {callback}) }}")
            } else {
                callback
            };
            writeln!(wrappers, "#[unsafe(export_name = {symbol:?})]\nunsafe extern \"C\" fn wrapper_{index}(env: i64{signature}, out: *mut i64) -> i32 {{\n    let call = || -> Result<i64, ::xb_library_sdk::Error> {{ let value: {rust} = {invoke}?; Ok({output}) }};\n    unsafe {{ abi::invoke(env, out, call) }}\n}}").unwrap();
        }
        if let Some(unknown) = self.thread_safe.difference(&declared).next() {
            return Err(format!("thread_safe: unknown native function {unknown}"));
        }
        for (kind, hook) in [("i", &self.initialize), ("d", &self.finalize)] {
            let symbol = xb_abi::library::symbol(&self.module, kind, "", "", 0, 0);
            let call = if let Some(name) = hook {
                format!("let () = super::{}()?;", rust_name(name)?)
            } else {
                String::new()
            };
            writeln!(wrappers, "#[unsafe(export_name = {symbol:?})]\nunsafe extern \"C\" fn lifecycle_{kind}(env: i64, out: *mut i64) -> i32 {{ unsafe {{ abi::invoke(env, out, || {{ {call} Ok(0) }}) }} }}").unwrap();
        }
        let marker = signature_marker(&self.module, &api);
        writeln!(
            wrappers,
            "#[unsafe(export_name = {marker:?})] pub extern \"C\" fn signature() {{}}\n}}"
        )
        .unwrap();
        wrappers.push_str(&types);
        wrappers.push_str(&records.render_views(&program, &copies)?);
        Ok((wrappers, api))
    }
}

fn rust_name(name: &str) -> Result<String, String> {
    let mut bytes = name.bytes();
    if !bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || matches!(name, "_" | "self" | "Self" | "super" | "crate")
    {
        return Err(format!(
            "Rust SDK callback requires an ASCII Rust identifier: {name}"
        ));
    }
    Ok(format!("r#{name}"))
}

pub use xb_library_api::signature_marker;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_single_declaration_drives_both_outputs() {
        let b = Bindings::new("words").thread_safe("echo");
        let (wrappers, api) = b.render("pub func echo(s: str) -> str\nendfunc\n").unwrap();
        for symbol in xb_library_api::symbols("words", &api).unwrap() {
            assert!(wrappers.contains(&format!("export_name = \"{symbol}\"")));
        }
        let other = Bindings::new("words")
            .render("pub func echo(s: str) -> int\nendfunc\n")
            .unwrap()
            .1;
        assert_ne!(
            signature_marker("words", &api),
            signature_marker("words", &other)
        );
        assert!(wrappers.contains("let value: String"));
    }
    #[test]
    fn tcp_handles_are_not_public_sdk_types() {
        let sdk = Bindings::new("demo");
        for source in [
            "import net\npub func read(socket: net.TcpStream)\nendfunc\n",
            "import net\npub func make() -> net.TcpStream\nendfunc\n",
            "import net[TcpStream]\npub func read(socket: TcpStream?)\nendfunc\n",
            "import net\npub struct Box\nvalue: net.TcpStream[]\nendstruct\n",
        ] {
            assert!(sdk.render(source).is_err(), "{source}");
        }
        assert!(Bindings::new("demo").thread_safe("read").render(
            "import net\npub func read(socket: net.TcpStream)\nendfunc\n"
        ).is_err());
        let (_, metadata) = sdk.render("pub func read(value: int)\nendfunc\n").unwrap();
        let mut bad: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
        bad["functions"][0]["params"][0]["type"] = "net.TcpStream".into();
        // Scalar XBN and SDK metadata share the existing format. A native
        // ABI declaration makes the SDK restriction explicit.
        bad["native_value_abi"] = "read_only_v1".into();
        assert!(xb_library_api::decode("demo", &serde_json::to_vec(&bad).unwrap()).is_err());
        bad["functions"][0]["params"][0]["type"] = "net.SharedTcpStream".into();
        assert!(xb_library_api::decode("demo", &serde_json::to_vec(&bad).unwrap()).is_err());
    }

    #[test]
    fn native_references_have_nominal_metadata_and_scoped_wrappers() {
        let source = concat!(
            "pub func make(value: int) -> Counter\nendfunc\n",
            "pub func read(value: Counter, numbers: int[]) -> int\nendfunc\n",
            "pub func ticket() -> Ticket\nendfunc\n",
            "pub func take(value: Ticket)\nendfunc\n",
        );
        let b = Bindings::new("words")
            .reference_type("Ticket")
            .reference_type("Counter");
        let (generated, metadata) = b.render(source).unwrap();
        assert!(generated.contains("NativeOwned<super::r#Counter>"));
        assert!(generated.contains("NativeOwned<super::r#Ticket>"));
        assert!(generated.contains("native_scope.read_native::<super::r#Counter>"));
        assert!(generated.contains("native_scope.read_native::<super::r#Ticket>"));
        assert!(generated.contains("abi::with_native_refs(|native_scope| abi::with_views"));
        assert!(generated.contains("static NATIVE_TOKEN_0:"));
        assert!(generated.contains("static NATIVE_TOKEN_1:"));
        let info: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
        assert_eq!(info["native_ref_abi"], "opaque_v1");
        assert_eq!(info["native_value_abi"], "read_only_v1");
        assert_eq!(
            info["native_refs"],
            serde_json::json!(["Counter", "Ticket"])
        );
        let decoded = xb_library_api::decode("words", &metadata).unwrap();
        assert_eq!(
            decoded
                .items
                .iter()
                .filter(|i| matches!(i, Item::NativeReference { .. }))
                .count(),
            2
        );
        let invalid = |edit: fn(&mut serde_json::Value)| {
            let mut wrong = info.clone();
            edit(&mut wrong);
            assert!(xb_library_api::decode("words", &serde_json::to_vec(&wrong).unwrap()).is_err());
        };
        invalid(|v| {
            v.as_object_mut().unwrap().remove("native_ref_abi");
        });
        invalid(|v| {
            v.as_object_mut().unwrap().remove("native_refs");
        });
        invalid(|v| v["native_ref_abi"] = "opaque_v999".into());
        invalid(|v| v["native_refs"] = serde_json::json!(["Counter", "Counter"]));
        invalid(|v| v["native_refs"] = serde_json::json!(["Ticket", "Counter"]));
        invalid(|v| v["functions"][0]["thread_safe"] = true.into());
        invalid(|v| {
            v["functions"][1]["params"][0]["type"] = serde_json::json!({"array":["Counter",1]})
        });
        invalid(|v| v["functions"][0]["result"] = serde_json::json!({"optional":"Counter"}));
        assert!(Bindings::new("words").render(source).is_err());
        assert!(
            Bindings::new("words")
                .reference_type("Counter")
                .thread_safe("make")
                .render("pub func make() -> Counter\nendfunc")
                .is_err()
        );
        assert!(
            b.render("pub struct Counter\nx:int\nendstruct\npub func make() -> Counter\nendfunc")
                .is_err()
        );
        assert!(
            Bindings::new("words")
                .reference_type("crate")
                .render("pub func make() -> crate\nendfunc")
                .is_err()
        );
        assert!(
            Bindings::new("words")
                .reference_type("Counter")
                .render("pub struct Data\nx:Counter\nendstruct\npub func make() -> Data\nendfunc")
                .is_err()
        );
        let (_, legacy) = Bindings::new("words")
            .render("pub func one() -> int\nendfunc")
            .unwrap();
        let legacy: serde_json::Value = serde_json::from_slice(&legacy).unwrap();
        assert!(legacy.get("native_ref_abi").is_none());
        assert!(legacy.get("native_refs").is_none());
    }

    fn data_api() -> &'static str {
        "pub struct Sample\nlabel: str\npoint: Point\nendstruct\npub struct Point\nx: float\nendstruct\npub func sample() -> Sample\nendfunc"
    }

    #[test]
    fn record_returns_bind_types_fields_and_runtime_requirement_to_the_api() {
        let sdk = Bindings::new("demo");
        let (generated, metadata) = sdk.render(data_api()).unwrap();
        assert!(generated.contains("let value: super::xbn_types::r#Sample"));
        assert!(generated.contains("pub r#point: self::r#Point"));
        assert!(generated.contains("::text(&self.r#label)"));
        let mut info: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
        assert_eq!(info["native_return_abi"], "record_v1");
        let invalid = |edit: fn(&mut serde_json::Value)| {
            let mut wrong = info.clone();
            edit(&mut wrong);
            let bytes = serde_json::to_vec(&wrong).unwrap();
            assert!(xb_library_api::decode("demo", &bytes).is_err());
        };
        invalid(|v| v["native_return_abi"] = "unknown".into());
        invalid(|v| v["structs"][0]["fields"][0]["private"] = true.into());
        invalid(|v| v["structs"][0]["fields"][0]["type"] = serde_json::json!({"optional":"str"}));
        invalid(|v| v["functions"][0]["result"] = "int".into());
        info.as_object_mut().unwrap().remove("native_return_abi");
        assert_ne!(
            signature_marker("demo", &metadata),
            signature_marker("demo", &serde_json::to_vec(&info).unwrap())
        );
        // Old Rust scalar API and ordinary XBN aggregate returns stay byte-identical.
        for s in ["pub func f() -> str\nendfunc", data_api()] {
            let p = xb_syntax::parse(s).unwrap();
            let bytes = xb_library_api::encode("demo", &p).unwrap();
            assert!(
                !std::str::from_utf8(&bytes)
                    .unwrap()
                    .contains("native_return_abi")
            );
            if !s.contains("struct") {
                assert_eq!(bytes, sdk.render(s).unwrap().1);
            }
        }
    }

    #[test]
    fn read_only_mode_preserves_legacy_bytes_callbacks_and_plain_types() {
        let sdk = Bindings::new("demo");
        let byte_fn = "pub func bytes_echo(v:bytes) -> bytes\nendfunc";
        let plain_api = format!("{}\n{byte_fn}", data_api());
        let (legacy, metadata) = sdk.render(&plain_api).unwrap();
        assert!(legacy.contains("abi::bytes(arg0)"));
        assert!(!legacy.contains("BytesRef"));
        assert!(!legacy.contains("VIEW_SERVICES"));
        let metadata: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
        assert_eq!(metadata["native_return_abi"], "record_v1");
        assert!(metadata.get("native_value_abi").is_none());
        let new = format!("{plain_api}\npub func inspect(p:Point) -> int\nendfunc");
        let (generated, metadata) = sdk.render(&new).unwrap();
        assert!(generated.contains("BytesRef<'_>"));
        assert!(generated.contains("super::xbn_types::r#Point::__xbn_view"));
        assert!(!generated.contains("self::r#Point<'call>"));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&metadata).unwrap()["native_value_abi"],
            "read_only_v1"
        );
    }

    #[test]
    fn legal_xbn_names_have_distinct_rust_spellings() {
        let src = "pub struct crate\nsuper: int\nSelf: int\n__xbn_super: int\ntype: int\nendstruct\npub func read() -> crate\nendfunc";
        let (wrappers, _) = Bindings::new("demo").render(src).unwrap();
        for name in [
            "struct r#__xbn_crate",
            "pub r#__xbn_super:",
            "pub r#__xbn_Self:",
            "pub r#__xbn___xbn_super:",
            "pub r#type:",
            "super::xbn_types::r#__xbn_crate",
        ] {
            assert!(wrappers.contains(name), "{name}");
        }
    }

    #[test]
    fn compound_copy_support_is_bound_to_its_metadata() {
        let sdk = Bindings::new("demo");
        let src = "pub struct Node\nvalue:int\nchildren:Node[]\nparent:Node?\nendstruct\npub func values(node:Node?,source:dict[str,int?[]]) -> int[,]?\nendfunc";
        let (wrappers, bytes) = sdk.render(src).unwrap();
        let api: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(api["native_value_abi"], "read_only_v1");
        assert!(api.get("native_return_abi").is_none());
        assert!(wrappers.contains("Option<::std::boxed::Box<self::r#Node>>"));
        assert!(wrappers.contains("xbn_sdk_v1_read_copy"));
        assert!(wrappers.contains("xbn_sdk_v1_new_copy"));
        assert!(wrappers.contains("::xb_library_sdk::Array<::core::primitive::i64,2>"));
        for edit in [
            |a: &mut serde_json::Value| a["native_value_abi"] = "unknown".into(),
            |a: &mut serde_json::Value| {
                a["functions"][0]["result"] = serde_json::json!({"optional":"Node"})
            },
            |a: &mut serde_json::Value| a["structs"][0]["fields"][0]["private"] = true.into(),
            |a: &mut serde_json::Value| {
                a["structs"][0]["fields"][0]["type"] = serde_json::json!({"set":"int"})
            },
        ] {
            let mut bad = api.clone();
            edit(&mut bad);
            assert!(
                xb_library_api::decode("demo", &serde_json::to_vec(&bad).unwrap()).is_err(),
                "{bad}"
            );
        }
        let plain = sdk.render(data_api()).unwrap().1;
        let plain: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert!(plain.get("native_value_abi").is_none());
        let mixed = sdk.render(&format!("{}\n{src}", data_api())).unwrap().1;
        let mixed: serde_json::Value = serde_json::from_slice(&mixed).unwrap();
        assert_eq!(mixed["native_value_abi"], "read_only_v1");
        assert_eq!(mixed["native_return_abi"], "record_v1");
        assert!(
            sdk.render(&format!(
                "pub func too_many(a: int[{}]) -> int\nendfunc",
                ",".repeat(128)
            ))
            .is_err()
        );
    }

    fn doubling_records(n: usize) -> String {
        let mut declarations = "pub struct D0\nx:int\nendstruct\n".to_owned();
        for i in 1..=n {
            use std::fmt::Write;
            writeln!(
                declarations,
                "pub struct D{i}\na:D{}\nb:D{}\nendstruct",
                i - 1,
                i - 1
            )
            .unwrap();
        }
        declarations
    }

    #[test]
    fn native_fixed_size_limits_cover_arguments_results_and_recursive_paths() {
        let sdk = Bindings::new("demo");
        let d11 = doubling_records(11);
        assert!(
            sdk.render(&format!("{d11}pub func f(v:D11)\nendfunc"))
                .is_ok()
        );
        assert!(
            sdk.render(&format!("{d11}pub func f(v:D11) -> int\nendfunc"))
                .unwrap_err()
                .contains("fixed-size")
        );
        assert!(
            sdk.render(&format!("{d11}pub func f(v:D10,w:D10)\nendfunc"))
                .is_ok()
        );
        assert!(
            sdk.render(&format!("{d11}pub func f(v:D10,w:D10) -> int\nendfunc"))
                .unwrap_err()
                .contains("fixed-size")
        );
        assert!(
            sdk.render(&format!("{d11}pub func f() -> D11\nendfunc"))
                .is_ok()
        );
        let large = doubling_records(12);
        assert!(
            sdk.render(&format!("{large}pub func f() -> D12\nendfunc"))
                .unwrap_err()
                .contains("fixed-size")
        );
        let repeated = format!(
            "{}pub struct Node\npayload:D9\nchildren:Node[]\nendstruct\npub func f(v:Node)\nendfunc",
            doubling_records(9)
        );
        assert!(
            sdk.render(&repeated)
                .unwrap_err()
                .contains("fixed-size value path")
        );
        let small = "pub struct Node\nx:int\nchildren:Node[]\ntail:Node?\nendstruct\npub func f(v:Node) -> int[]\nendfunc";
        sdk.render(small).unwrap();

        // Previously published record_v1 archives remain readable and use
        // the original ABI marker even if their source could no longer be
        // published by the SDK.
        let old = xb_syntax::parse(&format!("{large}pub func f() -> D12\nendfunc")).unwrap();
        let mut metadata: serde_json::Value =
            serde_json::from_slice(&xb_library_api::encode("demo", &old).unwrap()).unwrap();
        metadata["native_return_abi"] = "record_v1".into();
        assert!(xb_library_api::decode("demo", &serde_json::to_vec(&metadata).unwrap()).is_ok());
    }

    #[test]
    fn copy_metadata_must_round_trip_through_the_bounded_consumer() {
        let sdk = Bindings::new("demo");
        // Each array in api.json nests a map and a sequence; the metadata
        // JSON limit can be reached before the runtime's value-depth limit.
        let declaration = |n| format!("pub func f(source: int{}) -> int\nendfunc", "[]".repeat(n));
        let (_, ordinary) = sdk.render(&declaration(40)).unwrap();
        assert!(xb_library_api::decode("demo", &ordinary).is_ok());
        let excessive = sdk.render(&declaration(70)).unwrap_err();
        assert!(excessive.contains("recursion limit"), "{excessive}");
    }

    #[test]
    fn reject_non_data_declarations_and_unsupported_returns() {
        let sdk = Bindings::new("demo");
        for source in [
            "struct P\nx:int\nendstruct",
            "pub struct P\nprivate x:int\nendstruct",
            "pub struct P\nx:int=1\nendstruct",
            "pub struct P[T]\nx:T\nendstruct",
            "pub struct P\nx:P\nendstruct",
            "pub struct P\nx:int[]\nendstruct\npub func f() -> P\nendfunc",
            "pub struct P\nx:int\nendstruct\npub func f() -> P[]\nendfunc",
            "pub struct P\nx:int\nendstruct\npub func f() -> P?\nendfunc",
            "pub struct P\nx:int\nendstruct\npub func f() -> dict[str,P]\nendfunc",
            "pub struct P\nx:set[int]\nendstruct",
            "pub struct P\nx:int\ninit()\nself.x=1\nendinit\nendstruct",
            "pub struct P\nx:int\nfunc get() -> int\nreturn self.x\nendfunc\nendstruct",
        ] {
            let err = sdk.render(source).expect_err(source);
            assert!(!err.is_empty());
        }
    }

    #[test]
    fn streams_use_typed_lazy_adapters() {
        let sdk = Bindings::new("demo");
        let (plain, metadata) = sdk.render("pub func scalar() -> int\nendfunc").unwrap();
        assert!(!plain.contains("xbn_sdk_v1_new_stream"));
        assert!(
            !String::from_utf8(metadata)
                .unwrap()
                .contains("native_stream_abi")
        );

        let (generated, metadata) = sdk
            .render(concat!(
                "pub func one()->stream[int]\nendfunc\n",
                "pub func maybe()->stream[int?]\nendfunc\n",
                "pub func rows()->stream[dict[str,int[]]]\nendfunc\n",
            ))
            .unwrap();
        assert!(generated.contains("NativeStream<::core::primitive::i64>"));
        assert!(generated.contains("NativeStream<::core::option::Option<::core::primitive::i64>>"));
        assert!(generated.contains("abi::poll_stream::<"));
        assert!(generated.contains("abi::copy_result"));
        assert!(generated.contains("if value.is_none() { 0 } else {"));
        assert!(generated.contains("pull_0, xbn_sdk_v1_new_stream, xbn_sdk_v1_drop_record, 0"));
        assert!(generated.contains("pull_1, xbn_sdk_v1_new_stream, xbn_sdk_v1_drop_record, 3"));
        assert!(generated.contains("pull_2, xbn_sdk_v1_new_stream, xbn_sdk_v1_drop_record, 1"));
        assert!(xb_library_api::decode("demo", &metadata).is_ok());

        let (methods, _) = sdk.reference_type("Counter").render(
            "pub struct Counter implements ContextManager[stream[int]]\nfunc enter()->stream[int]\nendfunc\nfunc exit()\nendfunc\nendstruct",
        ).unwrap();
        assert!(methods.contains("super::r#Counter::r#enter"));
        assert!(methods.contains("::xb_library_sdk::NativeStream<::core::primitive::i64>"));
    }

    #[test]
    fn reject_unsupported_rust_boundary_at_build_time() {
        for source in [
            "func hidden()\nendfunc",
            "pub func invalid(xs: set[int]) -> int\nendfunc",
            "pub func invalid(xs: stream[int]) -> int\nendfunc",
            "pub func invalid(xs: dict[float,int]) -> int\nendfunc",
            "pub func a(x: int = 4)\nendfunc",
            "pub func a()\nprint(1)\nendfunc",
            "pub func a(x: int)\nendfunc\npub func a(x: str)\nendfunc",
            "pub func a(x: int, x: int)\nendfunc",
        ] {
            assert!(Bindings::new("demo").render(source).is_err(), "{source}");
        }
        assert!(
            Bindings::new("demo")
                .thread_safe("typo")
                .render("pub func a()\nendfunc")
                .is_err()
        );
    }
}
