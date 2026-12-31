//! Host-side generators for library authors. Not a dependency of an XBN program.
use std::{collections::BTreeSet, env, fmt::Write, fs, path::Path};
use xb_syntax::{Item, Type};
mod records;

/// Generate the C wrappers and their metadata from one declaration file.
#[derive(Default)]
pub struct Bindings {
    module: String,
    thread_safe: BTreeSet<String>,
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
        let program = xb_syntax::parse(source)
            .map_err(|e| format!("byte {}: {}", e.span.start, e.message))?;
        // Validation of XBN module names/lengths and serialized ABI declarations
        // belongs to the same encoder/decoder used by the consumer compiler.
        let api = xb_library_api::encode_native(&self.module, &program, |owner, name, _| {
            owner.is_empty() && self.thread_safe.contains(name)
        })?;
        let mut declared = BTreeSet::new();
        let mut wrappers = String::from(
            "#[cfg(panic = \"abort\")] compile_error!(\"XBN native libraries require panic=unwind\");\nmod __xbn_generated_exports {\nuse ::xb_library_sdk::boundary as abi;\n",
        );
        let records = records::Records::new(&program);
        let types = records.render(&program)?;
        if !types.is_empty() {
            wrappers.push_str("unsafe extern \"C\" { fn xbn_sdk_v1_new_record(fields: *const abi::Field<'_>, len: usize) -> i64; fn xbn_sdk_v1_drop_record(word: i64); }\n");
        }
        for (index, item) in program.items.iter().enumerate() {
            if matches!(item, Item::Struct { .. }) {
                continue;
            }
            let Item::Function(f) = item else {
                return Err(
                    "Rust SDK: expected a public function or data struct declaration".into(),
                );
            };
            let name = &f.name.text;
            let callback = rust_name(name)?;
            if !f.public
                || !f.statements.is_empty()
                || !f.type_params.is_empty()
                || !f.constraints.is_empty()
            {
                return Err(format!(
                    "{name}: expected a public, non-generic function without a body"
                ));
            }
            if !declared.insert(name.clone()) {
                return Err(format!("{name}: Rust SDK does not support overloads"));
            }
            let mut signature = String::new();
            let mut args = Vec::new();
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
                    Type::Int => a,
                    Type::Bool => format!("abi::boolean({a})?"),
                    Type::Byte => format!("abi::byte({a})?"),
                    Type::Float => format!("f64::from_bits({a} as u64)"),
                    Type::String => format!("unsafe {{ abi::string({a})? }}"),
                    Type::Bytes => format!("unsafe {{ abi::bytes({a})? }}"),
                    ty => return Err(format!("{name}: unsupported native argument type {ty}")),
                });
            }
            let record_ty;
            let (rust, output) = match f.result.as_ref().unwrap_or(&Type::Void) {
                Type::Int => ("i64", "value"),
                Type::Byte => ("u8", "i64::from(value)"),
                Type::Bool => ("bool", "i64::from(value)"),
                Type::Float => ("f64", "value.to_bits() as i64"),
                Type::String => ("String", "abi::return_string(value)"),
                Type::Bytes => ("Vec<u8>", "abi::return_bytes(value)"),
                Type::Void => ("()", "{ let () = value; 0 }"),
                ty if let Some(record) = records.name(ty) => {
                    record_ty = format!("super::xbn_types::{}", records::rust_name(record));
                    (
                        &*record_ty,
                        "{ let pending = { let mut fields = ::std::vec::Vec::new(); value.__xbn_fields(&mut fields); unsafe { abi::return_record(&fields, xbn_sdk_v1_new_record, xbn_sdk_v1_drop_record)? } }; ::std::mem::drop(value); pending.publish() }",
                    )
                }
                ty => return Err(format!("{name}: unsupported native return type {ty}")),
            };
            let symbol = xb_abi::library::symbol(&self.module, "f", "", name, 0, f.params.len());
            let args = args.join(", ");
            writeln!(wrappers, "#[unsafe(export_name = {symbol:?})]\nunsafe extern \"C\" fn wrapper_{index}(env: i64{signature}, out: *mut i64) -> i32 {{\n    let call = || -> Result<i64, ::xb_library_sdk::Error> {{ let value: {rust} = super::{callback}({args})?; Ok({output}) }};\n    unsafe {{ abi::invoke(env, out, call) }}\n}}").unwrap();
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
    fn reject_non_data_declarations_and_struct_arguments() {
        let sdk = Bindings::new("demo");
        for source in [
            "struct P\nx:int\nendstruct",
            "pub struct P\nprivate x:int\nendstruct",
            "pub struct P\nx:int=1\nendstruct",
            "pub struct P[T]\nx:T\nendstruct",
            "pub struct P\nx:int[]\nendstruct",
            "pub struct P\nx:int?\nendstruct",
            "pub struct P\nx:P\nendstruct",
            "pub struct P\nx:int\ninit()\nself.x=1\nendinit\nendstruct",
            "pub struct P\nx:int\nfunc get() -> int\nreturn self.x\nendfunc\nendstruct",
            "pub struct P\nx:int\nendstruct\npub func f(p:P) -> P\nendfunc",
            "pub struct P\nx:int\nendstruct\npub func f(p:P) -> int\nendfunc",
        ] {
            let err = sdk.render(source).expect_err(source);
            assert!(!err.is_empty());
        }
    }

    #[test]
    fn reject_unsupported_rust_boundary_at_build_time() {
        for source in [
            "func hidden()\nendfunc",
            "pub func read(xs: int[]) -> int\nendfunc",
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
