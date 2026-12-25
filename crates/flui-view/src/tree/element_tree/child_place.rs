//! Where a child goes under its parent.

use flui_rendering::parent_data::LazySlot;

/// Where a child goes under its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChildPlace {
    /// The child's index among the children of a parent that lists them.
    Dense(usize),
    /// The position a lazy host gives. The child's tree slot is 0: the host answers its position
    /// (`ElementBase::lazy_slot_of`).
    Lazy(LazySlot),
}

impl ChildPlace {
    /// The slot the child's node holds and its events name.
    pub(crate) const fn tree_slot(self) -> usize {
        match self {
            Self::Dense(slot) => slot,
            Self::Lazy(_) => 0,
        }
    }

    /// The position under a lazy host.
    pub(crate) const fn lazy_slot(self) -> Option<LazySlot> {
        match self {
            Self::Dense(_) => None,
            Self::Lazy(slot) => Some(slot),
        }
    }
}
