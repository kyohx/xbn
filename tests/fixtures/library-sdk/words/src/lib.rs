#[path = "../../hooks.rs"]
mod hooks;
use xb_library_sdk::{
    Array, ArrayRef, BytesRef, DictRef, Error, MatrixRef, NativeOwned, NativeRef,
};
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

fn decorate(value: String) -> Result<String, Error> {
    Ok(format!("[{value}]"))
}

fn reverse_bytes(value: BytesRef<'_>) -> Result<Vec<u8>, Error> {
    let mut owned = value.to_owned()?;
    owned.reverse();
    Ok(owned)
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

fn echo_ints(value: ArrayRef<'_, i64>) -> Result<Vec<i64>, Error> {
    value.to_owned()
}

fn echo_flags(value: ArrayRef<'_, Option<bool>>) -> Result<Vec<Option<bool>>, Error> {
    value.iter().collect()
}

fn echo_octets(value: ArrayRef<'_, u8>) -> Result<Vec<u8>, Error> {
    value.to_owned()
}

fn echo_measurements(value: ArrayRef<'_, f64>) -> Result<Vec<f64>, Error> {
    value.to_owned()
}

fn echo_text(value: ArrayRef<'_, Option<String>>) -> Result<Vec<Option<String>>, Error> {
    value.to_owned()
}

fn echo_bytes(value: ArrayRef<'_, BytesRef<'_>>) -> Result<Vec<Vec<u8>>, Error> {
    value.to_owned()
}

fn echo_nested(
    value: DictRef<'_, String, ArrayRef<'_, Option<i64>>>,
    mode: i64,
) -> Result<Vec<(String, Vec<Option<i64>>)>, Error> {
    // The returned snapshot is mutable; the source view is not.
    let mut owned = value.to_owned()?;
    match mode {
        0 => Ok(owned),
        1 => {
            owned[0].1.push(Some(99));
            Ok(owned)
        }
        2 => {
            owned.push(owned[0].clone());
            Ok(owned)
        }
        3 => Err(Error::value("invalid nested values")),
        4 => panic!("intentional native value panic"),
        _ => Err(Error::value("unknown mode")),
    }
}

fn echo_optional(value: Option<ArrayRef<'_, i64>>) -> Result<Option<Vec<i64>>, Error> {
    value.map(|view| view.to_owned()).transpose()
}

fn echo_matrix(value: MatrixRef<'_, i64, 2>, bad: bool) -> Result<Array<i64, 2>, Error> {
    let shape = value.shape();
    let mut owned = value.to_owned()?;
    if owned.shape != shape {
        return Err(Error::value("snapshot shape changed"));
    }
    if bad {
        // The descriptor's product must agree with its elements.
        owned.elements.push(99);
    }
    Ok(owned)
}

fn node_total(value: Option<Box<xbn_views::Node<'_>>>) -> Result<i64, Error> {
    fn sum(node: &xbn_views::Node<'_>) -> Result<i64, Error> {
        let mut total = node.id;
        for child in node.children.iter() {
            total += sum(&child?)?;
        }
        if let Some(tail) = node.tail.as_ref() {
            total += sum(tail)?;
        }
        Ok(total)
    }
    value.as_ref().map_or(Ok(0), |node| sum(node))
}

fn inspect_sample(value: xbn_views::Sample<'_>) -> Result<String, Error> {
    let mut owned = value.data.to_owned()?;
    owned[0] = 90;
    // Scalar fields are ordinary Rust values; only the bytes remain a view.
    Ok(format!(
        "{} {} {} {} {} {} {} {}",
        value.id,
        value.reading,
        value.valid,
        value.code,
        value.label,
        String::from_utf8(owned).map_err(|_| Error::value("invalid bytes"))?,
        value.point.x + 1.0,
        value.point.y,
    ))
}

fn peek_first(value: ArrayRef<'_, i64>) -> Result<i64, Error> {
    value.get(0)
}

fn peek_byte(value: BytesRef<'_>, index: i64) -> Result<u8, Error> {
    value.get(usize::try_from(index).map_err(|_| Error::value("negative index"))?)
}

fn peek_matrix(value: MatrixRef<'_, i64, 2>, row: i64, col: i64) -> Result<i64, Error> {
    let index = [row, col].map(|i| usize::try_from(i).unwrap_or(usize::MAX));
    value.get(index)
}

fn peek_dict(
    value: DictRef<'_, String, ArrayRef<'_, Option<i64>>>,
    key: String,
) -> Result<Option<i64>, Error> {
    match value.get(&key)? {
        None => Ok(None),
        Some(items) if items.len() == 0 => Ok(None),
        Some(items) => items.get(0),
    }
}

fn node_id(value: Option<Box<xbn_views::Node<'_>>>) -> Result<i64, Error> {
    Ok(value.as_ref().map_or(0, |node| node.id))
}

fn node_children(value: Option<Box<xbn_views::Node<'_>>>) -> Result<i64, Error> {
    let Some(node) = value else { return Ok(0) };
    // A cycle is legal to inspect finitely. Never walk the complete graph
    // while materializing the argument or following its first child.
    Ok(node.children.get(0)?.id)
}

fn dict_order(value: DictRef<'_, String, ArrayRef<'_, Option<i64>>>) -> Result<Vec<String>, Error> {
    value
        .iter()
        .map(|entry| entry.map(|(key, _)| key))
        .collect()
}

fn node_snapshot(value: ArrayRef<'_, xbn_views::Node<'_>>) -> Result<i64, Error> {
    fn sum(node: &xbn_types::Node) -> i64 {
        node.id
            + node.children.iter().map(sum).sum::<i64>()
            + node.tail.as_ref().map_or(0, |tail| sum(tail))
    }
    let owned = value.to_owned()?;
    Ok(owned.iter().map(sum).sum())
}

fn matrix_sum(value: MatrixRef<'_, i64, 2>) -> Result<i64, Error> {
    value.iter().sum()
}

// Compiled separately by the integration runner: these must NOT type-check.
#[cfg(feature = "read-only-negative")]
mod negative {
    use super::*;

    fn cannot_write(mut values: ArrayRef<'_, i64>) {
        values.set(0, 91).unwrap();
    }

    fn cannot_keep_bytes(value: BytesRef<'_>) -> BytesRef<'static> {
        value
    }

    fn cannot_send(value: BytesRef<'_>) {
        fn requires_send<T: Send>(_: T) {}
        requires_send(value);
    }
}

// Even the doc-hidden wrapper helpers cannot safely leak raw owned words.
#[cfg(feature = "read-only-negative")]
fn cannot_return_raw_word(pending: xb_library_sdk::boundary::PendingRecord) {
    let _ = xb_library_sdk::boundary::return_string("leak".to_owned());
    let _ = xb_library_sdk::boundary::return_bytes(vec![1]);
    let _ = pending.publish();
}

use std::sync::atomic::{AtomicI64, Ordering};

static COUNTER_DROPS: AtomicI64 = AtomicI64::new(0);

struct Counter {
    initial: i64,
    value: i64,
}

impl Counter {
    fn new(initial: i64) -> Self {
        Self {
            initial,
            value: initial,
        }
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        COUNTER_DROPS.fetch_add(1, Ordering::Relaxed);
        if std::env::var_os("XBN_TEST_SDK_DROPS").is_some() {
            eprintln!("drop:counter:{}", self.initial);
        }
        if self.initial == -999 {
            panic!("intentional native destructor panic");
        }
    }
}

fn new_counter(initial: i64) -> Result<NativeOwned<Counter>, Error> {
    Ok(NativeOwned::new(Counter::new(initial)))
}

fn counter_get(value: NativeRef<'_, Counter>) -> Result<i64, Error> {
    Ok(value.borrow()?.value)
}

fn counter_add(value: NativeRef<'_, Counter>, amount: i64) -> Result<i64, Error> {
    let mut counter = value.borrow_mut()?;
    counter.value = counter
        .value
        .checked_add(amount)
        .ok_or_else(|| Error::value("counter overflow"))?;
    Ok(counter.value)
}

fn counter_conflict(
    first: NativeRef<'_, Counter>,
    second: NativeRef<'_, Counter>,
) -> Result<i64, Error> {
    // Two aliases may point to the same native object. Validate the borrow
    // before modifying either object.
    let mut first = first.borrow_mut()?;
    let second = second.borrow()?;
    first.value = first
        .value
        .checked_add(second.value)
        .ok_or_else(|| Error::value("counter overflow"))?;
    Ok(first.value)
}

fn counter_read_pair(
    first: NativeRef<'_, Counter>,
    second: NativeRef<'_, Counter>,
) -> Result<i64, Error> {
    let first = first.borrow()?;
    let second = second.borrow()?;
    first
        .value
        .checked_add(second.value)
        .ok_or_else(|| Error::value("counter overflow"))
}

fn counter_drops() -> Result<i64, Error> {
    Ok(COUNTER_DROPS.load(Ordering::Relaxed))
}

fn fail_counter(initial: i64, panic_requested: bool) -> Result<NativeOwned<Counter>, Error> {
    let _pending = NativeOwned::new(Counter::new(initial));
    if panic_requested {
        panic!("intentional factory panic");
    }
    Err(Error::value("intentional factory failure"))
}

fn counter_panic(value: NativeRef<'_, Counter>) -> Result<(), Error> {
    let _borrow = value.borrow_mut()?;
    panic!("intentional borrowed counter panic");
}

struct Ticket {
    serial: i64,
}

fn new_ticket(serial: i64) -> Result<NativeOwned<Ticket>, Error> {
    Ok(NativeOwned::new(Ticket { serial }))
}

fn ticket_get(value: NativeRef<'_, Ticket>) -> Result<i64, Error> {
    Ok(value.borrow()?.serial)
}

#[cfg(feature = "read-only-negative")]
mod negative_native {
    use super::*;

    fn cannot_keep_native(value: NativeRef<'_, Counter>) -> NativeRef<'static, Counter> {
        value
    }

    fn cannot_send_native(value: NativeRef<'_, Counter>) {
        fn requires_native_send<T: Send>(_: T) {}
        requires_native_send(value);
    }

    fn cannot_share_native(value: NativeRef<'_, Counter>) {
        fn requires_native_sync<T: Sync>(_: T) {}
        requires_native_sync(value);
    }

    fn cannot_send_owner(value: NativeOwned<Counter>) {
        fn requires_owned_send<T: Send>(_: T) {}
        requires_owned_send(value);
    }

    fn cannot_borrow_from_callback(value: &i64) {
        let _owned = NativeOwned::new(value);
    }
}
