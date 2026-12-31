fn main() {
    xb_library_sdk_publisher::Bindings::new("foreign")
        .reference_type("Counter")
        .generate("api.xbn")
        .expect("valid native API");
}
