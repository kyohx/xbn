use xb_library_sdk::Error;
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFAbsoluteTimeGetCurrent() -> f64;
}

fn available() -> Result<bool, Error> {
    // SAFETY: This public CoreFoundation clock function takes no pointers
    // and returns seconds since 2001. The caller need not own a CF object.
    Ok(unsafe { CFAbsoluteTimeGetCurrent() } > 0.0)
}
