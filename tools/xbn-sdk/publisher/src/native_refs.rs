//! Native reference declarations use Rust-owned opaque payloads, not the
//! generated public value-record types. Each declared nominal gets its own
//! private process-lifetime identity token.
use std::{collections::BTreeMap, fmt::Write};
use xb_syntax::Type;

pub(super) struct References<'a> {
    slots: BTreeMap<&'a str, usize>,
}

pub(super) struct Reference {
    rust: String,
    token: String,
}

impl<'a> References<'a> {
    pub fn new(names: &'a [String]) -> Result<Self, String> {
        let mut slots = BTreeMap::new();
        for (i, name) in names.iter().enumerate() {
            super::rust_name(name).map_err(|_| {
                format!("native reference requires an ASCII Rust type identifier: {name}")
            })?;
            slots.insert(name.as_str(), i);
        }
        Ok(Self { slots })
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn declarations(&self, out: &mut String, methods: bool) {
        if self.is_empty() {
            return;
        }
        out.push_str("unsafe extern \"C\" {
fn xbn_sdk_v1_new_native(ptr: *mut ::core::ffi::c_void, token: *const ::core::ffi::c_void, drop: unsafe extern \"C\" fn(*mut ::core::ffi::c_void), out: *mut i64) -> i32;
fn xbn_sdk_v1_native_ptr(word: i64, token: *const ::core::ffi::c_void, out: *mut *mut ::core::ffi::c_void) -> i32;
}\n");
        if methods {
            out.push_str("unsafe extern \"C\" { fn xbn_sdk_v1_share_native(word: i64, token: *const ::core::ffi::c_void, out: *mut i64) -> i32; }\n");
        }
        for index in self.slots.values() {
            // An interior-mutable, non-zero-sized static has its own
            // allocation, even across independently linked SDK libraries.
            writeln!(out, "static NATIVE_TOKEN_{index}: ::core::sync::atomic::AtomicU8 = ::core::sync::atomic::AtomicU8::new(0);").unwrap();
        }
    }

    pub fn find(&self, ty: &Type) -> Option<Reference> {
        let Type::Named {
            module: None,
            name,
            arguments,
        } = ty
        else {
            return None;
        };
        if !arguments.is_empty() {
            return None;
        }
        self.named(&name.text)
    }

    pub fn named(&self, name: &str) -> Option<Reference> {
        let index = self.slots.get(name)?;
        Some(Reference {
            rust: format!("super::r#{name}"),
            token: format!(
                "::core::ptr::addr_of!(NATIVE_TOKEN_{index}).cast::<::core::ffi::c_void>()"
            ),
        })
    }
}

impl Reference {
    pub fn argument(&self, word: &str) -> String {
        format!(
            "native_scope.read_native::<{}>({word}, {}, xbn_sdk_v1_native_ptr)?",
            self.rust, self.token
        )
    }

    pub fn result_type(&self) -> String {
        format!("::xb_library_sdk::NativeOwned<{}>", self.rust)
    }

    pub fn publish(&self) -> String {
        format!(
            "{{ let pending = unsafe {{ abi::return_native(value, {}, xbn_sdk_v1_new_native, xbn_sdk_v1_drop_record)? }}; unsafe {{ pending.publish() }} }}",
            self.token
        )
    }

    pub fn method_result_type(&self) -> String {
        format!("::xb_library_sdk::NativeReturn<'_, {}>", self.rust)
    }

    pub fn publish_method(&self) -> String {
        format!(
            "{{ let pending = abi::return_native_result(value, {}, xbn_sdk_v1_new_native, xbn_sdk_v1_share_native, xbn_sdk_v1_drop_record)?; pending.publish() }}",
            self.token
        )
    }
}
