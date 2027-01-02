#[path = "../../hooks.rs"]
mod hooks;
use xb_library_sdk::{
    Array, ArrayRef, BytesRef, DictRef, Error, MatrixRef, NativeOwned, NativeRef, NativeReturn,
    NativeStream,
};
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

fn decorate(value: String) -> Result<String, Error> {
    Ok(format!("[{value}]"))
}

// Each OS worker must finish Rust TLS destruction before its XBN state and
// slot are published as completed. A test-controlled gate makes this deterministic.
struct ExitGate(std::path::PathBuf);

impl Drop for ExitGate {
    fn drop(&mut self) {
        use std::time::{Duration, Instant};
        let directory = &self.0;
        if std::fs::write(directory.join("tls-started"), b"started").is_err() {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !directory.join("tls-release").exists() {
            if Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = std::fs::write(directory.join("tls-completed"), b"complete");
    }
}

thread_local! {
    static EXIT_GATE: std::cell::RefCell<Option<ExitGate>> = const { std::cell::RefCell::new(None) };
}

fn tls_gate(directory: String) -> Result<(), Error> {
    EXIT_GATE.with(|gate| {
        *gate.borrow_mut() = Some(ExitGate(directory.into()));
    });
    Ok(())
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
    if let Ok(directory) = std::env::var("XBN_TEST_SDK_THREAD_TLS_DIR") {
        let marker = std::path::Path::new(&directory).join("tls-completed");
        if std::fs::read(marker).ok().as_deref() != Some(b"complete") {
            return Err(Error::value("finalize preceded worker TLS cleanup"));
        }
    }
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
static RESOURCE_DROPS: AtomicI64 = AtomicI64::new(0);

// The resource and its XBN-held object have independent lifetimes.
struct Resource(i64);

impl Drop for Resource {
    fn drop(&mut self) {
        RESOURCE_DROPS.fetch_add(1, Ordering::Relaxed);
    }
}

struct Counter {
    initial: i64,
    resource: Option<Resource>,
    enters: i64,
    exits: i64,
}

fn checked_add(a: i64, b: i64) -> Result<i64, Error> {
    a.checked_add(b)
        .ok_or_else(|| Error::value("counter overflow"))
}

impl Counter {
    fn new(initial: i64) -> Self {
        Self {
            initial,
            resource: Some(Resource(initial)),
            enters: 0,
            exits: 0,
        }
    }

    fn current(&self) -> Result<i64, Error> {
        self.resource
            .as_ref()
            .map(|r| r.0)
            .ok_or_else(|| Error::value("counter closed"))
    }

    fn apply(&mut self, amount: i64) -> Result<i64, Error> {
        let resource = self
            .resource
            .as_mut()
            .ok_or_else(|| Error::value("counter closed"))?;
        resource.0 = checked_add(resource.0, amount)?;
        Ok(resource.0)
    }

    fn value(this: NativeRef<'_, Self>) -> Result<i64, Error> {
        this.borrow()?.current()
    }

    fn add<'call>(
        this: NativeRef<'call, Self>,
        amount: i64,
    ) -> Result<NativeReturn<'call, Self>, Error> {
        this.borrow_mut()?.apply(amount)?;
        Ok(this.into())
    }

    fn fork<'call>(
        this: NativeRef<'call, Self>,
        amount: i64,
    ) -> Result<NativeReturn<'call, Self>, Error> {
        let value = checked_add(this.borrow()?.current()?, amount)?;
        Ok(NativeOwned::new(Self::new(value)).into())
    }

    fn use_other<'call>(
        this: NativeRef<'call, Self>,
        other: NativeRef<'call, Self>,
    ) -> Result<NativeReturn<'call, Self>, Error> {
        this.borrow()?.current()?;
        other.borrow()?.current()?;
        Ok(other.into())
    }

    fn add_values<'call>(
        this: NativeRef<'call, Self>,
        values: ArrayRef<'call, i64>,
    ) -> Result<NativeReturn<'call, Self>, Error> {
        let mut amount = 0;
        for value in values.iter() {
            amount = checked_add(amount, value?)?;
        }
        this.borrow_mut()?.apply(amount)?;
        Ok(this.into())
    }

    fn snapshot(this: NativeRef<'_, Self>) -> Result<xbn_types::Sample, Error> {
        sample(this.borrow()?.current()?)
    }

    fn numbers(this: NativeRef<'_, Self>, count: i64) -> Result<NativeStream<i64>, Error> {
        // The iterator owns only a Rust integer. It cannot keep this borrow.
        let start = this.borrow()?.current()?;
        stream_ints(start, count, 0)
    }

    fn close(this: NativeRef<'_, Self>) -> Result<(), Error> {
        let retired = this.borrow_mut()?.resource.take();
        drop(retired);
        Ok(())
    }

    fn is_closed(this: NativeRef<'_, Self>) -> Result<bool, Error> {
        Ok(this.borrow()?.resource.is_none())
    }

    fn enter<'call>(this: NativeRef<'call, Self>) -> Result<NativeReturn<'call, Self>, Error> {
        {
            let mut counter = this.borrow_mut()?;
            counter.enters += 1;
            counter.current()?;
            if counter.initial == -70 {
                return Err(Error::value("intentional enter failure"));
            }
        }
        Ok(this.into())
    }

    fn exit(this: NativeRef<'_, Self>) -> Result<(), Error> {
        let initial = {
            let mut counter = this.borrow_mut()?;
            counter.exits += 1;
            counter.initial
        };
        if std::env::var_os("XBN_TEST_SDK_DROPS").is_some() {
            eprintln!("exit:counter:{initial}");
        }
        Self::close(this)?;
        if initial == -80 {
            return Err(Error::value("intentional exit failure"));
        }
        Ok(())
    }

    // Test observations remain readable after close.
    fn enter_calls(this: NativeRef<'_, Self>) -> Result<i64, Error> {
        Ok(this.borrow()?.enters)
    }

    fn exit_calls(this: NativeRef<'_, Self>) -> Result<i64, Error> {
        Ok(this.borrow()?.exits)
    }

    fn cast_counter<'call>(
        this: NativeRef<'call, Self>,
    ) -> Result<NativeReturn<'call, Self>, Error> {
        // AliasCounter is the same Rust type but a different ABI token.
        // The runtime must refuse returning its borrowed alias as Counter.
        Ok(this.into())
    }
}

fn resource_drops() -> Result<i64, Error> {
    Ok(RESOURCE_DROPS.load(Ordering::Relaxed))
}

type AliasCounter = Counter;

fn new_alias_counter(initial: i64) -> Result<NativeOwned<AliasCounter>, Error> {
    Ok(NativeOwned::new(Counter::new(initial)))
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
    value.borrow()?.current()
}

fn counter_add(value: NativeRef<'_, Counter>, amount: i64) -> Result<i64, Error> {
    value.borrow_mut()?.apply(amount)
}

fn counter_conflict(
    first: NativeRef<'_, Counter>,
    second: NativeRef<'_, Counter>,
) -> Result<i64, Error> {
    // Two aliases may point to the same native object. Validate the borrow
    // before modifying either object.
    let mut first = first.borrow_mut()?;
    let second = second.borrow()?;
    first.apply(second.current()?)
}

fn counter_read_pair(
    first: NativeRef<'_, Counter>,
    second: NativeRef<'_, Counter>,
) -> Result<i64, Error> {
    let first = first.borrow()?;
    let second = second.borrow()?;
    checked_add(first.current()?, second.current()?)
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
    closed: bool,
}

impl Ticket {
    fn enter<'call>(this: NativeRef<'call, Self>) -> Result<NativeReturn<'call, Counter>, Error> {
        let ticket = this.borrow()?;
        if ticket.closed {
            return Err(Error::value("ticket closed"));
        }
        Ok(NativeOwned::new(Counter::new(ticket.serial)).into())
    }

    fn exit(this: NativeRef<'_, Self>) -> Result<(), Error> {
        Self::close(this)
    }

    fn close(this: NativeRef<'_, Self>) -> Result<(), Error> {
        this.borrow_mut()?.closed = true;
        Ok(())
    }

    fn is_closed(this: NativeRef<'_, Self>) -> Result<bool, Error> {
        Ok(this.borrow()?.closed)
    }
}

fn new_ticket(serial: i64) -> Result<NativeOwned<Ticket>, Error> {
    Ok(NativeOwned::new(Ticket {
        serial,
        closed: false,
    }))
}

// Context-manager-shaped methods do not imply the nominal interface.
struct CloseOnly(bool);

impl CloseOnly {
    fn close(this: NativeRef<'_, Self>) -> Result<(), Error> {
        this.borrow_mut()?.0 = true;
        Ok(())
    }

    fn is_closed(this: NativeRef<'_, Self>) -> Result<bool, Error> {
        Ok(this.borrow()?.0)
    }

    fn enter<'call>(this: NativeRef<'call, Self>) -> Result<NativeReturn<'call, Self>, Error> {
        Ok(this.into())
    }

    fn exit(this: NativeRef<'_, Self>) -> Result<(), Error> {
        Self::close(this)
    }
}

fn new_close_only() -> Result<NativeOwned<CloseOnly>, Error> {
    Ok(NativeOwned::new(CloseOnly(false)))
}

fn ticket_get(value: NativeRef<'_, Ticket>) -> Result<i64, Error> {
    Ok(value.borrow()?.serial)
}

#[cfg(feature = "read-only-negative")]
mod negative_native {
    use super::*;

    fn cannot_keep_return(value: NativeRef<'_, Counter>) -> NativeReturn<'static, Counter> {
        value.into()
    }

    fn cannot_send_return(value: NativeReturn<'_, Counter>) {
        fn requires_return_send<T: Send>(_: T) {}
        requires_return_send(value);
    }

    fn cannot_share_return(value: NativeReturn<'_, Counter>) {
        fn requires_return_sync<T: Sync>(_: T) {}
        requires_return_sync(value);
    }

    fn cannot_return_while_borrowed<'call>(
        value: NativeRef<'call, Counter>,
    ) -> Result<NativeReturn<'call, Counter>, Error> {
        let guard = value.borrow_mut()?;
        let result = value.into();
        drop(guard);
        Ok(result)
    }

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

static STREAM_CREATED: AtomicI64 = AtomicI64::new(0);
static STREAM_PULLS: AtomicI64 = AtomicI64::new(0);
static STREAM_DROPS: AtomicI64 = AtomicI64::new(0);

struct Tracked<I> {
    inner: I,
    id: i64,
    panic_on_drop: bool,
}

impl<I: Iterator> Iterator for Tracked<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        STREAM_PULLS.fetch_add(1, Ordering::Relaxed);
        self.inner.next()
    }
}

impl<I> Drop for Tracked<I> {
    fn drop(&mut self) {
        STREAM_DROPS.fetch_add(1, Ordering::Relaxed);
        if std::env::var_os("XBN_TEST_SDK_DROPS").is_some() {
            eprintln!("drop:stream:{}", self.id);
        }
        if self.panic_on_drop {
            panic!("intentional native iterator destructor panic");
        }
    }
}

fn tracked<T: 'static>(
    inner: impl Iterator<Item = Result<T, Error>> + 'static,
    id: i64,
    panic_on_drop: bool,
) -> NativeStream<T> {
    STREAM_CREATED.fetch_add(1, Ordering::Relaxed);
    NativeStream::new(Tracked {
        inner,
        id,
        panic_on_drop,
    })
}

fn stream_created() -> Result<i64, Error> {
    Ok(STREAM_CREATED.load(Ordering::Relaxed))
}

fn stream_pulls() -> Result<i64, Error> {
    Ok(STREAM_PULLS.load(Ordering::Relaxed))
}

fn stream_drops() -> Result<i64, Error> {
    Ok(STREAM_DROPS.load(Ordering::Relaxed))
}

fn stream_ints(start: i64, count: i64, mode: i64) -> Result<NativeStream<i64>, Error> {
    if count < 0 {
        return Err(Error::value("negative count"));
    }
    let source = (0..count).map(move |index| {
        if index == 1 {
            match mode {
                1 => return Err(Error::value("intentional native iterator error")),
                2 | 4 => panic!("intentional native iterator panic"),
                _ => {}
            }
        }
        start
            .checked_add(index)
            .ok_or_else(|| Error::value("stream integer overflow"))
    });
    Ok(tracked(source, start, mode == 3 || mode == 4))
}

fn fail_stream(mode: i64) -> Result<NativeStream<i64>, Error> {
    let _pending = tracked(std::iter::once(Ok(1i64)), -1, mode == 2);
    if mode != 0 {
        panic!("intentional stream factory panic");
    }
    Err(Error::value("intentional stream factory failure"))
}

fn stream_optional() -> Result<NativeStream<Option<i64>>, Error> {
    Ok(tracked(
        [None, Some(0), Some(7), None].into_iter().map(Ok),
        201,
        false,
    ))
}

fn stream_text() -> Result<NativeStream<String>, Error> {
    Ok(tracked(
        ["", "雪\0😀"].into_iter().map(|s| Ok(s.to_owned())),
        202,
        false,
    ))
}

fn stream_bytes() -> Result<NativeStream<Vec<u8>>, Error> {
    Ok(tracked(
        [b"".as_slice(), b"\0\xff"]
            .into_iter()
            .map(|v| Ok(v.to_vec())),
        203,
        false,
    ))
}

fn stream_flags() -> Result<NativeStream<bool>, Error> {
    Ok(tracked([false, true].into_iter().map(Ok), 204, false))
}

fn stream_octets() -> Result<NativeStream<u8>, Error> {
    Ok(tracked([0, 255].into_iter().map(Ok), 205, false))
}

fn stream_float() -> Result<NativeStream<f64>, Error> {
    Ok(tracked([1.5, f64::NAN].into_iter().map(Ok), 206, false))
}

fn stream_arrays() -> Result<NativeStream<Vec<i64>>, Error> {
    let source = (0..3).map(|i| Ok(if i == 0 { Vec::new() } else { vec![i, i + 1] }));
    Ok(tracked(source, 207, false))
}

fn stream_dicts(bad: bool) -> Result<NativeStream<Vec<(String, Vec<Option<i64>>)>>, Error> {
    let source = (0..2).map(move |i| {
        let mut value = vec![
            ("row".to_owned(), vec![Some(i), None]),
            ("雪".to_owned(), vec![]),
        ];
        if bad && i == 1 {
            value.push(value[0].clone());
        }
        Ok(value)
    });
    Ok(tracked(source, 208, false))
}

fn stream_matrices(bad: bool) -> Result<NativeStream<Array<i64, 2>>, Error> {
    let source = (0..2).map(move |i| {
        let mut value = Array {
            shape: [2, 2],
            elements: vec![i, i + 1, i + 2, i + 3],
        };
        if bad && i == 1 {
            value.elements.push(99);
        }
        Ok(value)
    });
    Ok(tracked(source, 209, false))
}

// Empty/zero owned values remain distinct from an optional null and EOF.
fn optional_value<T: 'static>(value: T) -> Result<NativeStream<Option<T>>, Error> {
    Ok(NativeStream::new(
        [None, Some(value), None].into_iter().map(Ok),
    ))
}

fn stream_optional_flags() -> Result<NativeStream<Option<bool>>, Error> {
    optional_value(false)
}

fn stream_optional_octets() -> Result<NativeStream<Option<u8>>, Error> {
    optional_value(255)
}

fn stream_optional_floats() -> Result<NativeStream<Option<f64>>, Error> {
    optional_value(1.5)
}

fn stream_optional_texts() -> Result<NativeStream<Option<String>>, Error> {
    optional_value(String::new())
}

fn stream_optional_buffers() -> Result<NativeStream<Option<Vec<u8>>>, Error> {
    optional_value(vec![])
}

fn stream_optional_arrays() -> Result<NativeStream<Option<Vec<i64>>>, Error> {
    optional_value(vec![7, 9])
}

fn stream_optional_matrices() -> Result<NativeStream<Option<Array<i64, 2>>>, Error> {
    optional_value(Array {
        shape: [1, 2],
        elements: vec![7, 9],
    })
}

fn stream_optional_dicts() -> Result<NativeStream<Option<Vec<(String, i64)>>>, Error> {
    optional_value(vec![("key".into(), 7)])
}

#[cfg(feature = "read-only-negative")]
mod negative_stream {
    use super::*;

    fn cannot_send_stream(value: NativeStream<i64>) {
        fn requires_stream_send<T: Send>(_: T) {}
        requires_stream_send(value);
    }

    fn cannot_share_stream(value: NativeStream<i64>) {
        fn requires_stream_sync<T: Sync>(_: T) {}
        requires_stream_sync(value);
    }

    fn cannot_capture_view(value: ArrayRef<'_, i64>) -> NativeStream<i64> {
        NativeStream::new(std::iter::once_with(move || value.get(0)))
    }

    fn cannot_capture_native(value: NativeRef<'_, Counter>) -> NativeStream<i64> {
        NativeStream::new(std::iter::once_with(move || value.borrow()?.current()))
    }
}
