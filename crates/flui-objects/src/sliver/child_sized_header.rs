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
//! [`RenderError::ContractViolation`] that states both numbers. No child is read at a position the
//! flags imply before that check. A prototype is laid out under an unbounded main axis and its
//! main-axis extent is its measure. Prototypes have no part in the header's [`SliverParts`], so they
//! are not painted, hit or published (Flutter #153014).
//!
//! Without a maximum prototype the maximum is the child's maximum intrinsic extent on the main
//! axis, asked through the sliver layout context. A child whose intrinsic query fails answers the
//! pipeline's stand-in of zero, and a child that builds during layout (`RenderLayoutBuilder`)
//! answers zero too, so such a header takes its minimum as its maximum: an answer below the
//! minimum, a prototype's included, is raised to it. Such a child needs a maximum prototype.
//!
//! # What the child reads
//!
//! Each layout writes a [`HeaderLayout`] to the header's [`HeaderFrameRecord`]: the minimum and
//! maximum extent and whether content is scrolled under the header, which holds while a
//! preceding pinned sliver overlaps it or its own leading edge has scrolled past the viewport's
//! (the pinned header then paints over the content after it, the resizing one shrinks). The
//! current extent is not in it: it is the child's own constraint. The record is written by the
//! layout that computed it and by nothing else, and its wake runs when the value differs from the
//! one written before, so a scroll that changes none of the three runs no wake.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::panic::Obligation;
use flui_foundation::{Single, Variable};
use flui_rendering::{
    RenderError, RenderResult, RenderUpdateImpact,
    constraints::{SliverConstraints, SliverGeometry, child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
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
/// The header's layout is its only writer. The widget installs a wake with
/// [`set_wake`](Self::set_wake) when it is created; the wake runs inside layout,
/// after the record holds the new value and with no borrow of the record held, so it records
/// state and schedules work and does not change the tree. A delivery stays owed until a wake
/// returns: a wake that panics, or a change written while no wake is installed, is delivered by
/// the next layout, whether or not that layout changes the value again.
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

    /// What the last layout of the header decided, `None` before its first layout.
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
        // `Obligation::take` raises a flag it finds clear (docs/gaps.md), so it
        // is asked only when a delivery is owed.
        if !self.inner.owed.get() {
            return;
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

/// The refusal of a resizing header whose child count is not `expected`, stating both numbers.
/// The pipeline's error carries a static message, so each pair has its text.
fn mismatched_children(expected: usize, found: usize) -> RenderError {
    let what = match (expected, found) {
        (1, 0) => "its prototype flags name 1 child (the child alone) and it has 0",
        (1, 2) => "its prototype flags name 1 child (the child alone) and it has 2",
        (1, 3) => "its prototype flags name 1 child (the child alone) and it has 3",
        (1, _) => "its prototype flags name 1 child (the child alone) and it has more than 3",
        (2, 0) => "its prototype flags name 2 children (the child and a prototype) and it has 0",
        (2, 1) => "its prototype flags name 2 children (the child and a prototype) and it has 1",
        (2, 3) => "its prototype flags name 2 children (the child and a prototype) and it has 3",
        (2, _) => {
            "its prototype flags name 2 children (the child and a prototype) and it has more \
             than 3"
        }
        (_, 0) => {
            "its prototype flags name 3 children (the child and both prototypes) and it has 0"
        }
        (_, 1) => {
            "its prototype flags name 3 children (the child and both prototypes) and it has 1"
        }
        (_, 2) => {
            "its prototype flags name 3 children (the child and both prototypes) and it has 2"
        }
        (_, _) => {
            "its prototype flags name 3 children (the child and both prototypes) and it has more \
             than 3"
        }
    };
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

// =============================================================================
// RenderPinnedHeaderSliver
// =============================================================================

/// A header that stays at the viewport's leading edge once reached, at its child's extent.
///
/// The child is laid out under an unbounded main axis; its extent is the header's scroll extent,
/// maximum paint extent and scroll obstruction. Each layout writes a [`HeaderLayout`] whose
/// minimum and maximum are that extent to the header's [`HeaderFrameRecord`].
#[derive(Debug)]
pub struct RenderPinnedHeaderSliver {
    frame: HeaderFrameRecord,
}

impl RenderPinnedHeaderSliver {
    /// A pinned header that writes its layout to `frame`.
    #[must_use]
    pub fn new(frame: HeaderFrameRecord) -> Self {
        Self { frame }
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

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let child_extent = if ctx.child_count() > 0 {
            let size =
                ctx.layout_box_child(0, constraints.unbounded_main_axis_box_constraints())?;
            main_extent(&constraints, size)
        } else {
            0.0
        };
        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, child_extent);
        let geometry = pinned_geometry(
            &constraints,
            child_extent,
            child_extent,
            child_extent,
            cache_extent,
        );
        if ctx.child_count() > 0 {
            let offset = child_paint_offset(
                &constraints,
                &geometry,
                constraints.scroll_offset,
                child_extent,
            );
            ctx.position_child(0, offset);
        }
        self.frame.commit(HeaderLayout {
            min_extent: child_extent,
            max_extent: child_extent,
            scrolled_under: scrolled_under(&constraints),
        });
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
/// obstruction is the minimum. Each layout writes a [`HeaderLayout`] to the header's
/// [`HeaderFrameRecord`].
#[derive(Debug)]
pub struct RenderSliverResizingHeader {
    frame: HeaderFrameRecord,
    prototypes: HeaderPrototypes,
    /// The child the last layout showed; the prototypes are never in it.
    shown: SliverParts,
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

    fn lay_out(
        &self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverPhysicalParentData>,
        mut pass: PartsBuilder,
    ) -> RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        let expected = self.prototypes.child_count();
        if ctx.child_count() != expected {
            return Err(mismatched_children(expected, ctx.child_count()));
        }
        let unbounded = constraints.unbounded_main_axis_box_constraints();
        let mut next = 1;
        let min_extent = if self.prototypes.min_extent {
            next += 1;
            main_extent(&constraints, ctx.layout_box_child(1, unbounded)?)
        } else {
            0.0
        };
        let measured = if self.prototypes.max_extent {
            main_extent(&constraints, ctx.layout_box_child(next, unbounded)?)
        } else {
            match constraints.axis() {
                Axis::Vertical => {
                    ctx.box_child_max_intrinsic_height(0, constraints.cross_axis_extent)?
                }
                Axis::Horizontal => {
                    ctx.box_child_max_intrinsic_width(0, constraints.cross_axis_extent)?
                }
            }
        };
        let max_extent = measured.max(min_extent);
        let child_size = ctx.layout_box_child(
            0,
            constraints.as_box_constraints(
                min_extent,
                min_extent.max(max_extent - constraints.scroll_offset),
                None,
            ),
        )?;
        let child_extent = main_extent(&constraints, child_size);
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
        self.frame.commit(HeaderLayout {
            min_extent,
            max_extent,
            scrolled_under: scrolled_under(&constraints),
        });
        Ok((geometry, pass))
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

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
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
    /// name and the count it has, for every count a layout can meet.
    #[test]
    fn a_mismatch_states_both_counts() {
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
            let error = mismatched_children(flags.child_count(), found);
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
