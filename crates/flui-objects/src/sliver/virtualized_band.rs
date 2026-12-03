//! Shared virtualizer band-walk for the request-strategy lazy lists
//! ([`super::sliver_list::RenderSliverList`] and
//! [`super::sliver_varied_extent_list::RenderSliverVariedExtentList`]).
//!
//! ## Sharing contract
//!
//! [`walk_virtualizer_band`] handles everything the request strategy needs:
//! virtualizer sync, band query, logical↔dense-slot reconciliation, geometry
//! computation, and anchor correction. Off-band eviction is NOT one of
//! those — the element tree owns it, driven by the retained band this
//! function returns (the caller forwards it to `ctx.emit_retain_band`); the
//! render side never disposes a child itself, which is what avoids an ABA
//! double-remove between the render and element sides.
//!
//! Where an item's extent comes from is the caller's [`BandExtents`]: a
//! resident's own size ([`BandExtents::Measured`]) or a delegate's answer
//! ([`BandExtents::Authored`]). The one piece still delegated to the caller is
//! what to do with an in-band index that has **no** currently-attached child:
//!
//! - `on_absent(logical_i, dense_count, box_constraints, ctx)`: decides what
//!   to do with a missing in-band item (request it, etc.).

use std::cell::Cell;
use std::collections::BTreeMap;

use super::item_extent::{
    EAGER_EXTENT_LIMIT, ItemExtentDelegate, ItemExtentDimensions, asked_extent,
};
use super::placement::Placed;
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
/// | `cache_after`        | `(remaining_cache_extent - remaining_paint_extent).max(0)`|
///
/// This is a free function that lives *outside* the `virtualization` module
/// (which must stay protocol-agnostic).
#[inline]
pub(super) fn constraints_to_scroll_window(c: &SliverConstraints) -> ScrollWindow {
    let cache_before = (-c.cache_origin).max(0.0);
    let cache_after = (c.remaining_cache_extent - c.remaining_paint_extent).max(0.0);
    ScrollWindow {
        offset: c.scroll_offset,
        main_extent: c.remaining_paint_extent,
        cache_before,
        cache_after,
    }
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
    Measured,
    /// Each item is asked of a delegate once, stored, and its resident laid
    /// out tight on the main axis at the stored extent; the child's size is
    /// never written back.
    Authored(AuthoredExtents<'a>),
}

/// A delegate and the dimensions its answers are asked under, for one
/// layout.
pub(super) struct AuthoredExtents<'a> {
    delegate: &'a dyn ItemExtentDelegate,
    dimensions: ItemExtentDimensions,
    /// How many answers this layout asked.
    asked: Cell<usize>,
}

impl<'a> AuthoredExtents<'a> {
    /// Answers asked of `delegate` under `dimensions`.
    pub(super) fn new(
        delegate: &'a dyn ItemExtentDelegate,
        dimensions: ItemExtentDimensions,
    ) -> Self {
        Self {
            delegate,
            dimensions,
            asked: Cell::new(0),
        }
    }

    /// Asks the delegate for `index` when the index holds no answer yet,
    /// refuses an answer that is not finite or is negative, and stores it.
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
        let extent = asked_extent(self.delegate, index, &self.dimensions)?;
        let correction = virtualizer.set_measured(index, extent, anchor);
        accumulate_anchor_correction(pending_correction, correction);
        Ok(())
    }
}

/// The most items an authored band spans, the thousand
/// [`UNBOUNDED_SENTINEL_WINDOW`] serves an unbounded window. An authored
/// extent is known before its child is built, so the walk's re-query asks
/// what each widening covers within one layout; over a run of zero extents
/// that never covers the viewport, and with an endless source it would never
/// end. Rows so thin that a thousand do not cover the cache window leave the
/// rest of it unbuilt.
const AUTHORED_BAND_LIMIT: usize = UNBOUNDED_SENTINEL_WINDOW;

impl BandExtents<'_> {
    /// Whether this pass re-hints the items not yet measured with the band's
    /// mean. A measured list does in every pass; an authored one only in a
    /// pass that asked something, so a pass over answers it already holds
    /// keeps the estimate the last asking pass left (a list scrolled back to
    /// rows it asked does not move its scroll extent), and an eager pass,
    /// which leaves nothing unasked, leaves its band's mean as the estimate of
    /// the items a larger count adds.
    fn adapts_estimate(&self) -> bool {
        match self {
            Self::Measured => true,
            Self::Authored(authored) => authored.asked.get() > 0,
        }
    }

    /// The most items the band spans.
    fn band_limit(&self) -> usize {
        match self {
            Self::Measured => usize::MAX,
            Self::Authored(_) => AUTHORED_BAND_LIMIT,
        }
    }

    /// Before the band is queried: an authored list whose count is at most
    /// [`EAGER_EXTENT_LIMIT`] asks every item it holds no answer for, so its
    /// scroll extent is exact from this layout on. The index's own anchor (the
    /// first visible item the last layout handed over) keeps its content still
    /// across the answers above it. Once every item is answered this costs one
    /// comparison.
    fn ask_every_item(
        &self,
        virtualizer: &mut Virtualizer,
        pending_correction: &mut f64,
    ) -> flui_rendering::RenderResult<()> {
        let Self::Authored(authored) = self else {
            return Ok(());
        };
        let count = virtualizer.len();
        if count > EAGER_EXTENT_LIMIT || virtualizer.measured_count() == count {
            return Ok(());
        }
        let anchor = virtualizer.anchor_item();
        for index in 0..count {
            authored.ask(virtualizer, index, anchor, pending_correction)?;
        }
        Ok(())
    }

    /// Settles the extent of the in-band item `logical_i`, laying out its
    /// resident in `slot` when it has one. Returns whether it had one.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a distinct borrow of the walk's state; the walk calls this from two loops"
    )]
    fn settle(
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
            Self::Measured => {
                let Some(slot) = slot else {
                    return Ok(false);
                };
                let loose = constraints.as_box_constraints(0.0, f64::INFINITY, None);
                if let Some(extent) = resident_extent(ctx, slot, loose, constraints.axis_direction)?
                {
                    let correction = virtualizer.set_measured(logical_i, extent, anchor);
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
                let tight = constraints.as_box_constraints(extent, extent, None);
                let _size = ctx.layout_box_child(slot, tight)?;
                Ok(true)
            }
        }
    }

    /// After the band: an authored list stores only what its index has not
    /// been told, so it re-stores the first visible item at its stored extent,
    /// which changes no extent and hands the walk's anchor to the index. A
    /// measured list stores every resident each pass, so its anchor is
    /// current already.
    fn hand_over_anchor(&self, virtualizer: &mut Virtualizer, anchor: (usize, f64)) {
        let Self::Authored(_) = self else {
            return;
        };
        if let Some(extent) = virtualizer.extent_of(anchor.0)
            && extent.is_measured()
        {
            let correction = virtualizer.set_measured(anchor.0, extent.extent(), anchor);
            debug_assert!(
                correction.is_none(),
                "BUG: re-storing an item at its stored extent moved the anchor"
            );
        }
    }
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

// Pure-function mirrors of `RenderSliver::calculate_paint_offset` /
// `calculate_cache_offset`.  Identical formulae, but free functions avoid
// requiring `&self` in the shared walk.
#[inline]
fn calc_paint_offset(c: &SliverConstraints, from: f64, to: f64) -> f64 {
    debug_assert!(from <= to);
    let a = c.scroll_offset;
    let b = c.scroll_offset + c.remaining_paint_extent;
    (to.min(b) - from.max(a)).max(0.0)
}

#[inline]
fn calc_cache_offset(c: &SliverConstraints, from: f64, to: f64) -> f64 {
    debug_assert!(from <= to);
    let a = c.scroll_offset + c.cache_origin;
    let b = c.scroll_offset + c.remaining_cache_extent;
    (to.min(b) - from.max(a))
        .max(0.0)
        .min(c.remaining_cache_extent)
}

// ============================================================================
// SHARED BAND-WALK
// ============================================================================

/// Drives the full virtualized-band layout pass for one sliver scroll frame.
///
/// This is the request strategy's shared geometry engine, used by
/// [`super::sliver_list::RenderSliverList`] and
/// [`super::sliver_varied_extent_list::RenderSliverVariedExtentList`]. The
/// extent source and the absent-in-band action are the points delegated to
/// the caller.
///
/// ## Parameters
///
/// - `virtualizer`: per-item extent store with `O(log n)` range queries.
/// - `logical_to_slot`: logical-index → dense-slot map; cleared and rebuilt
///   on each pass.  Kept on the caller to reuse the `BTreeMap` allocation.
/// - `item_count`: total known item count.  May be shrunken mid-pass by the
///   `NoChild` outcome of `on_absent`.
/// - `pending_correction`: the anchor-correction accumulator (see
///   [`super::sliver_list`] module doc).
/// - `constraints`: sliver constraints for this layout pass.
/// - `ctx`: live sliver layout context wired to the pipeline.
/// - `extents`: where an item's extent comes from ([`BandExtents`]).
/// - `on_absent(logical_i, dense_count, box_constraints, ctx)`: strategy for
///   each in-band index that has **no** attached child.  `dense_count` is the
///   pre-loop child count; the request strategy ignores it — the element
///   tree decides placement once it services the request.
/// - `placed`: cleared, then filled with every in-band child this pass
///   positioned, in slot order and at its undisplaced content position, for
///   a placement track and for the caller's shown record.
///
/// ## Returns
///
/// `(geometry, cache_first, cache_last)`:
/// - `geometry` — the [`SliverGeometry`] for this pass.
/// - `cache_first` / `cache_last` — the `[first, last)` logical-index band
///   that was retained this pass (the `Virtualizer::query` result, clamped
///   by any mid-pass `item_count` shrink via `NoChild`).  The caller forwards
///   these to `ctx.emit_retain_band(cache_first, cache_last)` so the element
///   tree can evict everything outside the band.
///
/// # Errors
///
/// A child's layout error, and an authored extent that is not finite or is
/// negative.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a distinct borrow of the caller's layout state or its context; bundling them would add a struct that exists only for this one call"
)]
pub(super) fn walk_virtualizer_band<'ctx, G>(
    virtualizer: &mut Virtualizer,
    logical_to_slot: &mut BTreeMap<usize, usize>,
    item_count: &mut usize,
    pending_correction: &mut f64,
    // Latches the count already warned about, so an unbounded window that
    // re-lays out every frame warns once rather than once per frame — the same
    // discipline as the fixed-extent list's `warned_truncation_for`.
    warned_unbounded: &mut Option<usize>,
    constraints: &SliverConstraints,
    ctx: &mut SliverLayoutContext<'ctx, Variable, SliverMultiBoxAdaptorParentData>,
    extents: &BandExtents<'_>,
    on_absent: &mut G,
    placed: &mut Vec<Placed>,
) -> flui_rendering::RenderResult<(SliverGeometry, usize, usize)>
where
    G: FnMut(
        usize, // logical_i
        usize, // dense_count (pre-loop; ignored by the request strategy)
        BoxConstraints,
        &mut SliverLayoutContext<'ctx, Variable, SliverMultiBoxAdaptorParentData>,
    ) -> ChildLayout,
{
    // ── 1. Sync virtualizer count ──────────────────────────────────────────
    virtualizer.set_count(*item_count);
    extents.ask_every_item(virtualizer, pending_correction)?;

    // ── 2. Query visible/cache band ────────────────────────────────────────
    let window = constraints_to_scroll_window(constraints);
    let range = virtualizer.query(&window);
    let cache_first = range.cache_first;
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
    // items), so the loop terminates for every count, the one that means
    // "unknown" included.
    let band_limit = extents.band_limit();
    let band_ceiling = if constraints.remaining_cache_extent.is_finite() {
        *item_count
    } else {
        bounded_unbounded_window(*item_count, cache_first, range.cache_last, warned_unbounded)
    }
    .min(cache_first.saturating_add(band_limit));
    let cache_last = range.cache_last.min(band_ceiling);

    // ── 3. Build logical → dense-slot map from current parent data ─────────
    // O(K) where K = currently attached child count (bounded by viewport).
    logical_to_slot.clear();
    let dense_count = ctx.child_count();
    for slot in 0..dense_count {
        if let Some(pd) = ctx.child_parent_data(slot) {
            let previous = logical_to_slot.insert(pd.index, slot);
            // Two attached children carrying one logical index would leave
            // one of them unpositioned and painted at a stale offset. Every
            // path that stamps an index (adopt-time, relocation, a keyed
            // remap) owes uniqueness; a collision here is a bug in one of
            // them, not a state to tolerate quietly.
            debug_assert!(
                previous.is_none(),
                "BUG: lazy sliver has two attached children stamped with logical index {} \
                 (dense slots {:?} and {slot})",
                pd.index,
                previous,
            );
        }
    }

    // ── 4. Lay out in-band children + dispatch the absent strategy ─────────
    // The constraints an absent item's request carries: cross axis tight,
    // main axis unbounded. The request strategy ignores them.
    let box_constraints = constraints.as_box_constraints(0.0, f64::INFINITY, None);
    // Anchor = first visible item this pass.  Feeds `set_measured` so that
    // re-measuring an item above the viewport emits an `AnchorCorrection`
    // that keeps the viewport pixel-stationary.
    let anchor = (range.first, 0.0_f64);

    for logical_i in cache_first..cache_last {
        if logical_i >= *item_count {
            break;
        }

        let slot = logical_to_slot.get(&logical_i).copied();
        let resident = extents.settle(
            ctx,
            virtualizer,
            logical_i,
            slot,
            constraints,
            anchor,
            pending_correction,
        )?;
        if !resident {
            // Absent: strategy owns the complete decision.
            // match_same_arms: `Scheduled`'s empty body is kept separate from
            // the `#[non_exhaustive]` forward-compat wildcard on purpose — the
            // arm exists to document this variant's semantics, and merging it
            // into `_` would silently absorb future `ChildLayout` variants.
            #[expect(
                clippy::match_same_arms,
                reason = "the empty `Scheduled` arm documents the variant and must not merge into the `#[non_exhaustive]` wildcard, which would absorb future variants"
            )]
            match on_absent(logical_i, dense_count, box_constraints, ctx) {
                ChildLayout::Scheduled => {
                    // Parked for the element tree to service between layout
                    // passes of this frame's fixpoint. Use the virtualizer
                    // extent this pass; a measured list learns the real one
                    // once the request is serviced and a later pass lays it out.
                }
                ChildLayout::NoChild => {
                    // Strategy declined — end of data.  Clamp count to actual.
                    *item_count = logical_i;
                    virtualizer.set_count(logical_i);
                    break;
                }
                ChildLayout::Unwired => {
                    // No request sink wired — expected in Direct/test contexts;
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
    // An authored list re-hints only in a pass that asked something: the
    // estimate then moves only when new answers arrive, and a pass over
    // answers it already holds neither moves it nor rebuilds the index.
    if extents.adapts_estimate()
        && let Some(mean) = virtualizer.measured_mean_in(cache_first..cache_last)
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
    // here, exactly as step 4 lays out the first query's residents: step 10
    // positions every in-band child from the virtualizer's extents, and a
    // resident positioned from an extent this pass never measured (its
    // view changed size, or the pass adapted the hint under it) would be
    // painted at a stale offset — and everything after it with it — until
    // the next frame's first query happened to cover it. Measuring those
    // residents can move the window once more, so the query repeats until
    // the covered range stops growing: a band whose newly covered indices
    // were all attached and all measured smaller than their hints builds
    // and evicts nothing, so nothing else would schedule the pass that
    // requests what the last widening exposed. An authored band asks each
    // newly covered item, so it would widen again on every answer smaller
    // than its hint; the covered range never spans more than the band's
    // limit. The covered range only ever grows, is bounded by the item count
    // and by that limit, so the loop terminates.
    let mut covered_first = cache_first;
    let mut covered_last = cache_last;
    let mut stop = false;
    while !stop {
        let widened = virtualizer.query(&window);
        let next_first = widened.cache_first.min(covered_first);
        let next_last = widened.cache_last.max(covered_last).min(band_ceiling);
        if next_first == covered_first && next_last == covered_last {
            break;
        }
        // An authored band never spans more than its limit: the items a
        // widening past it would cover stay unbuilt. Upward this is the bound
        // that holds, since the band's ceiling caps only its far end.
        if next_last - next_first > band_limit {
            break;
        }
        let newly_covered = (next_first..covered_first).chain(covered_last..next_last);
        for logical_i in newly_covered {
            let slot = logical_to_slot.get(&logical_i).copied();
            let resident = extents.settle(
                ctx,
                virtualizer,
                logical_i,
                slot,
                constraints,
                anchor,
                pending_correction,
            )?;
            if resident {
                continue;
            }
            match on_absent(logical_i, dense_count, box_constraints, ctx) {
                ChildLayout::NoChild => {
                    *item_count = logical_i;
                    virtualizer.set_count(logical_i);
                    stop = true;
                    break;
                }
                ChildLayout::Unwired => {
                    stop = true;
                    break;
                }
                _ => {}
            }
        }
        covered_first = next_first;
        covered_last = next_last;
    }
    let cache_first = covered_first;
    let cache_last = covered_last;
    extents.hand_over_anchor(virtualizer, anchor);

    // ── 4b. Clamp cache_last after possible mid-pass item_count shrink ──────
    // The NoChild branch above may call `virtualizer.set_count(logical_i)`,
    // shrinking `*item_count`.  Shadow `cache_last` so every downstream gate
    // uses the tighter bound; stale high-index children fall outside the
    // in-band check → disposed instead of panicking on `offset_of`.
    let cache_last = cache_last.min(*item_count);

    // ── 5. The attached count this pass positions ─────────────────────────
    // Off-band eviction is not this function's job: the element tree drives
    // it via `SparseChildren::retain_band` using the `cache_first`/
    // `cache_last` band this function returns, which is what avoids an ABA
    // double-remove between the render and element sides.
    let dense_now = ctx.child_count();

    // ── 6. Build slot → logical map for positioning ───────────────────────
    // Rebuilt after the layout pass so newly-materialized children are
    // included.
    let slot_to_logical: Vec<Option<usize>> = (0..dense_now)
        .map(|slot| ctx.child_parent_data(slot).map(|pd| pd.index))
        .collect();

    // ── 7. Write layout_offset to parent data ─────────────────────────────
    // O(K · log n): K slot reads, each offset_of O(log n).
    for (slot, maybe_logical) in slot_to_logical.iter().enumerate() {
        let Some(&logical_i) = maybe_logical.as_ref() else {
            continue;
        };
        let in_band = logical_i >= cache_first && logical_i < cache_last;
        if !in_band {
            continue;
        }
        let layout_offset = virtualizer.offset_of(logical_i);
        if let Some(pd) = ctx.child_parent_data_mut(slot) {
            pd.index = logical_i;
            pd.layout_offset = layout_offset;
        }
    }

    // ── 8. Compute geometry ────────────────────────────────────────────────
    let scroll_extent = virtualizer.total_extent().value();
    let paint_extent = calc_paint_offset(constraints, 0.0, scroll_extent);
    let cache_extent = calc_cache_offset(constraints, 0.0, scroll_extent);
    let geometry = SliverGeometry::new(scroll_extent, paint_extent, 0.0)
        .with_max_paint_extent(scroll_extent)
        .with_cache_extent(cache_extent)
        .with_visual_overflow(
            scroll_extent > constraints.remaining_paint_extent || constraints.scroll_offset > 0.0,
        );

    // ── 9. Position in-band children ───────────────────────────────────────
    placed.clear();
    // Run after geometry is known so `child_paint_offset` clips correctly.
    // O(K · log n): K slots, each offset_of + stored_extent O(log n).
    for (slot, maybe_logical) in slot_to_logical.iter().enumerate() {
        let Some(&logical_i) = maybe_logical.as_ref() else {
            continue;
        };
        let in_band = logical_i >= cache_first && logical_i < cache_last;
        if !in_band {
            continue;
        }
        let layout_offset = virtualizer.offset_of(logical_i);
        let item_extent = stored_extent(virtualizer, logical_i);
        let paint_offset = child_paint_offset(constraints, &geometry, layout_offset, item_extent);
        ctx.position_child(slot, paint_offset);
        placed.push(Placed {
            slot,
            logical: logical_i,
            main: layout_offset,
            cross: 0.0,
            extent: item_extent,
        });
    }

    // ── 10. Anchor correction ───────────────────────────────────────────────
    let geometry = match take_anchor_correction(pending_correction) {
        Some(correction) => geometry.with_scroll_offset_correction(correction),
        None => geometry,
    };

    // Return the geometry and the retained band so the caller can forward it
    // to `ctx.emit_retain_band`.
    Ok((geometry, cache_first, cache_last))
}
