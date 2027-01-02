//! Compile public native value declarations into typed Rust adapters and the
//! same versioned schema the runtime will use to check the managed values.
use std::collections::{HashMap, HashSet};
use xb_abi::library::copy::{Schema, Type as Wire};
use xb_syntax::{Item, Parameter, Program, Type};

pub(super) struct Copies<'a> {
    records: Vec<&'a [Parameter]>,
    borrowed: HashSet<&'a str>,
    indices: HashMap<&'a str, usize>,
    plain: HashSet<&'a str>,
    enabled: bool,
}

fn compound(ty: &Type) -> bool {
    matches!(ty, Type::Array(..) | Type::Dict(..) | Type::Optional(_))
}

impl<'a> Copies<'a> {
    pub fn new(program: &'a Program) -> Self {
        let mut records = Vec::new();
        let mut indices = HashMap::new();
        for item in &program.items {
            if let Item::Struct {
                public: true,
                name,
                fields,
                ..
            } = item
            {
                indices.insert(name.text.as_str(), records.len());
                records.push(fields.as_slice());
            }
        }
        // Plain records have the #293 projection. Track transitively so a
        // composite field cannot accidentally use that legacy ABI.
        fn is_plain<'a>(
            name: &'a str,
            indices: &HashMap<&str, usize>,
            records: &[&'a [Parameter]],
            active: &mut HashSet<&'a str>,
            plain: &mut HashSet<&'a str>,
        ) -> bool {
            if plain.contains(name) {
                return true;
            }
            if active.len() >= xb_abi::library::copy::MAX_DEPTH || !active.insert(name) {
                return false;
            }
            let ok = indices.get(name).is_some_and(|&i| {
                records[i].iter().all(|f| match &f.ty {
                    Type::Int
                    | Type::Float
                    | Type::Bool
                    | Type::Byte
                    | Type::String
                    | Type::Bytes => true,
                    Type::Named {
                        module: None,
                        name,
                        arguments,
                    } if arguments.is_empty() => {
                        is_plain(&name.text, indices, records, active, plain)
                    }
                    _ => false,
                })
            });
            active.remove(name);
            if ok {
                plain.insert(name);
            }
            ok
        }
        let mut plain = HashSet::new();
        for name in indices.keys() {
            is_plain(name, &indices, &records, &mut HashSet::new(), &mut plain);
        }
        let mut c = Self {
            records,
            indices,
            plain,
            borrowed: HashSet::new(),
            enabled: false,
        };
        // Records contain a lifetime only if a reachable field holds a
        // read-only managed collection. Ownership-only plain records do not.
        fn has_view(t: &Type, borrowed: &HashSet<&str>) -> bool {
            match t {
                Type::Bytes | Type::Array(..) | Type::Dict(..) => true,
                Type::Optional(e) => has_view(e, borrowed),
                Type::Named {
                    module: None,
                    name,
                    arguments,
                } if arguments.is_empty() => borrowed.contains(name.text.as_str()),
                _ => false,
            }
        }
        loop {
            let mut changed = false;
            for (&name, &i) in &c.indices {
                if c.records[i].iter().any(|f| has_view(&f.ty, &c.borrowed)) {
                    changed |= c.borrowed.insert(name);
                }
            }
            if !changed {
                break;
            }
        }
        c.enabled = c
            .records
            .iter()
            .any(|fs| fs.iter().any(|f| compound(&f.ty)))
            || program.items.iter().any(|item| {
                let needs = |f: &xb_syntax::Function| {
                    f.params.iter().any(|p| c.argument(&p.ty))
                        || f.result.as_ref().is_some_and(|t| {
                            compound(t) || matches!(t, Type::Stream(element) if compound(element))
                        })
                };
                match item {
                    Item::Function(f) => needs(f),
                    Item::NativeReference { methods, .. } => methods.iter().any(needs),
                    _ => false,
                }
            });
        c
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn plain(&self, name: &str) -> bool {
        self.plain.contains(name)
    }

    fn name<'b>(&self, ty: &'b Type) -> Option<&'b str> {
        match ty {
            Type::Named {
                module: None,
                name,
                arguments,
            } if arguments.is_empty() && self.indices.contains_key(name.text.as_str()) => {
                Some(name.text.as_str())
            }
            _ => None,
        }
    }

    pub fn argument(&self, ty: &Type) -> bool {
        compound(ty) || self.name(ty).is_some()
    }

    pub fn result(&self, ty: &Type) -> bool {
        compound(ty)
    }

    // The same owned value materialization is used for ordinary returns and
    // each yielded stream item. There are no author-defined destructors in
    // compound return types; release the Rust buffers before publication.
    pub fn result_adapter(&self, ty: &Type) -> Result<String, String> {
        fn needs_drop(ty: &Type) -> bool {
            match ty {
                Type::Array(..) | Type::Dict(..) | Type::String | Type::Bytes => true,
                Type::Optional(e) => needs_drop(e),
                _ => false,
            }
        }
        let encode = self.encode(ty, "&value")?;
        let schema = self.schema(ty)?;
        let drop_value = if needs_drop(ty) {
            "::std::mem::drop(value);"
        } else {
            ""
        };
        Ok(format!(
            "{{ let pending = unsafe {{ abi::copy_result({schema}, xbn_sdk_v1_new_copy, xbn_sdk_v1_drop_record, |e| {encode})? }}; {drop_value} unsafe {{ pending.publish() }} }}"
        ))
    }

    fn wire_type(&self, ty: &Type) -> Result<Wire, String> {
        let child = |t| self.wire_type(t).map(Box::new);
        Ok(match ty {
            Type::Int => Wire::Int,
            Type::Float => Wire::Float,
            Type::Bool => Wire::Bool,
            Type::Byte => Wire::Byte,
            Type::String => Wire::Text,
            Type::Bytes => Wire::Bytes,
            Type::Array(e, rank) => Wire::Array(child(e)?, *rank),
            Type::Dict(k, v) => Wire::Dict(child(k)?, child(v)?),
            Type::Optional(e) => Wire::Optional(child(e)?),
            t if self.name(t).is_some() => Wire::Record(self.indices[self.name(t).unwrap()]),
            t => return Err(format!("unsupported native copy type {t}")),
        })
    }

    pub fn schema(&self, ty: &Type) -> Result<String, String> {
        // A scalar/container-only signature should not pay for the module's
        // unrelated records on every call. Assign local table indexes to
        // just the reachable declarations, including recursive references.
        fn remap(t: &mut Wire, indexes: &mut HashMap<usize, usize>, pending: &mut Vec<usize>) {
            match t {
                Wire::Record(old) => {
                    *old = *indexes.entry(*old).or_insert_with(|| {
                        pending.push(*old);
                        pending.len() - 1
                    });
                }
                Wire::Array(e, _) | Wire::Optional(e) => remap(e, indexes, pending),
                Wire::Dict(k, v) => {
                    remap(k, indexes, pending);
                    remap(v, indexes, pending);
                }
                _ => {}
            }
        }
        let mut root = self.wire_type(ty)?;
        let mut indexes = HashMap::new();
        let mut pending = Vec::new();
        remap(&mut root, &mut indexes, &mut pending);
        let mut records = Vec::new();
        while records.len() < pending.len() {
            let mut fields = self.records[pending[records.len()]]
                .iter()
                .map(|f| self.wire_type(&f.ty))
                .collect::<Result<Vec<_>, _>>()?;
            for field in &mut fields {
                remap(field, &mut indexes, &mut pending);
            }
            records.push(fields);
        }
        let schema = Schema { records, root }.encode().map_err(str::to_owned)?;
        // Validation of raw schemas is shared with the runtime.
        Schema::decode(&schema).map_err(str::to_owned)?;
        Ok(format!("&{schema:?}"))
    }

    pub fn rust_type(&self, ty: &Type, owner: &str) -> Result<String, String> {
        let r = |t| self.rust_type(t, owner);
        Ok(match ty {
            Type::Int => "::core::primitive::i64".into(),
            Type::Float => "::core::primitive::f64".into(),
            Type::Bool => "::core::primitive::bool".into(),
            Type::Byte => "::core::primitive::u8".into(),
            Type::String => "::std::string::String".into(),
            Type::Bytes => "::std::vec::Vec<::core::primitive::u8>".into(),
            Type::Array(e, 1) => format!("::std::vec::Vec<{}>", r(e)?),
            Type::Array(e, rank) => format!("::xb_library_sdk::Array<{},{}>", r(e)?, rank),
            Type::Dict(k, v) => format!("::std::vec::Vec<({}, {})>", r(k)?, r(v)?),
            Type::Optional(e) => {
                let t = r(e)?;
                // A record can refer back to itself through an Optional, so
                // make that ownership explicit without an infinitely sized type.
                if self.name(e).is_some() {
                    format!("::core::option::Option<::std::boxed::Box<{t}>>")
                } else {
                    format!("::core::option::Option<{t}>")
                }
            }
            t if let Some(n) = self.name(t) => format!("{owner}{}", super::records::rust_name(n)),
            t => return Err(format!("unsupported native copy type {t}")),
        })
    }

    pub fn decode(&self, ty: &Type, owner: &str) -> Result<String, String> {
        let inner = |t| self.decode(t, owner).map(|s| format!("|d| {s}"));
        Ok(match ty {
            Type::Int => "d.int()".into(),
            Type::Float => "d.float()".into(),
            Type::Bool => "d.boolean()".into(),
            Type::Byte => "d.byte()".into(),
            Type::String => "d.text()".into(),
            Type::Bytes => "d.bytes()".into(),
            Type::Array(e, 1) => format!("d.array({})", inner(e)?),
            Type::Array(e, _) => format!("d.matrix({})", inner(e)?),
            Type::Dict(k, v) => format!("d.dict({}, {})", inner(k)?, inner(v)?),
            Type::Optional(e) if self.name(e).is_some() => format!(
                "d.optional(|d| {}.map(::std::boxed::Box::new))",
                self.decode(e, owner)?
            ),
            Type::Optional(e) => format!("d.optional({})", inner(e)?),
            t if let Some(n) = self.name(t) => {
                format!("{owner}{}::__xbn_read(d)", super::records::rust_name(n))
            }
            t => return Err(format!("unsupported native copy argument type {t}")),
        })
    }

    pub fn borrowed(&self, name: &str) -> bool {
        self.borrowed.contains(name)
    }

    pub fn view_argument(&self, t: &Type) -> bool {
        self.enabled && (self.argument(t) || matches!(t, Type::Bytes))
    }

    pub fn storage(&self, t: &Type) -> Result<u32, String> {
        Ok(self.wire_type(t)?.storage().word() as u32)
    }

    pub fn view_type(
        &self,
        t: &Type,
        owner: &str,
        owned_owner: &str,
        lifetime: &str,
    ) -> Result<String, String> {
        let ty = |e| self.view_type(e, owner, owned_owner, lifetime);
        Ok(match t {
            Type::Bytes => format!("::xb_library_sdk::BytesRef<{lifetime}>"),
            Type::Array(e, 1) => format!("::xb_library_sdk::ArrayRef<{lifetime},{}>", ty(e)?),
            Type::Array(e, n) => format!("::xb_library_sdk::MatrixRef<{lifetime},{},{n}>", ty(e)?),
            Type::Dict(k, v) => format!(
                "::xb_library_sdk::DictRef<{lifetime},{},{}>",
                ty(k)?,
                ty(v)?
            ),
            Type::Optional(e) => {
                let e_ty = ty(e)?;
                if self.name(e).is_some() {
                    format!("::core::option::Option<::std::boxed::Box<{e_ty}>>")
                } else {
                    format!("::core::option::Option<{e_ty}>")
                }
            }
            t if let Some(n) = self.name(t) => {
                let lifetime = if self.borrowed(n) {
                    format!("<{lifetime}>")
                } else {
                    String::new()
                };
                let prefix = if self.borrowed(n) { owner } else { owned_owner };
                format!("{prefix}{}{lifetime}", super::records::rust_name(n))
            }
            _ => self.rust_type(t, owner)?,
        })
    }

    pub fn view_decode(
        &self,
        t: &Type,
        view_owner: &str,
        owned_owner: &str,
    ) -> Result<String, String> {
        let inner = |e| {
            self.view_decode(e, view_owner, owned_owner)
                .map(|s| format!("|d| {s}"))
        };
        Ok(match t {
            Type::Array(e, rank) => {
                let schema = self.schema(t)?;
                let storage = self.storage(e)?;
                let m = if *rank == 1 { "array" } else { "rectangular" };
                format!(
                    "d.{m}({storage},{schema},{},|d| {})",
                    inner(e)?,
                    self.decode(t, owned_owner)?
                )
            }
            Type::Dict(k, v) => {
                let schema = self.schema(t)?;
                format!(
                    "d.dict({},{},{schema},{},{},|d| {})",
                    self.storage(k)?,
                    self.storage(v)?,
                    inner(k)?,
                    inner(v)?,
                    self.decode(t, owned_owner)?
                )
            }
            Type::Optional(e) if self.name(e).is_some() => format!(
                "d.optional(|d| {}.map(::std::boxed::Box::new))",
                self.view_decode(e, view_owner, owned_owner)?
            ),
            Type::Optional(e) => format!("d.optional({})", inner(e)?),
            t if let Some(n) = self.name(t) => {
                let owner = if self.borrowed(n) {
                    view_owner
                } else {
                    owned_owner
                };
                format!("{owner}{}::__xbn_view(d)", super::records::rust_name(n))
            }
            t => self.decode(t, owned_owner)?,
        })
    }

    pub fn encode(&self, ty: &Type, value: &str) -> Result<String, String> {
        let inner = |t| self.encode(t, "v").map(|s| format!("|e,v| {s}"));
        Ok(match ty {
            Type::Int => format!("e.int({value})"),
            Type::Float => format!("e.float({value})"),
            Type::Bool => format!("e.boolean({value})"),
            Type::Byte => format!("e.byte({value})"),
            Type::String => format!("e.text({value})"),
            Type::Bytes => format!("e.bytes({value})"),
            Type::Array(e, 1) => format!("e.array({value}, {})", inner(e)?),
            Type::Array(e, _) => format!("e.matrix({value}, {})", inner(e)?),
            Type::Dict(k, v) => format!("e.dict({value}, {}, {})", inner(k)?, inner(v)?),
            Type::Optional(e) => format!("e.optional({value}, {})", inner(e)?),
            t => {
                return Err(format!(
                    "unsupported native copy return type {t}; structures inside returns are not supported"
                ));
            }
        })
    }
}
