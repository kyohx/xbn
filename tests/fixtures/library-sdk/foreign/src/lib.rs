use xb_library_sdk::{Error, NativeOwned, NativeRef};
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

struct Counter(i64);

fn new_counter(initial: i64) -> Result<NativeOwned<Counter>, Error> {
    Ok(NativeOwned::new(Counter(initial)))
}

fn counter_get(value: NativeRef<'_, Counter>) -> Result<i64, Error> {
    Ok(value.borrow()?.0)
}
