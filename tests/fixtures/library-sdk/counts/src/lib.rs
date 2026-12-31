#[path = "../../hooks.rs"]
mod hooks;
use std::sync::atomic::{AtomicI64, Ordering};
use xb_library_sdk::Error;
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

static STARTS: AtomicI64 = AtomicI64::new(0);
fn start() -> Result<(), Error> {
    STARTS.fetch_add(1, Ordering::Relaxed);
    hooks::record("counts.init")
}
fn startup_count() -> Result<i64, Error> {
    Ok(STARTS.load(Ordering::Relaxed))
}

fn sum_values(value: String) -> Result<i64, Error> {
    let values = value
        .split(',')
        .map(str::parse::<i64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::value("invalid integer"))?;
    values
        .into_iter()
        .try_fold(0i64, i64::checked_add)
        .ok_or_else(|| Error::value("sum overflow"))
}

fn fail(panic_requested: bool) -> Result<(), Error> {
    if panic_requested {
        panic!("intentional fixture panic")
    }
    Err(Error::value("intentional value error"))
}

fn finish() -> Result<(), Error> {
    hooks::record("counts.finish")
}

fn reverse_bytes(mut value: Vec<u8>) -> Result<Vec<u8>, Error> {
    value.reverse();
    Ok(value)
}
