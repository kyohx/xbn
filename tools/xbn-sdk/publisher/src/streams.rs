//! Generate typed Rust iteration adapters over the versioned stream pull ABI.
use super::copies::Copies;
use std::fmt::Write;
use xb_syntax::{Item, Program, Type};

pub(super) fn enabled(program: &Program) -> bool {
    let returns = |f: &xb_syntax::Function| matches!(f.result, Some(Type::Stream(_)));
    program.items.iter().any(|item| match item {
        Item::Function(f) => returns(f),
        Item::NativeReference { methods, .. } => methods.iter().any(returns),
        _ => false,
    })
}

pub(super) fn declarations(wrappers: &mut String) {
    wrappers.push_str("unsafe extern \"C\" { fn xbn_sdk_v1_new_stream(ptr: *mut ::core::ffi::c_void, pull: unsafe extern \"C\" fn(*mut ::core::ffi::c_void, i64, *mut i64) -> i32, dispose: unsafe extern \"C\" fn(*mut ::core::ffi::c_void), storage: i64, out: *mut i64) -> i32; }\n");
}

// The API validator only allows owned basic/compound elements. The ordinary
// copy adapter materializes each compound element with the same schema and
// ownership checks used for non-stream results. The callback's Option is
// consumed by poll_stream, independently of any Option in the element type.
pub(super) fn result(
    wrappers: &mut String,
    copies: &Copies<'_>,
    index: &str,
    element: &Type,
) -> Result<(String, String), String> {
    let rust = copies.rust_type(element, "super::xbn_types::")?;
    let conversion = match element {
        Type::Int => "value".into(),
        Type::Byte | Type::Bool => "i64::from(value)".into(),
        Type::Float => "value.to_bits() as i64".into(),
        Type::String => "unsafe { abi::return_string(value) }".into(),
        Type::Bytes => "unsafe { abi::return_bytes(value) }".into(),
        // Optional null has no payload or owned runtime reference. A zero
        // word is still a yielded item because poll reports its own status.
        Type::Optional(_) => format!(
            "if value.is_none() {{ 0 }} else {{ {} }}",
            copies.result_adapter(element)?
        ),
        t if copies.result(t) => copies.result_adapter(t)?,
        _ => return Err(format!("unsupported native stream element {element}")),
    };
    let storage = copies.storage(element)?;
    writeln!(wrappers,
        "unsafe extern \"C\" fn pull_{index}(ptr: *mut ::core::ffi::c_void, env: i64, out: *mut i64) -> i32 {{\n    let convert = |value: {rust}| -> Result<i64, ::xb_library_sdk::Error> {{ Ok({conversion}) }};\n    unsafe {{ abi::poll_stream::<{rust}>(ptr, env, out, convert) }}\n}}"
    ).unwrap();
    Ok((
        format!("::xb_library_sdk::NativeStream<{rust}>"),
        format!(
            "{{ let pending = unsafe {{ abi::return_stream(value, pull_{index}, xbn_sdk_v1_new_stream, xbn_sdk_v1_drop_record, {storage})? }}; unsafe {{ pending.publish() }} }}"
        ),
    ))
}
