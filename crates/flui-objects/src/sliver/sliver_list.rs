//! `RenderSliverList` — request-strategy lazily-virtualized list of Box children.
//!
//! # Request strategy
//!
//! A pass over the band states the list's [`LazyDemand`]: the indices of the in-band children
//! that are absent, and the band to keep built. Its host, `SliverAdaptorElement<RenderSliverList>`
//! in `flui-view`, takes that demand between layout passes of the frame's layout↔build
//! fixpoint: it mounts the wanted children, evicts those the band does not hold, and marks
//! this sliver for the next pass, so a fresh band is laid out and painted in the same frame
//! that asked for it. Children are never built here; this object carries no child source.
//!
//! Without a host (a render-only harness) the demand is stated and never taken: the list lays
//! out the estimate geometry and renders nothing for the absent children.
//!
//! # Design notes
//!
//! This object carries **no `child_source`** — it cannot build render objects
//! directly. The element tree's child manager owns the construction. Existing
//! arena-resident children (built in a prior pass) are laid out normally; only
//! absent in-band children are wanted.
//!
//! # Sticky rows
//!
//! With [`StickyRows`] the header of the section at the leading edge is painted there over
//! the rows until the next header pushes it off (`super::band_parts`). A header the band has
//! left stays built: the region the list commits keeps its index ([`IndexBand::keeping`]), and
//! the list measures it, places it and shows it last. Its extent is the list's scroll
//! obstruction.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};

use flui_rendering::{
    constraints::{SliverGeometry, child_paint_offset, grid_child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    lazy::{IndexBand, LazyDemand},
    parent_data::SliverMultiBoxAdaptorParentData,
    pipeline::LocalRenderInvalidationHandle,
    protocol::ChildLayout,
    traits::{PinnedBefore, RenderSliver},
    virtualization::Virtualizer,
};

use super::announced_set::AnnouncedSet;
use super::answer_settlement::{AnswerSettlement, BandSettlement};
use super::band_parts::{BandParts, add_correction};
use super::item_effect::{ItemEffect, ItemEffects, ItemsLaidOut};
use super::key_slots::KeySlots;
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::{PlacedChild, Placement, PlacementTrack};
use super::sticky_rows::{StickyRows, replace_sticky_rows, sticky_obstruction_before};
use super::virtualized_band::{
    BandExtents, WalkedBand, constraints_to_scroll_window, stored_extent, walk_virtualizer_band,
};
use crate::shown::{PartsBuilder, SliverParts};

// ============================================================================
// RENDER OBJECT
// ============================================================================

/// A request-strategy lazily-virtualized `SliverList` (the render half).
///
/// Lays out the resident children of the visible-plus-cache band and wants the absent ones in
/// its [`demand`](Self::demand), which the element tree serves between layout passes of the same
/// frame (see the module doc).
///
/// # Child manager
///
/// The manager that serves the demand is
/// `SliverAdaptorElement<RenderSliverList>` (`flui-view`); this object is the
/// render half of that split.
///
/// # Construction
///
/// ```
/// use flui_objects::RenderSliverList;
///
/// let list = RenderSliverList::new(10_000, 48.0);
/// assert_eq!(list.item_count(), 10_000);
/// ```
///
/// `default_extent_estimate` must be finite and positive; it seeds the
/// [`Virtualizer`] until real measurements arrive from laid-out children.
pub struct RenderSliverList {
    // ── item count ───────────────────────────────────────────────────────────
    /// Total known item count (may be updated via `set_item_count` once
    /// the child manager learns the real count from the data source).
    item_count: usize,
    /// What the children are announced as.
    announced: AnnouncedSet,

    /// Estimate currently assigned to unmeasured children.
    default_extent_estimate: f64,

    // ── virtualization state ─────────────────────────────────────────────────
    /// Protocol-agnostic windowing engine.
    virtualizer: Virtualizer,
    /// Whether it learned an extent the estimate of the others does not follow yet.
    learned: Cell<bool>,

    /// Logical → dense-slot map rebuilt from parent-data on every pass.
    /// Kept as a field to reuse the allocation across passes.
    slots: KeySlots<usize>,

    // ── anchor correction ───────────────────────────────────────────────────
    /// The row shown when a layout began, so a walk that fails partway keeps
    /// its correction only while the next layout's offset still names that row.
    settlement: AnswerSettlement,

    // ── shown answer ────────────────────────────────────────────────────────
    /// The children the last layout positioned in the band, shown, and the
    /// pinned residents it laid out outside it, announced. Paint, hit testing
    /// and the semantics visit read it.
    shown: SliverParts,

    /// The item count already warned about for an unbounded main axis, so the
    /// truncation warns once rather than once per frame.
    warned_unbounded: Option<usize>,

    // ── placement ───────────────────────────────────────────────────────────
    /// Animates the children of an animated list into their new positions.
    placement: PlacementTrack,
    /// The children the last pass positioned. Kept to reuse the allocation.
    placed_children: Vec<PlacedChild>,
    /// The pinned residents outside the band (`set_pinned`).
    pinned: PinnedChildren<usize>,
    /// The items the last layout keeps built, and the absent ones it wants.
    demand: LazyDemand<usize>,
    /// The headers of the list's sections, when its rows stick (`set_sticky_rows`).
    sticky: Option<Rc<StickyRows>>,
    /// How an item is shown by its place in the viewport (`set_item_effect`).
    effects: ItemEffects,
}

impl RenderSliverList {
    /// Creates a new `RenderSliverList`.
    ///
    /// `default_extent_estimate` must be finite and positive; it seeds the
    /// [`Virtualizer`] until real measurements arrive from laid-out children.
    ///
    /// # Panics
    ///
    /// Panics if `default_extent_estimate` is not finite or is zero/negative —
    /// a zero estimate would produce a virtualizer with infinite band width.
    #[must_use]
    pub fn new(item_count: usize, default_extent_estimate: f64) -> Self {
        assert!(
            default_extent_estimate.is_finite() && default_extent_estimate > 0.0,
            "default_extent_estimate must be finite and positive, got {default_extent_estimate}",
        );
        Self {
            item_count,
            announced: AnnouncedSet::of_items(flui_semantics::SemanticsCollectionKind::List),
            default_extent_estimate,
            virtualizer: Virtualizer::new(item_count, default_extent_estimate),
            learned: Cell::new(false),
            slots: KeySlots::new(),
            settlement: AnswerSettlement::new(),
            shown: SliverParts::new(),
            warned_unbounded: None,
            placement: PlacementTrack::default(),
            placed_children: Vec::new(),
            pinned: PinnedChildren::default(),
            demand: LazyDemand::new(),
            sticky: None,
            effects: ItemEffects::default(),
        }
    }

    /// The known item count (the data source length as last told).
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Names the collection for assistive technology: the label of the list
    /// or grid node this sliver publishes.
    pub fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.announced.set_label(label)
    }

    /// Declares how many members the set of this sliver's children has, in place of the count of its
    /// items. `None` declares no set: the sliver has no node, and one above it says what the
    /// children are.
    pub fn set_semantic_set(
        &mut self,
        set: Option<flui_semantics::SetSize>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.announced.declare(set)
    }

    /// Updates the known item count.  Call when the data source length changes.
    pub fn set_item_count(&mut self, count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.item_count == count {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.item_count = count;
        self.virtualizer.set_count(count);
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Replaces the estimate the list starts from. It counts only while no child is
    /// measured: from then on the layout estimates from its own measurements.
    ///
    /// # Panics
    ///
    /// Panics if `estimate` is not finite and positive, as [`new`](Self::new)
    /// does.
    pub fn set_default_extent_estimate(
        &mut self,
        estimate: f64,
    ) -> flui_rendering::RenderUpdateImpact {
        assert!(
            estimate.is_finite() && estimate > 0.0,
            "default_extent_estimate must be finite and positive, got {estimate}",
        );
        if self.default_extent_estimate == estimate {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.default_extent_estimate = estimate;
        // Once a child is measured the layout keeps the estimate itself, at the mean of what the
        // band measured, and moves the scroll offset with it so the content on screen stays put.
        // The caller's value would move that content, and the next layout would take it back.
        if self.virtualizer.measured_count() > 0 || !self.virtualizer.set_default_estimate(estimate)
        {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Animate children into new positions after the owner changes its
    /// roster (see [`Placement`]); `None` places them at once.
    pub fn set_placement(
        &mut self,
        placement: Option<&Placement>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.placement.set(placement)
    }

    /// The indices of the pinned residents outside the band, ascending. Each is laid
    /// out after the band at its estimated offset, adds nothing to the
    /// geometry, the anchor or the measured extents, and is announced:
    /// semantics keeps it, and paint and hit testing do not reach it.
    pub fn set_pinned(&mut self, indices: &[usize]) -> flui_rendering::RenderUpdateImpact {
        self.pinned.set(indices)
    }

    /// What the last layout asked of the host that builds this sliver's children. It is the
    /// host's to read: a second reader takes the host's keys, and the next layout names them
    /// again.
    pub fn demand_mut(&mut self) -> &mut LazyDemand<usize> {
        &mut self.demand
    }

    /// What the last layout asked of the host, to read: the region it keeps.
    #[must_use]
    pub const fn demand(&self) -> &LazyDemand<usize> {
        &self.demand
    }

    /// Sticks the header of the section at the leading edge, or none with `None` (see the
    /// module documentation). Headers equal to the ones held, shared or not, are no change.
    pub fn set_sticky_rows(
        &mut self,
        sticky: Option<&Rc<StickyRows>>,
    ) -> flui_rendering::RenderUpdateImpact {
        replace_sticky_rows(&mut self.sticky, sticky)
    }

    /// Shows each item through `effect`, or as it is laid out with `None` ([`ItemEffect`]). The
    /// stuck header and the pinned residents outside the band are shown without it.
    pub fn set_item_effect(
        &mut self,
        effect: Option<&Rc<dyn ItemEffect>>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.effects.set(effect)
    }

    /// The scroll offset, in logical pixels from the list's start, where item `index` begins,
    /// using measured extents where known and the default estimate elsewhere; `None` when
    /// `index` is out of bounds.
    ///
    /// Complexity: `O(log n)`.
    #[must_use]
    pub fn item_offset(&self, index: usize) -> Option<f64> {
        (index < self.virtualizer.len()).then(|| self.virtualizer.offset_of(index))
    }

    /// The scroll obstruction, in logical pixels, that this list's sticky header paints in front
    /// of item `index`: `0.0` when the list has no sticky rows, `index` precedes the first
    /// header, or `index` is itself the header.
    ///
    /// Complexity: `O(log n)` in the number of headers.
    #[must_use]
    pub fn obstruction_before_item(&self, index: usize) -> f64 {
        sticky_obstruction_before(self.sticky.as_deref(), &self.virtualizer, index)
    }

    /// The scroll offset, in logical pixels from the list's start, that reveals item `index` at
    /// the leading edge: [`item_offset`](Self::item_offset), less
    /// [`obstruction_before_item`](Self::obstruction_before_item), so the item lands below its
    /// section's stuck header rather than behind it. Not below zero.
    ///
    /// Complexity: `O(log n)` in the item count and in the number of headers.
    #[must_use]
    pub fn reveal_offset(&self, index: usize) -> Option<f64> {
        let offset = self.item_offset(index)?;
        Some((offset - self.obstruction_before_item(index)).max(0.0))
    }
}

impl fmt::Debug for RenderSliverList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSliverList")
            .field("item_count", &self.item_count)
            .field("shown", &self.shown.shown_count())
            .field(
                "pending_correction",
                &self.settlement.moved(&self.virtualizer),
            )
            .finish_non_exhaustive()
    }
}

impl Clone for RenderSliverList {
    fn clone(&self) -> Self {
        Self {
            item_count: self.item_count,
            announced: self.announced.clone(),
            default_extent_estimate: self.default_extent_estimate,
            virtualizer: self.virtualizer.clone(),
            learned: self.learned.clone(),
            slots: KeySlots::new(), // transient: reset each pass
            settlement: AnswerSettlement::new(),
            shown: self.shown.clone(),
            warned_unbounded: None,
            placement: self.placement.clone(),
            placed_children: Vec::new(),
            pinned: self.pinned.clone(),
            demand: LazyDemand::new(), // transient: stated by each pass
            sticky: self.sticky.clone(),
            effects: self.effects.clone(),
        }
    }
}

// ============================================================================
// Inspect + capability impls
// ============================================================================

impl Inspect for RenderSliverList {
    fn kind(&self) -> &'static str {
        "RenderSliverList"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("item_count", &self.item_count);
    }
}

// ============================================================================
// RenderSliver impl
// ============================================================================

impl RenderSliverList {
    /// Walks the band, then shows every child it positions, announces the pinned residents
    /// it lays out outside the band and shows the stuck header last (`super::band_parts`).
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        let window = constraints_to_scroll_window(&constraints);
        self.settlement.begin(&self.virtualizer, window.offset);
        if let BandSettlement::Alone(correction) =
            self.settlement.settle(&self.virtualizer, window.offset)
        {
            return Ok((SliverGeometry::scroll_offset_correction(correction), pass));
        }

        let mut requested = false;
        let mut walk_moves = 0.0;
        let mut demand = ctx.demand_pass(&mut self.demand);
        let extents = BandExtents::Measured {
            learned: &self.learned,
        };
        let WalkedBand {
            mut geometry,
            band,
            shown,
        } = walk_virtualizer_band(
            &mut self.virtualizer,
            &mut self.slots,
            &mut self.item_count,
            &mut walk_moves,
            &mut self.warned_unbounded,
            &constraints,
            ctx,
            &extents,
            &mut |index| {
                let outcome = demand.want(index);
                requested |= matches!(outcome, ChildLayout::Scheduled);
                outcome
            },
            &mut self.placed_children,
        )?;
        if self.settlement.has_shown() {
            let moved = self.settlement.moved(&self.virtualizer);
            geometry.scroll_offset_correction = (moved != 0.0).then_some(moved);
        }
        let sticky = self.sticky.as_deref().and_then(|rows| {
            rows.stuck(&self.virtualizer, &constraints)
                .map(|header| (rows, header))
        });
        // The stuck header's offset is the sticky rule's: it takes no part in placement,
        // and `BandParts` takes the placed children without it.
        if let Some((_, header)) = sticky {
            self.placed_children.retain(|child| child.logical != header);
        }
        if self.placement.is_active() {
            let settled = !requested && geometry.scroll_offset_correction.is_none();
            self.placement.place(
                &self.placed_children,
                settled,
                &constraints,
                |child, main, cross| {
                    ctx.position_child(
                        child.slot,
                        grid_child_paint_offset(&constraints, &geometry, main, child.extent, cross),
                    );
                },
            );
        }
        let item_count = self.item_count;
        let pinned_constraints = constraints.as_box_constraints(0.0, f64::INFINITY, None);
        let mut sticky_moves = 0.0;
        let stuck = BandParts {
            items: ItemsLaidOut {
                constraints: &constraints,
                geometry: &geometry,
                item_cross_extent: constraints.cross_axis_extent,
                placement: Some(&self.placement),
            },
            effects: &self.effects,
            band: band.clone(),
            placed_child: &self.placed_children,
            rows: self.sticky.as_deref(),
            sticky,
        }
        .lay_out(
            &mut self.virtualizer,
            ctx,
            &mut pass,
            &mut demand,
            &self.pinned,
            |virtualizer, index| {
                (index < item_count).then(|| {
                    let layout_offset = virtualizer.offset_of(index);
                    let extent = stored_extent(virtualizer, index);
                    PinnedPlace {
                        constraints: pinned_constraints,
                        layout_offset,
                        paint_offset: child_paint_offset(
                            &constraints,
                            &geometry,
                            layout_offset,
                            extent,
                        ),
                    }
                })
            },
            &extents,
            &mut sticky_moves,
        )?;
        // A stuck header the band left, measured for the first time, moves the anchor.
        if self.settlement.has_shown() {
            let moved = self.settlement.moved(&self.virtualizer);
            geometry.scroll_offset_correction = (moved != 0.0).then_some(moved);
        } else {
            add_correction(&mut geometry, sticky_moves);
        }
        ctx.retain(
            demand,
            IndexBand::new(band).showing(shown).keeping(stuck.kept),
        );
        self.settlement.close();
        Ok((
            geometry
                .with_max_scroll_obstruction(stuck.obstruction)
                // The stuck header leaves with its section.
                .with_pinned_extent(0.0),
            pass,
        ))
    }
}

impl RenderSliver for RenderSliverList {
    type Arity = Variable;
    type ParentData = SliverMultiBoxAdaptorParentData;

    fn pinned_before_child(
        &self,
        _child_slot: usize,
        parent_data: Option<&SliverMultiBoxAdaptorParentData>,
    ) -> PinnedBefore {
        parent_data.map_or(PinnedBefore::Nothing, |data| {
            PinnedBefore::Extent(self.obstruction_before_item(data.index))
        })
    }

    /// What the last layout shows, the number of children it shows, and the anchor correction
    /// it holds for the next pass.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
        out.field(
            "pending_correction",
            &self.settlement.moved(&self.virtualizer),
        )
        .unit(Unit::LogicalPx);
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        self.announced.describe(self.item_count, config);
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
        self.shown
            .commit(laid_out)
            .map(|geometry| self.effects.over(geometry))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.shown.paint(ctx);
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.placement.attach(handle);
    }

    fn detach(&mut self) {
        self.placement.detach();
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        self.shown.hit_test(ctx)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.shown.publishes(child_slot)
    }

    fn describe_approximate_paint_clip(&self, child_slot: usize, _size: Size) -> Option<Rect> {
        self.shown.clip_of(child_slot)
    }
}

// ============================================================================
// UNIT TESTS
// ============================================================================
