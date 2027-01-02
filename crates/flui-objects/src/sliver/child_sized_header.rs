//! Headers sized by their children. [`RenderPinnedHeaderSliver`] stays at the viewport's leading
//! edge once reached, at its child's extent; [`RenderSliverResizingHeader`] shrinks from a maximum
//! to a minimum extent as it scrolls, both measured from children; [`RenderSliverFloatingHeader`]
//! leaves with the content and returns as soon as it scrolls back. The persistent headers of
//! `sliver_persistent_header.rs` take authored extents instead.
//!
//! # Geometry
//!
//! The floating header keeps the floating state of `floating_header_state.rs`, hiding at its
//! child's extent, and [`floating_geometry`] places it from that state's effective scroll offset:
//! it paints from the overlap a preceding pinned sliver leaves, so it returns below that sliver,
//! and paints what is left of the child past the effective offset, at most the room after the
//! overlap. Its layout extent is what is left of the child past the real scroll offset, or its
//! paint extent under [`FloatingHeaderSnapMode::Scroll`]. Its minimum in the record is zero.
//!
//! The other two are pinned, and one rule places them ([`pinned_geometry`]): the header paints from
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
//! pinned header's child whose layout failed or is poisoned), an intrinsic query after which the
//! pass is degraded (`descendant_layout_degraded`) and a non-finite intrinsic extent measure
//! nothing (ADR-0054). A poisoned child answers an intrinsic query from its cache, or with zero,
//! and degrades nothing, so the child's answer is a measure only when the child's last layout
//! under the header was measured in a pass that had not degraded: after a stand-in, the layout
//! in which the child lays out measured again still keeps the last measured extents, and the
//! next one measures. A descendant of the child that recovers in the pass the child answered
//! from its poison is not covered (`docs/gaps.md`, "A poisoned node answers an intrinsic query
//! as if it measured").
//!
//! Over a stand-in for a measure the header writes nothing to its record, reports
//! `measured=false` in its layout facts, and lays out with the extents of the last layout it
//! wrote: both of them, never a fresh measure of one beside the kept other. Before its first
//! measured layout it takes zero for each stand-in, and a maximum below the minimum is raised to
//! it. A stand-in the walk substituted degrades the pass, and the viewport publishes no scroll
//! dimensions from a degraded pass. The resizing header's own child is not one of its measures:
//! over a stand-in for the child the header takes the extent it offered the child, and when its
//! measures are no stand-ins it still writes them and reports `measured=true`. A layout clears
//! `measured` when it starts and sets it before the record's wake runs, so one that returns an
//! error reports `measured=false` and one whose wake panics reports what it measured.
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

use flui_animation::AnimationController;
use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_foundation::panic::Obligation;
use flui_foundation::{NonLeafArity, Single, Variable};
use flui_layer::StaysWithin;
use flui_rendering::{
    RenderError, RenderResult, RenderUpdateImpact,
    constraints::{BoxConstraints, SliverConstraints, SliverGeometry, child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::{ParentData, SliverPhysicalParentData},
    pipeline::LocalRenderInvalidationHandle,
    protocol::BoxChildSize,
    traits::RenderSliver,
};

use super::floating_header_state::{
    FloatingHeaderSnapConfiguration, FloatingHeaderState, SnapAction, SnapCommand,
};
use super::kept_place;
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

/// Checks that a resizing header has the children `prototypes` name, given the count it has,
/// `found`. A mismatch is refused with a sentence that states the count the flags name and, up
/// to three, `found`, since the pipeline's error carries a static message.
fn check_children(prototypes: HeaderPrototypes, found: usize) -> RenderResult<()> {
    if found == prototypes.child_count() {
        return Ok(());
    }
    let what = MISMATCHES[prototypes.child_count() - 1][found.min(4)];
    Err(RenderError::contract_violation(
        "RenderSliverResizingHeader",
        what,
    ))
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
fn measured_extent<A: NonLeafArity, P: ParentData + Default>(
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

/// The minimum and maximum extent a resizing header lays out with, given the measures of this
/// pass (`None` for a stand-in) and the layout its record `kept`: both measures when neither is
/// a stand-in, else the kept pair, else each measure with zero for a stand-in. A maximum below
/// the minimum is raised to it.
fn header_extents(
    min_measure: Option<f64>,
    max_measure: Option<f64>,
    kept: Option<HeaderLayout>,
) -> (f64, f64) {
    let (min_extent, max_extent) = match (min_measure, max_measure, kept) {
        (Some(min_extent), Some(max_extent), _) => (min_extent, max_extent),
        (_, _, Some(kept)) => (kept.min_extent, kept.max_extent),
        (min_extent, max_extent, None) => (min_extent.unwrap_or(0.0), max_extent.unwrap_or(0.0)),
    };
    (min_extent, max_extent.max(min_extent))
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
    /// Where the last layout has the header keep its place.
    stays: StaysWithin,
    /// Whether the last layout measured the child, not a stand-in. A layout clears it first, so
    /// one that returns an error leaves it false.
    measured: bool,
}

impl RenderPinnedHeaderSliver {
    /// A pinned header that writes its layout to `frame`.
    #[must_use]
    pub fn new(frame: HeaderFrameRecord) -> Self {
        Self {
            frame,
            stays: StaysWithin::ALWAYS,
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
        // Until this pass measures, it has measured nothing: an `Err` below leaves it false.
        self.measured = false;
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
        self.stays = kept_place::pinned(&constraints);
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
        // It stands still while the space around it scrolls (ADR-0622 §5).
        ctx.paint_child_in_own_space(self.stays);
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

// =============================================================================
// RenderSliverFloatingHeader
// =============================================================================

/// What a floating header takes from the layout while it shows away from its own place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FloatingHeaderSnapMode {
    /// The header paints over the content after it, which keeps its place: the layout extent is
    /// what is left of the header past the scroll offset.
    #[default]
    Overlay,
    /// The header pushes the content after it: the layout extent is the paint extent, so the
    /// content moves with the header as it returns or snaps.
    Scroll,
}

/// The geometry of a floating header `extent` long drawn at `effective` (see
/// `floating_header_state.rs`) under `constraints`. It paints from the overlap a preceding pinned
/// sliver leaves, so it returns below that sliver, at most the room the viewport leaves after it.
fn floating_geometry(
    constraints: &SliverConstraints,
    extent: f64,
    effective: f64,
    snap_mode: FloatingHeaderSnapMode,
) -> SliverGeometry {
    let overlap = constraints.overlap.max(0.0);
    let room = (constraints.remaining_paint_extent - overlap).max(0.0);
    let paint_extent = (extent - effective).clamp(0.0, room);
    let layout_extent = match snap_mode {
        FloatingHeaderSnapMode::Overlay => extent - constraints.scroll_offset,
        FloatingHeaderSnapMode::Scroll => paint_extent,
    }
    .clamp(0.0, paint_extent);
    SliverGeometry::new(extent, paint_extent, overlap)
        .with_layout_extent(layout_extent)
        .with_max_paint_extent(extent)
        .with_visual_overflow(true)
}

/// A header that leaves with the content and returns, by the distance scrolled, as soon as the
/// content scrolls back toward the start, at its child's extent.
///
/// The child is laid out under an unbounded main axis; its extent is the header's scroll extent
/// and the extent it hides at. Where the header is drawn follows the floating state the
/// persistent floating headers keep too (`floating_header_state.rs`): it returns under a
/// preceding pinned sliver, from the overlap that sliver leaves, and its child slides out from
/// under that sliver's trailing edge. A settle command snaps a partly shown header open when more
/// than half of it shows and hides it otherwise; a header shown whole or hidden stays.
///
/// Each layout that measured the child writes a [`HeaderLayout`] to the header's
/// [`HeaderFrameRecord`]: a minimum of zero, the child's extent as the maximum, and whether content
/// is scrolled under it. A layout whose child is a stand-in keeps the last measured extent.
pub struct RenderSliverFloatingHeader {
    frame: HeaderFrameRecord,
    floating: FloatingHeaderState,
    snap_mode: FloatingHeaderSnapMode,
    /// Where the last layout has the header keep its place.
    stays: StaysWithin,
    /// The child's extent at the last layout, which a settle snaps against.
    extent: f64,
    /// Whether the last layout measured the child, not a stand-in. A layout clears it first, so
    /// one that returns an error leaves it false.
    measured: bool,
}

impl RenderSliverFloatingHeader {
    /// A floating header that writes its layout to `frame` and snaps with `controller` when one
    /// is given, over the default [`FloatingHeaderSnapConfiguration`].
    #[must_use]
    pub fn new(frame: HeaderFrameRecord, controller: Option<AnimationController>) -> Self {
        let mut floating = FloatingHeaderState::new(controller);
        floating.set_snap_configuration(Some(FloatingHeaderSnapConfiguration::default()));
        Self {
            frame,
            floating,
            snap_mode: FloatingHeaderSnapMode::default(),
            stays: StaysWithin::ALWAYS,
            extent: 0.0,
            measured: false,
        }
    }

    /// Replaces what the header takes from the layout while it shows away from its place; a
    /// change lays the header out again.
    pub fn set_snap_mode(&mut self, snap_mode: FloatingHeaderSnapMode) -> RenderUpdateImpact {
        if self.snap_mode == snap_mode {
            return RenderUpdateImpact::NONE;
        }
        self.snap_mode = snap_mode;
        RenderUpdateImpact::LAYOUT
    }

    /// Replaces the curve and duration of a snap. A snap in flight keeps the animation it
    /// started with.
    pub fn set_snap_configuration(&mut self, snap: FloatingHeaderSnapConfiguration) {
        self.floating.set_snap_configuration(Some(snap));
    }

    /// Applies a snap command once per epoch: a settle snaps a partly shown header to the
    /// nearer edge, open when more than half of it shows, and a stop halts a snap in flight. The
    /// next layout decides a settle, once it has laid out the last steps of the scroll that
    /// ended, so a settle asks for layout.
    pub fn apply_snap_command(&mut self, command: SnapCommand) -> RenderUpdateImpact {
        match self.floating.admit(command) {
            Some(SnapAction::Settle(direction)) => {
                self.floating.owe_settle(direction);
                RenderUpdateImpact::LAYOUT
            }
            Some(SnapAction::Stop) => {
                self.floating.stop_snap();
                RenderUpdateImpact::NONE
            }
            None => RenderUpdateImpact::NONE,
        }
    }

    /// Snaps a partly shown header to the nearer edge, from where a layout at `scroll_offset`
    /// shows it. The header can hide no further than its own place, that offset, so a header
    /// still at its place stays.
    fn settle(&mut self, scroll_offset: f64) {
        let Some(effective) = self.floating.effective_scroll_offset() else {
            return;
        };
        let hidden_at = self.extent.min(scroll_offset);
        if effective >= hidden_at {
            return;
        }
        let target = if self.extent - effective > self.extent / 2.0 {
            0.0
        } else {
            hidden_at
        };
        if effective != target {
            self.floating.snap_to(target);
        }
    }
}

impl fmt::Debug for RenderSliverFloatingHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSliverFloatingHeader")
            .field("snap_mode", &self.snap_mode)
            .field("extent", &self.extent)
            .field(
                "effective_scroll_offset",
                &self.floating.effective_scroll_offset(),
            )
            .finish_non_exhaustive()
    }
}

impl Inspect for RenderSliverFloatingHeader {
    fn kind(&self) -> &'static str {
        "RenderSliverFloatingHeader"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        let snap_mode = match self.snap_mode {
            FloatingHeaderSnapMode::Overlay => "overlay",
            FloatingHeaderSnapMode::Scroll => "scroll",
        };
        out.field("snap_mode", snap_mode);
    }
}

impl RenderSliver for RenderSliverFloatingHeader {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    /// Whether the last layout measured, the record's facts and the effective scroll offset.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        inspect_header_layout(out, self.measured, &self.frame);
        if let Some(effective) = self.floating.effective_scroll_offset() {
            out.field("effective_scroll_offset", &effective)
                .unit(Unit::LogicalPx);
        }
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        // Until this pass measures, it has measured nothing: an `Err` below leaves it false.
        self.measured = false;
        let measured = if ctx.child_count() > 0 {
            measured_extent(ctx, 0, constraints.unbounded_main_axis_box_constraints())?
        } else {
            Some(0.0)
        };
        self.measured = measured.is_some();
        let extent = measured
            .or_else(|| self.frame.layout().map(HeaderLayout::max_extent))
            .unwrap_or(0.0);
        if let Some(last) = self.floating.last_scroll_offset()
            && extent != self.extent
        {
            self.floating
                .retarget_hiding_snap(self.extent.min(last), extent.min(constraints.scroll_offset));
        }
        self.extent = extent;
        // The one part that can fail, the measurement, is behind.
        let step = self.floating.step(&constraints, extent);
        let effective = step.effective;
        self.floating.commit(step);
        if self.floating.take_owed_settle().is_some() {
            self.settle(constraints.scroll_offset);
        }
        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, extent);
        let geometry = floating_geometry(&constraints, extent, effective, self.snap_mode)
            .with_cache_extent(cache_extent);
        // The child begins the effective offset before the paint origin, so what shows of it is
        // its trailing part while it returns, under a preceding pinned sliver or past the
        // viewport's edge, and its leading part once whole; never more than its extent before.
        let child_position = -(effective.min(extent));
        let offset = child_paint_offset(
            &constraints,
            &geometry,
            constraints.scroll_offset + child_position,
            extent,
        );
        ctx.position_child(0, offset);
        let float = step.hidden_up_to(extent);
        self.stays = kept_place::floating(&constraints, &float);
        // What follows gives way to one that comes back, so it goes twice as far as the content.
        let changes = match self.snap_mode {
            FloatingHeaderSnapMode::Overlay => 0.0,
            FloatingHeaderSnapMode::Scroll => extent,
        };
        let moves = kept_place::float_moves(&constraints, &float, changes);
        if self.measured {
            self.frame.commit(HeaderLayout {
                min_extent: 0.0,
                max_extent: extent,
                scrolled_under: scrolled_under(&constraints),
            });
        }
        Ok(geometry.with_moves_along(moves))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        // It stands or slides while the space around it scrolls (ADR-0622 §5).
        ctx.paint_child_in_own_space(self.stays);
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.floating.attach(handle);
    }

    /// Withdraws the snap subscription; the controller is the widget's.
    fn detach(&mut self) {
        self.floating.detach();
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
/// header's [`HeaderFrameRecord`]; a layout with a stand-in for either lays out with the extents
/// of the last one it wrote.
#[derive(Debug)]
pub struct RenderSliverResizingHeader {
    frame: HeaderFrameRecord,
    prototypes: HeaderPrototypes,
    /// The child the last layout showed; the prototypes are never in it.
    shown: SliverParts,
    /// Whether the last layout measured the minimum and the maximum, not a stand-in. A layout
    /// clears it first, so one that returns an error leaves it false.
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

    /// The child's maximum intrinsic extent on the main axis, when it is a measure: finite and
    /// with no degradation seen after it. Asked before any child is laid out in the pass, so a
    /// degradation seen after it is the query's.
    fn max_intrinsic_extent(
        ctx: &mut SliverLayoutContext<'_, Variable, SliverPhysicalParentData>,
    ) -> RenderResult<Option<f64>> {
        let constraints = *ctx.constraints();
        let extent = match constraints.axis() {
            Axis::Vertical => {
                ctx.box_child_max_intrinsic_height(0, constraints.cross_axis_extent)?
            }
            Axis::Horizontal => {
                ctx.box_child_max_intrinsic_width(0, constraints.cross_axis_extent)?
            }
        };
        Ok((extent.is_finite() && !ctx.descendant_layout_degraded()).then_some(extent))
    }

    /// Lays the header out. It clears `measured` first and sets it before the record's wake runs.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverPhysicalParentData>,
        mut pass: PartsBuilder,
    ) -> RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        // Until this pass measures, it has measured nothing: an `Err` below leaves it false.
        self.measured = false;
        check_children(self.prototypes, ctx.child_count())?;
        let intrinsic = if self.prototypes.max_extent {
            None
        } else {
            Self::max_intrinsic_extent(ctx)?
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
        let (min_extent, max_extent) =
            header_extents(min_measure, max_measure, self.frame.layout());
        let offered = min_extent.max(max_extent - constraints.scroll_offset);
        let child = measured_extent(
            ctx,
            0,
            constraints.as_box_constraints(min_extent, offered, None),
        )?;
        let child_extent = child.unwrap_or(offered);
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
        pass.show_in_own_space(0, kept_place::pinned(&constraints));
        self.measured = min_measure.is_some() && max_measure.is_some();
        if self.measured {
            self.frame.commit(HeaderLayout {
                min_extent,
                max_extent,
                scrolled_under: scrolled_under(&constraints),
            });
        }
        let moves = kept_place::moves_unless_changing(&constraints, max_extent - min_extent);
        Ok((geometry.with_moves_along(moves), pass))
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
    use super::{HeaderPrototypes, check_children};
    use flui_rendering::RenderError;

    /// The count the flags name is accepted; any other is refused with an
    /// error that names the resizing header and states the count its flags
    /// name and the count it has, up to three, and "more than 3" past it.
    #[test]
    fn the_flagged_count_is_accepted_and_a_mismatch_states_both_up_to_three() {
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
            let Err(error) = check_children(flags, found) else {
                panic!("{flags:?} over {found}: refused");
            };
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
        for (flags, named) in [(none, 1), (one, 2), (both, 3)] {
            assert!(
                check_children(flags, named).is_ok(),
                "{flags:?} over {named}: accepted"
            );
        }
    }
}
