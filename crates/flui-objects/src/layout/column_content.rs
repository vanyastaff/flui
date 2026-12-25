//! WIP: [`ColumnContent`], the widths of the widest content of a table's columns, shared by tables
//! of one row each.

use std::cell::{Cell, RefCell};

use flui_foundation::RenderId;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use super::tracks::IntrinsicQuery;

/// The content widths the measuring tables of a group found, and the tables that lay out by them.
#[derive(Debug, Default)]
pub struct ColumnContent {
    /// Per column, the largest minimum and the largest maximum intrinsic width.
    extents: RefCell<Vec<[f64; 2]>>,
    grew: Cell<bool>,
    readers: RefCell<Vec<LocalRenderInvalidationHandle>>,
}

impl ColumnContent {
    pub(crate) fn read(&self, column: usize, kind: IntrinsicQuery) -> f64 {
        self.extents
            .borrow()
            .get(column)
            .map_or(0.0, |extents| extents[kind as usize])
    }

    pub(crate) fn raise(&self, column: usize, kind: IntrinsicQuery, extent: f64) -> f64 {
        let mut extents = self.extents.borrow_mut();
        if extents.len() <= column {
            extents.resize(column + 1, [0.0; 2]);
        }
        let held = &mut extents[column][kind as usize];
        if extent > *held {
            *held = extent;
            self.grew.set(true);
        }
        *held
    }

    /// Marks every reader for layout if a column grew since the last call.
    pub(crate) fn publish(&self) {
        if self.grew.replace(false) {
            let readers = self.readers.borrow().clone();
            for reader in readers {
                let _gone = reader.request_update(flui_rendering::RenderUpdateImpact::LAYOUT);
            }
        }
    }

    pub(crate) fn watch(&self, reader: LocalRenderInvalidationHandle) {
        self.readers.borrow_mut().push(reader);
    }

    pub(crate) fn unwatch(&self, id: RenderId) {
        self.readers.borrow_mut().retain(|reader| reader.id() != id);
    }
}
