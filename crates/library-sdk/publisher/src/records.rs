//! Derive Rust-owned data and the borrowed ABI projection from the same fields.
use std::{collections::HashSet, fmt::Write};
use xb_syntax::{Item, Program, Type};

const ESCAPE: &str = "__xbn_";
/// XBN names are ASCII identifiers. Rust's non-raw names need a reversible
/// spelling; escape the escape prefix too, so two distinct fields never alias.
pub(super) fn rust_name(name: &str) -> String {
    if matches!(name, "_" | "crate" | "self" | "Self" | "super") || name.starts_with(ESCAPE) {
        format!("r#{ESCAPE}{name}")
    } else {
        format!("r#{name}")
    }
}

pub(super) struct Records<'a>(HashSet<&'a str>);
impl<'a> Records<'a> {
    pub fn new(p: &'a Program) -> Self {
        Self(
            p.items
                .iter()
                .filter_map(|i| match i {
                    Item::Struct {
                        public: true, name, ..
                    } => Some(name.text.as_str()),
                    _ => None,
                })
                .collect(),
        )
    }
    pub fn name<'b>(&self, t: &'b Type) -> Option<&'b str> {
        if let Type::Named {
            module: None,
            name,
            arguments,
        } = t
            && arguments.is_empty()
            && self.0.contains(name.text.as_str())
        {
            Some(&name.text)
        } else {
            None
        }
    }
    pub fn render(
        &self,
        p: &Program,
        copies: &super::copies::Copies<'_>,
    ) -> Result<String, String> {
        let mut out = String::new();
        let prefix = "::xb_library_sdk::boundary::Field";
        for item in &p.items {
            let Item::Struct {
                name,
                public,
                fields,
                type_params,
                constraints,
                implements,
                methods,
                constructor,
            } = item
            else {
                continue;
            };
            if !public
                || !type_params.is_empty()
                || !constraints.is_empty()
                || !implements.is_empty()
                || !methods.is_empty()
                || constructor.is_some()
            {
                return Err(format!(
                    "{}: Rust SDK requires a public data struct without generics, implements, methods or a constructor",
                    name.text
                ));
            }
            let record = rust_name(&name.text);
            if out.is_empty() {
                out.push_str(
                    "#[allow(non_camel_case_types, non_snake_case)] pub mod xbn_types {\n",
                );
            }
            writeln!(out, "pub struct {record} {{").unwrap();
            let mut visit = String::new();
            let mut read = String::new();
            writeln!(
                visit,
                "out.reserve({}); out.push({prefix}::record({}));",
                fields.len() + 1,
                fields.len()
            )
            .unwrap();
            for f in fields {
                if f.private || f.default.is_some() {
                    return Err(format!(
                        "{}.{}: Rust SDK fields must be public and have no default",
                        name.text, f.name.text
                    ));
                }
                let n = rust_name(&f.name.text);
                if copies.enabled() {
                    writeln!(read, "{n}: {}?,", copies.decode(&f.ty, "self::")?).unwrap();
                }
                if !copies.plain(&name.text) {
                    writeln!(out, "pub {n}: {},", copies.rust_type(&f.ty, "self::")?).unwrap();
                    continue;
                }
                if let Some(child) = self.name(&f.ty) {
                    writeln!(out, "pub {n}: self::{},", rust_name(child)).unwrap();
                    writeln!(visit, "self.{n}.__xbn_fields(out);").unwrap();
                    continue;
                }
                let (ty, op, borrow) = match &f.ty {
                    Type::Int => ("::core::primitive::i64", "int", ""),
                    Type::Float => ("::core::primitive::f64", "float", ""),
                    Type::Bool => ("::core::primitive::bool", "boolean", ""),
                    Type::Byte => ("::core::primitive::u8", "byte", ""),
                    Type::String => ("::std::string::String", "text", "&"),
                    Type::Bytes => ("::std::vec::Vec<::core::primitive::u8>", "bytes", "&"),
                    t => {
                        return Err(format!(
                            "{}.{}: unsupported native field type {t}",
                            name.text, f.name.text
                        ));
                    }
                };
                writeln!(out, "pub {n}: {ty},").unwrap();
                writeln!(visit, "out.push({prefix}::{op}({borrow}self.{n}));").unwrap();
            }
            writeln!(out, "}}\nimpl {record} {{").unwrap();
            if copies.plain(&name.text) {
                writeln!(out, "pub(super) fn __xbn_fields<'a>(&'a self, out: &mut ::std::vec::Vec<{prefix}<'a>>) {{\n{visit} }}").unwrap();
            }
            if copies.enabled() {
                writeln!(out, "pub(super) fn __xbn_read(d: &mut ::xb_library_sdk::boundary::Decoder<'_>) -> ::core::result::Result<Self, ::xb_library_sdk::Error> {{ d.record(|d| Ok(Self {{ {read} }})) }}").unwrap();
            }
            writeln!(out, "}}").unwrap();
        }
        if !out.is_empty() {
            out.push_str("}\n");
        }
        Ok(out)
    }
}
