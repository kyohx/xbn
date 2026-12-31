fn main() {
    xb_library_sdk_publisher::Bindings::new("words")
        .thread_safe("decorate")
        .reference_type("Counter")
        .reference_type("Ticket")
        .initialize("start")
        .finalize("finish")
        .generate("api.xbn")
        .expect("valid native API");
}
