//! Shared api.json format. The writer and importer validate the same contract.
//! An import reconstructs declarations; actual bodies, initializer expressions
//! and omitted-arity calls execute **only** in the linked native archive.
mod decode;
mod encode;
mod fingerprint;
mod native_limits;
pub use fingerprint::{signature_marker, verify_signature};
#[cfg(test)]
mod tests;
mod ty;
mod validate;
mod wire;

use std::{collections::HashSet, ops::RangeInclusive};
use wire::{Api, Record};
use xb_syntax::{Name, Program, Span};

const MAX_BYTES: usize = 8 * 1024 * 1024;

/// XBN producer. Thread eligibility is deliberately conservative when absent.
pub fn encode(module: &str, root: &Program) -> Result<Vec<u8>, String> {
    encode_with_thread_safety(module, root, |_, _, _| false)
}

/// Native producers can declare eligibility per (owner, name, public overload).
/// The ordinary XBN compiler does not infer this property.
pub fn encode_with_thread_safety(
    module: &str,
    root: &Program,
    safe: impl Fn(&str, &str, usize) -> bool,
) -> Result<Vec<u8>, String> {
    encode_api(module, root, safe, false, &[])
}

/// SDK producer; only packages which call the new runtime service carry its
/// requirement. API signatures bind the requirement to each target archive.
pub fn encode_native(
    module: &str,
    root: &Program,
    safe: impl Fn(&str, &str, usize) -> bool,
) -> Result<Vec<u8>, String> {
    encode_native_with_references(module, root, safe, &[])
}

/// Native references are registered by the SDK author, not source syntax.
/// The published names become opaque nominal types in the consumer.
pub fn encode_native_with_references(
    module: &str,
    root: &Program,
    safe: impl Fn(&str, &str, usize) -> bool,
    references: &[String],
) -> Result<Vec<u8>, String> {
    encode_api(module, root, safe, true, references)
}

fn encode_api(
    module: &str,
    root: &Program,
    safe: impl Fn(&str, &str, usize) -> bool,
    native: bool,
    references: &[String],
) -> Result<Vec<u8>, String> {
    let mut api = Api::from_program(module, root, safe, references)?;
    encode::qualify_selected_standard_types(&mut api, root)?;
    if !references.is_empty() {
        api.native_ref_abi = Some(wire::NativeRefAbi::OpaqueV1);
        api.native_refs = references.to_vec();
        api.native_refs.sort_unstable();
    }
    if native && api.has_record_return() {
        api.native_return_abi = Some(wire::NativeReturnAbi::RecordV1);
    }
    if native && api.has_stream_return() {
        api.native_stream_abi = Some(wire::NativeStreamAbi::PullV1);
    }
    if native && api.has_copy_declaration() {
        api.native_value_abi = Some(wire::NativeValueAbi::ReadOnlyV1);
    }
    if native {
        api.validate_native_streams(true)?;
    }
    api.normalize()?;
    // Existing metadata and archives stay readable, but all newly generated
    // SDK wrappers must keep their by-value Rust declarations bounded.
    if native {
        api.validate_native_fixed_layout()?;
    }
    let (public, _) = api.declarations(module)?;
    let standard_imports: HashSet<_> = root
        .items
        .iter()
        .filter_map(|item| match item {
            xb_syntax::Item::Import(i) if i.kind == xb_syntax::ImportKind::Standard => {
                Some(i.name.text.as_str())
            }
            _ => None,
        })
        .collect();
    for item in public.items {
        if let xb_syntax::Item::Import(i) = item
            && !standard_imports.contains(i.name.text.as_str())
        {
            return Err(format!(
                "public type uses a nonstandard or unimported module: {}",
                i.name.text
            ));
        }
    }
    let bytes = serde_json::to_vec(&api).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("api.json exceeds 8 MiB".into());
    }
    // The wire decoder's JSON recursion bound also applies to the published
    // signature. Reject at generation, not the eventual consumer's linker.
    if native
        && (api.native_value_abi.is_some()
            || api.native_ref_abi.is_some()
            || api.native_stream_abi.is_some())
    {
        read(&bytes)?;
    }
    Ok(bytes)
}

fn read(json: &[u8]) -> Result<Api, String> {
    if json.len() > MAX_BYTES {
        return Err("api.json exceeds 8 MiB".into());
    }
    let mut api: Api =
        serde_json::from_slice(json).map_err(|e| format!("invalid api.json: {e}"))?;
    api.normalize()?;
    if api.native_value_abi.is_some()
        || api.native_ref_abi.is_some()
        || api.native_stream_abi.is_some()
    {
        api.validate_native_fixed_layout()?;
    }
    Ok(api)
}

/// Consumers must type-check this program in its own module namespace and
/// resolve its standard imports through exactly the same resolver as source.
pub fn decode(module: &str, json: &[u8]) -> Result<Program, String> {
    decode_with_symbols(module, json).map(|(p, _)| p)
}

/// The compiler uses both outputs; parse the common metadata just once.
pub fn decode_with_symbols(module: &str, json: &[u8]) -> Result<(Program, Vec<String>), String> {
    read(json)?.declarations(module)
}

/// Decode signatures and their declared worker eligibility in a single pass.
pub fn decode_with_thread_safety(
    module: &str,
    json: &[u8],
) -> Result<(Program, Vec<String>, Vec<String>), String> {
    let api = read(json)?;
    let safe = api.functions.iter().filter(|f| f.thread_safe)
        .flat_map(|f| f.symbols.iter().cloned()).collect();
    let (program, symbols) = api.declarations(module)?;
    Ok((program, symbols, safe))
}

/// Use the same validation for all payloads when packaging a native library.
pub fn symbols(module: &str, json: &[u8]) -> Result<Vec<String>, String> {
    decode_with_symbols(module, json).map(|(_, s)| s)
}

fn ctor_arities(record: &Record) -> Option<RangeInclusive<usize>> {
    if let Some(params) = &record.constructor {
        return Some(params.iter().take_while(|p| !p.has_default).count()..=params.len());
    }
    if record.fields.iter().any(|p| p.private && !p.has_default)
        || !record.fields.iter().any(|p| p.has_default)
    {
        // Direct generation has either no callable constructor or a StructLiteral.
        return None;
    }
    Some(
        record
            .fields
            .iter()
            .filter(|p| !p.private && !p.has_default)
            .count()..=record.fields.iter().filter(|p| !p.private).count(),
    )
}

struct Names<'a> {
    types: HashSet<&'a str>,
    contracts: HashSet<&'a str>,
}

#[derive(Default)]
struct Spans(usize);
impl Spans {
    fn next(&mut self) -> Span {
        let start = self.0;
        self.0 += 1;
        Span { start, end: self.0 }
    }
    fn name(&mut self, text: &str) -> Result<Name, String> {
        if !xb_syntax::is_identifier(text) {
            return Err(format!("invalid XBN identifier: {text:?}"));
        }
        Ok(Name {
            span: self.next(),
            text: text.into(),
        })
    }
}
