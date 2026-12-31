//! Data only. A package can describe declarations, never a function body, a
//! default expression, an arbitrary linker option or a numeric compiler type ID.
use super::ty::Ty;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum NativeReturnAbi {
    RecordV1,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum NativeValueAbi {
    ReadOnlyV1,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum NativeRefAbi {
    OpaqueV1,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum NativeMethodAbi {
    MethodsV1,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum NativeStreamAbi {
    PullV1,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Api {
    pub module: String,
    // Older readers deny unknown fields. Omit on all APIs that don't need
    // the extra runtime entry, preserving their exact marker and ABI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_return_abi: Option<NativeReturnAbi>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_value_abi: Option<NativeValueAbi>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_ref_abi: Option<NativeRefAbi>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_method_abi: Option<NativeMethodAbi>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_methods: Vec<NativeMethods>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_stream_abi: Option<NativeStreamAbi>,
    pub init: String,
    pub cleanup: String,
    #[serde(default)]
    pub functions: Vec<Func>,
    #[serde(default)]
    pub structs: Vec<Record>,
    #[serde(default)]
    pub enums: Vec<Enum>,
    #[serde(default)]
    pub aliases: Vec<Alias>,
    #[serde(default)]
    pub interfaces: Vec<Interface>,
}

// Method-only declarations for registered opaque types. Their layout and
// construction are still entirely owned by their Rust publisher.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NativeMethods {
    pub name: String,
    pub methods: Vec<Func>,
    pub implements: Vec<Contract>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Func {
    pub name: String,
    pub params: Vec<Param>,
    pub result: Option<Ty>,
    pub symbols: Vec<String>,
    #[serde(default)]
    pub property: bool,
    #[serde(default)]
    pub thread_safe: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Param {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Ty,
    #[serde(default)]
    pub has_default: bool,
    #[serde(default)]
    pub private: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub name: String,
    pub fields: Vec<Param>,
    #[serde(default)]
    pub methods: Vec<Func>,
    #[serde(default)]
    pub implements: Vec<Contract>,
    /// Absent for direct-field generation. Never include a constructor body.
    pub constructor: Option<Vec<Param>>,
    pub constructor_symbols: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Alias {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Ty,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Enum {
    pub name: String,
    pub members: Vec<(String, i64)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Interface {
    pub name: String,
    pub methods: Vec<Func>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Contract {
    pub name: String,
    pub arguments: Vec<Ty>,
}
