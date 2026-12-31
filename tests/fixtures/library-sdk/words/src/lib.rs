#[path = "../../hooks.rs"]
mod hooks;
use xb_library_sdk::Error;
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

fn decorate(value: String) -> Result<String, Error> {
    Ok(format!("[{value}]"))
}

fn reverse_bytes(mut value: Vec<u8>) -> Result<Vec<u8>, Error> {
    value.reverse();
    Ok(value)
}

fn start() -> Result<(), Error> {
    hooks::record("words.init")
}

fn finish() -> Result<(), Error> {
    hooks::record("words.finish")
}

fn origin() -> Result<xbn_types::Point, Error> {
    Ok(xbn_types::Point { x: 0.0, y: 0.0 })
}

fn sample(i: i64) -> Result<xbn_types::Sample, Error> {
    let point = xbn_types::Point {
        x: i as f64,
        y: -(i as f64),
    };
    let sample = xbn_types::Sample {
        id: i,
        reading: i as f64 + 0.5,
        valid: true,
        code: 42,
        label: "雪".to_owned(),
        data: b"ABC".to_vec(),
        point,
    };
    // Errors must not expose any of the owned fields to the caller.
    match i {
        -1 => Err(Error::value("invalid sample")),
        -2 => panic!("intentional record fixture panic"),
        _ => Ok(sample),
    }
}

// An author-defined destructor can still fail after the wrapper materializes
// the XBN return. Neither the outer nor a nested destructor may leak it.
impl Drop for xbn_types::Point {
    fn drop(&mut self) {
        if self.x == -3.0 {
            panic!("nested sample drop");
        }
    }
}

impl Drop for xbn_types::Sample {
    fn drop(&mut self) {
        if self.id == -4 {
            panic!("outer sample drop");
        }
    }
}
