/// Invalidation bits set by DOM mutations.
///
/// Consumers take the accumulated flags with
/// [`Document::take_dirty`](crate::Document::take_dirty) and recompute only the
/// affected stage instead of rebuilding the whole pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DirtyFlags(u8);

impl DirtyFlags {
    /// No pending work.
    pub const CLEAN: Self = Self(0);
    /// Computed style may have changed.
    pub const STYLE: Self = Self(1 << 0);
    /// Box tree or geometry may have changed.
    pub const LAYOUT: Self = Self(1 << 1);
    /// Pixels or display list may have changed.
    pub const PAINT: Self = Self(1 << 2);
    /// All stages are dirty.
    pub const ALL: Self = Self(Self::STYLE.0 | Self::LAYOUT.0 | Self::PAINT.0);

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    pub(crate) fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}
