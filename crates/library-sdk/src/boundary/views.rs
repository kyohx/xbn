//! A callback's safe views never own XBN allocations individually. The
//! compiler owns its argument roots for the synchronous call, and the scope
//! forbids escaping views, mutation and callbacks into XBN.
use super::{Decoder, Error, copy_argument};
use std::{ffi::c_void, marker::PhantomData, rc::Rc};
use xb_abi::library::{copy, record::Field, view};

type ReadCopy = unsafe extern "C" fn(
    i64,
    *const u8,
    usize,
    unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i32,
    *mut c_void,
) -> i32;

/// Internal function table supplied by generated native exports. Runtime
/// dependencies remain in the wrappers that actually use the view ABI.
#[derive(Clone, Copy)]
pub struct ViewServices {
    pub info: unsafe extern "C" fn(i64, u32, *mut view::Info) -> i32,
    pub at: unsafe extern "C" fn(i64, u32, usize, *mut view::Slot) -> i32,
    pub dim: unsafe extern "C" fn(i64, usize, *mut usize) -> i32,
    pub entry: unsafe extern "C" fn(i64, usize, *mut view::Slot, *mut view::Slot) -> i32,
    pub lookup: unsafe extern "C" fn(i64, *const Field<'_>, *mut view::Slot) -> i32,
    pub snapshot: ReadCopy,
}

pub struct ViewContext {
    services: ViewServices,
    // Neither a context nor any reference to it can move to another thread.
    _thread: PhantomData<Rc<()>>,
}

/// # Safety
/// The services are the matching runtime's nonmutating entries and the
/// compiler retains all argument roots until f returns. No reentry or
/// mutation of those roots can occur. T cannot contain a call-scoped view.
pub unsafe fn with_views<T>(
    services: ViewServices,
    f: impl for<'call> FnOnce(&'call ViewContext) -> Result<T, Error>,
) -> Result<T, Error> {
    let ctx = ViewContext {
        services,
        _thread: PhantomData,
    };
    f(&ctx)
}

fn invalid() -> Error {
    Error::value("invalid Rust SDK view (type, index or layout)")
}

fn check(status: i32) -> Result<(), Error> {
    if status == copy::OK {
        Ok(())
    } else {
        Err(invalid())
    }
}

impl ViewContext {
    fn info(&self, word: i64, kind: u32) -> Result<view::Info, Error> {
        if word == 0 {
            return Err(invalid());
        }
        let mut info = view::Info::default();
        check(unsafe { (self.services.info)(word, kind, &mut info) })?;
        Ok(info)
    }

    fn at(&self, word: i64, kind: u32, index: usize) -> Result<view::Slot, Error> {
        let mut slot = view::Slot::default();
        check(unsafe { (self.services.at)(word, kind, index, &mut slot) })?;
        Ok(slot)
    }

    fn snapshot<T>(&self, word: i64, schema: &[u8], decode: DecodeOwned<T>) -> Result<T, Error> {
        // The runtime creates a bounded owned packet only for this explicit
        // operation. It checks cycles before a value can be published.
        unsafe { copy_argument(word, schema, self.services.snapshot, decode) }
    }
}

/// The owned Rust representation used when a collection view is explicitly
/// copied. Generated record types implement this too.
#[doc(hidden)]
pub trait ViewValue {
    type Owned;
}
macro_rules! immediate {
    ($($t:ty),*) => { $(impl ViewValue for $t { type Owned = $t; })* };
}
immediate!(i64, f64, bool, u8, String);
impl<T: ViewValue> ViewValue for Option<T> {
    type Owned = Option<T::Owned>;
}
impl<T: ViewValue> ViewValue for Box<T> {
    type Owned = Box<T::Owned>;
}

type DecodeView<'call, T> = fn(ViewDecoder<'call>) -> Result<T, Error>;
type DecodeOwned<T> = fn(&mut Decoder<'_>) -> Result<T, Error>;

/// Internal typed slot decoder. Its private context is the only lifetime
/// source for the views; safe callbacks never receive raw slots.
pub struct ViewDecoder<'call> {
    ctx: &'call ViewContext,
    slot: view::Slot,
    depth: usize,
}

impl<'call> ViewDecoder<'call> {
    /// # Safety
    /// word is a compiler-owned live argument of the specified storage kind.
    pub unsafe fn root(ctx: &'call ViewContext, word: i64, storage: u32) -> Self {
        Self {
            ctx,
            slot: view::Slot { word, storage },
            depth: 0,
        }
    }

    fn child(&self, slot: view::Slot) -> Result<Self, Error> {
        // Only eager field/optional decoding uses this depth. A user may
        // take any finite number of separate read-only reference steps.
        if self.depth + 1 >= copy::MAX_DEPTH {
            return Err(Error::value(
                "Rust SDK eager value decoding exceeds its depth limit",
            ));
        }
        Ok(Self {
            ctx: self.ctx,
            slot,
            depth: self.depth + 1,
        })
    }

    fn storage(&self, storage: u32) -> Result<i64, Error> {
        if self.slot.storage != storage {
            Err(invalid())
        } else {
            Ok(self.slot.word)
        }
    }

    pub fn int(self) -> Result<i64, Error> {
        self.storage(0)
    }
    pub fn float(self) -> Result<f64, Error> {
        Ok(f64::from_bits(self.storage(0)? as u64))
    }
    pub fn boolean(self) -> Result<bool, Error> {
        super::boolean(self.storage(0)?)
    }
    pub fn byte(self) -> Result<u8, Error> {
        super::byte(self.storage(0)?)
    }
    pub fn text(self) -> Result<String, Error> {
        // Immutable text is copied only when this particular value is read.
        unsafe { super::string(self.storage(1)?) }
    }

    pub fn bytes(self) -> Result<BytesRef<'call>, Error> {
        let word = self.storage(1)?;
        let count = self.ctx.info(word, view::BYTES)?.count;
        Ok(BytesRef {
            ctx: self.ctx,
            word,
            len: count,
        })
    }

    pub fn optional<T>(
        self,
        decode: impl FnOnce(Self) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        let word = self.storage(3)?;
        if word == 0 {
            return Ok(None);
        }
        let slot = self.ctx.at(word, view::OPTIONAL, 0)?;
        decode(self.child(slot)?).map(Some)
    }

    pub fn record<T>(
        self,
        fields: usize,
        decode: impl FnOnce(Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let word = self.storage(2)?;
        if self.ctx.info(word, view::RECORD)?.count != fields {
            return Err(invalid());
        }
        decode(self)
    }

    pub fn field<T>(
        &self,
        index: usize,
        decode: impl FnOnce(Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let word = self.storage(2)?;
        let slot = self.ctx.at(word, view::RECORD, index)?;
        decode(self.child(slot)?)
    }

    pub fn array<T: ViewValue>(
        self,
        storage: u32,
        schema: &'static [u8],
        decode: DecodeView<'call, T>,
        copy: DecodeOwned<Vec<T::Owned>>,
    ) -> Result<ArrayRef<'call, T>, Error> {
        Ok(ArrayRef {
            inner: self.matrix(storage, schema, decode, copy)?,
        })
    }

    fn matrix<T: ViewValue, O, const N: usize>(
        self,
        storage: u32,
        schema: &'static [u8],
        decode: DecodeView<'call, T>,
        copy: DecodeOwned<O>,
    ) -> Result<ArrayView<'call, T, O, N>, Error> {
        let word = self.storage(1)?;
        let info = self.ctx.info(word, view::ARRAY)?;
        if info.rank != N || info.first_storage != storage {
            return Err(invalid());
        }
        let mut shape = [0; N];
        for (i, dim) in shape.iter_mut().enumerate() {
            check(unsafe { (self.ctx.services.dim)(word, i, dim) })?;
        }
        if copy::element_count(&shape).map_err(|_| invalid())? != info.count {
            return Err(invalid());
        }
        Ok(ArrayView {
            ctx: self.ctx,
            word,
            shape,
            len: info.count,
            schema,
            decode,
            copy,
        })
    }

    pub fn rectangular<T: ViewValue, const N: usize>(
        self,
        storage: u32,
        schema: &'static [u8],
        decode: DecodeView<'call, T>,
        copy: DecodeOwned<super::Array<T::Owned, N>>,
    ) -> Result<MatrixRef<'call, T, N>, Error> {
        Ok(MatrixRef {
            inner: self.matrix(storage, schema, decode, copy)?,
        })
    }

    pub fn dict<K: DictKey + ViewValue, V: ViewValue>(
        self,
        ks: u32,
        vs: u32,
        schema: &'static [u8],
        key: DecodeView<'call, K>,
        value: DecodeView<'call, V>,
        copy: DecodeOwned<Vec<(K::Owned, V::Owned)>>,
    ) -> Result<DictRef<'call, K, V>, Error> {
        let word = self.storage(1)?;
        let info = self.ctx.info(word, view::DICT)?;
        if info.first_storage != ks || info.second_storage != vs {
            return Err(invalid());
        }
        Ok(DictRef {
            ctx: self.ctx,
            word,
            len: info.count,
            schema,
            key,
            value,
            copy,
        })
    }
}

struct ArrayView<'call, T, O, const N: usize> {
    ctx: &'call ViewContext,
    word: i64,
    shape: [usize; N],
    len: usize,
    schema: &'static [u8],
    decode: DecodeView<'call, T>,
    copy: DecodeOwned<O>,
}
impl<'call, T, O, const N: usize> ArrayView<'call, T, O, N> {
    fn get(&self, index: usize) -> Result<T, Error> {
        if index >= self.len {
            return Err(invalid());
        }
        let slot = self.ctx.at(self.word, view::ARRAY, index)?;
        (self.decode)(ViewDecoder {
            ctx: self.ctx,
            slot,
            depth: 0,
        })
    }
    fn to_owned(&self) -> Result<O, Error> {
        self.ctx.snapshot(self.word, self.schema, self.copy)
    }
}

/// Read-only, call-scoped XBN array. No materialization is performed on open.
pub struct ArrayRef<'call, T: ViewValue> {
    inner: ArrayView<'call, T, Vec<T::Owned>, 1>,
}
impl<T: ViewValue> ViewValue for ArrayRef<'_, T> {
    type Owned = Vec<T::Owned>;
}
impl<'call, T: ViewValue> ArrayRef<'call, T> {
    pub fn len(&self) -> usize {
        self.inner.len
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, index: usize) -> Result<T, Error> {
        self.inner.get(index)
    }
    pub fn iter(&self) -> impl Iterator<Item = Result<T, Error>> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
    pub fn to_owned(&self) -> Result<Vec<T::Owned>, Error> {
        self.inner.to_owned()
    }
}

/// Read-only, call-scoped rectangular XBN array, with row-major iteration.
pub struct MatrixRef<'call, T: ViewValue, const N: usize> {
    inner: ArrayView<'call, T, super::Array<T::Owned, N>, N>,
}
impl<T: ViewValue, const N: usize> ViewValue for MatrixRef<'_, T, N> {
    type Owned = super::Array<T::Owned, N>;
}
impl<'call, T: ViewValue, const N: usize> MatrixRef<'call, T, N> {
    pub fn len(&self) -> usize {
        self.inner.len
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn shape(&self) -> [usize; N] {
        self.inner.shape
    }
    pub fn get(&self, indices: [usize; N]) -> Result<T, Error> {
        let mut flat = 0usize;
        for (i, n) in indices.into_iter().zip(self.inner.shape) {
            if i >= n {
                return Err(invalid());
            }
            flat = flat
                .checked_mul(n)
                .and_then(|v| v.checked_add(i))
                .ok_or_else(invalid)?;
        }
        self.inner.get(flat)
    }
    pub fn iter(&self) -> impl Iterator<Item = Result<T, Error>> + '_ {
        (0..self.len()).map(|i| self.inner.get(i))
    }
    pub fn to_owned(&self) -> Result<super::Array<T::Owned, N>, Error> {
        self.inner.to_owned()
    }
}

mod keys {
    pub trait Sealed {}
    impl Sealed for i64 {}
    impl Sealed for bool {}
    impl Sealed for u8 {}
    impl Sealed for String {}
}
/// XBN's supported dictionary key representation.
#[doc(hidden)]
pub trait DictKey: keys::Sealed {
    fn field(&self) -> Field<'_>;
}
impl DictKey for i64 {
    fn field(&self) -> Field<'_> {
        Field::int(*self)
    }
}
impl DictKey for bool {
    fn field(&self) -> Field<'_> {
        Field::boolean(*self)
    }
}
impl DictKey for u8 {
    fn field(&self) -> Field<'_> {
        Field::byte(*self)
    }
}
impl DictKey for String {
    fn field(&self) -> Field<'_> {
        Field::text(self)
    }
}

/// Read-only dictionary view. Iteration preserves XBN insertion order.
pub struct DictRef<'call, K: DictKey + ViewValue, V: ViewValue> {
    ctx: &'call ViewContext,
    word: i64,
    len: usize,
    schema: &'static [u8],
    key: DecodeView<'call, K>,
    value: DecodeView<'call, V>,
    copy: DecodeOwned<Vec<(K::Owned, V::Owned)>>,
}
impl<K: DictKey + ViewValue, V: ViewValue> ViewValue for DictRef<'_, K, V> {
    type Owned = Vec<(K::Owned, V::Owned)>;
}
impl<'call, K: DictKey + ViewValue, V: ViewValue> DictRef<'call, K, V> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, key: &K) -> Result<Option<V>, Error> {
        let field = key.field();
        let mut slot = view::Slot::default();
        let status = unsafe { (self.ctx.services.lookup)(self.word, &field, &mut slot) };
        if status == view::ABSENT {
            return Ok(None);
        }
        check(status)?;
        (self.value)(ViewDecoder {
            ctx: self.ctx,
            slot,
            depth: 0,
        })
        .map(Some)
    }
    pub fn iter(&self) -> impl Iterator<Item = Result<(K, V), Error>> + '_ {
        let mut index = 0usize;
        let mut done = false;
        std::iter::from_fn(move || {
            loop {
                if done {
                    return None;
                }
                let mut k = view::Slot::default();
                let mut v = view::Slot::default();
                let status = unsafe { (self.ctx.services.entry)(self.word, index, &mut k, &mut v) };
                match status {
                    view::END => {
                        done = true;
                        return None;
                    }
                    view::ABSENT => {
                        index += 1;
                        continue;
                    }
                    copy::OK => {
                        index += 1;
                        let pair = (|| {
                            Ok((
                                (self.key)(ViewDecoder {
                                    ctx: self.ctx,
                                    slot: k,
                                    depth: 0,
                                })?,
                                (self.value)(ViewDecoder {
                                    ctx: self.ctx,
                                    slot: v,
                                    depth: 0,
                                })?,
                            ))
                        })();
                        if pair.is_err() {
                            done = true;
                        }
                        return Some(pair);
                    }
                    _ => {
                        done = true;
                        return Some(Err(invalid()));
                    }
                }
            }
        })
    }
    pub fn to_owned(&self) -> Result<Vec<(K::Owned, V::Owned)>, Error> {
        self.ctx.snapshot(self.word, self.schema, self.copy)
    }
}

/// Read-only byte buffer view; neither a slice nor a native pointer escapes.
pub struct BytesRef<'call> {
    ctx: &'call ViewContext,
    word: i64,
    len: usize,
}
impl ViewValue for BytesRef<'_> {
    type Owned = Vec<u8>;
}
impl BytesRef<'_> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, index: usize) -> Result<u8, Error> {
        if index >= self.len {
            return Err(invalid());
        }
        let slot = self.ctx.at(self.word, view::BYTES, index)?;
        ViewDecoder {
            ctx: self.ctx,
            slot,
            depth: 0,
        }
        .byte()
    }
    pub fn iter(&self) -> impl Iterator<Item = Result<u8, Error>> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
    pub fn to_owned(&self) -> Result<Vec<u8>, Error> {
        // A byte buffer has no child values or cycles. The compiler keeps
        // its root alive and the call scope forbids mutation or reentry.
        // Copy the existing runtime view once rather than making a packet.
        unsafe { copy_byte_buffer(self.word, self.len, super::xbn_sdk_v1_read_bytes) }
    }
}

/// # Safety
/// word is a live bytes value retained for this call. read returns a valid
/// runtime-owned byte view for that word; no mutation or reentry may occur
/// before the bytes are copied. The pointer never leaves this function.
unsafe fn copy_byte_buffer(
    word: i64,
    expected_len: usize,
    read: unsafe extern "C" fn(i64, u32, *mut *const u8, *mut usize) -> i32,
) -> Result<Vec<u8>, Error> {
    // Preserve the previous snapshot limit, including its 64-bit length.
    let limit = || Error::value("Rust SDK value copy exceeds its size or depth limit");
    if expected_len > copy::MAX_COPY_BYTES - size_of::<u64>() {
        return Err(limit());
    }
    let mut ptr = std::ptr::null();
    let mut len = 0;
    if unsafe { read(word, 1, &mut ptr, &mut len) } != 0
        || len != expected_len
        || (len != 0 && ptr.is_null())
    {
        return Err(invalid());
    }
    let mut owned = Vec::new();
    owned.try_reserve_exact(len).map_err(|_| limit())?;
    if len != 0 {
        owned.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    }
    Ok(owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_snapshot_uses_one_owned_copy_and_keeps_wire_limits() {
        static BYTES: [u8; 3] = [0, 255, 1];
        unsafe extern "C" fn read(
            word: i64,
            kind: u32,
            ptr: *mut *const u8,
            len: *mut usize,
        ) -> i32 {
            assert_eq!(kind, 1);
            let (data, size) = match word {
                0 => return 1,
                1 => (BYTES.as_ptr(), BYTES.len()),
                2 => (std::ptr::null(), 0),
                3 => (std::ptr::null(), 3),
                _ => return 1,
            };
            unsafe {
                ptr.write(data);
                len.write(size);
            }
            0
        }
        let copy = |word, len| unsafe { copy_byte_buffer(word, len, read) };
        let mut owned = copy(1, 3).unwrap();
        owned[0] = 9;
        assert_eq!(copy(1, 3).unwrap(), BYTES);
        assert!(copy(2, 0).unwrap().is_empty());
        assert!(copy(1, 2).is_err());
        assert!(copy(3, 3).is_err());
        assert!(copy(0, 0).is_err());
        // A large length is rejected before reading any runtime buffer.
        let cap = copy::MAX_COPY_BYTES - size_of::<u64>();
        assert!(
            copy(1, cap + 1)
                .unwrap_err()
                .message
                .contains("size or depth limit")
        );
        assert!(
            !copy(1, cap)
                .unwrap_err()
                .message
                .contains("size or depth limit")
        );
    }

    #[test]
    fn declaration_budget_bounds_the_view_handles() {
        use std::mem::size_of;
        let words = view::FIXED_VIEW_WORDS * size_of::<usize>();
        assert!(size_of::<ArrayRef<i64>>() <= words);
        assert!(size_of::<DictRef<String, ArrayRef<i64>>>() <= words);
        assert!(size_of::<MatrixRef<i64, 128>>() <= words + 128 * size_of::<usize>());
        assert!(size_of::<BytesRef>() <= 3 * size_of::<usize>());
        assert!(size_of::<Option<ArrayRef<i64>>>() <= words + size_of::<usize>());
    }
}
