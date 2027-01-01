//! The content widths of the columns a group of tables shares (ADR-0538 §3).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{RenderId, Subscription};
use flui_rendering::layout::{End, Gathers, LayoutContext, Render, Source};
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use flui_rendering::{RenderResult, RenderUpdateImpact};
use smallvec::SmallVec;

use super::tracks::INLINE_TRACKS;

/// The largest extent of a cell that counts as a width: past it, neighbouring floating point
/// numbers are more than a pixel apart. The sum of any columns within it is finite.
const WIDEST_CELL: f64 = 9_007_199_254_740_992.0;

/// What a cell that answers `extent` adds to a shared column: nothing for an extent no column can
/// have.
pub(super) fn shared_extent(extent: f64) -> f64 {
    if extent <= WIDEST_CELL { extent } else { 0.0 }
}

/// The widest content of one column's cells, at both ends.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct ContentWidth {
    least: f64,
    most: f64,
}

/// The content widths of the columns of one table or of a group, by column.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ContentWidths(SmallVec<[ContentWidth; INLINE_TRACKS]>);

impl ContentWidths {
    /// The widest of the cells of `column` at `end`, zero for a column never measured.
    fn get(&self, column: usize, end: End) -> f64 {
        let width = self.0.get(column).copied().unwrap_or_default();
        match end {
            End::Least => width.least,
            End::Most => width.most,
        }
    }

    /// Widens `column` to `extent` at `end`, and answers whether it grew.
    pub(super) fn widen(&mut self, column: usize, end: End, extent: f64) -> bool {
        if extent <= self.get(column, end) {
            return false;
        }
        if self.0.len() <= column {
            self.0.resize(column + 1, ContentWidth::default());
        }
        let width = &mut self.0[column];
        match end {
            End::Least => width.least = extent,
            End::Most => width.most = extent,
        }
        true
    }
}

/// The content widths of the columns that several [`RenderTable`](super::RenderTable)s lay out by,
/// so that tables of one row each stay one table: every table that is given the same width and
/// resolves the same track sizes gets the same columns. A clone is the same record.
///
/// While it is open, each table that is laid out widens it by its own cells, and marks the others
/// for layout when a column grew. Once it is [closed](Self::close), a table asks none of its cells
/// for the width of its content.
///
/// The tables of one record are in one render tree.
#[derive(Clone)]
pub struct ColumnContent(Rc<Record>);

struct Record {
    widths: RefCell<ContentWidths>,
    open: Cell<bool>,
    /// The mounted tables that lay out by it, and what a wider column marks in each.
    tables: RefCell<Vec<(LocalRenderInvalidationHandle, RenderUpdateImpact)>>,
}

impl ColumnContent {
    /// An open record of columns no cell was measured for.
    #[must_use]
    pub fn new() -> Self {
        Self(Rc::new(Record {
            widths: RefCell::default(),
            open: Cell::new(true),
            tables: RefCell::default(),
        }))
    }

    /// No later cell widens a column.
    pub fn close(&self) {
        self.0.open.set(false);
    }

    /// Whether the cells of a table laid out now widen the columns.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.0.open.get()
    }

    /// The widest of the cells measured for `column` at `end`.
    pub(super) fn width(&self, column: usize, end: End) -> f64 {
        self.0.widths.borrow().get(column, end)
    }

    /// Has the record widened to what a table `measured` in the layout of `cx`, once that has ended.
    pub(super) fn widen_after<T: Render>(
        &self,
        cx: &mut LayoutContext<'_, T>,
        measured: ContentWidths,
    ) -> RenderResult<()> {
        if self.is_open() && measured != ContentWidths::default() {
            cx.contribute(&self.0, measured)?;
        }
        Ok(())
    }
}

impl Gathers<ContentWidths> for Record {
    fn gather(&self, measured: ContentWidths, by: RenderId) {
        if !self.open.get() {
            return;
        }
        let mut widths = self.widths.borrow_mut();
        let mut grew = false;
        for (column, width) in measured.0.iter().enumerate() {
            for (end, extent) in [(End::Least, width.least), (End::Most, width.most)] {
                grew |= widths.widen(column, end, extent);
            }
        }
        drop(widths);
        if !grew {
            return;
        }
        // Marking wakes the host, whose code may unmount a table.
        let tables = self.tables.borrow();
        let others = tables.iter().filter(|(table, _)| table.id() != by);
        let others: SmallVec<[_; 8]> = others.cloned().collect();
        drop(tables);
        for (table, impact) in others {
            // This runs in the layout of the table that grew, which a panic of the host's wake would
            // fail for no defect of its own. The mark is kept before the wake, so the next pass of the
            // pipeline lays the table out, in this frame or in the one after it.
            let mut wake = FirstPanic::new();
            // Refused by a table that left since: it has no columns to lay out.
            let _ = wake.contain(|| table.request_update(impact));
        }
    }
}

impl Source for ColumnContent {
    fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn mark_on_change(
        &self,
        node: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) -> Subscription {
        self.0.tables.borrow_mut().push((node.clone(), impact));
        Subscription::for_source(&self.0, node.id(), |record, table, _| {
            let mut tables = record.tables.borrow_mut();
            let at = tables.iter().position(|(each, _)| each.id() == table);
            at.map(|at| tables.swap_remove(at))
        })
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
            .field("widths", &self.0.widths)
            .field("open", &self.0.open)
            .field("tables", &self.0.tables.borrow().len())
            .finish()
    }
}
