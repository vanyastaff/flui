//! Shared virtualizer band-walk for the lazy lists
//! ([`super::sliver_list::RenderSliverList`],
//! [`super::sliver_varied_extent_list::RenderSliverVariedExtentList`] and
//! [`super::sliver_tree::RenderTreeSliver`]).
//!
//! ## Sharing contract
//!
//! [`walk_virtualizer_band`] syncs the virtualizer, queries the band, finds the
//! child at each index, computes the geometry and corrects the anchor. It
//! returns the band and the part of it the viewport shows, which the caller
//! commits as its region (`ctx.retain`): the element tree evicts what the region
//! does not contain, and the render side never disposes a child itself, so no
//! child is removed twice.
//!
//! Where an item's extent comes from is the caller's [`BandExtents`]: a
//! resident's own size ([`BandExtents::Measured`]) or a delegate's answer
//! ([`BandExtents::Authored`]). What an in-band index with no attached child
//! asks for is the caller's `on_absent`: a key of its demand.

use std::cell::Cell;
use std::ops::Range;

use super::item_extent::{ExtentAnswers, ItemExtentDimensions, asked_extent};
use super::key_slots::KeySlots;
use super::placement::PlacedChild;
use super::sliver_grid::{MAX_UNBOUNDED_WINDOW_CHILDREN, UNBOUNDED_SENTINEL_WINDOW};

use flui_foundation::Variable;
use flui_rendering::constraints::AxisDirection;

use flui_rendering::{
    constraints::{BoxConstraints, SliverConstraints, SliverGeometry, child_paint_offset},
    context::SliverLayoutContext,
    parent_data::SliverMultiBoxAdaptorParentData,
    protocol::{BoxChildSize, ChildLayout},
    virtualization::{AnchorCorrection, ScrollWindow, Virtualizer},
};

/// How far the running mean of measured extents must drift from the current
/// estimate before the unmeasured items are re-hinted — relative to the
/// estimate, with a 1 px floor. Re-hinting moves every unmeasured offset (and
/// therefore the scrollbar's total), so it is done for a material change,
/// not on every remeasure of a heterogeneous list.
const ADAPTIVE_ESTIMATE_RELATIVE_TOLERANCE: f64 = 0.05;

// ============================================================================
// HELPER FREE FUNCTIONS  (pub(super) — used by sliver_list)
// ============================================================================

/// Adapts [`SliverConstraints`] to the protocol-agnostic [`ScrollWindow`]
/// that [`Virtualizer::query`] expects.
///
/// Field mapping:
///
/// | `ScrollWindow` field | `SliverConstraints` field(s)                              |
/// |----------------------|-----------------------------------------------------------|
/// | `offset`             | `scroll_offset`                                           |
/// | `main_extent`        | `remaining_paint_extent`                                  |
/// | `cache_before`       | `(-cache_origin).max(0)` — cache behind the leading edge  |
/// | `cache_after`        | `(remaining_cache_extent + cache_origin - remaining_paint_extent).max(0)` |
///
/// This is a free function that lives *outside* the `virtualization` module
/// (which must stay protocol-agnostic).
#[inline]
pub(super) fn constraints_to_scroll_window(c: &SliverConstraints) -> ScrollWindow {
    let cache_before = (-c.cache_origin).max(0.0);
    let cache_after =
        (c.remaining_cache_extent + c.cache_origin - c.remaining_paint_extent).max(0.0);
    ScrollWindow::new(c.scroll_offset, c.remaining_paint_extent)
        .with_cache_before(cache_before)
        .with_cache_after(cache_after)
}

/// Truncates a band whose end came from an unbounded main axis.
///
/// A shrink-wrapping viewport gives an infinite `remaining_cache_extent`, so
/// the queried band covers every declared item. That is fine for a real count
/// and fatal for the unbounded sentinel, which declares `usize::MAX`. Counts
/// past [`MAX_UNBOUNDED_WINDOW_CHILDREN`] are therefore read as "no real data
/// source has this many" and served [`UNBOUNDED_SENTINEL_WINDOW`] items, so the
/// committed extent falls far short of the declared content rather than the
/// walk never returning.
fn bounded_unbounded_window(
    item_count: usize,
    cache_first: usize,
    cache_last: usize,
    warned: &mut Option<usize>,
) -> usize {
    if item_count <= MAX_UNBOUNDED_WINDOW_CHILDREN {
        return cache_last;
    }
    if *warned != Some(item_count) {
        *warned = Some(item_count);
        tracing::warn!(
            item_count,
            threshold = MAX_UNBOUNDED_WINDOW_CHILDREN,
            window = UNBOUNDED_SENTINEL_WINDOW,
            "variable-extent list asked to fill an unbounded main axis declares more \
             children than any real data source has; reading the count as an \
             undefined-count stand-in and serving a small bounded window instead, so \
             the committed extent is far short of the declared content"
        );
    }
    cache_last.min(cache_first.saturating_add(UNBOUNDED_SENTINEL_WINDOW))
}

/// Returns the main-axis extent of `size` for `axis_direction`.
#[inline]
pub(super) fn main_axis_extent(
    size: flui_foundation::geometry::Size,
    axis_direction: AxisDirection,
) -> f64 {
    match axis_direction {
        AxisDirection::TopToBottom | AxisDirection::BottomToTop => size.height,
        AxisDirection::LeftToRight | AxisDirection::RightToLeft => size.width,
    }
}

/// Lays out the resident child in `slot` and returns the extent to record
/// for it, or `None` when the walk substituted its size.
///
/// A stand-in (a failed child's `Size::ZERO`, a poisoned child's last
/// geometry) is not the child's extent: recording it would move every item
/// below by the stand-in's error now and back again once the child recovers,
/// and an item above the anchor would emit a correction for a size it never
/// had. The item keeps its last measured extent, or its estimate, and the pass
/// still positions the child with the stand-in (ADR-0054 decision 2). A child
/// laid out over a failed descendant is measured: that is the size it paints
/// at.
fn resident_extent(
    ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
    slot: usize,
    box_constraints: BoxConstraints,
    axis_direction: AxisDirection,
) -> flui_rendering::error::RenderResult<Option<f64>> {
    Ok(match ctx.measure_box_child(slot, box_constraints)? {
        BoxChildSize::Measured(size) => Some(main_axis_extent(size, axis_direction)),
        BoxChildSize::StandIn(_) => None,
    })
}

/// The extent the virtualizer stores for the item at `logical_i`, measured or
/// estimated, read back as written: never recovered as the difference of two
/// offsets, whose rounding turns a stored `100.0` into `99.99999999999999`.
///
/// Returns `0.0` past the last item.
///
/// Complexity: `O(log n)`.
#[inline]
pub(super) fn stored_extent(v: &Virtualizer, logical_i: usize) -> f64 {
    v.extent_of(logical_i).map_or(0.0, |extent| extent.extent())
}

/// Where the walk takes the extent of an item in its band.
pub(super) enum BandExtents<'a> {
    /// A resident is laid out with an unbounded main axis and the full
    /// cross-axis extent, and its own main-axis size is stored, unless the
    /// walk substituted it (a stand-in keeps the item's last extent or its
    /// estimate, ADR-0054). An absent item keeps its estimate.
    Measured {
        /// Whether the index was given a size it did not hold since the estimate last followed the
        /// band's mean. It is the list's and outlives a layout: a row first measured after the
        /// estimate was taken gives the next layout a reason to take it again.
        learned: &'a Cell<bool>,
    },
    /// Each item is asked of a delegate once, stored, and its resident laid
    /// out tight on the main axis at the stored extent; the child's size is
    /// never written back.
    Authored(AuthoredExtents<'a>),
}

/// Where the rows of an authored band lie when that is not where the offset
/// index puts them: a tree's rows, set in by their depth and moved by the
/// blocks that reveal or hide them (`super::sliver_tree`).
pub(super) trait BandRows {
    /// The window of the offset index whose items cover what `constraints`
    /// show, under the answers `virtualizer` holds now.
    fn window(&self, virtualizer: &Virtualizer, constraints: &SliverConstraints) -> ScrollWindow;

    /// How far row `index` is set in across the axis: it is laid out in the
    /// cross-axis extent left after it, in logical pixels.
    fn inset(&self, index: usize, cross_axis_extent: f64) -> f64;

    /// Whether a reveal clip hides row `index` whole under `virtualizer`.
    fn is_hidden(&self, _virtualizer: &Virtualizer, _index: usize) -> bool {
        false
    }

    /// The first row in `index..last` not hidden whole by a reveal clip, or `last`.
    fn next_visible(&self, _virtualizer: &Virtualizer, index: usize, last: usize) -> usize {
        index.min(last)
    }

    /// The last row in `first..index` not hidden whole by a reveal clip.
    fn previous_visible(
        &self,
        _virtualizer: &Virtualizer,
        index: usize,
        first: usize,
    ) -> Option<usize> {
        (index > first).then(|| index - 1)
    }
}

/// A delegate and the dimensions its answers are asked under, for one
/// layout.
pub(super) struct AuthoredExtents<'a> {
    answers: &'a dyn ExtentAnswers,
    dimensions: ItemExtentDimensions,
    /// Answers asked earlier under the same delegate and dimensions that the
    /// index does not hold (a pinned row's outside the band), by index: one
    /// the layout needs is taken from here, not asked again.
    held: &'a [(usize, f64)],
    /// Where the rows lie when not at the index's offsets; `None` for a list.
    rows: Option<&'a dyn BandRows>,
    /// How many answers this layout stored.
    asked: Cell<usize>,
}

impl<'a> AuthoredExtents<'a> {
    /// Answers asked of `answers` under `dimensions`, beside the answers
    /// `held` already holds for them.
    pub(super) fn new(
        answers: &'a dyn ExtentAnswers,
        dimensions: ItemExtentDimensions,
        held: &'a [(usize, f64)],
    ) -> Self {
        Self {
            answers,
            dimensions,
            held,
            rows: None,
            asked: Cell::new(0),
        }
    }

    /// The same answers, for rows that lie where `rows` puts them. The walk
    /// queries the window `rows` maps and lays each row out in the cross-axis
    /// extent its inset leaves.
    pub(super) fn placed_by(mut self, rows: &'a dyn BandRows) -> Self {
        self.rows = Some(rows);
        self
    }

    /// Stores the answer for `index` when the index holds none yet: the one
    /// `held` keeps, or the delegate's, refusing one that is not finite or is
    /// negative.
    fn ask(
        &self,
        virtualizer: &mut Virtualizer,
        index: usize,
        anchor: (usize, f64),
        pending_correction: &mut f64,
    ) -> flui_rendering::RenderResult<()> {
        if virtualizer.is_measured(index) {
            return Ok(());
        }
        self.asked.set(self.asked.get() + 1);
        let extent = match self.held.iter().find(|&&(held, _)| held == index) {
            Some(&(_, answer)) => answer,
            None => asked_extent(self.answers, index, &self.dimensions)?,
        };
        let correction = virtualizer.set_measured(index, extent, anchor);
        accumulate_anchor_correction(pending_correction, correction);
        Ok(())
    }

    /// Stores the answer for `index` when the index holds none for it, moving
    /// no anchor: the eager pass of an [`AnswerSettlement`], which measures
    /// the whole change against what the viewport showed when it began.
    ///
    /// [`AnswerSettlement`]: super::answer_settlement::AnswerSettlement
    pub(super) fn answer(
        &self,
        virtualizer: &mut Virtualizer,
        index: usize,
    ) -> flui_rendering::RenderResult<()> {
        // Nothing lies above item 0, so no answer returns a correction against it.
        let mut unanchored = 0.0;
        self.ask(virtualizer, index, (0, 0.0), &mut unanchored)
    }
}

/// The mean of the answers `virtualizer` stores over `range`, when it is finite: a sum of
/// finite answers can overflow, and an infinite estimate would be stored for every item not
/// yet asked. Every writer of the estimate from answers reads it here.
///
/// Complexity: `O(log n)`.
pub(super) fn finite_mean_in(
    virtualizer: &Virtualizer,
    range: std::ops::Range<usize>,
) -> Option<f64> {
    virtualizer
        .measured_mean_in(range)
        .filter(|mean| mean.is_finite())
}

/// Sets the estimate of a list whose every item is answered to the mean of every answer, for
/// the items a larger count adds; with every item answered it moves no offset.
pub(super) fn estimate_at_the_mean_of_every_answer(virtualizer: &mut Virtualizer) {
    let count = virtualizer.len();
    if virtualizer.measured_count() == count
        && let Some(mean) = finite_mean_in(virtualizer, 0..count)
    {
        let _changed = virtualizer.set_default_estimate(mean);
    }
}

/// The most items that take room an authored band spans, and the most items
/// one walk of an authored band asks for the first time: the thousand
/// [`UNBOUNDED_SENTINEL_WINDOW`] serves an unbounded window. An authored
/// extent is known before its child is built, so the walk's re-query asks
/// what each widening covers within one layout; over a run of zero extents,
/// which covers no pixel, and with an endless source it would never end. An
/// item whose answer is zero takes no room in the window, so the band neither
/// builds it nor counts it ([`BandCut`]): rows so thin that a thousand do not
/// cover the cache window leave the rest of that window unbuilt, never the
/// visible rows past a run of zero extents, wherever the run lies.
const AUTHORED_BAND_LIMIT: usize = UNBOUNDED_SENTINEL_WINDOW;

/// Whether item `index` takes room in the window: an answer above zero, or no
/// answer yet, since an estimate is the mean of answers above zero.
fn takes_room(v: &Virtualizer, index: usize) -> bool {
    !v.is_measured(index) || stored_extent(v, index) > 0.0
}

/// A window of no extent at `offset`, for asking the index which item covers
/// a point.
pub(super) fn point(offset: f64) -> ScrollWindow {
    ScrollWindow::new(offset, 0.0)
}

/// The first item at or after `index` and before `last` that takes room, or
/// `last`. Every item of a run of answered zero extents starts where the run
/// ends, so one query crosses the run.
///
/// Complexity: `O(log n)` per run crossed.
fn next_taking_room(v: &Virtualizer, mut index: usize, last: usize) -> usize {
    while index < last {
        if takes_room(v, index) {
            return index;
        }
        let past_run = v.query(&point(v.offset_of(index).next_up())).first;
        index = if past_run > index {
            past_run
        } else {
            index + 1
        };
    }
    last
}

/// The last item before `index` and at or after `first` that takes room. The
/// item before a run of answered zero extents is the one that covers the
/// point just before the run starts.
///
/// Complexity: `O(log n)` per run crossed.
fn previous_taking_room(v: &Virtualizer, mut index: usize, first: usize) -> Option<usize> {
    while index > first {
        let before = index - 1;
        if takes_room(v, before) {
            return Some(before);
        }
        let start = v.offset_of(before);
        if start <= 0.0 {
            return None;
        }
        let covering = v.query(&point(start.next_down())).first;
        index = if covering < before {
            covering + 1
        } else {
            before
        };
    }
    None
}

/// The first item in `index..last` that takes room and is not hidden whole by a
/// reveal clip, or `last`.
fn next_visible_taking_room(
    v: &Virtualizer,
    rows: Option<&dyn BandRows>,
    mut index: usize,
    last: usize,
) -> usize {
    loop {
        let room = next_taking_room(v, index, last);
        let Some(rows) = rows else {
            return room;
        };
        let visible = rows.next_visible(v, room, last);
        if visible == room || visible >= last {
            return visible;
        }
        index = visible;
    }
}

/// The last item in `first..index` that takes room and is not hidden whole by a
/// reveal clip.
fn previous_visible_taking_room(
    v: &Virtualizer,
    rows: Option<&dyn BandRows>,
    mut index: usize,
    first: usize,
) -> Option<usize> {
    loop {
        let room = previous_taking_room(v, index, first)?;
        let Some(rows) = rows else {
            return Some(room);
        };
        let visible = rows.previous_visible(v, room + 1, first)?;
        if visible == room {
            return Some(visible);
        }
        index = visible + 1;
    }
}

/// Holds a band to at most `limit` items that take room, keeping `lead`, the
/// first visible item that does. Items of zero extent or hidden whole by a
/// reveal clip inside the band are neither counted nor built.
#[derive(Clone, Copy, Debug)]
struct BandCut {
    lead: usize,
    limit: usize,
}

impl BandCut {
    /// `[first, last)` when at most the limit of its items take room;
    /// otherwise the span of the limit's worth of them from the lead on, and
    /// before the lead what the limit leaves once the band reaches `last`.
    fn cut(
        self,
        v: &Virtualizer,
        rows: Option<&dyn BandRows>,
        first: usize,
        last: usize,
    ) -> (usize, usize) {
        if last.saturating_sub(first) <= self.limit {
            return (first, last);
        }
        let start = next_visible_taking_room(v, rows, self.lead.clamp(first, last - 1), last);
        let mut counted = 0;
        let mut end = start;
        let mut at = start;
        while at < last && counted < self.limit {
            counted += 1;
            end = at + 1;
            at = next_visible_taking_room(v, rows, end, last);
        }
        if at >= last {
            end = last;
        }
        let mut begin = start.min(end);
        while counted < self.limit {
            let Some(before) = previous_visible_taking_room(v, rows, begin, first) else {
                begin = first;
                break;
            };
            counted += 1;
            begin = before;
        }
        (begin, end)
    }
}

impl BandExtents<'_> {
    /// The window of the offset index the band covers: the window
    /// `constraints` show, mapped by an authored source's rows when they do
    /// not lie at the index's offsets.
    fn window(&self, virtualizer: &Virtualizer, constraints: &SliverConstraints) -> ScrollWindow {
        match self {
            Self::Authored(AuthoredExtents {
                rows: Some(rows), ..
            }) => rows.window(virtualizer, constraints),
            Self::Measured { .. } | Self::Authored(_) => constraints_to_scroll_window(constraints),
        }
    }

    /// The cross-axis extent row `logical_i` is laid out in: the sliver's,
    /// less the row's inset when its rows are set in.
    fn cross_axis_extent(&self, logical_i: usize, constraints: &SliverConstraints) -> f64 {
        let full = constraints.cross_axis_extent;
        match self {
            Self::Authored(AuthoredExtents {
                rows: Some(rows), ..
            }) => (full - rows.inset(logical_i, full)).max(0.0),
            Self::Measured { .. } | Self::Authored(_) => full,
        }
    }

    /// How many answers this layout stored from an authored source so far,
    /// held or asked; zero for a measured one.
    fn asked(&self) -> usize {
        match self {
            Self::Measured { .. } => 0,
            Self::Authored(authored) => authored.asked.get(),
        }
    }

    /// Whether this pass re-hints the items not yet measured with the band's
    /// mean, and takes the reason to: a measured list has one while a size it
    /// stored was new since the last pass that re-hinted, an authored one in a
    /// walk that asked something. A walk over extents the index already holds
    /// gives none, so a list scrolled back to rows it knows keeps its scroll
    /// extent, unless its last pass learned a size as it widened the band. Two
    /// bands of different means, each brought in sight by the other's estimate,
    /// then do not trade places until the viewport's layout cycles run out. An
    /// authored walk that leaves every item answered sets the mean of every
    /// answer instead ([`estimate_at_the_mean_of_every_answer`]).
    fn take_rehint(&self, asked_before_walk: usize) -> bool {
        match self {
            Self::Measured { learned } => learned.take(),
            Self::Authored(_) => self.asked() > asked_before_walk,
        }
    }

    /// Whether the walk may widen the band once more: an authored walk stops
    /// once it has asked [`AUTHORED_BAND_LIMIT`] answers.
    fn may_widen(&self, asked_before_walk: usize) -> bool {
        match self {
            Self::Measured { .. } => true,
            Self::Authored(_) => self.asked() - asked_before_walk < AUTHORED_BAND_LIMIT,
        }
    }

    /// The most items that take room the band spans.
    fn band_limit(&self) -> usize {
        match self {
            Self::Measured { .. } => usize::MAX,
            Self::Authored(_) => AUTHORED_BAND_LIMIT,
        }
    }

    /// The row-placement mapping when an authored source does not lie at the
    /// index's offsets.
    fn rows(&self) -> Option<&dyn BandRows> {
        match self {
            Self::Authored(AuthoredExtents { rows, .. }) => *rows,
            Self::Measured { .. } => None,
        }
    }

    /// The next item at or after `index` and before `last` the band settles:
    /// every item for a measured source; for an authored one the next item
    /// that takes room (and is not hidden whole by a reveal clip) or holds a
    /// resident, so a run of answered zero extents or hidden reveal rows costs
    /// one query and its residents are still laid out.
    fn next_in_band(
        &self,
        virtualizer: &Virtualizer,
        index: usize,
        last: usize,
        slots: &KeySlots<usize>,
    ) -> usize {
        match self {
            Self::Measured { .. } => index,
            Self::Authored(AuthoredExtents { rows, .. }) => {
                let resident = slots.first_in(index..last).unwrap_or(last);
                next_visible_taking_room(virtualizer, *rows, index, last).min(resident)
            }
        }
    }

    /// Whether an absent in-band item is requested: always for a measured
    /// source, whose extent is known only once its child is laid out; for an
    /// authored one only when the item takes room and is not hidden whole by a
    /// reveal clip.
    fn builds_absent(&self, virtualizer: &Virtualizer, logical_i: usize) -> bool {
        match self {
            Self::Measured { .. } => true,
            Self::Authored(AuthoredExtents { rows, .. }) => {
                takes_room(virtualizer, logical_i)
                    && !rows.is_some_and(|rows| rows.is_hidden(virtualizer, logical_i))
            }
        }
    }
    /// Settles the extent of the item `logical_i`, laying out its resident in
    /// `slot` when it has one, and returns whether it had one. The walk calls
    /// it from its two loops for an item in the band, and the sticky step of
    /// `BandParts` for a stuck header the band left, so that header is stored
    /// by the rule that stores a row of the band.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a distinct borrow of the walk's state; the walk calls this from two loops and the sticky step for a header the band left"
    )]
    pub(super) fn settle(
        &self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        virtualizer: &mut Virtualizer,
        logical_i: usize,
        slot: Option<usize>,
        constraints: &SliverConstraints,
        anchor: (usize, f64),
        pending_correction: &mut f64,
    ) -> flui_rendering::RenderResult<bool> {
        match self {
            Self::Measured { learned } => {
                let Some(slot) = slot else {
                    return Ok(false);
                };
                let loose = constraints.as_box_constraints(0.0, f64::INFINITY, None);
                if let Some(extent) = resident_extent(ctx, slot, loose, constraints.axis_direction)?
                {
                    let held = virtualizer.extent_of(logical_i);
                    let correction = virtualizer.set_measured(logical_i, extent, anchor);
                    if held != virtualizer.extent_of(logical_i) {
                        learned.set(true);
                    }
                    accumulate_anchor_correction(pending_correction, correction);
                }
                Ok(true)
            }
            Self::Authored(authored) => {
                authored.ask(virtualizer, logical_i, anchor, pending_correction)?;
                let Some(slot) = slot else {
                    return Ok(false);
                };
                let extent = stored_extent(virtualizer, logical_i);
                let cross = self.cross_axis_extent(logical_i, constraints);
                let tight = constraints.as_box_constraints(extent, extent, Some(cross));
                let _size = ctx.layout_box_child(slot, tight)?;
                Ok(true)
            }
        }
    }
}

/// The geometry of a band whose content is `scroll_extent` long, laid out
/// under `constraints`: painted and cached where the window and the cache
/// reach, overflowing when it is longer than the window or scrolled.
pub(super) fn band_geometry(constraints: &SliverConstraints, scroll_extent: f64) -> SliverGeometry {
    let paint_extent = constraints.calculate_paint_offset(0.0, scroll_extent);
    let cache_extent = constraints.calculate_cache_offset(0.0, scroll_extent);
    SliverGeometry::new(scroll_extent, paint_extent, 0.0)
        .with_max_paint_extent(scroll_extent)
        .with_cache_extent(cache_extent)
        .with_visual_overflow(
            scroll_extent > constraints.remaining_paint_extent || constraints.scroll_offset > 0.0,
        )
}

/// Feeds a [`Virtualizer::set_measured`] result into the anchor-correction
/// accumulator.
#[inline]
pub(super) fn accumulate_anchor_correction(
    pending_correction: &mut f64,
    correction: Option<AnchorCorrection>,
) {
    if let Some(c) = correction {
        *pending_correction += c.delta;
    }
}

/// Takes the accumulated anchor correction for this pass.
///
/// Emitted whenever it is non-zero, in either scroll direction. The anchor
/// (the first visible item) stays pixel-stationary only if the offset moves
/// by exactly the growth above it in the same pass; deferring the correction
/// would itself be a one-frame content jump.
///
/// # Returns
///
/// `Some(delta)` to emit as `SliverGeometry::scroll_offset_correction`;
/// `None` when nothing is pending.
#[inline]
pub(super) fn take_anchor_correction(pending_correction: &mut f64) -> Option<f64> {
    if *pending_correction == 0.0 {
        None
    } else {
        let out = *pending_correction;
        *pending_correction = 0.0;
        Some(out)
    }
}

// ============================================================================
// SHARED BAND-WALK
// ============================================================================

/// What [`walk_virtualizer_band`] leaves for the rest of the caller's pass.
pub(super) struct WalkedBand {
    /// The geometry of the pass.
    pub(super) geometry: SliverGeometry,
    /// The indices the pass keeps built: the queried cache band, clamped by a
    /// count that shrank during the walk.
    pub(super) band: Range<usize>,
    /// The indices the viewport shows, without its cache extent, under the
    /// extents the walk settled.
    pub(super) shown: Range<usize>,
}

/// Drives the full virtualized-band layout pass for one sliver scroll frame.
///
/// This is the lazy lists' shared geometry engine, used by
/// [`super::sliver_list::RenderSliverList`],
/// [`super::sliver_varied_extent_list::RenderSliverVariedExtentList`] and
/// [`super::sliver_tree::RenderTreeSliver`]. The extent source and the
/// absent-in-band action are the points delegated to the caller.
///
/// ## Parameters
///
/// - `virtualizer`: per-item extent store with `O(log n)` range queries.
/// - `slots`: the table from a child's index to its slot, rebuilt here from the
///   children's parent data.  Kept on the caller to reuse its [`KeySlots`] buffer.
/// - `item_count`: total known item count.  May be shrunken mid-pass by the
///   `NoChild` outcome of `on_absent`.
/// - `pending_correction`: the anchor-correction accumulator (see
///   [`super::sliver_list`] module doc).
/// - `constraints`: sliver constraints for this layout pass.
/// - `ctx`: live sliver layout context wired to the pipeline.
/// - `extents`: where an item's extent comes from ([`BandExtents`]).
/// - `on_absent(logical_i)`: names an in-band index that has **no** attached
///   child, which the lists want built.
/// - `placed_children`: cleared, then filled with every in-band child this pass
///   positioned, in slot order and at its undisplaced content position, for
///   a placement track and for the caller's shown record.
///
/// # Errors
///
/// A child's layout error, and an authored extent that is not finite or is
/// negative.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a distinct borrow of the caller's layout state or its context; bundling them would add a struct that exists only for this one call"
)]
pub(super) fn walk_virtualizer_band(
    virtualizer: &mut Virtualizer,
    slots: &mut KeySlots<usize>,
    item_count: &mut usize,
    pending_correction: &mut f64,
    // Latches the count already warned about, so an unbounded window that
    // re-lays out every frame warns once rather than once per frame — the same
    // discipline as the fixed-extent list's `warned_truncation_for`.
    warned_unbounded: &mut Option<usize>,
    constraints: &SliverConstraints,
    ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
    extents: &BandExtents<'_>,
    on_absent: &mut impl FnMut(usize) -> ChildLayout,
    placed_children: &mut Vec<PlacedChild>,
) -> flui_rendering::RenderResult<WalkedBand> {
    // ── 1. Sync virtualizer count ──────────────────────────────────────────
    virtualizer.set_count(*item_count);
    let window = extents.window(virtualizer, constraints);
    // The answers this walk stores count from here: an eager pass before it
    // asks with a source of its own, and the band is bounded by what it adds.
    let asked_before_walk = extents.asked();

    // ── 2. Query visible/cache band ────────────────────────────────────────
    let range = virtualizer.query(&window);
    // An unbounded main axis (a shrink-wrapping viewport) makes the cache end
    // infinite, so a band derived from it spans every declared item — and with
    // an unbounded item count (ADR-0053's `usize::MAX` sentinel) that is a
    // synchronous walk over `usize::MAX` indices. The fixed-extent list and the
    // grid already truncate exactly this combination; this is the variable-extent
    // list's half of the same guard, with the same two constants so the three
    // agree on what "more children than any real source has" means.
    // The ceiling every band computation in this pass is held to. With a finite
    // cache extent it is the item count, exactly as before. With an unbounded
    // one — a shrink-wrapping viewport — the queried band covers every declared
    // item, which is fine for a real count and fatal for ADR-0053's `usize::MAX`
    // sentinel. It is applied to the re-query below as well as here, as is the
    // band's own limit (an authored band spans at most `AUTHORED_BAND_LIMIT`
    // items that take room, counted by `BandCut` from the first visible one), so the loop
    // terminates for every count, the one that means "unknown" included.
    let band_ceiling = if constraints.remaining_cache_extent.is_finite() {
        *item_count
    } else {
        bounded_unbounded_window(
            *item_count,
            range.cache_first,
            range.cache_last,
            warned_unbounded,
        )
    };
    let band_cut = BandCut {
        lead: range.first,
        limit: extents.band_limit(),
    };
    let (cache_first, cache_last) = band_cut.cut(
        virtualizer,
        extents.rows(),
        range.cache_first,
        range.cache_last.min(band_ceiling),
    );

    // ── 3. Build the key → dense-slot table from current parent data ───────
    slots.rebuild(ctx);

    // ── 4. Lay out in-band children + dispatch the absent strategy ─────────
    // Anchor = first visible item this pass.  Feeds `set_measured` so that
    // re-measuring an item above the viewport emits an `AnchorCorrection`
    // that keeps the viewport pixel-stationary.
    let anchor = (range.first, 0.0_f64);

    let mut next = extents.next_in_band(virtualizer, cache_first, cache_last, slots);
    while next < cache_last {
        let logical_i = next;
        if logical_i >= *item_count {
            break;
        }

        let slot = slots.get(logical_i);
        let resident = extents.settle(
            ctx,
            virtualizer,
            logical_i,
            slot,
            constraints,
            anchor,
            pending_correction,
        )?;
        next = extents.next_in_band(virtualizer, logical_i + 1, cache_last, slots);
        if !resident && extents.builds_absent(virtualizer, logical_i) {
            // Absent: strategy owns the complete decision.
            // match_same_arms: `Scheduled`'s empty body is kept separate from
            // the `#[non_exhaustive]` forward-compat wildcard on purpose — the
            // arm exists to document this variant's semantics, and merging it
            // into `_` would silently absorb future `ChildLayout` variants.
            #[expect(
                clippy::match_same_arms,
                reason = "the empty `Scheduled` arm documents the variant and must not merge into the `#[non_exhaustive]` wildcard, which would absorb future variants"
            )]
            match on_absent(logical_i) {
                ChildLayout::Scheduled => {
                    // Built by the element tree between layout
                    // passes of this frame's fixpoint. Use the virtualizer
                    // extent this pass; a measured list learns the real one
                    // once the child is built and a later pass lays it out.
                }
                ChildLayout::NoChild => {
                    // Strategy declined — end of data.  Clamp count to actual.
                    *item_count = logical_i;
                    virtualizer.set_count(logical_i);
                    break;
                }
                ChildLayout::Unwired => {
                    // No pipeline lays the list out: a direct or a test context;
                    // a production consumer that hits this arm has a wiring bug.
                    break;
                }
                // ChildLayout is #[non_exhaustive]; forward-compat wildcard.
                _ => {}
            }
        }
    }

    // ── 4a. Adapt the estimate for still-unmeasured items ──────────────────
    // The caller's `default_extent_estimate` seeds the first pass only. From
    // then on the unmeasured items are hinted with the mean of the band's
    // own measured children — the band's, not all history's, so a jump from
    // tall items into short ones adapts on the first measured batch instead
    // of after hundreds. Without this a band under an over-estimate
    // converges geometrically — each pass only requests the few items the
    // stale hint says still fit — which is a many-frame pop-in on the old
    // post-frame service path and a bounded-fixpoint overrun on the in-frame
    // one. Re-hinting the items above the anchor moves the anchor's offset,
    // so the delta goes through the same correction accumulator a remeasure
    // does: the anchored content stays pixel-stationary.
    // Only a pass that learned an extent does it (`BandExtents::take_rehint`): a pass over
    // extents it already holds neither moves the estimate nor rebuilds the index.
    if extents.take_rehint(asked_before_walk)
        && let Some(mean) = finite_mean_in(virtualizer, cache_first..cache_last)
    {
        let current = virtualizer.default_estimate();
        let tolerance = (current * ADAPTIVE_ESTIMATE_RELATIVE_TOLERANCE).max(1.0);
        if (mean - current).abs() > tolerance {
            let correction = virtualizer.adapt_default_estimate(mean, anchor);
            accumulate_anchor_correction(pending_correction, correction);
        }
    }

    // ── 4a'. Re-query the band until the measurements stop moving it ───────
    // Steps 2–4 sized the band with pre-measure hints. Measuring (and any
    // re-hint above) moves every offset after the first changed item, so
    // the window now covers indices the first query did not see. Those must
    // be handled in THIS pass: the frame's fixpoint only runs another
    // pass when the manager built or evicted something, so an item that
    // came into band purely through measurement would otherwise wait for
    // the next frame — with a 1000 px seed over 1 px items, the whole
    // viewport would. When a correction is pending the viewport re-runs
    // this layout at the corrected offset in the same pass and that run
    // re-queries on its own; a request against the pre-correction window
    // is at worst a child the re-run evicts next pass, never a lost one.
    //
    // An index the widening pulls in that is ALREADY attached is laid out
    // here, exactly as step 4 lays out the first query's residents: step 6
    // positions every in-band child from the virtualizer's extents, and a
    // resident positioned from an extent this pass never measured (its
    // view changed size, or the pass adapted the hint under it) would be
    // painted at a stale offset — and everything after it with it — until
    // the next frame's first query happened to cover it. Measuring those
    // residents can move the window once more, so the query repeats until
    // the covered range stops changing: a band whose newly covered indices
    // were all attached and all measured smaller than their hints builds
    // and evicts nothing, so nothing else would schedule the pass that
    // requests what the last widening exposed. An authored band asks each
    // newly covered item, so it would widen again on every answer smaller
    // than its hint; `band_cut` holds the covered range to the band's limit
    // of items that take room, counted from the first visible one, and the
    // loop stops once the walk has asked that many answers (`may_widen`).
    // A measured band's covered range only ever grows, bounded by the item
    // count, so the loop terminates. An authored band's cut can raise the
    // start above the range it covered (the limit reached from the first
    // visible item before the cache above it is filled), so a span the cut
    // leaves inverted is empty and is skipped; the loop terminates because
    // a widening that asks nothing leaves the index as it was, and the same
    // query then gives the same cut.
    let mut covered_first = cache_first;
    let mut covered_last = cache_last;
    let mut stop = false;
    while !stop && extents.may_widen(asked_before_walk) {
        // Rows set in by an authored source map the window through the
        // answers the walk stored so far.
        let widened = virtualizer.query(&extents.window(virtualizer, constraints));
        let (next_first, next_last) = band_cut.cut(
            virtualizer,
            extents.rows(),
            widened.cache_first.min(covered_first),
            widened.cache_last.max(covered_last).min(band_ceiling),
        );
        if next_first == covered_first && next_last == covered_last {
            break;
        }
        for (span_first, span_last) in [(next_first, covered_first), (covered_last, next_last)] {
            if span_first >= span_last {
                continue;
            }
            let mut next = extents.next_in_band(virtualizer, span_first, span_last, slots);
            while !stop && next < span_last {
                let logical_i = next;
                let slot = slots.get(logical_i);
                let resident = extents.settle(
                    ctx,
                    virtualizer,
                    logical_i,
                    slot,
                    constraints,
                    anchor,
                    pending_correction,
                )?;
                next = extents.next_in_band(virtualizer, logical_i + 1, span_last, slots);
                if resident || !extents.builds_absent(virtualizer, logical_i) {
                    continue;
                }
                match on_absent(logical_i) {
                    ChildLayout::NoChild => {
                        *item_count = logical_i;
                        virtualizer.set_count(logical_i);
                        stop = true;
                    }
                    ChildLayout::Unwired => stop = true,
                    _ => {}
                }
            }
        }
        covered_first = next_first;
        covered_last = next_last;
    }
    let cache_first = covered_first;
    let cache_last = covered_last;
    // A walk that asked the last items an authored list held no answer for
    // leaves every item answered, and the estimate the mean of every answer.
    if extents.asked() > asked_before_walk {
        estimate_at_the_mean_of_every_answer(virtualizer);
    }

    // ── 4b. Clamp cache_last after possible mid-pass item_count shrink ──────
    // The NoChild branch above may call `virtualizer.set_count(logical_i)`,
    // shrinking `*item_count`.  Shadow `cache_last` so every downstream gate
    // uses the tighter bound; stale high-index children fall outside the
    // in-band check → disposed instead of panicking on `offset_of`.
    let cache_last = cache_last.min(*item_count);

    // ── 5. Compute geometry ────────────────────────────────────────────────
    let geometry = band_geometry(constraints, virtualizer.total_extent().value());

    // ── 6. Write layout_offset to parent data and position in-band children ─
    // Run after geometry is known so `child_paint_offset` clips in the same
    // pass, computing `virtualizer.offset_of` once per in-band slot with no
    // intermediate `slot_to_logical` allocation.
    placed_children.clear();
    for slot in 0..ctx.child_count() {
        let Some(logical_i) = ctx.child_parent_data(slot).map(|pd| pd.index) else {
            continue;
        };
        if logical_i < cache_first || logical_i >= cache_last {
            continue;
        }
        let layout_offset = virtualizer.offset_of(logical_i);
        if let Some(pd) = ctx.child_parent_data_mut(slot) {
            pd.layout_offset = layout_offset;
        }
        let item_extent = stored_extent(virtualizer, logical_i);
        let paint_offset = child_paint_offset(constraints, &geometry, layout_offset, item_extent);
        ctx.position_child(slot, paint_offset);
        placed_children.push(PlacedChild {
            slot,
            logical: logical_i,
            main: layout_offset,
            cross: 0.0,
            extent: item_extent,
        });
    }

    // ── 7. Anchor correction ────────────────────────────────────────────────
    let geometry = match take_anchor_correction(pending_correction) {
        Some(correction) => geometry.with_scroll_offset_correction(correction),
        None => geometry,
    };

    let visible = virtualizer.query(&extents.window(virtualizer, constraints));
    Ok(WalkedBand {
        geometry,
        band: cache_first..cache_last,
        shown: visible.first..visible.last,
    })
}
