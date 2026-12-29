fn main() {
    xb_library_sdk::publisher::Bindings::new("counts")
        .initialize("start")
        .generate("api.xbn")
        .expect("valid native API");
}
