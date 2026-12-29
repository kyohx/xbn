fn main() {
    xb_library_sdk::publisher::Bindings::new("apple_clock")
        .generate("api.xbn")
        .expect("valid native API");
}
