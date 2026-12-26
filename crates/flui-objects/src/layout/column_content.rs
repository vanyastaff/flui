//! The content widths of the columns a group of tables shares (ADR-0538 §3).

use std::cell::{Cell, RefCell};

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use smallvec::SmallVec;

use super::tracks::{INLINE_TRACKS, IntrinsicQuery};

/// The largest extent of a cell that counts as a width: past it, neighbouring floating point
/// numbers are more than a pixel apart. The sum of any columns within it is finite.
const WIDEST_CELL: f64 = 9_007_199_254_740_992.0;

/// What a cell that answers `extent` adds to a shared column: nothing for an extent no column can
/// have.
pub(super) fn shared_extent(extent: f64) -> f64 {
    if (0.0..=WIDEST_CELL).contains(&extent) {
        extent
    } else {
        0.0
    }
}

/// The widest intrinsic widths of one column's cells.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct ContentWidth {
    min: f64,
    max: f64,
}

/// The content widths of the columns of one table or of a group, by column.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ContentWidths(SmallVec<[ContentWidth; INLINE_TRACKS]>);

impl ContentWidths {
    /// The widest answer to `kind` of the cells of `column`, zero for one never measured.
    fn get(&self, column: usize, kind: IntrinsicQuery) -> f64 {
        let width = self.0.get(column).copied().unwrap_or_default();
        match kind {
            IntrinsicQuery::Min => width.min,
            IntrinsicQuery::Max => width.max,
        }
    }

    /// Widens `column` to `extent` for `kind`, and answers whether it grew.
    pub(super) fn widen(&mut self, column: usize, kind: IntrinsicQuery, extent: f64) -> bool {
        if extent <= self.get(column, kind) {
            return false;
        }
        if self.0.len() <= column {
            self.0.resize(column + 1, ContentWidth::default());
        }
        let width = &mut self.0[column];
        match kind {
            IntrinsicQuery::Min => width.min = extent,
            IntrinsicQuery::Max => width.max = extent,
        }
        true
    }
}

/// The content widths of the columns that several [`RenderTable`](super::RenderTable)s lay out by,
/// so that tables of one row each stay one table: every table that is given the same width and
/// resolves the same track sizes gets the same columns.
///
/// While it is open, each table that is laid out widens it by its own cells, and marks the others
/// for layout when a column grew. Once it is [closed](Self::close), a table asks none of its cells
/// for an intrinsic width.
///
/// The tables of one record are in one render tree.
pub struct ColumnContent {
    widths: RefCell<ContentWidths>,
    open: Cell<bool>,
    /// The attached tables that lay out by this record.
    tables: RefCell<Vec<LocalRenderInvalidationHandle>>,
}

impl ColumnContent {
    /// An open record of columns no cell was measured for.
    #[must_use]
    pub fn new() -> Self {
        Self {
            widths: RefCell::default(),
            open: Cell::new(true),
            tables: RefCell::default(),
        }
    }

    /// No later cell widens a column.
    pub fn close(&self) {
        self.open.set(false);
    }

    /// Whether the cells of a table laid out now widen the columns.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    /// The widest answer to `kind` of the cells measured for `column`.
    pub(super) fn width(&self, column: usize, kind: IntrinsicQuery) -> f64 {
        self.widths.borrow().get(column, kind)
    }

    /// Widens the columns to `measured`, and marks each table but `by` for layout if one grew.
    pub(super) fn widen(&self, measured: &ContentWidths, by: Option<RenderId>) {
        if !self.is_open() {
            return;
        }
        let mut widths = self.widths.borrow_mut();
        let mut grew = false;
        for (column, width) in measured.0.iter().enumerate() {
            for (kind, extent) in [
                (IntrinsicQuery::Min, width.min),
                (IntrinsicQuery::Max, width.max),
            ] {
                grew |= widths.widen(column, kind, extent);
            }
        }
        drop(widths);
        if !grew {
            return;
        }
        // Marking wakes the host, whose code may detach a table.
        let others: SmallVec<[LocalRenderInvalidationHandle; 8]> = self
            .tables
            .borrow()
            .iter()
            .filter(|table| Some(table.id()) != by)
            .cloned()
            .collect();
        for table in others {
            // This runs in the layout of the table that grew, which a panic of the host's wake would
            // fail for no defect of its own. The mark is kept before the wake, so the next pass of the
            // pipeline lays the table out, in this frame or in the one after it.
            let mut wake = FirstPanic::new();
            // Refused by a table that left since: it has no columns to lay out.
            let _ = wake.contain(|| table.mark_needs_layout());
        }
    }

    /// Adds an attached table to those told when a column grows.
    pub(super) fn join(&self, table: LocalRenderInvalidationHandle) {
        self.tables.borrow_mut().push(table);
    }

    /// Takes a table out of those told when a column grows.
    pub(super) fn leave(&self, table: RenderId) {
        self.tables.borrow_mut().retain(|each| each.id() != table);
    }
}

impl Default for ColumnContent {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ColumnContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColumnContent")
            .field("widths", &self.widths)
            .field("open", &self.open)
            .field("tables", &self.tables.borrow().len())
            .finish()
    }
}
