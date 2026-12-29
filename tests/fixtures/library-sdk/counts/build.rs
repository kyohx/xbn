fn main() {
    xb_library_sdk::publisher::Bindings::new("counts")
        .initialize("start")
        .finalize("finish")
        .generate("api.xbn")
        .expect("valid native API");
}
