//! `RenderSingleChildViewport`: the viewport over one box, sized to that box
//! within its parent's constraints.
//!
//! The two viewports beside it scroll slivers, and a sliver is told its cross
//! extent before it lays out, so each of them needs a bounded cross axis and
//! `RenderViewport` a bounded main one. A box can be measured first. This
//! viewport lays its child out unbounded along the scroll axis (or in its own
//! room there, for one that wraps first), under its own
//! constraints across it, and takes the child's size as far as its parent
//! allows: on an axis the parent leaves unbounded (the height of a list's row,
//! the width of a row's cell) it is as large as its content, and there is
//! nothing to scroll along it.

use flui_foundation::Single;
use flui_foundation::geometry::{Axis, Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{ScrollRange, TrackTime};
use flui_painting::paint::Clip;
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::{AxisDirection, BoxConstraints},
    context::{BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    storage::IntrinsicDimension,
    traits::{RenderBox, SemanticsClip},
    view::{ScrollPosition, ViewportLayout as _, ViewportOffset},
};

use super::core::{DEFAULT_CACHE_EXTENT, grow_along_axis, scrolled_by, scrolled_track};
use super::subscribed_offset::SubscribedOffset;
use super::way::{CacheExtents, WayAhead};
use crate::shown::OverflowClip;

/// How far, in logical pixels, a child that wraps first may miss its room by the rounding of sums of
/// extents and still be laid out in it, with nothing to scroll.
const FIT_TOLERANCE: f64 = 1e-6;

/// A box that shows a window into one larger box and scrolls it by a
/// [`ViewportOffset`].
///
/// Its size is the child's, constrained by its parent, on both axes; without a
/// child it is the smallest its parent allows. The child is free to be any size
/// along the scroll axis, and what does not fit is what there is to scroll.
///
/// It answers no baseline: the child's would move in a baseline-aligned parent
/// as the content scrolls.
#[derive(Debug)]
pub struct RenderSingleChildViewport<O = ScrollPosition> {
    axis_direction: AxisDirection,
    /// See [`set_wraps_first`](Self::set_wraps_first).
    wraps_first: bool,
    scroll: SubscribedOffset<O>,
    /// The scroll offset the last layout placed the child at.
    scroll_offset: f64,
    /// The scroll range the last layout published.
    range: ScrollRange,
    /// What moves the child until the next layout. It is laid out whole, so the way ahead is there.
    way: WayAhead,
    /// Whether paint and the paint clip cut the child to this box.
    overflow: OverflowClip,
}

impl RenderSingleChildViewport<ScrollPosition> {
    /// Creates a viewport with a fixed offset at zero.
    #[inline]
    #[must_use]
    pub fn new(axis_direction: AxisDirection) -> Self {
        Self::with_offset(axis_direction, ScrollPosition::fixed(0.0))
    }
}

impl<O: ViewportOffset + 'static> RenderSingleChildViewport<O> {
    /// Creates a viewport that shows its child at `offset`.
    #[inline]
    #[must_use]
    pub const fn with_offset(axis_direction: AxisDirection, offset: O) -> Self {
        Self {
            axis_direction,
            wraps_first: false,
            scroll: SubscribedOffset::new(offset),
            scroll_offset: 0.0,
            range: ScrollRange::UNKNOWN,
            way: WayAhead::new(),
            overflow: OverflowClip::new(),
        }
    }

    /// Returns the viewport offset object.
    #[inline]
    #[must_use]
    pub const fn offset(&self) -> &O {
        &self.scroll.offset
    }

    /// Replaces the viewport offset object wholesale. See
    /// [`RenderViewport::set_offset`](super::RenderViewport::set_offset) for
    /// the identity-check contract a caller injecting an external offset must
    /// follow, and for the attached-listener re-registration this shares.
    #[inline]
    pub fn set_offset(&mut self, offset: O) -> RenderUpdateImpact {
        self.scroll.replace(offset)
    }

    /// Sets the direction the content extends in from its scroll origin.
    #[inline]
    pub fn set_axis_direction(&mut self, axis_direction: AxisDirection) -> RenderUpdateImpact {
        if self.axis_direction == axis_direction {
            return RenderUpdateImpact::NONE;
        }
        self.axis_direction = axis_direction;
        RenderUpdateImpact::LAYOUT
    }

    /// Lays the child out within this box's constraints along the scroll axis too, though in no
    /// less than the child's least intrinsic extent there, so its content wraps before there is
    /// anything to scroll. CSS lays a table out so in a box with `overflow-x: auto`.
    #[inline]
    pub fn set_wraps_first(&mut self, wraps_first: bool) -> RenderUpdateImpact {
        if self.wraps_first == wraps_first {
            return RenderUpdateImpact::NONE;
        }
        self.wraps_first = wraps_first;
        RenderUpdateImpact::LAYOUT
    }

    fn main_axis_extent(&self, size: Size) -> f64 {
        match self.axis_direction.axis() {
            Axis::Horizontal => size.width,
            Axis::Vertical => size.height,
        }
    }

    /// The child's constraints: this box's own across the scroll axis, and along it none, or for
    /// a child that [wraps first](Self::set_wraps_first) this box's own with room for `least`,
    /// the child's least extent there.
    fn content_constraints(&self, constraints: &BoxConstraints, least: f64) -> BoxConstraints {
        let along = |min: f64, max: f64| {
            if self.wraps_first {
                let is_too_narrow = least > max + FIT_TOLERANCE;
                (min, if is_too_narrow { least } else { max })
            } else {
                (0.0, f64::INFINITY)
            }
        };
        let mut content = *constraints;
        match self.axis_direction.axis() {
            Axis::Horizontal => {
                (content.min_width, content.max_width) =
                    along(constraints.min_width, constraints.max_width);
            }
            Axis::Vertical => {
                (content.min_height, content.max_height) =
                    along(constraints.min_height, constraints.max_height);
            }
        }
        content
    }

    /// The query for the least extent [`content_constraints`](Self::content_constraints) needs:
    /// `None` where the extent changes nothing, so a child is not measured for it.
    fn least_extent_query(
        &self,
        constraints: &BoxConstraints,
    ) -> Option<(IntrinsicDimension, f64)> {
        let (query, room) = match self.axis_direction.axis() {
            Axis::Horizontal => (
                (IntrinsicDimension::MinWidth, constraints.max_height),
                constraints.max_width,
            ),
            Axis::Vertical => (
                (IntrinsicDimension::MinHeight, constraints.max_width),
                constraints.max_height,
            ),
        };
        (self.wraps_first && room.is_finite()).then_some(query)
    }

    /// Where a child of size `content` stands in a box of size `size` when it
    /// is scrolled by `pixels`: a reverse axis measures from the far edge.
    fn content_offset(&self, pixels: f64, content: Size, size: Size) -> Offset {
        match self.axis_direction {
            AxisDirection::TopToBottom => Offset::new(0.0, -pixels),
            AxisDirection::BottomToTop => Offset::new(0.0, pixels + size.height - content.height),
            AxisDirection::LeftToRight => Offset::new(-pixels, 0.0),
            AxisDirection::RightToLeft => Offset::new(pixels + size.width - content.width, 0.0),
        }
    }

    /// This box's extent along the scroll axis where `constraints` leave it no
    /// choice, so that it is known before the child is laid out.
    fn given_extent(&self, constraints: &BoxConstraints) -> Option<f64> {
        let tight = match self.axis_direction.axis() {
            Axis::Horizontal => constraints.has_tight_width(),
            Axis::Vertical => constraints.has_tight_height(),
        };
        let extent = self.main_axis_extent(constraints.smallest());
        (tight && extent.is_finite()).then_some(extent)
    }

    /// Lays the child out and publishes what there is to scroll; returns this
    /// box's size with whether the child leaves it.
    fn lay_out(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<(Size, bool)> {
        let constraints = *ctx.constraints();
        // Accepted apart from the child, as `RenderViewport` does: a window
        // resized while the child fails is scrolled by its new extent.
        if let Some(extent) = self.given_extent(&constraints) {
            let _ = self.scroll.offset.apply_viewport_dimension(extent);
        }
        let mut proposal = self.scroll.offset.begin_layout();
        let content = if ctx.has_children() {
            let least = match self.least_extent_query(&constraints) {
                Some((dimension, extent)) => ctx.child_intrinsic(0, dimension, extent)?,
                None => 0.0,
            };
            ctx.layout_child(0, self.content_constraints(&constraints, least))?
        } else {
            Size::ZERO
        };
        let size = constraints.constrain(content);

        // A stand-in, or a child still being built, does not have the
        // content's extent: published, it would clamp the user's offset to a
        // place the real content never had. The offset keeps the extents it
        // has until the child lays out for real. The child is laid out the
        // same at every offset, so one these dimensions move needs no second
        // pass.
        if !ctx.descendant_layout_degraded() {
            let viewport_extent = self.main_axis_extent(size);
            // The extent of this box does not wait for the child: a build in the same frame can
            // read it.
            let _ = proposal.apply_viewport_dimension(viewport_extent);
            if !ctx.descendant_layout_provisional() {
                let left_to_scroll = self.main_axis_extent(content) - viewport_extent;
                self.range = ScrollRange::new(0.0, left_to_scroll.max(0.0));
                let _ = proposal.apply_content_dimensions(self.range.min(), self.range.max());
            }
            self.scroll.offset.accept_layout(proposal)?;
        }

        let (pixels, ratio) = (self.scroll.offset.pixels(), ctx.device_pixel_ratio());
        self.scroll_offset = self.range.layout_pixels(pixels, ratio);
        let is_whole = !ctx.descendant_layout_degraded() && !ctx.descendant_layout_provisional();
        let track = if is_whole {
            let path = self.scroll.offset.path_ahead();
            (self.way).commit(path, pixels, CacheExtents::WHOLE, self.range, ratio)
        } else {
            self.way.stand();
            None
        };
        self.scroll.offset.commit_track(track);
        self.scroll.offset.set_posed_by_offset(false);
        if !ctx.has_children() {
            return Ok((size, false));
        }
        let place = self.content_offset(self.scroll_offset, content, size);
        ctx.position_child(0, place);
        // A track may move out what does not leave it now.
        let is_moved = self.way.track().is_some();
        Ok((size, is_moved || OverflowClip::leaves(size, place, content)))
    }

    /// The height to ask the child's intrinsic width at: the one layout would give it in a box
    /// `height` tall. Along the scroll axis that is none, so the extent this box would have there
    /// does not wrap the content, unless the content [wraps first](Self::set_wraps_first).
    fn extent_for_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        match self.axis_direction.axis() {
            Axis::Vertical if !self.wraps_first => Ok(f64::INFINITY),
            Axis::Vertical if height.is_finite() => {
                Ok(height.max(ctx.child_min_intrinsic_height(0, f64::INFINITY)?))
            }
            Axis::Vertical | Axis::Horizontal => Ok(height),
        }
    }

    /// The width to ask the child's intrinsic height at, by the rule of
    /// [`extent_for_width`](Self::extent_for_width).
    fn extent_for_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        match self.axis_direction.axis() {
            Axis::Horizontal if !self.wraps_first => Ok(f64::INFINITY),
            Axis::Horizontal if width.is_finite() => {
                Ok(width.max(ctx.child_min_intrinsic_width(0, f64::INFINITY)?))
            }
            Axis::Vertical | Axis::Horizontal => Ok(width),
        }
    }
}

impl Default for RenderSingleChildViewport<ScrollPosition> {
    fn default() -> Self {
        Self::new(AxisDirection::TopToBottom)
    }
}

impl<O: ViewportOffset + 'static> Inspect for RenderSingleChildViewport<O> {
    fn kind(&self) -> &'static str {
        "RenderSingleChildViewport"
    }

    fn kind_args(&self, args: &mut dyn FnMut(&'static str)) {
        args(std::any::type_name::<O>());
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("axis_direction", &self.axis_direction);
        out.field("wraps_first", &self.wraps_first);
    }
}

impl<O: ViewportOffset + 'static> RenderBox for RenderSingleChildViewport<O> {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// The default `hit_test` misses outside the size before anything else,
    /// and the type has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    /// A repaint boundary (ADR-0441): its content records apart from the
    /// boundary above it, so a repaint outside the scroll view neither walks
    /// nor composes the child it holds.
    fn is_repaint_boundary(&self) -> bool {
        true
    }

    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("scroll_offset", &self.scroll_offset)
            .unit(Unit::LogicalPx);
    }

    // `SubscribedOffset` holds the offset subscription, the same for every
    // viewport.
    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.scroll.attach(handle);
    }

    fn detach(&mut self) {
        self.scroll.detach();
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, Self::ParentData>,
    ) -> RenderResult<Size> {
        self.overflow.begin();
        let laid_out = self.lay_out(ctx);
        if laid_out.is_err() {
            self.way.stand();
            self.scroll.offset.commit_track(None);
        }
        self.overflow.commit(ctx, laid_out)
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        let extent = self.extent_for_width(height, ctx)?;
        ctx.child_min_intrinsic_width(0, extent)
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        let extent = self.extent_for_width(height, ctx)?;
        ctx.child_max_intrinsic_width(0, extent)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        let extent = self.extent_for_height(width, ctx)?;
        ctx.child_min_intrinsic_height(0, extent)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        let extent = self.extent_for_height(width, ctx)?;
        ctx.child_max_intrinsic_height(0, extent)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        if ctx.child_count() == 0 {
            return Ok(constraints.smallest());
        }
        let least = match self.least_extent_query(&constraints) {
            Some((dimension, extent)) => ctx.child_intrinsic(0, dimension, extent)?,
            None => 0.0,
        };
        let content = ctx.child_dry_layout(0, self.content_constraints(&constraints, least))?;
        Ok(constraints.constrain(content))
    }

    fn keeps_hits_at(&self, at: TrackTime) -> bool {
        self.way.track().is_some_and(|track| track.strays_at(at))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        let by = scrolled_by(self.axis_direction, self.scroll_offset);
        let paint_child = |ctx: &mut PaintContext<'_, Single>| match scrolled_track(
            self.axis_direction,
            self.way.track(),
        ) {
            Some(track) => {
                ctx.in_scrolled_space(by, track, PaintContext::<Single>::paint_child);
            }
            None => ctx.in_moved_space(by, PaintContext::<Single>::paint_child),
        };
        if let Some(bounds) = self.overflow.clip(Clip::HardEdge, ctx.size()) {
            ctx.with_clip_rect(bounds, Clip::HardEdge, paint_child);
        } else {
            paint_child(ctx);
        }
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.overflow.clip(Clip::HardEdge, size)
    }

    /// This box grown along the scroll axis by the cache extent a
    /// [`RenderViewport`](super::RenderViewport) keeps by default, so what
    /// assistive technology reaches past the edge is the same in every scroll
    /// view.
    fn describe_semantics_clip(&self, _child_slot: usize, size: Size) -> Option<SemanticsClip> {
        let along = self.axis_direction.axis();
        let bounds = Rect::from_origin_size(Point::ZERO, size);
        Some(SemanticsClip::ScrollCache {
            bounds: grow_along_axis(bounds, along, DEFAULT_CACHE_EXTENT),
            along,
        })
    }
}
