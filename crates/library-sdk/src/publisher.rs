//! Host-side generators for library authors. Not a dependency of an XBN program.
use std::{collections::BTreeSet, env, fmt::Write, fs, path::Path};
use xb_syntax::{Item, Type};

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
        let api =
            xb_library_api::encode_with_thread_safety(&self.module, &program, |owner, name, _| {
                owner.is_empty() && self.thread_safe.contains(name)
            })?;
        let mut declared = BTreeSet::new();
        let mut wrappers = String::from(
            "#[cfg(panic = \"abort\")] compile_error!(\"XBN native libraries require panic=unwind\");\nmod __xbn_generated_exports {\nuse ::xb_library_sdk::boundary as abi;\n",
        );
        for (index, item) in program.items.iter().enumerate() {
            let Item::Function(f) = item else {
                return Err("Rust SDK: expected a public function declaration".into());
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
            let (rust, output) = match f.result.as_ref().unwrap_or(&Type::Void) {
                Type::Int => ("i64", "value"),
                Type::Byte => ("u8", "i64::from(value)"),
                Type::Bool => ("bool", "i64::from(value)"),
                Type::Float => ("f64", "value.to_bits() as i64"),
                Type::String => ("String", "abi::return_string(value)"),
                Type::Bytes => ("Vec<u8>", "abi::return_bytes(value)"),
                Type::Void => ("()", "{ let () = value; 0 }"),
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

/// Detect accidentally switching API files or target archives with equal C
/// arities but different value types. This is not a publisher signature.
pub fn signature_marker(module: &str, api: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, api);
    let mut name = format!("xbn_sdk_signature_{module}_");
    for b in digest.as_ref() {
        write!(name, "{b:02x}").unwrap();
    }
    name
}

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
