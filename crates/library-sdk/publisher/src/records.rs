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
    pub fn render_views(
        &self,
        p: &Program,
        copies: &super::copies::Copies<'_>,
    ) -> Result<String, String> {
        if !copies.enabled() {
            return Ok(String::new());
        }
        let mut out = String::new();
        for item in &p.items {
            let Item::Struct { name, fields, .. } = item else {
                continue;
            };
            if !copies.borrowed(&name.text) {
                continue;
            }
            if out.is_empty() {
                out.push_str(
                    "#[allow(non_camel_case_types, non_snake_case)] pub mod xbn_views {\n",
                );
            }
            let record = rust_name(&name.text);
            let borrowed = copies.borrowed(&name.text);
            let lifetime = if borrowed { "<'call>" } else { "" };
            let method_lifetime = if borrowed { "" } else { "<'call>" };
            writeln!(out, "pub struct {record}{lifetime} {{").unwrap();
            let mut read = String::new();
            for (i, field) in fields.iter().enumerate() {
                let n = rust_name(&field.name.text);
                writeln!(
                    out,
                    "pub {n}: {},",
                    copies.view_type(&field.ty, "self::", "super::xbn_types::", "'call")?
                )
                .unwrap();
                writeln!(
                    read,
                    "{n}: d.field({i},|d| {})?,",
                    copies.view_decode(&field.ty, "self::", "super::xbn_types::")?
                )
                .unwrap();
            }
            writeln!(out,"}}\nimpl{lifetime} ::xb_library_sdk::ViewValue for {record}{lifetime} {{ type Owned=super::xbn_types::{record}; }}").unwrap();
            writeln!(out,"impl{lifetime} {record}{lifetime} {{ pub(super) fn __xbn_view{method_lifetime}(d: ::xb_library_sdk::boundary::ViewDecoder<'call>) -> ::core::result::Result<Self,::xb_library_sdk::Error> {{ d.record({},|d| Ok(Self {{ {read} }})) }} }}",fields.len()).unwrap();
        }
        if !out.is_empty() {
            out.push_str("}\n");
        }
        Ok(out)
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
            let mut read_view = String::new();
            writeln!(
                visit,
                "out.reserve({}); out.push({prefix}::record({}));",
                fields.len() + 1,
                fields.len()
            )
            .unwrap();
            for (i, f) in fields.iter().enumerate() {
                if f.private || f.default.is_some() {
                    return Err(format!(
                        "{}.{}: Rust SDK fields must be public and have no default",
                        name.text, f.name.text
                    ));
                }
                let n = rust_name(&f.name.text);
                if copies.enabled() {
                    writeln!(read, "{n}: {}?,", copies.decode(&f.ty, "self::")?).unwrap();
                    if !copies.borrowed(&name.text) {
                        writeln!(
                            read_view,
                            "{n}: d.field({i},|d| {})?,",
                            copies.view_decode(&f.ty, "super::xbn_views::", "self::")?
                        )
                        .unwrap();
                    }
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
            if copies.enabled() && !copies.borrowed(&name.text) {
                writeln!(out,"pub(super) fn __xbn_view<'call>(d: ::xb_library_sdk::boundary::ViewDecoder<'call>) -> ::core::result::Result<Self,::xb_library_sdk::Error> {{ d.record({},|d| Ok(Self {{ {read_view} }})) }}",fields.len()).unwrap();
            }
            writeln!(out, "}}").unwrap();
            if copies.enabled() && !copies.borrowed(&name.text) {
                writeln!(
                    out,
                    "impl ::xb_library_sdk::ViewValue for {record} {{ type Owned=Self; }}"
                )
                .unwrap();
            }
        }
        if !out.is_empty() {
            out.push_str("}\n");
        }
        Ok(out)
    }
}
