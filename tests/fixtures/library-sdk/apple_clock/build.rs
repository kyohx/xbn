fn main() {
    xb_library_sdk_publisher::Bindings::new("apple_clock")
        .generate("api.xbn")
        .expect("valid native API");
}
