fn main() {
    xb_library_sdk::publisher::Bindings::new("words")
        .thread_safe("decorate")
        .initialize("start")
        .finalize("finish")
        .generate("api.xbn")
        .expect("valid native API");
}
