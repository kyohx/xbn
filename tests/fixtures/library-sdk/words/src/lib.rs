use xb_library_sdk::Error;
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

fn decorate(value: String) -> Result<String, Error> {
    Ok(format!("[{value}]"))
}

fn reverse_bytes(mut value: Vec<u8>) -> Result<Vec<u8>, Error> {
    value.reverse();
    Ok(value)
}
