fn main() {
    println!("cargo::rustc-check-cfg=cfg(xbn_windows_bundle)");
    println!("cargo::rerun-if-env-changed=XBN_WINDOWS_BUNDLE");
    if std::env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc")
        && std::env::var_os("XBN_WINDOWS_BUNDLE").is_some()
    {
        println!("cargo::rustc-cfg=xbn_windows_bundle");
    }
}
