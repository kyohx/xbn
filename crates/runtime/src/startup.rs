// Compiled to an object for the standalone linker. Rust's main initializes
// the standard library, including access to argc and argv on musl.
use std::process::ExitCode;

unsafe extern "C" {
    fn xb_native_main() -> i32;
}

fn main() -> ExitCode {
    // SAFETY: XBN code generation defines this function with the same C ABI.
    ExitCode::from(unsafe { xb_native_main() } as u8)
}
