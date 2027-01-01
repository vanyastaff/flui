//! `RenderSliverPersistentHeader` family — headers that shrink to a minimum
//! extent as the viewport scrolls, in four combinations of "does it scroll
//! off?" and "does it float back into view on reverse scroll?".
//!
//! # The four variants
//!
//! | Type | Scrolls off? | Floats back in on reverse scroll? |
//! |------|-------------|-----------------------------------|
//! | [`RenderSliverScrollingPersistentHeader`] | yes | no |
//! | [`RenderSliverPinnedPersistentHeader`] | no (pinned) | n/a (always visible) |
//! | [`RenderSliverFloatingPersistentHeader`] | yes | yes |
//! | [`RenderSliverFloatingPinnedPersistentHeader`] | no (pinned) | yes (grows back) |
//!
//! # Rust shape — two families, not one generic
//!
//! The four variants split along where the *state*, not just the
//! *behavior*, actually diverges:
//!
//! - **Scrolling / Pinned** (this module's [`RenderSliverScrollingPersistentHeader`]
//!   and [`RenderSliverPinnedPersistentHeader`]) carry no animation state at
//!   all and their `perform_layout`/geometry formulas differ enough (Pinned's
//!   `max_scroll_obstruction_extent` contribution, its always-`0.0` child
//!   position, its distinct cache-extent formula) that collapsing them into
//!   one generic — à la [`RenderClip<S>`](crate::RenderClip) —
//!   would add ceremony without deduplicating anything nontrivial. They are
//!   two small, independent structs, each embedding [`PersistentHeaderCore`]
//!   directly.
//! - **Floating / FloatingPinned** ([`RenderSliverFloatingPersistentHeader`],
//!   [`RenderSliverFloatingPinnedPersistentHeader`]) share their layout
//!   around the floating state, which lives in `floating_header_state.rs`
//!   and which the child-sized
//!   [`RenderSliverFloatingHeader`](super::RenderSliverFloatingHeader) keeps
//!   too:
//!   [`RenderSliverFloatingExtentHeader<M>`] is generic over the sealed
//!   [`FloatingHeaderMode`] trait, which carries only the `update_geometry`
//!   formula difference between the two. [`RenderSliverFloatingPersistentHeader`]
//!   and [`RenderSliverFloatingPinnedPersistentHeader`] are type aliases
//!   monomorphizing it.
//!
//! # Integration
//!
//! The widget's floating-header host observes scroll activity and sends
//! monotone [`SnapCommand`] values through its element. The render object
//! applies each command once, preserving the separation between widget-owned
//! controller lifetime and render-owned invalidation subscriptions. Header
//! children are ordinary views; no delegate rebuilds them from layout.
//!
//! Descendant reveal uses the framework's semantics scroll-ancestor routing
//! (ADR-0168), rather than an imperative method on every render object.
//!
//! # Traps
//!
//! 1. `update_child` is called only under a three-way change-detection guard
//!    (needs-update / shrink-offset changed / overlaps-content changed), never
//!    unconditionally — see [`PersistentHeaderCore::layout_child`].
//! 2. The floating variants' `update_geometry` uses `effective_scroll_offset`
//!    for `paint_extent` but **raw** `constraints.scroll_offset` for
//!    `layout_extent` — conflating the two breaks the "float back into view
//!    without pushing siblings" effect.
//! 3. The floating state's outer gate (`floating_header_state.rs`) is a
//!    conjunction with history: "have we laid out before, AND (scrolling
//!    backward OR already partially revealed)", and both disjuncts matter.
//! 4. A reveal has two disjuncts there (`user_scroll_direction == Forward`
//!    OR `last_started_scroll_direction == Some(Forward)`); the second
//!    exists for pointer and wheel scrolling.
//! 5. `max_scroll_obstruction_extent` must be reported on the Pinned /
//!    FloatingPinned variants even though nothing inside this render object
//!    consumes it: it sets `pinned_extent`, which a reveal of a child after it reads for each sliver
//!    that `RenderViewport::laid_out_before` names. It does **not** feed the *next sibling's*
//!    `SliverConstraints.overlap`: the viewport computes `overlap` from an
//!    accumulated paint offset built from `paint_extent`
//!    (`layout_child_sequence` in `viewport/core.rs`), not from the obstruction extent.
//! 6. The stretch trigger is **edge-triggered** (`stretch_offset >= trigger
//!    && last_stretch_offset < trigger`), running once per crossing, not once
//!    per frame spent at or above the trigger. Flutter compares the previous
//!    stretch with `<=`, which runs it again on every layout that rests
//!    exactly on the offset.
//! 7. `layout_child`'s own
//!    stretch-offset formula (used for the child's box constraints, gated on
//!    `constraints.scroll_offset == 0.0`) is a **different formula** from
//!    `update_geometry`'s stretch-offset (used for `max_paint_extent`, gated
//!    only on `stretch_configuration.is_some()`, no scroll-offset check).
//!    Reusing one for the other silently changes stretch behavior.

use std::{fmt, marker::PhantomData, rc::Rc};

use flui_animation::AnimationController;
use flui_foundation::Single;
use flui_foundation::geometry::Axis;
use flui_foundation::inspect::{Fields, Inspect, Unit};

use flui_layer::StaysWithin;
use flui_rendering::{
    constraints::{MovesAlong, SliverConstraints, SliverGeometry, child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::RenderSliver,
    view::ScrollDirection,
};

use super::floating_header_state::{
    FloatingHeaderSnapConfiguration, FloatingHeaderState, SnapAction, SnapCommand,
};
use super::kept_place;

// =============================================================================
// Configuration types
// =============================================================================

/// Told when a stretched header's over-scroll reaches
/// [`stretch_trigger_offset`](OverScrollHeaderStretchConfiguration::stretch_trigger_offset):
/// once per crossing, on the layout whose stretch first reaches the offset,
/// and again only after a layout whose stretch fell below it.
///
/// It runs inside layout, so it records state and schedules work (a rebuild,
/// an animation, a refresh); it does not change the tree.
#[derive(Clone)]
pub struct StretchTrigger(Rc<dyn Fn()>);

impl StretchTrigger {
    /// A trigger that runs `on_stretch_trigger` at each crossing.
    #[must_use]
    pub fn new(on_stretch_trigger: impl Fn() + 'static) -> Self {
        Self(Rc::new(on_stretch_trigger))
    }

    fn notify(&self) {
        (self.0)();
    }
}

impl fmt::Debug for StretchTrigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StretchTrigger").finish_non_exhaustive()
    }
}

/// Specifies how a header stretches past its maximum extent when the scroll
/// view over-scrolls at its start, and what it tells when the stretch gets
/// far enough.
///
/// [`on_stretch_trigger`](Self::on_stretch_trigger) runs **edge-triggered**,
/// once per crossing of `stretch_trigger_offset` — see
/// `PersistentHeaderCore::layout_child`.
#[derive(Clone, Debug)]
pub struct OverScrollHeaderStretchConfiguration {
    /// The over-scroll extent, in logical pixels, at which
    /// [`on_stretch_trigger`](Self::on_stretch_trigger) runs.
    pub stretch_trigger_offset: f64,
    /// Run once each time the stretch reaches `stretch_trigger_offset`.
    pub on_stretch_trigger: Option<StretchTrigger>,
}

impl OverScrollHeaderStretchConfiguration {
    /// Creates a stretch configuration with an explicit trigger offset and
    /// an optional trigger.
    #[must_use]
    pub fn new(stretch_trigger_offset: f64, on_stretch_trigger: Option<StretchTrigger>) -> Self {
        Self {
            stretch_trigger_offset,
            on_stretch_trigger,
        }
    }
}

impl Default for OverScrollHeaderStretchConfiguration {
    fn default() -> Self {
        Self {
            stretch_trigger_offset: 100.0,
            on_stretch_trigger: None,
        }
    }
}

// =============================================================================
// PersistentHeaderCore — shared by all four variants
// =============================================================================

/// State and layout math shared by every persistent-header variant.
///
/// `min_extent`/`max_extent` are plain fields here, not a delegate: a
/// delegate that supplies them at the *widget* layer is a `build`-producing,
/// View-shaped concept that doesn't belong in `flui-rendering`.
#[derive(Debug)]
struct PersistentHeaderCore {
    stretch_configuration: Option<OverScrollHeaderStretchConfiguration>,
    /// The stretch the previous layout gave the child, in logical pixels: the
    /// trigger is armed while it is below `stretch_trigger_offset`. Starts at
    /// `0.0`, no stretch, so a first layout already past a positive offset
    /// runs the trigger; an offset of zero or below is reached by every
    /// layout and so never crossed.
    last_stretch_offset: f64,
    /// Starts `true` — the very first `layout_child` call always
    /// invokes `update_child` regardless of shrink-offset/overlap history.
    needs_update_child: bool,
    last_shrink_offset: f64,
    last_overlaps_content: bool,
    min_extent: f64,
    max_extent: f64,
    /// Where the last layout has the header keep its place; `None` where it goes with the content.
    stays: Option<StaysWithin>,
    /// Build-during-layout mailbox (ADR-0017), when an element is driving a
    /// delegate. `None` for a header with a static child — including every
    /// render-harness test, which is why publishing is not unconditional.
    shrink_cell: Option<std::rc::Rc<crate::layout::HeaderShrinkCell>>,
}

impl PersistentHeaderCore {
    fn sanitize_extent(value: f64) -> f64 {
        if value.is_finite() && value >= 0.0 {
            value
        } else {
            0.0
        }
    }

    fn new(
        min_extent: f64,
        max_extent: f64,
        stretch_configuration: Option<OverScrollHeaderStretchConfiguration>,
    ) -> Self {
        let min_extent = Self::sanitize_extent(min_extent);
        let max_extent = Self::sanitize_extent(max_extent).max(min_extent);
        Self {
            stretch_configuration,
            last_stretch_offset: 0.0,
            needs_update_child: true,
            last_shrink_offset: 0.0,
            last_overlaps_content: false,
            min_extent,
            max_extent,
            stays: None,
            shrink_cell: None,
        }
    }

    /// Over how much of the scroll past the edge the header changes: until it is as short as it gets, and
    /// one that a delegate builds until the whole of it is scrolled, since that is what it is told of.
    fn changes(&self) -> f64 {
        if self.shrink_cell.is_some() && self.max_extent > self.min_extent {
            self.max_extent
        } else {
            self.max_extent - self.min_extent
        }
    }

    /// How far the header moves along where the content is pulled past its start: one that stretches
    /// there is another in each frame.
    fn moves_unless_pulled(&self, constraints: &SliverConstraints) -> MovesAlong {
        if self.stretch_configuration.is_some() {
            kept_place::moves_from_the_start(constraints)
        } else if self.stays.is_some() {
            kept_place::moves_unless_pulled(constraints)
        } else {
            MovesAlong::FREELY
        }
    }

    /// Paints the child where the last layout has it stay.
    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        match self.stays {
            // It stands while the space around it scrolls (ADR-0622 §5).
            Some(within) => ctx.paint_child_in_own_space(within),
            None => ctx.paint_child(),
        }
    }

    fn set_min_extent(&mut self, min_extent: f64) -> bool {
        let min_extent = Self::sanitize_extent(min_extent);
        if self.min_extent == min_extent {
            return false;
        }
        self.min_extent = min_extent;
        if self.max_extent < min_extent {
            self.max_extent = min_extent;
        }
        // Every dirtying event forces `needs_update_child`, not just a
        // shrink-offset change — a future delegate-driven child rebuild
        // must see the extent change even if the shrink offset happens to
        // land on the same numeric value as before.
        self.needs_update_child = true;
        true
    }

    fn set_max_extent(&mut self, max_extent: f64) -> bool {
        let max_extent = Self::sanitize_extent(max_extent).max(self.min_extent);
        if self.max_extent == max_extent {
            return false;
        }
        self.max_extent = max_extent;
        self.needs_update_child = true;
        true
    }

    fn set_stretch_configuration(
        &mut self,
        stretch_configuration: Option<OverScrollHeaderStretchConfiguration>,
    ) -> bool {
        let was_some = self.stretch_configuration.is_some();
        let now_some = stretch_configuration.is_some();
        self.stretch_configuration = stretch_configuration;
        was_some != now_some
    }

    /// `update_geometry`'s stretch-offset formula — gated ONLY on
    /// `stretch_configuration.is_some()`, with **no** `scroll_offset == 0.0`
    /// check. This is a genuinely different formula from
    /// [`Self::layout_child`]'s own stretch-offset computation (trap #7 in
    /// the module docs); conflating them is an easy bug.
    fn stretch_offset_for_geometry(&self, constraints: &SliverConstraints) -> f64 {
        if self.stretch_configuration.is_some() {
            over_scroll(constraints)
        } else {
            0.0
        }
    }

    /// Lays out the child, including:
    /// - the three-way change-detection guard before calling `update_child`
    ///   (trap #1);
    /// - the `min_extent <= max_extent` invariant check;
    /// - a stretch-offset formula gated on `constraints.scroll_offset ==
    ///   0.0` — **distinct** from [`Self::stretch_offset_for_geometry`]
    ///   (trap #7);
    /// - the edge-triggered stretch trigger (trap #6).
    ///
    /// Returns the child's post-layout main-axis extent (`0.0` if there is no
    /// child).
    /// Attaches the build-during-layout mailbox this header publishes into.
    ///
    /// Set once by the element that owns the delegate, in its first build. A header with
    /// a static child never calls this and publishes nothing.
    /// Record the core's fields shared by every header variant.
    fn inspect_core(&self, out: &mut Fields<'_>) {
        out.field("min_extent", &self.min_extent)
            .unit(Unit::LogicalPx);
        out.field("max_extent", &self.max_extent)
            .unit(Unit::LogicalPx);
        if let Some(stretch) = &self.stretch_configuration {
            out.field("stretch_trigger_offset", &stretch.stretch_trigger_offset)
                .unit(Unit::LogicalPx);
        }
    }

    fn set_shrink_cell(&mut self, cell: std::rc::Rc<crate::layout::HeaderShrinkCell>) {
        self.shrink_cell = Some(cell);
        // The delegate has never been built against this header, so the next
        // layout must publish regardless of how the offsets compare.
        self.needs_update_child = true;
    }

    fn layout_child(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
        constraints: &SliverConstraints,
        scroll_offset: f64,
        overlaps_content: bool,
        update_child: impl FnOnce(f64, bool),
    ) -> flui_rendering::RenderResult<f64> {
        let shrink_offset = scroll_offset.min(self.max_extent);
        if self.needs_update_child
            || self.last_shrink_offset != shrink_offset
            || self.last_overlaps_content != overlaps_content
        {
            // Publish before the direct callback: the cell is what an
            // element-driven delegate rebuilds from, and it is serviced
            // *between* layout passes (ADR-0017) rather than here — the layout
            // walk holds the render tree, so building now would self-deadlock.
            if let Some(cell) = &self.shrink_cell {
                let shrink = crate::layout::HeaderShrink {
                    shrink_offset,
                    overlaps_content,
                };
                // `needs_update_child` is a force-dirty signal the payload
                // cannot express: an extent change demands a rebuild even
                // though the header has not moved, so an equality-gated
                // publish would silently drop it.
                if self.needs_update_child {
                    cell.publish_forced(shrink);
                } else {
                    cell.publish(shrink);
                }
            }
            update_child(shrink_offset, overlaps_content);
            self.last_shrink_offset = shrink_offset;
            self.last_overlaps_content = overlaps_content;
            self.needs_update_child = false;
        }
        debug_assert!(
            self.min_extent <= self.max_extent,
            "min_extent ({}) must not exceed max_extent ({})",
            self.min_extent,
            self.max_extent,
        );

        // Stretch extent for the CHILD's own box constraints — gated on
        // `scroll_offset == 0.0` (`:243-246`). See trap #7: this is NOT the
        // same formula `update_geometry` uses.
        let stretch_offset =
            if self.stretch_configuration.is_some() && constraints.scroll_offset == 0.0 {
                over_scroll(constraints)
            } else {
                0.0
            };

        let child_extent = if ctx.child_count() > 0 {
            let max_child_extent =
                self.min_extent.max(self.max_extent - shrink_offset) + stretch_offset;
            let child_size = ctx.layout_box_child(
                0,
                constraints.as_box_constraints(0.0, max_child_extent, None),
            )?;
            match constraints.axis() {
                Axis::Horizontal => child_size.width,
                Axis::Vertical => child_size.height,
            }
        } else {
            0.0
        };

        // The new stretch is recorded before the trigger runs, so a trigger
        // that panics has still disarmed this crossing.
        let previous_stretch_offset =
            std::mem::replace(&mut self.last_stretch_offset, stretch_offset);
        if let Some(cfg) = self.stretch_configuration.as_ref()
            && let Some(trigger) = cfg.on_stretch_trigger.as_ref()
            && stretch_offset >= cfg.stretch_trigger_offset
            && previous_stretch_offset < cfg.stretch_trigger_offset
        {
            trigger.notify();
        }

        Ok(child_extent)
    }
}

/// How far the viewport is scrolled past its start, which reaches a header as a negative overlap.
/// A positive one is a pinned sliver before it, which stretches nothing.
fn over_scroll(constraints: &SliverConstraints) -> f64 {
    (-constraints.overlap).max(0.0)
}

/// How much of a header of `max_extent` that takes no room in the layout the cache has: past the edge it
/// is there for a scroll that brings it in (ADR-0639 §4).
fn cached_ahead(constraints: &SliverConstraints, max_extent: f64) -> f64 {
    if constraints.scroll_offset > 0.0 {
        0.0
    } else {
        constraints.calculate_cache_offset(0.0, max_extent)
    }
}

fn layout_impact(changed: bool) -> flui_rendering::RenderUpdateImpact {
    if changed {
        flui_rendering::RenderUpdateImpact::LAYOUT
    } else {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

/// Positions the sliver's Box child (if any) using the shared
/// `child_paint_offset` helper, reusing the trick already established by
/// `RenderSliverToBoxAdapter`/`RenderSliverFillRemaining*`: the helper wants
/// `layout_offset` measured from the sliver's own scroll origin, so we pass
/// `child_position + constraints.scroll_offset` and let it cancel back to
/// `child_position` internally.
fn position_persistent_header_child(
    ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    constraints: &SliverConstraints,
    geometry: &SliverGeometry,
    child_position: f64,
    child_extent: f64,
) {
    if ctx.child_count() == 0 {
        return;
    }
    let layout_offset = child_position + constraints.scroll_offset;
    let offset = child_paint_offset(constraints, geometry, layout_offset, child_extent);
    ctx.position_child(0, offset);
}

// =============================================================================
// RenderSliverScrollingPersistentHeader — "no effort to avoid overlapping"
// =============================================================================

/// Generate the extent, stretch, and shrink-cell accessors every persistent
/// header delegates to its [`PersistentHeaderCore`].
///
/// The pinned, scrolling, and floating variants hold the same core and differ
/// only in layout behavior, so the delegation surface has one body per method.
/// The impl header is passed verbatim, which is what lets the generic floating
/// base take part.
macro_rules! header_core_accessors {
    (impl $($header:tt)*) => {
        impl $($header)* {
            /// The current minimum extent.
            #[must_use]
            pub fn min_extent(&self) -> f64 {
                self.core.min_extent
            }

            /// The current maximum extent.
            #[must_use]
            pub fn max_extent(&self) -> f64 {
                self.core.max_extent
            }

            /// Replaces the minimum extent and returns the exact pipeline
            /// impact.
            pub fn set_min_extent(
                &mut self,
                min_extent: f64,
            ) -> flui_rendering::RenderUpdateImpact {
                layout_impact(self.core.set_min_extent(min_extent))
            }

            /// Attaches the build-during-layout mailbox this header publishes
            /// into (ADR-0017). Set by the element that drives a delegate; a
            /// header with a static child leaves it unset and publishes
            /// nothing.
            pub fn set_shrink_cell(
                &mut self,
                cell: std::rc::Rc<crate::layout::HeaderShrinkCell>,
            ) {
                self.core.set_shrink_cell(cell);
            }

            /// Replaces the maximum extent and returns the exact pipeline
            /// impact.
            pub fn set_max_extent(
                &mut self,
                max_extent: f64,
            ) -> flui_rendering::RenderUpdateImpact {
                layout_impact(self.core.set_max_extent(max_extent))
            }

            /// Replaces the stretch configuration; the impact reports layout
            /// when the configuration's presence changed.
            pub fn set_stretch_configuration(
                &mut self,
                stretch: Option<OverScrollHeaderStretchConfiguration>,
            ) -> flui_rendering::RenderUpdateImpact {
                layout_impact(self.core.set_stretch_configuration(stretch))
            }

            /// Installs a stretch configuration (builder style).
            #[must_use]
            pub fn with_stretch_configuration(
                mut self,
                stretch: OverScrollHeaderStretchConfiguration,
            ) -> Self {
                self.core.stretch_configuration = Some(stretch);
                self
            }
        }
    };
}

/// A header that shrinks to `min_extent` as it hits the leading edge of the
/// viewport, then scrolls off normally.
#[derive(Debug)]
pub struct RenderSliverScrollingPersistentHeader {
    core: PersistentHeaderCore,
}

header_core_accessors!(impl RenderSliverScrollingPersistentHeader);

impl RenderSliverScrollingPersistentHeader {
    /// Creates a scrolling persistent header with the given extents.
    #[must_use]
    pub fn new(min_extent: f64, max_extent: f64) -> Self {
        Self {
            core: PersistentHeaderCore::new(min_extent, max_extent, None),
        }
    }

    /// The child position uses the **raw**, pre-clamp `paint_extent` local
    /// (`raw_paint_extent - child_extent`), not the clamped value stored on
    /// `SliverGeometry`.
    fn update_geometry(
        &self,
        constraints: &SliverConstraints,
        child_extent: f64,
    ) -> (SliverGeometry, f64) {
        let stretch_offset = self.core.stretch_offset_for_geometry(constraints);
        let max_extent = self.core.max_extent;
        let raw_paint_extent = max_extent - constraints.scroll_offset;
        let cache_extent = self.calculate_cache_offset(constraints, 0.0, max_extent);
        let paint_extent = raw_paint_extent.clamp(0.0, constraints.remaining_paint_extent);
        // `layout_extent`, `hit_test_extent` and `visible` follow the paint
        // extent, as `new` derives them.
        let geometry = SliverGeometry::new(max_extent, paint_extent, constraints.overlap.min(0.0))
            .with_max_paint_extent(max_extent + stretch_offset)
            .with_cache_extent(cache_extent)
            .with_visual_overflow(true);
        let child_position = if stretch_offset > 0.0 {
            0.0
        } else {
            (raw_paint_extent - child_extent).min(0.0)
        };
        (geometry, child_position)
    }
}

impl Inspect for RenderSliverScrollingPersistentHeader {
    fn kind(&self) -> &'static str {
        "RenderSliverScrollingPersistentHeader"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.core.inspect_core(out);
    }
}

impl RenderSliver for RenderSliverScrollingPersistentHeader {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        // No `overlaps_content` arg, defaults to `false`.
        let child_extent = self.core.layout_child(
            ctx,
            &constraints,
            constraints.scroll_offset,
            false,
            |_, _| {},
        )?;
        let (geometry, child_position) = self.update_geometry(&constraints, child_extent);
        position_persistent_header_child(
            ctx,
            &constraints,
            &geometry,
            child_position,
            child_extent,
        );
        self.core.stays = kept_place::scrolling(&constraints);
        let moves = kept_place::moves_unless_changing(&constraints, self.core.changes());
        Ok(geometry.with_moves_along(moves.and(self.core.moves_unless_pulled(&constraints))))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        self.core.paint(ctx);
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

// =============================================================================
// RenderSliverPinnedPersistentHeader — "never scrolls off"
// =============================================================================

/// A header that shrinks to `min_extent` as it hits the leading edge of the
/// viewport, then stays pinned there.
///
/// There is no `show_on_screen` override — see the module docs.
#[derive(Debug)]
pub struct RenderSliverPinnedPersistentHeader {
    core: PersistentHeaderCore,
}

header_core_accessors!(impl RenderSliverPinnedPersistentHeader);

impl RenderSliverPinnedPersistentHeader {
    /// Creates a pinned persistent header with the given extents.
    #[must_use]
    pub fn new(min_extent: f64, max_extent: f64) -> Self {
        Self {
            core: PersistentHeaderCore::new(min_extent, max_extent, None),
        }
    }
}

impl Inspect for RenderSliverPinnedPersistentHeader {
    fn kind(&self) -> &'static str {
        "RenderSliverPinnedPersistentHeader"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.core.inspect_core(out);
    }
}

impl RenderSliver for RenderSliverPinnedPersistentHeader {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let max_extent = self.core.max_extent;
        let min_extent = self.core.min_extent;
        let overlaps_content = constraints.overlap > 0.0;

        let child_extent = self.core.layout_child(
            ctx,
            &constraints,
            constraints.scroll_offset,
            overlaps_content,
            |_, _| {},
        )?;

        let effective_remaining_paint_extent =
            (constraints.remaining_paint_extent - constraints.overlap).max(0.0);
        let layout_extent =
            (max_extent - constraints.scroll_offset).clamp(0.0, effective_remaining_paint_extent);
        let stretch_offset = self.core.stretch_offset_for_geometry(&constraints);

        // A child that stands shorter than the room it takes from the layout still paints that
        // room: a sliver never consumes more than it paints.
        let paint_extent = child_extent
            .max(layout_extent)
            .min(effective_remaining_paint_extent);
        // `paint_origin` is `constraints.overlap` as it is: a pinned header stands below what a
        // preceding pinned sliver paints over the content, as the floating variants do. Only the
        // scrolling variant clamps it with `.min(0.0)`, since it leaves under that sliver.
        //
        // `layout_extent` is deliberately narrower than `paint_extent`: a
        // pinned header keeps painting at the edge after it has stopped
        // consuming layout space. Everything not set here takes the
        // constructor default via `new` rather than `..ZERO`'s zero/false.
        let geometry = SliverGeometry::new(max_extent, paint_extent, constraints.overlap)
            .with_layout_extent(layout_extent)
            .with_max_paint_extent(max_extent + stretch_offset)
            .with_max_scroll_obstruction(min_extent)
            .with_cache_extent(if layout_extent > 0.0 {
                -constraints.cache_origin + layout_extent
            } else {
                cached_ahead(&constraints, max_extent)
            })
            .with_visual_overflow(true);

        position_persistent_header_child(ctx, &constraints, &geometry, 0.0, child_extent);
        self.core.stays = Some(kept_place::pinned(&constraints));
        let moves = kept_place::moves_unless_changing(&constraints, self.core.changes());
        Ok(geometry.with_moves_along(moves.and(self.core.moves_unless_pulled(&constraints))))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        self.core.paint(ctx);
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

// =============================================================================
// FloatingHeaderMode — sealed trait for the animated pair
// =============================================================================

mod sealed {
    pub trait Sealed {}
}

/// Per-variant `update_geometry` formula for the floating pair.
///
/// Sealed: [`FloatingMode`] (scrolls off) and [`FloatingPinnedMode`] (stays
/// pinned) are the only implementors. The two variants share one
/// [`RenderSliverFloatingExtentHeader`], its layout and its floating state, and
/// differ in this formula alone.
pub trait FloatingHeaderMode: sealed::Sealed + 'static {
    /// The inspect kind.
    const DIAGNOSTIC_NAME: &'static str;

    /// Whether it stays at the edge once it has shrunk.
    const IS_PINNED: bool;

    /// Computes this variant's [`SliverGeometry`] and the child's main-axis
    /// position, given the already-computed `effective_scroll_offset` and
    /// post-layout `child_extent`.
    fn update_geometry(
        core: &PersistentHeaderCoreView<'_>,
        constraints: &SliverConstraints,
        effective_scroll_offset: f64,
        child_extent: f64,
    ) -> (SliverGeometry, f64);
}

/// A read-only view of the fields of [`PersistentHeaderCore`] the sealed
/// [`FloatingHeaderMode`] formulas need, without giving them access to
/// `layout_child`/setters (which stay `perform_layout`'s job).
#[derive(Debug)]
pub struct PersistentHeaderCoreView<'a> {
    core: &'a PersistentHeaderCore,
}

impl PersistentHeaderCoreView<'_> {
    /// The minimum extent.
    #[must_use]
    pub fn min_extent(&self) -> f64 {
        self.core.min_extent
    }

    /// The maximum extent.
    #[must_use]
    pub fn max_extent(&self) -> f64 {
        self.core.max_extent
    }

    /// `update_geometry`'s stretch-offset formula — see
    /// [`PersistentHeaderCore::stretch_offset_for_geometry`].
    #[must_use]
    pub fn stretch_offset_for_geometry(&self, constraints: &SliverConstraints) -> f64 {
        self.core.stretch_offset_for_geometry(constraints)
    }
}

/// Marker mode for [`RenderSliverFloatingPersistentHeader`] — scrolls off the
/// leading edge when fully shrunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloatingMode;

/// Marker mode for [`RenderSliverFloatingPinnedPersistentHeader`] — stays
/// pinned at the leading edge when fully shrunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloatingPinnedMode;

impl sealed::Sealed for FloatingMode {}
impl sealed::Sealed for FloatingPinnedMode {}

impl FloatingHeaderMode for FloatingMode {
    const DIAGNOSTIC_NAME: &'static str = "RenderSliverFloatingPersistentHeader";
    const IS_PINNED: bool = false;

    fn update_geometry(
        core: &PersistentHeaderCoreView<'_>,
        constraints: &SliverConstraints,
        effective_scroll_offset: f64,
        child_extent: f64,
    ) -> (SliverGeometry, f64) {
        let stretch_offset = core.stretch_offset_for_geometry(constraints);
        let max_extent = core.max_extent();
        // The header paints below what a preceding pinned sliver covers, in the room left there.
        let room = (constraints.remaining_paint_extent - constraints.overlap.max(0.0)).max(0.0);
        // Trap #2: paint_extent uses `effective_scroll_offset`, layout_extent
        // uses the RAW `constraints.scroll_offset` — do not conflate.
        let raw_paint_extent = max_extent - effective_scroll_offset;
        let raw_layout_extent = max_extent - constraints.scroll_offset;
        let paint_extent = raw_paint_extent.clamp(0.0, room);
        let layout_extent = raw_layout_extent.clamp(0.0, paint_extent);
        // `visible` and `hit_test_extent` take `new`'s constructor defaults.
        // The cache extent follows `layout_extent`, which is narrower than
        // `new`'s `paint_extent` default — hence the explicit setter.
        let geometry = SliverGeometry::new(max_extent, paint_extent, constraints.overlap)
            .with_layout_extent(layout_extent)
            .with_max_paint_extent(max_extent + stretch_offset)
            .with_cache_extent(if layout_extent > 0.0 {
                layout_extent
            } else {
                cached_ahead(constraints, max_extent)
            })
            .with_visual_overflow(true);
        // Uses the RAW (pre-clamp) `paint_extent` local, not the clamped
        // `geometry.paint_extent`.
        let child_position = if stretch_offset > 0.0 {
            0.0
        } else {
            (raw_paint_extent - child_extent).min(0.0)
        };
        (geometry, child_position)
    }
}

impl FloatingHeaderMode for FloatingPinnedMode {
    const DIAGNOSTIC_NAME: &'static str = "RenderSliverFloatingPinnedPersistentHeader";
    const IS_PINNED: bool = true;

    fn update_geometry(
        core: &PersistentHeaderCoreView<'_>,
        constraints: &SliverConstraints,
        effective_scroll_offset: f64,
        child_extent: f64,
    ) -> (SliverGeometry, f64) {
        let _ = child_extent; // Always pinned at 0.0 — unlike Floating, which can be negative.
        let min_extent = core.min_extent();
        let max_extent = core.max_extent();
        // As above: below a preceding pinned sliver, in the room left there.
        let room = (constraints.remaining_paint_extent - constraints.overlap.max(0.0)).max(0.0);
        let min_allowed_extent = min_extent.clamp(0.0, room);
        let paint_extent = max_extent - effective_scroll_offset;
        let clamped_paint_extent = paint_extent.clamp(min_allowed_extent, room);
        let layout_extent =
            (max_extent - constraints.scroll_offset).clamp(0.0, clamped_paint_extent.max(0.0));
        let stretch_offset = core.stretch_offset_for_geometry(constraints);
        // As above: `visible` and `hit_test_extent` take `new`'s defaults;
        // the cache extent follows `layout_extent`.
        let geometry = SliverGeometry::new(max_extent, clamped_paint_extent, constraints.overlap)
            .with_layout_extent(layout_extent)
            .with_max_paint_extent(max_extent + stretch_offset)
            .with_max_scroll_obstruction(min_extent)
            .with_cache_extent(if layout_extent > 0.0 {
                layout_extent
            } else {
                cached_ahead(constraints, max_extent)
            })
            .with_visual_overflow(true);
        (geometry, 0.0)
    }
}

// =============================================================================
// RenderSliverFloatingExtentHeader<M>, the animated pair
// =============================================================================

/// A header that shrinks like [`RenderSliverScrollingPersistentHeader`]
/// (`M = FloatingMode`) or [`RenderSliverPinnedPersistentHeader`]
/// (`M = FloatingPinnedMode`), but immediately floats back into view when
/// the user scrolls in the reverse direction.
///
/// # Snap-animation controller injection
///
/// This render
/// object never builds its own [`AnimationController`] — it receives one
/// already-built (or `None`, meaning snapping is unavailable) at
/// construction, and subscribes to it in [`attach`](RenderSliver::attach).
pub type RenderSliverFloatingPersistentHeader = RenderSliverFloatingExtentHeader<FloatingMode>;

/// See `RenderSliverFloatingExtentHeader`, the generic engine both of this
/// family's aliases monomorphize.
pub type RenderSliverFloatingPinnedPersistentHeader =
    RenderSliverFloatingExtentHeader<FloatingPinnedMode>;

/// Generic engine behind [`RenderSliverFloatingPersistentHeader`] and
/// [`RenderSliverFloatingPinnedPersistentHeader`] — see the module docs for
/// why this pair is generic while Scrolling/Pinned are not. The floating
/// state, its snap animation included, is the one
/// [`RenderSliverFloatingHeader`](super::RenderSliverFloatingHeader) keeps
/// too (`floating_header_state.rs`), hiding at the maximum extent here.
pub struct RenderSliverFloatingExtentHeader<M: FloatingHeaderMode> {
    core: PersistentHeaderCore,
    floating: FloatingHeaderState,
    _mode: PhantomData<M>,
}

header_core_accessors!(impl<M: FloatingHeaderMode> RenderSliverFloatingExtentHeader<M>);

impl<M: FloatingHeaderMode> RenderSliverFloatingExtentHeader<M> {
    /// Creates a floating persistent header. `controller` is optional: pass
    /// `None` when this header will never snap or programmatically expand.
    #[must_use]
    pub fn new(min_extent: f64, max_extent: f64, controller: Option<AnimationController>) -> Self {
        Self {
            core: PersistentHeaderCore::new(min_extent, max_extent, None),
            floating: FloatingHeaderState::new(controller),
            _mode: PhantomData,
        }
    }

    /// Installs a snap configuration (builder style).
    #[must_use]
    pub fn with_snap_configuration(mut self, snap: FloatingHeaderSnapConfiguration) -> Self {
        self.floating.set_snap_configuration(Some(snap));
        self
    }

    /// Replaces the snap configuration. Inert setter — no dirty-marking.
    pub fn set_snap_configuration(&mut self, snap: Option<FloatingHeaderSnapConfiguration>) {
        self.floating.set_snap_configuration(snap);
    }

    /// Applies a widget-layer snap command exactly once per epoch.
    ///
    /// The command rides the VIEW through the canonical
    /// `update_render_object` path (so no caller ever mutates this render
    /// object outside the frame's own update step), and updates re-deliver
    /// whatever command the view currently carries: the epoch is what makes
    /// redelivery idempotent. A command with an epoch not newer than the last
    /// applied one is refused, never re-run: an update pass rebuilding the
    /// view for an unrelated reason must not restart a snap the user has
    /// since interrupted. A settle is deferred to the next layout pass so it
    /// reads where the header shows once the scroll's last step has laid out,
    /// and returns `RenderUpdateImpact::LAYOUT` to request that layout; a
    /// stop halts an in-flight snap and drops any settle owed to that layout.
    pub fn apply_snap_command(
        &mut self,
        command: SnapCommand,
    ) -> flui_rendering::RenderUpdateImpact {
        match self.floating.admit(command) {
            Some(SnapAction::Settle(direction)) => {
                self.floating.owe_settle(direction);
                flui_rendering::RenderUpdateImpact::LAYOUT
            }
            Some(SnapAction::Stop) => {
                self.floating.stop_snap();
                flui_rendering::RenderUpdateImpact::NONE
            }
            None => flui_rendering::RenderUpdateImpact::NONE,
        }
    }

    /// Injects (or withdraws) the controller that drives snap and
    /// programmatic-expand animations.
    ///
    /// Constructor-time injection covers a header built where a registry is in
    /// hand; this setter covers the element-driven path, where the render
    /// object is created first and the element registers a controller with
    /// its ambient registry afterwards. `None` returns
    /// [`Self::maybe_start_snap_animation`] to its documented inert state;
    /// any in-flight animation keeps its own already-cloned controller and
    /// settles normally.
    pub fn set_snap_controller(&mut self, controller: Option<AnimationController>) {
        self.floating.set_controller(controller);
    }

    /// The scroll offset currently driving the header's shrink/reveal state
    /// (post-clamp, as the floating state tracks it). `None` before
    /// the first layout.
    #[must_use]
    pub fn effective_scroll_offset(&self) -> Option<f64> {
        self.floating.effective_scroll_offset()
    }

    /// Records the scroll direction active when the current scroll gesture
    /// started. An admitted settle command records it, and a later layout
    /// whose own scroll direction is idle still reveals after a `Forward`
    /// one (trap #4).
    pub fn update_scroll_start_direction(&mut self, direction: ScrollDirection) {
        self.floating.update_scroll_start_direction(direction);
    }

    /// If the header isn't already fully exposed, scrolls it into view:
    /// toward fully open for `Forward`, toward hidden at the maximum extent
    /// otherwise. A no-op if there is no
    /// [`FloatingHeaderSnapConfiguration`] or no injected controller.
    pub fn maybe_start_snap_animation(&mut self, direction: ScrollDirection) {
        let effective = self.floating.effective_scroll_offset().unwrap_or(0.0);
        let max_extent = self.core.max_extent;
        let end_value = if direction == ScrollDirection::Forward {
            if effective <= 0.0 {
                return;
            }
            0.0
        } else {
            if direction == ScrollDirection::Reverse && effective >= max_extent {
                return;
            }
            max_extent
        };
        self.floating.snap_to(end_value);
    }
}

impl<M: FloatingHeaderMode> fmt::Debug for RenderSliverFloatingExtentHeader<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSliverFloatingExtentHeader")
            .field("min_extent", &self.core.min_extent)
            .field("max_extent", &self.core.max_extent)
            .field(
                "effective_scroll_offset",
                &self.floating.effective_scroll_offset(),
            )
            .finish_non_exhaustive()
    }
}

impl<M: FloatingHeaderMode> Inspect for RenderSliverFloatingExtentHeader<M> {
    fn kind(&self) -> &'static str {
        M::DIAGNOSTIC_NAME
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.core.inspect_core(out);
    }
}

impl<M: FloatingHeaderMode> RenderSliver for RenderSliverFloatingExtentHeader<M> {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn inspect_layout(&self, out: &mut Fields<'_>) {
        if let Some(offset) = &self.floating.effective_scroll_offset() {
            out.field("effective_scroll_offset", offset)
                .unit(Unit::LogicalPx);
        }
    }

    /// Computes the floating step (traps #3 and #4, see the module docs),
    /// lays the child out at the shrink that step leaves, commits it once the child is laid out,
    /// and computes this mode's geometry (trap #2).
    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let step = self.floating.step(&constraints, self.core.max_extent);
        let effective_scroll_offset = step.effective;
        let overlaps_content = effective_scroll_offset < constraints.scroll_offset;

        let child_extent = self.core.layout_child(
            ctx,
            &constraints,
            effective_scroll_offset,
            overlaps_content,
            |_, _| {},
        )?;
        let core_view = PersistentHeaderCoreView { core: &self.core };
        let (geometry, child_position) = M::update_geometry(
            &core_view,
            &constraints,
            effective_scroll_offset,
            child_extent,
        );
        self.floating.commit(step);
        self.core.stays = Some(if M::IS_PINNED {
            kept_place::pinned(&constraints)
        } else {
            kept_place::floating_from_the_start(&constraints, &step)
        });
        let moves = kept_place::float_moves(
            &constraints,
            &step.hidden_up_to(self.core.max_extent),
            self.core.changes(),
        );
        if let Some(direction) = self.floating.take_owed_settle() {
            self.maybe_start_snap_animation(direction);
        }

        position_persistent_header_child(
            ctx,
            &constraints,
            &geometry,
            child_position,
            child_extent,
        );
        Ok(geometry.with_moves_along(moves.and(self.core.moves_unless_pulled(&constraints))))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        self.core.paint(ctx);
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.floating.attach(handle);
    }

    /// Withdraws the snap subscription. The controller is the widget's, and is left running:
    /// `detach` also runs on a
    /// remove and insert that attaches again.
    fn detach(&mut self) {
        self.floating.detach();
    }
}

#[cfg(test)]
mod extent_sanitization_tests {
    use super::*;

    #[test]
    fn persistent_header_core_sanitizes_negative_nan_and_inverted_extents() {
        let mut core = PersistentHeaderCore::new(-10.0, f64::NAN, None);
        assert_eq!(core.min_extent, 0.0);
        assert_eq!(core.max_extent, 0.0);

        assert!(core.set_min_extent(60.0));
        assert_eq!(core.min_extent, 60.0);
        assert_eq!(core.max_extent, 60.0);

        assert!(!core.set_max_extent(20.0));
        assert_eq!(core.max_extent, 60.0);

        assert!(core.set_max_extent(120.0));
        assert_eq!(core.max_extent, 120.0);

        let view = PersistentHeaderCoreView { core: &core };
        let constraints = SliverConstraints::default()
            .with_remaining_paint_extent(-5.0)
            .with_scroll_offset(10.0);
        let (geom, _) = FloatingPinnedMode::update_geometry(&view, &constraints, 200.0, 60.0);
        assert!(geom.paint_extent.is_finite() && geom.paint_extent >= 0.0);
        assert!(geom.layout_extent.is_finite() && geom.layout_extent >= 0.0);
    }
}
