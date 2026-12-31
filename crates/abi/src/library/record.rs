//! Borrowed scalar descriptors used for one native SDK return. This is a
//! versioned C layout, not the layout of an XBN or user-defined Rust record.
use std::marker::PhantomData;

pub const INT: u32 = 0;
pub const FLOAT: u32 = 1;
pub const BOOL: u32 = 2;
pub const BYTE: u32 = 3;
pub const TEXT: u32 = 4;
pub const BYTES: u32 = 5;
pub const RECORD: u32 = 6;

/// Preorder entry. A record carries its immediate field count; a leaf
/// carries scalar bits or a byte length. A byte pointer is borrowed for the
/// duration of the call. No language-managed pointers appear in this array.
#[repr(C)]
pub struct Field<'a> {
    kind: u32,
    bits: u64,
    ptr: *const u8,
    borrowed: PhantomData<&'a [u8]>,
}

impl<'a> Field<'a> {
    pub fn kind(&self) -> u32 {
        self.kind
    }
    pub fn bits(&self) -> u64 {
        self.bits
    }
    pub fn ptr(&self) -> *const u8 {
        self.ptr
    }
    pub fn scalar(kind: u32, bits: u64) -> Self {
        Self {
            kind,
            bits,
            ptr: std::ptr::null(),
            borrowed: PhantomData,
        }
    }
    pub fn record(count: usize) -> Self {
        Self::scalar(RECORD, count as u64)
    }
    pub fn int(value: i64) -> Self {
        Self::scalar(INT, value as u64)
    }
    pub fn float(value: f64) -> Self {
        Self::scalar(FLOAT, value.to_bits())
    }
    pub fn boolean(value: bool) -> Self {
        Self::scalar(BOOL, u64::from(value))
    }
    pub fn byte(value: u8) -> Self {
        Self::scalar(BYTE, u64::from(value))
    }
    fn view(kind: u32, bytes: &'a [u8]) -> Self {
        Self {
            kind,
            bits: bytes.len() as u64,
            ptr: bytes.as_ptr(),
            borrowed: PhantomData,
        }
    }
    pub fn text(value: &'a str) -> Self {
        Self::view(TEXT, value.as_bytes())
    }
    pub fn bytes(value: &'a [u8]) -> Self {
        Self::view(BYTES, value)
    }
}
