//! [`SliverTableController`]: takes the page to a row of a [`SliverTable`](super::SliverTable) by
//! its index.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use flui_foundation::{MutatedDuringBuild, RenderId};
use flui_objects::SubtreeAnchor;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::view::{ScrollPosition, ViewportOffset as _};
use flui_scheduler::PostFrameHandle;

use crate::scroll::ScrollController;
use crate::scroll::row_place::row_offset;
use crate::scroll::scrollable::place_in_viewport;

/// How many frames may correct one reveal. A frame measures a window of rows, so an estimate has to
/// be several times short of the rows to need more.
const CORRECTIONS: u32 = 8;

/// How far from its place, in logical pixels, a revealed row may stay.
const AT_PLACE: f64 = 0.5;

/// Where [`SliverTableController::reveal`] puts a row in the part of the viewport that nothing
/// pinned covers.
///
/// A row taller than that part is put at its leading edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RevealAlignment {
    /// The shortest way that shows the whole row; none when it shows already.
    Nearest,
    /// At the leading edge, right below the header.
    Leading,
    /// In the middle.
    Center,
    /// At the trailing edge.
    Trailing,
}

/// Why [`SliverTableController::reveal`] could not place a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RevealRowError {
    /// No [`SliverTable`](super::SliverTable) holds the controller.
    #[error("no table holds this controller")]
    Detached,
    /// The table has no such row.
    #[error("row {row} is past the {row_count} rows of the table")]
    PastTheEnd {
        /// The row asked for.
        row: usize,
        /// How many rows the table was last built with.
        row_count: usize,
    },
    /// No frame has laid the table out in a scroll view.
    #[error("the table was not laid out in a scroll view")]
    NotLaidOut,
    /// The page is being built, and a build scrolls nothing.
    #[error(transparent)]
    Building(#[from] MutatedDuringBuild),
}

/// Scrolls the page to a row of the [`SliverTable`](super::SliverTable) that holds it, built or not.
///
/// It drives one table at a time, the first live one given it; another given it waits for that one
/// to leave the page or to be given another controller.
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::{RevealAlignment, RowExtent, SliverTable, SliverTableController};
/// let controller = SliverTableController::new();
/// let numbers = SliverTable::new([TrackSize::Flex(1.0)], RowExtent::fixed(48.0), 1000, |index| {
///     TableRow::new(vec![Text::new(index.to_string()).boxed()])
/// })
/// .controller(controller.clone());
/// // In the callback of a search that found its match in the data:
/// let shown = controller.reveal(500, RevealAlignment::Center);
/// # assert!(shown.is_err());
/// ```
#[derive(Clone, Default)]
pub struct SliverTableController {
    /// The tables given the controller, the oldest first. A table leaves when it lets go.
    tables: Rc<RefCell<Vec<Weak<RevealedTable>>>>,
}

impl fmt::Debug for SliverTableController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverTableController")
            .field("attached", &self.table().is_some())
            .finish()
    }
}

/// The controller itself, and not the table it drives.
impl PartialEq for SliverTableController {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.tables, &other.tables)
    }
}

impl SliverTableController {
    /// A controller that no table holds yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Scrolls the enclosing scroll view so that `row` sits where `alignment` says, clear of the
    /// table's header and of what is pinned before the table. The focus stays where it is.
    /// A scroll view around that one is not scrolled, so a page as long as its content (`shrink_wrap`
    /// inside another page) stays as it is. A scroll already under way stops.
    ///
    /// Rows are counted as the table was last built: after a change of the data, call it once a
    /// frame has shown the change. Under [`RowExtent::content`](super::RowExtent::content) the
    /// first frame goes to an estimate, and the next ones correct it by the rows they measured,
    /// unless the page is scrolled meanwhile.
    ///
    /// # Errors
    ///
    /// [`RevealRowError`]; the page stays where it is.
    pub fn reveal(&self, row: usize, alignment: RevealAlignment) -> Result<(), RevealRowError> {
        let table = self.table().ok_or(RevealRowError::Detached)?;
        table.reveal(row, alignment)
    }

    fn table(&self) -> Option<Rc<RevealedTable>> {
        self.tables.borrow().iter().find_map(Weak::upgrade)
    }

    pub(super) fn attach(&self, table: &Rc<RevealedTable>) {
        let mut tables = self.tables.borrow_mut();
        tables.retain(|given| given.strong_count() > 0);
        tables.push(Rc::downgrade(table));
    }

    pub(super) fn detach(&self, table: &Rc<RevealedTable>) {
        table.underway.set(None);
        let this = Rc::as_ptr(table);
        self.tables
            .borrow_mut()
            .retain(|given| !std::ptr::eq(given.as_ptr(), this));
    }
}

/// What a mounted table tells the controller that reveals its rows.
pub(super) struct RevealedTable {
    row_count: Cell<usize>,
    /// The sliver of the data rows.
    rows: SubtreeAnchor,
    pipeline: Option<PipelineCell>,
    post_frame: Option<PostFrameHandle>,
    /// The controller of the scroll view around the table.
    page: RefCell<Option<ScrollController>>,
    /// The last reveal, until a frame has shown its row in its place.
    underway: Cell<Option<Reveal>>,
    /// Held by the callback that corrects [`underway`](Self::underway) after the next frame.
    awaits_frame: RefCell<Weak<()>>,
}

/// A row on its way to its place.
#[derive(Clone, Copy)]
struct Reveal {
    row: usize,
    alignment: RevealAlignment,
    /// Where the page was sent, less what layout had corrected its offset by then.
    sent_to: f64,
    corrections_left: u32,
}

impl RevealedTable {
    pub(super) fn new(
        rows: SubtreeAnchor,
        pipeline: Option<PipelineCell>,
        post_frame: Option<PostFrameHandle>,
    ) -> Self {
        Self {
            row_count: Cell::new(0),
            rows,
            pipeline,
            post_frame,
            page: RefCell::new(None),
            underway: Cell::new(None),
            awaits_frame: RefCell::new(Weak::new()),
        }
    }

    pub(super) fn set_row_count(&self, row_count: usize) {
        self.row_count.set(row_count);
    }

    pub(super) fn set_page(&self, page: Option<ScrollController>) {
        let outgoing = self.page.replace(page);
        drop(outgoing);
    }

    fn reveal(
        self: &Rc<Self>,
        row: usize,
        alignment: RevealAlignment,
    ) -> Result<(), RevealRowError> {
        let page = self.page.borrow().clone();
        let page = page.ok_or(RevealRowError::NotLaidOut)?;
        page.check_build()?;
        let row_count = self.row_count.get();
        if row >= row_count {
            return Err(RevealRowError::PastTheEnd { row, row_count });
        }
        let target = self
            .offset_that_shows(row, alignment, &page)
            .ok_or(RevealRowError::NotLaidOut)?;
        self.go(row, alignment, target, CORRECTIONS, &page)?;
        Ok(())
    }

    /// Sends the page to `target`, and looks again after the frame that shows it.
    fn go(
        self: &Rc<Self>,
        row: usize,
        alignment: RevealAlignment,
        target: f64,
        corrections_left: u32,
        page: &ScrollController,
    ) -> Result<(), MutatedDuringBuild> {
        let awaits_frame = self.awaits_frame.borrow().strong_count() > 0;
        // Nowhere to go and no frame awaited means that none is on its way, and the next one may
        // be a scroll of the user's.
        let is_underway = awaits_frame || target != page.pixels();
        self.underway.set(is_underway.then(|| Reveal {
            row,
            alignment,
            sent_to: target - page.position().corrected_by_layout(),
            corrections_left,
        }));
        if is_underway && !awaits_frame {
            self.correct_after_frame();
        }
        page.jump_to(target)
            .inspect_err(|_| self.underway.set(None))
    }

    fn correct_after_frame(self: &Rc<Self>) {
        let Some(post_frame) = &self.post_frame else {
            return;
        };
        let held = Rc::new(());
        self.awaits_frame.replace(Rc::downgrade(&held));
        let table = Rc::downgrade(self);
        // A refusal is the end of the runtime, and of the table with it.
        let _ = post_frame.schedule(move |_| {
            drop(held);
            if let Some(table) = table.upgrade() {
                table.correct();
            }
        });
    }

    /// Sends the page on if the frame measured rows that moved the revealed one.
    fn correct(self: &Rc<Self>) {
        let Some(reveal) = self.underway.take() else {
            return;
        };
        let Some(corrections_left) = reveal.corrections_left.checked_sub(1) else {
            return;
        };
        if reveal.row >= self.row_count.get() {
            return;
        }
        let Some(page) = self.page.borrow().clone() else {
            return;
        };
        let position = page.position();
        let expected = clamped(&position, reveal.sent_to + position.corrected_by_layout());
        // An animation or a finger has the page before it moved it.
        if position.is_scrolling() || (position.pixels() - expected).abs() > AT_PLACE {
            return;
        }
        let Some(target) = self.offset_that_shows(reveal.row, reveal.alignment, &page) else {
            return;
        };
        if (target - position.pixels()).abs() > AT_PLACE {
            // Refused while the page is built: the row stays where the last jump took it.
            let _ = self.go(
                reveal.row,
                reveal.alignment,
                target,
                corrections_left,
                &page,
            );
        }
    }

    /// The scroll offset of `page` that shows `row` where `alignment` says, within the extents of
    /// the page. `None` where the table has no layout in it.
    fn offset_that_shows(
        &self,
        row: usize,
        alignment: RevealAlignment,
        page: &ScrollController,
    ) -> Option<f64> {
        let rows = self.rows.get()?;
        let position = page.position();
        let target = self
            .pipeline
            .as_ref()?
            .try_with_layout(|owner| offset_that_shows(owner, rows, row, alignment, &position))
            .flatten()?;
        target.is_finite().then(|| clamped(&position, target))
    }
}

fn clamped(position: &ScrollPosition, offset: f64) -> f64 {
    let min = position.min_scroll_extent();
    offset.clamp(min, position.max_scroll_extent().max(min))
}

fn offset_that_shows(
    owner: &PipelineOwner,
    rows: RenderId,
    row: usize,
    alignment: RevealAlignment,
    position: &ScrollPosition,
) -> Option<f64> {
    let (constraints, geometry) = owner.sliver_layout(rows)?;
    let place = place_in_viewport(owner, position, rows)?;
    let offset = row_offset(owner, rows, row)?;
    let end = row_offset(owner, rows, row + 1).unwrap_or(geometry.scroll_extent);
    let viewport = constraints.viewport_main_axis_extent;
    if place.is_in_inner_viewport {
        return None;
    }
    if viewport.is_infinite() {
        // All of the page shows.
        return Some(position.pixels());
    }
    // Distances from the edge the slivers grow away from, which is where the pinned ones are.
    let first = place.obstruction;
    let last = (viewport - (end - offset)).max(first);
    // How far the row is from the start of the slivers that grow its way.
    let start = constraints.preceding_scroll_extent + offset;
    let zero = place.anchor * viewport;
    let to_offset = |shown_at: f64| {
        if place.is_reverse_half {
            zero - start - viewport + shown_at
        } else {
            zero + start - shown_at
        }
    };
    let shown_at = match alignment {
        RevealAlignment::Leading => first,
        RevealAlignment::Center => f64::midpoint(first, last),
        RevealAlignment::Trailing => last,
        RevealAlignment::Nearest => {
            let now = if place.is_reverse_half {
                position.pixels() - zero + start + viewport
            } else {
                zero + start - position.pixels()
            };
            now.clamp(first, last)
        }
    };
    Some(to_offset(shown_at))
}
