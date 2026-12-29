fn main() {
    xb_library_sdk_publisher::Bindings::new("counts")
        .initialize("start")
        .finalize("finish")
        .generate("api.xbn")
        .expect("valid native API");
}
