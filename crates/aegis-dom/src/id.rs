use std::fmt;

/// Handle to a node in a [`crate::Document`] arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl NodeId {
    pub(crate) const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// Arena slot index. Only meaningful together with [`NodeId::generation`].
    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }

    /// Generation of the node that occupied the slot when this handle was made.
    #[must_use]
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "node({}v{})", self.index, self.generation)
    }
}
