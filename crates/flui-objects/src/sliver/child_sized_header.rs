//! Headers sized by their children. [`RenderPinnedHeaderSliver`] stays at the viewport's leading
//! edge once reached, at its child's extent; [`RenderSliverResizingHeader`] shrinks from a maximum
//! to a minimum extent as it scrolls, both measured from children. The persistent headers of
//! `sliver_persistent_header.rs` take authored extents instead.
//!
//! # Geometry
//!
//! Both headers are pinned, and one rule places them ([`pinned_geometry`]): the header paints from
//! the overlap a preceding pinned sliver leaves, its paint extent is the child's extent capped by
//! the remaining paint extent less that overlap, and its layout extent is what is left of its
//! scroll extent past the scroll offset, at most the child's extent and at most the paint extent.
//! A child taller than the viewport therefore paints the room it has and stays finite. The child
//! sits at the start of the painted extent.
//!
//! - The pinned header's scroll extent, maximum paint extent and scroll obstruction are its
//!   child's extent, which its child takes under an unbounded main axis.
//! - The resizing header's scroll extent and maximum paint extent are its maximum and its scroll
//!   obstruction is its minimum (Flutter #162661), so a reveal of a rectangle stops at the
//!   trailing edge of the header as it is once shrunk. The child is laid out between the minimum
//!   and the maximum less the scroll offset, never below the minimum.
//!
//! # The resizing header's children
//!
//! The child comes first, then the prototypes its [`HeaderPrototypes`] names, the minimum's before
//! the maximum's. The widget reconciles its children densely and sets the flags in
//! `update_render_object`, so the flags and the children are two records of one fact: layout
//! checks them first, and a count other than one plus the flagged prototypes is a
//! [`RenderError::ContractViolation`] that states the count the flags name and the count found,
//! up to three; past three the error says "more than 3", since the pipeline's error carries a
//! static message. No child is read at a position the flags imply before that check. A prototype
//! is laid out under an unbounded main axis and its main-axis extent is its measure. Prototypes
//! have no part in the header's [`SliverParts`], so they are not painted, hit or published
//! (Flutter #153014).
//!
//! Without a maximum prototype the maximum is the child's maximum intrinsic extent on the main
//! axis, asked through the sliver layout context before any child is laid out. A child that
//! builds during layout (`RenderLayoutBuilder`) answers zero, so such a header takes its minimum
//! as its maximum: an answer below the minimum, a prototype's included, is raised to it. Such a
//! child needs a maximum prototype.
//!
//! # A stand-in is not a measure
//!
//! A size the walk substituted for a measured child (`BoxChildSize::StandIn`: a prototype or a
//! pinned header's child whose layout failed or is poisoned), an intrinsic query that degraded
//! the pass (`descendant_layout_degraded` after it) and a non-finite intrinsic extent measure
//! nothing (ADR-0054). The header then lays out with the extents of its last measured layout, or
//! zero and the minimum before it has one, writes nothing to its record, and reports
//! `measured=false` in its layout facts; the viewport, which sees the degraded pass, publishes
//! no scroll dimensions from it. A resizing header whose child is a stand-in takes the extent it
//! offered the child.
//!
//! # What the child reads
//!
//! Each layout that measured its extents writes a [`HeaderLayout`] to the header's
//! [`HeaderFrameRecord`]: the minimum and maximum extent and whether content is scrolled under
//! the header, which holds while a preceding pinned sliver overlaps it or its own leading edge
//! has scrolled past the viewport's (the pinned header then paints over the content after it, the
//! resizing one shrinks). The current extent is not in it: it is the child's own constraint. The
//! record is written by the layout that computed it and by nothing else, and its wake runs when
//! the value differs from the one written before, so a scroll that changes none of the three runs
//! no wake.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_foundation::panic::Obligation;
use flui_foundation::{Arity, Single, Variable};
use flui_rendering::{
    RenderError, RenderResult, RenderUpdateImpact,
    constraints::{BoxConstraints, SliverConstraints, SliverGeometry, child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::{ParentData, SliverPhysicalParentData},
    protocol::BoxChildSize,
    traits::RenderSliver,
};

use crate::shown::{PartsBuilder, SliverParts};

/// What a child-sized header's last layout decided for its child to read: its minimum and
/// maximum extent and whether content is scrolled under it. A pinned header's minimum and
/// maximum are both its child's extent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeaderLayout {
    min_extent: f64,
    max_extent: f64,
    scrolled_under: bool,
}

impl HeaderLayout {
    /// The extent the header shrinks to, in logical pixels.
    #[must_use]
    pub fn min_extent(self) -> f64 {
        self.min_extent
    }

    /// The extent the header has before it scrolls, in logical pixels.
    #[must_use]
    pub fn max_extent(self) -> f64 {
        self.max_extent
    }

    /// Whether content is scrolled under the header: a preceding pinned sliver overlaps it, or
    /// its own leading edge has scrolled past the viewport's.
    #[must_use]
    pub fn is_scrolled_under(self) -> bool {
        self.scrolled_under
    }
}

/// The record a child-sized header writes its [`HeaderLayout`] to, shared with the widget that
/// shows the header. A clone shares the same record.
///
/// A layout of the header that measured its extents is its only writer. The widget installs a
/// wake with [`set_wake`](Self::set_wake) when it is created; the wake runs inside layout, after
/// the record holds the new value and with no borrow of the record held, so it records state and
/// schedules work and does not change the tree. A delivery stays owed until a wake returns: a
/// wake that panics, or a change written while no wake is installed, is delivered by the next
/// write, whether or not that write changes the value again.
#[derive(Clone, Default)]
pub struct HeaderFrameRecord {
    inner: Rc<RecordState>,
}

#[derive(Default)]
struct RecordState {
    layout: Cell<Option<HeaderLayout>>,
    /// A change not yet delivered to a wake that returned.
    owed: Cell<bool>,
    wake: RefCell<Option<Rc<dyn Fn()>>>,
}

impl HeaderFrameRecord {
    /// A record no layout has written.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// What the last layout of the header that measured its extents decided, `None` before the
    /// first.
    #[must_use]
    pub fn layout(&self) -> Option<HeaderLayout> {
        self.inner.layout.get()
    }

    /// Installs the wake a change runs, or removes it with `None`. The replaced wake is dropped
    /// after the record lets go of it.
    pub fn set_wake(&self, wake: Option<Rc<dyn Fn()>>) {
        let replaced = self.inner.wake.replace(wake);
        drop(replaced);
    }

    /// Writes what a layout decided and runs the wake if a change is owed.
    fn commit(&self, layout: HeaderLayout) {
        if self.inner.layout.replace(Some(layout)) != Some(layout) {
            self.inner.owed.set(true);
        }
        let Some(wake) = self.inner.wake.borrow().clone() else {
            return;
        };
        if let Some(delivery) = Obligation::take(&self.inner.owed) {
            wake();
            delivery.discharge();
        }
    }
}

impl fmt::Debug for HeaderFrameRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeaderFrameRecord")
            .field("layout", &self.layout())
            .field("owed", &self.inner.owed.get())
            .field("wake", &self.inner.wake.borrow().is_some())
            .finish()
    }
}

/// Which extent prototypes follow a resizing header's child, the minimum's first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeaderPrototypes {
    /// A prototype measures the minimum extent; without one the minimum is zero.
    pub min_extent: bool,
    /// A prototype measures the maximum extent; without one it is the child's maximum
    /// intrinsic extent.
    pub max_extent: bool,
}

impl HeaderPrototypes {
    /// How many children the header takes: the child and each flagged prototype.
    fn child_count(self) -> usize {
        1 + usize::from(self.min_extent) + usize::from(self.max_extent)
    }
}

/// The sentences of a mismatch whose flags name `$named`, indexed by the count found: 0 to 3,
/// then "more than 3".
macro_rules! mismatches {
    ($named:literal) => {
        [
            concat!("its prototype flags name ", $named, " and it has 0"),
            concat!("its prototype flags name ", $named, " and it has 1"),
            concat!("its prototype flags name ", $named, " and it has 2"),
            concat!("its prototype flags name ", $named, " and it has 3"),
            concat!(
                "its prototype flags name ",
                $named,
                " and it has more than 3"
            ),
        ]
    };
}

/// A mismatch's sentence for each count the flags name (1 to 3) and each count found.
const MISMATCHES: [[&str; 5]; 3] = [
    mismatches!("1 child (the child alone)"),
    mismatches!("2 children (the child and a prototype)"),
    mismatches!("3 children (the child and both prototypes)"),
];

/// The refusal of a resizing header whose child count, `found`, is not the one `prototypes`
/// name: it states that count and, up to three, `found`. The pipeline's error carries a static
/// message.
fn mismatched_children(prototypes: HeaderPrototypes, found: usize) -> RenderError {
    let what = MISMATCHES[prototypes.child_count() - 1][found.min(4)];
    RenderError::contract_violation("RenderSliverResizingHeader", what)
}

/// The main-axis extent of a box child of `size` under `constraints`.
fn main_extent(constraints: &SliverConstraints, size: Size) -> f64 {
    match constraints.axis() {
        Axis::Vertical => size.height,
        Axis::Horizontal => size.width,
    }
}

/// Whether content is scrolled under a header laid out under `constraints`.
fn scrolled_under(constraints: &SliverConstraints) -> bool {
    constraints.overlap > 0.0 || constraints.scroll_offset > 0.0
}

/// The geometry of a header pinned at the leading edge whose child takes `child_extent` now:
/// `scroll_extent` is what it takes from the scroll range and the most it paints, `obstruction`
/// what it keeps covering once pinned, `cache_extent` the cache it takes.
fn pinned_geometry(
    constraints: &SliverConstraints,
    child_extent: f64,
    scroll_extent: f64,
    obstruction: f64,
    cache_extent: f64,
) -> SliverGeometry {
    // A parent that reports an overlap past the remaining extent gets a header that paints
    // nothing, not a negative extent.
    let room = (constraints.remaining_paint_extent - constraints.overlap).max(0.0);
    let paint_extent = child_extent.min(room);
    let layout_extent = (scroll_extent - constraints.scroll_offset).clamp(0.0, paint_extent);
    SliverGeometry::new(scroll_extent, paint_extent, constraints.overlap)
        .with_layout_extent(layout_extent)
        .with_max_paint_extent(scroll_extent)
        .with_max_scroll_obstruction(obstruction)
        .with_cache_extent(cache_extent)
        .with_visual_overflow(true)
}

/// The main-axis extent of box child `index` laid out under `box_constraints`, or `None` when
/// the walk substituted a stand-in for its size, which still positions the child in this pass.
fn measured_extent<A: Arity, P: ParentData + Default>(
    ctx: &mut SliverLayoutContext<'_, A, P>,
    index: usize,
    box_constraints: BoxConstraints,
) -> RenderResult<Option<f64>> {
    let constraints = *ctx.constraints();
    Ok(match ctx.measure_box_child(index, box_constraints)? {
        BoxChildSize::Measured(size) => Some(main_extent(&constraints, size)),
        BoxChildSize::StandIn(_) => None,
    })
}

/// The facts a header's layout computed beyond its geometry: whether its last layout measured
/// its extents, and what its record holds.
fn inspect_header_layout(out: &mut Fields<'_>, measured: bool, frame: &HeaderFrameRecord) {
    out.field("measured", &measured);
    if let Some(layout) = frame.layout() {
        out.field("min_extent", &layout.min_extent)
            .unit(Unit::LogicalPx);
        out.field("max_extent", &layout.max_extent)
            .unit(Unit::LogicalPx);
        out.field("scrolled_under", &layout.scrolled_under);
    }
}

// =============================================================================
// RenderPinnedHeaderSliver
// =============================================================================

/// A header that stays at the viewport's leading edge once reached, at its child's extent.
///
/// The child is laid out under an unbounded main axis; its extent is the header's scroll extent,
/// maximum paint extent and scroll obstruction. Each layout that measured the child writes a
/// [`HeaderLayout`] whose minimum and maximum are that extent to the header's
/// [`HeaderFrameRecord`]; a layout whose child is a stand-in keeps the last measured extent.
#[derive(Debug)]
pub struct RenderPinnedHeaderSliver {
    frame: HeaderFrameRecord,
    /// Whether the last layout measured the child, not a stand-in.
    measured: bool,
}

impl RenderPinnedHeaderSliver {
    /// A pinned header that writes its layout to `frame`.
    #[must_use]
    pub fn new(frame: HeaderFrameRecord) -> Self {
        Self {
            frame,
            measured: false,
        }
    }
}

impl Inspect for RenderPinnedHeaderSliver {
    fn kind(&self) -> &'static str {
        "RenderPinnedHeaderSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for RenderPinnedHeaderSliver {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn inspect_layout(&self, out: &mut Fields<'_>) {
        inspect_header_layout(out, self.measured, &self.frame);
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        // A header with no child measures zero; asking for a missing child would answer a
        // stand-in.
        let measured = if ctx.child_count() > 0 {
            measured_extent(ctx, 0, constraints.unbounded_main_axis_box_constraints())?
        } else {
            Some(0.0)
        };
        self.measured = measured.is_some();
        let child_extent = measured
            .or_else(|| self.frame.layout().map(HeaderLayout::max_extent))
            .unwrap_or(0.0);
        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, child_extent);
        let geometry = pinned_geometry(
            &constraints,
            child_extent,
            child_extent,
            child_extent,
            cache_extent,
        );
        // Positioning a missing child does nothing.
        let offset = child_paint_offset(
            &constraints,
            &geometry,
            constraints.scroll_offset,
            child_extent,
        );
        ctx.position_child(0, offset);
        if self.measured {
            self.frame.commit(HeaderLayout {
                min_extent: child_extent,
                max_extent: child_extent,
                scrolled_under: scrolled_under(&constraints),
            });
        }
        Ok(geometry)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

// =============================================================================
// RenderSliverResizingHeader
// =============================================================================

/// A pinned header that shrinks from its maximum to its minimum extent as it scrolls.
///
/// Its children are the child and then the prototypes its [`HeaderPrototypes`] names, the
/// minimum's first. A prototype is laid out and never painted, hit or published. The minimum is
/// the minimum prototype's extent, or zero; the maximum is the maximum prototype's extent or,
/// without one, the child's maximum intrinsic extent, and never less than the minimum. The scroll
/// obstruction is the minimum. Each layout that measured both writes a [`HeaderLayout`] to the
/// header's [`HeaderFrameRecord`]; a layout with a stand-in for either keeps the last measured
/// one.
#[derive(Debug)]
pub struct RenderSliverResizingHeader {
    frame: HeaderFrameRecord,
    prototypes: HeaderPrototypes,
    /// The child the last layout showed; the prototypes are never in it.
    shown: SliverParts,
    /// Whether the last layout measured the minimum and the maximum, not a stand-in.
    measured: bool,
}

impl RenderSliverResizingHeader {
    /// A resizing header whose children after the child are `prototypes`, writing its layout to
    /// `frame`.
    #[must_use]
    pub fn new(frame: HeaderFrameRecord, prototypes: HeaderPrototypes) -> Self {
        Self {
            frame,
            prototypes,
            shown: SliverParts::new(),
            measured: false,
        }
    }

    /// Replaces which prototypes follow the child; a change lays the header out again.
    pub fn set_prototypes(&mut self, prototypes: HeaderPrototypes) -> RenderUpdateImpact {
        if self.prototypes == prototypes {
            return RenderUpdateImpact::NONE;
        }
        self.prototypes = prototypes;
        RenderUpdateImpact::LAYOUT
    }

    /// Lays the header out; the flag says whether it measured both extents.
    fn lay_out(
        &self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverPhysicalParentData>,
        mut pass: PartsBuilder,
    ) -> RenderResult<(SliverGeometry, PartsBuilder, bool)> {
        let constraints = *ctx.constraints();
        if ctx.child_count() != self.prototypes.child_count() {
            return Err(mismatched_children(self.prototypes, ctx.child_count()));
        }
        // Asked before any child is laid out, so a degradation seen after it is the query's.
        let intrinsic = if self.prototypes.max_extent {
            None
        } else {
            let extent = match constraints.axis() {
                Axis::Vertical => {
                    ctx.box_child_max_intrinsic_height(0, constraints.cross_axis_extent)?
                }
                Axis::Horizontal => {
                    ctx.box_child_max_intrinsic_width(0, constraints.cross_axis_extent)?
                }
            };
            (extent.is_finite() && !ctx.descendant_layout_degraded()).then_some(extent)
        };
        let unbounded = constraints.unbounded_main_axis_box_constraints();
        let mut next = 1;
        let min_measure = if self.prototypes.min_extent {
            next += 1;
            measured_extent(ctx, 1, unbounded)?
        } else {
            Some(0.0)
        };
        let max_measure = if self.prototypes.max_extent {
            measured_extent(ctx, next, unbounded)?
        } else {
            intrinsic
        };
        let kept = self.frame.layout();
        let min_extent = min_measure
            .or(kept.map(HeaderLayout::min_extent))
            .unwrap_or(0.0);
        let max_extent = max_measure
            .or(kept.map(HeaderLayout::max_extent))
            .unwrap_or(0.0)
            .max(min_extent);
        let offered = min_extent.max(max_extent - constraints.scroll_offset);
        let child_extent = measured_extent(
            ctx,
            0,
            constraints.as_box_constraints(min_extent, offered, None),
        )?
        .unwrap_or(offered);
        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, child_extent);
        let geometry = pinned_geometry(
            &constraints,
            child_extent,
            max_extent,
            min_extent,
            cache_extent,
        );
        let offset = child_paint_offset(
            &constraints,
            &geometry,
            constraints.scroll_offset,
            child_extent,
        );
        ctx.position_child(0, offset);
        pass.show(0, None);
        let measured = min_measure.is_some() && max_measure.is_some();
        if measured {
            self.frame.commit(HeaderLayout {
                min_extent,
                max_extent,
                scrolled_under: scrolled_under(&constraints),
            });
        }
        Ok((geometry, pass, measured))
    }
}

impl Inspect for RenderSliverResizingHeader {
    fn kind(&self) -> &'static str {
        "RenderSliverResizingHeader"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("min_extent_prototype", &self.prototypes.min_extent);
        out.field("max_extent_prototype", &self.prototypes.max_extent);
    }
}

impl RenderSliver for RenderSliverResizingHeader {
    type Arity = Variable;
    type ParentData = SliverPhysicalParentData;

    /// The number of children the last layout shows, and the facts of its extents.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
        inspect_header_layout(out, self.measured, &self.frame);
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass).map(|(geometry, pass, measured)| {
            self.measured = measured;
            (geometry, pass)
        });
        self.shown.commit(laid_out)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.shown.paint(ctx);
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        self.shown.hit_test(ctx)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.shown.publishes(child_slot)
    }
}

#[cfg(test)]
mod tests {
    use super::{HeaderPrototypes, mismatched_children};
    use flui_rendering::RenderError;

    /// The refusal names the resizing header and states the count its flags
    /// name and the count it has, up to three, and "more than 3" past it.
    #[test]
    fn a_mismatch_states_the_flagged_count_and_the_found_one_up_to_three() {
        let none = HeaderPrototypes::default();
        let one = HeaderPrototypes {
            min_extent: false,
            max_extent: true,
        };
        let both = HeaderPrototypes {
            min_extent: true,
            max_extent: true,
        };
        for (flags, found, named, has) in [
            (none, 0, "name 1 child (the child alone)", "has 0"),
            (none, 2, "name 1 child (the child alone)", "has 2"),
            (none, 3, "name 1 child (the child alone)", "has 3"),
            (none, 4, "name 1 child (the child alone)", "has more than 3"),
            (
                one,
                0,
                "name 2 children (the child and a prototype)",
                "has 0",
            ),
            (
                one,
                1,
                "name 2 children (the child and a prototype)",
                "has 1",
            ),
            (
                one,
                3,
                "name 2 children (the child and a prototype)",
                "has 3",
            ),
            (
                one,
                9,
                "name 2 children (the child and a prototype)",
                "has more than 3",
            ),
            (
                both,
                0,
                "name 3 children (the child and both prototypes)",
                "has 0",
            ),
            (
                both,
                1,
                "name 3 children (the child and both prototypes)",
                "has 1",
            ),
            (
                both,
                2,
                "name 3 children (the child and both prototypes)",
                "has 2",
            ),
            (
                both,
                4,
                "name 3 children (the child and both prototypes)",
                "has more than 3",
            ),
        ] {
            let error = mismatched_children(flags, found);
            let RenderError::ContractViolation {
                render_object,
                what,
            } = error
            else {
                panic!("{flags:?} over {found}: a contract violation, not {error:?}");
            };
            assert_eq!(render_object, "RenderSliverResizingHeader");
            assert!(
                what.contains(named) && what.ends_with(has),
                "{flags:?} over {found}: {what:?} states {named:?} and {has:?}"
            );
        }
    }
}
