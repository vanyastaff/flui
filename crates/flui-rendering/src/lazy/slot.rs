//! The position of a lazy child in its parent data: [`LazySlot::stamp`] writes it and
//! [`lazy_slot_of`] reads it back.

use super::{CellIndex, LazyKey};
use crate::parent_data::{ParentData, SliverMultiBoxAdaptorParentData, SliverSlot};
use crate::pipeline::ParentDataSlot;

/// The position a lazy host gave a child, carried down to the child's render object.
#[expect(
    clippy::exhaustive_enums,
    reason = "one variant for each implementation of the sealed `LazyKey`: a match that names \
              every key stops compiling when a key is added, which is the reader it has to reach"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LazySlot {
    /// The index of a list's or a grid's child, with its place in the semantic set.
    Index(SliverSlot),
    /// The cell of a two-axis viewport.
    Cell(CellIndex),
}

const _: () = assert!(size_of::<Option<LazySlot>>() == 3 * size_of::<usize>());

impl LazySlot {
    /// Writes the position into the parent data of a lazy child: in place when the data is of
    /// this slot's kind, which keeps what the parent's layout wrote there, and as new data of
    /// that kind otherwise.
    pub fn stamp(self, data: &mut ParentDataSlot<'_>) {
        match self {
            Self::Index(slot) => {
                if let Some(held) = data.downcast_mut::<SliverMultiBoxAdaptorParentData>() {
                    held.index = slot.logical;
                    held.semantic_index = slot.semantic;
                } else {
                    data.set(Box::new(
                        SliverMultiBoxAdaptorParentData::with_semantic_index(
                            slot.logical,
                            slot.semantic,
                        ),
                    ));
                }
            }
            Self::Cell(cell) => {
                if let Some(held) = data.downcast_mut::<CellParentData>() {
                    held.cell = cell;
                } else {
                    data.set(Box::new(CellParentData { cell }));
                }
            }
        }
    }

    /// The child's place among the members of its host's semantic set; `None` for a child that
    /// is no member, and for a cell, which publishes its row and column.
    pub(crate) const fn position_in_set(self) -> Option<usize> {
        match self {
            Self::Index(slot) => slot.semantic,
            Self::Cell(_) => None,
        }
    }
}

/// The slot `data` carries, when it is the parent data of a lazy child.
#[must_use]
pub fn lazy_slot_of(data: &dyn ParentData) -> Option<LazySlot> {
    if let Some(child) = data.downcast_ref::<SliverMultiBoxAdaptorParentData>() {
        return Some(LazySlot::Index(SliverSlot {
            logical: child.index,
            semantic: child.semantic_index,
        }));
    }
    data.downcast_ref::<CellParentData>()
        .map(|child| LazySlot::Cell(child.cell))
}

/// Parent data a lazy object reads a child's key from.
pub trait LazyParentData: ParentData {
    /// The key of the object's children.
    type Key: LazyKey;

    /// The key of the child this data belongs to.
    fn key(&self) -> Self::Key;
}

impl LazyParentData for SliverMultiBoxAdaptorParentData {
    type Key = usize;

    fn key(&self) -> usize {
        self.index
    }
}

/// Parent data of a cell of a two-axis viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CellParentData {
    /// Where the cell sits in the table.
    pub cell: CellIndex,
}

impl CellParentData {
    /// The data of the child at `cell`.
    #[must_use]
    pub const fn new(cell: CellIndex) -> Self {
        Self { cell }
    }
}

/// The first cell, which a layout context installs before a host stamps the position.
impl Default for CellParentData {
    fn default() -> Self {
        Self {
            cell: CellIndex { row: 0, column: 0 },
        }
    }
}

impl ParentData for CellParentData {}

impl LazyParentData for CellParentData {
    type Key = CellIndex;

    fn key(&self) -> CellIndex {
        self.cell
    }
}
