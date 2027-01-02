fn main() {
    xb_library_sdk_publisher::Bindings::new("words")
        .thread_safe("decorate")
        .thread_safe("tls_gate")
        .reference_type("Counter")
        .reference_type("Ticket")
        .reference_type("CloseOnly")
        .reference_type("AliasCounter")
        .initialize("start")
        .finalize("finish")
        .generate("api.xbn")
        .expect("valid native API");
}
