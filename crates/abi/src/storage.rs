//! Copy policy and GC hints shared by generated code and the runtime.

#[repr(i64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageKind {
    Immediate = 0,
    Reference = 1,
    Record = 2,
    Optional = 3,
}

impl StorageKind {
    pub const fn word(self) -> i64 {
        self as i64
    }

    #[inline]
    const fn from_word(word: i64) -> Self {
        match word {
            x if x == Self::Immediate.word() => Self::Immediate,
            x if x == Self::Reference.word() => Self::Reference,
            x if x == Self::Record.word() => Self::Record,
            x if x == Self::Optional.word() => Self::Optional,
            _ => panic!("invalid storage kind"),
        }
    }

    pub const fn is_managed(self) -> bool {
        !matches!(self, Self::Immediate)
    }

    pub const fn element(self) -> ElementStorage {
        ElementStorage(self.word())
    }
}

/// Collection elements and record fields can be proven unable to lead back to
/// their container. Older objects omit the hint and remain conservative.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementStorage(i64);

impl ElementStorage {
    const LEAF: i64 = 4;

    pub const fn from_word(word: i64) -> Self {
        Self(word)
    }

    pub const fn word(self) -> i64 {
        self.0
    }

    pub const fn as_leaf(self) -> Self {
        if self.is_managed() {
            Self(self.0 | Self::LEAF)
        } else {
            self
        }
    }

    #[inline]
    pub const fn kind(self) -> StorageKind {
        StorageKind::from_word(self.0 & !Self::LEAF)
    }

    pub const fn is_optional(self) -> bool {
        (self.0 & !Self::LEAF) == StorageKind::Optional.word()
    }

    pub const fn is_managed(self) -> bool {
        self.0 != StorageKind::Immediate.word()
    }

    pub const fn can_hold_cycle(self) -> bool {
        self.is_managed() && self.0 & Self::LEAF == 0
    }
}

/// The frame's GC hint is independent of the ownership of the yielded value.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamStorage(i64);

impl StreamStorage {
    const LEAF_FRAME: i64 = 1 << 8;

    pub const fn new(yielded: StorageKind, frame_may_cycle: bool) -> Self {
        Self(yielded.word() | if frame_may_cycle { 0 } else { Self::LEAF_FRAME })
    }

    pub const fn from_word(word: i64) -> Self {
        Self(word)
    }

    pub const fn word(self) -> i64 {
        self.0
    }

    #[inline]
    pub const fn yielded(self) -> StorageKind {
        StorageKind::from_word(self.0 & !Self::LEAF_FRAME)
    }

    pub const fn frame_may_cycle(self) -> bool {
        self.0 & Self::LEAF_FRAME == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_words_match_legacy_abi() {
        for (kind, bare, leaf) in [
            (StorageKind::Immediate, 0, 0),
            (StorageKind::Reference, 1, 5),
            (StorageKind::Record, 2, 6),
            (StorageKind::Optional, 3, 7),
        ] {
            assert_eq!(kind.word(), bare);
            assert_eq!(kind.element().word(), bare);
            assert_eq!(kind.element().as_leaf().word(), leaf);
            for word in [bare, leaf] {
                let element = ElementStorage::from_word(word);
                assert_eq!(element.kind(), kind);
                assert_eq!(element.is_optional(), bare == 3);
                assert_eq!(element.is_managed(), bare != 0);
                assert_eq!(element.can_hold_cycle(), word == bare && bare != 0);
            }
            for (word, may_cycle) in [(bare, true), (256 + bare, false)] {
                assert_eq!(StreamStorage::new(kind, may_cycle).word(), word);
                let stream = StreamStorage::from_word(word);
                assert_eq!(stream.yielded(), kind);
                assert_eq!(stream.frame_may_cycle(), may_cycle);
            }
        }
    }
}
