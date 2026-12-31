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

fn echo_ints(value: Vec<i64>) -> Result<Vec<i64>, Error> {
    Ok(value)
}

fn echo_flags(value: Vec<Option<bool>>) -> Result<Vec<Option<bool>>, Error> {
    Ok(value)
}

fn echo_octets(value: Vec<u8>) -> Result<Vec<u8>, Error> {
    Ok(value)
}

fn echo_measurements(value: Vec<f64>) -> Result<Vec<f64>, Error> {
    Ok(value)
}

fn echo_text(value: Vec<Option<String>>) -> Result<Vec<Option<String>>, Error> {
    Ok(value)
}

fn echo_bytes(value: Vec<Vec<u8>>) -> Result<Vec<Vec<u8>>, Error> {
    Ok(value)
}

fn echo_nested(
    mut value: Vec<(String, Vec<Option<i64>>)>,
    mode: i64,
) -> Result<Vec<(String, Vec<Option<i64>>)>, Error> {
    match mode {
        0 => Ok(value),
        1 => {
            value[0].1.push(Some(99));
            Ok(value)
        }
        2 => {
            value.push(value[0].clone());
            Ok(value)
        }
        3 => Err(Error::value("invalid nested values")),
        4 => panic!("intentional complex value panic"),
        _ => Err(Error::value("unknown mode")),
    }
}

fn echo_optional(value: Option<Vec<i64>>) -> Result<Option<Vec<i64>>, Error> {
    Ok(value)
}

fn echo_matrix(
    mut value: xb_library_sdk::Array<i64, 2>,
    bad: bool,
) -> Result<xb_library_sdk::Array<i64, 2>, Error> {
    if bad {
        // The descriptor's product must agree with its elements.
        value.elements.push(99);
    }
    Ok(value)
}

fn node_total(value: Option<Box<xbn_types::Node>>) -> Result<i64, Error> {
    fn sum(node: &xbn_types::Node) -> i64 {
        node.id
            + node.children.iter().map(sum).sum::<i64>()
            + node.tail.as_ref().map_or(0, |tail| sum(tail))
    }
    Ok(value.as_ref().map_or(0, |node| sum(node)))
}

fn inspect_sample(mut value: xbn_types::Sample) -> Result<String, Error> {
    value.data[0] = 90;
    value.point.x += 1.0;
    Ok(format!(
        "{} {} {} {} {} {} {} {}",
        value.id,
        value.reading,
        value.valid,
        value.code,
        value.label,
        String::from_utf8(value.data.clone()).map_err(|_| Error::value("invalid bytes"))?,
        value.point.x,
        value.point.y,
    ))
}
