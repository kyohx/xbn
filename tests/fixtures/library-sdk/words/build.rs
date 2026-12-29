fn main() {
    xb_library_sdk::publisher::Bindings::new("words")
        .thread_safe("decorate")
        .generate("api.xbn")
        .expect("valid native API");
}
