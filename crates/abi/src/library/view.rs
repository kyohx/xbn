//! Borrowed SDK views. Managed words stay in the executable; the safe SDK
//! wrapper exposes only call-scoped typed accessors.
pub const ARRAY: u32 = 0;
pub const DICT: u32 = 1;
pub const RECORD: u32 = 2;
pub const OPTIONAL: u32 = 3;
pub const BYTES: u32 = 4;

pub const ABSENT: i32 = 4;
pub const END: i32 = 5;

// Conservative fixed Rust adapter estimate, checked against actual layouts
// by SDK tests on every supported platform. Matrix dimensions add words.
pub const FIXED_VIEW_WORDS: usize = 12;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Slot {
    pub word: i64,
    pub storage: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Info {
    pub count: usize,
    pub rank: usize,
    pub first_storage: u32,
    pub second_storage: u32,
}
