//! `ViewportCore`: what a viewport of slivers is whatever rule sizes it.
//!
//! Both viewports that host slivers keep a scroll offset (a
//! [`SubscribedOffset`]), an axis, a cache extent, a paint order and a clip
//! behaviour. Both lay out a run of sliver children with one walk, stage where
//! each child goes, position the accepted pass against the final size, and
//! answer paint, hit testing and clips from what that pass committed. How a
//! viewport sizes itself, where its zero-scroll line sits and what it publishes
//! to the offset stay with `RenderViewport` and `RenderShrinkWrappingViewport`;
//! what one pass accumulates is a [`PassRecord`] each of them defines.

use std::sync::Arc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Axis, DevicePixelRatio};
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Unit};
use flui_layer::{PathTrack, ScrollRange, ScrollTrack, TrackTime, TransformTrack};
use flui_painting::paint::Clip;
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::{
        AxisDirection,
        AxisDirection::{BottomToTop, LeftToRight, RightToLeft, TopToBottom},
        GrowthDirection, MovesAlong, SliverConstraints, SliverGeometry,
    },
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::SemanticsClip,
    view::{CacheExtentStyle, ScrollDirection, SliverPaintOrder, ViewportOffset},
};

use super::subscribed_offset::SubscribedOffset;
use super::way::{CacheExtents, WayAhead};

/// How many correction passes a viewport tries per child before it commits
/// the last one.
pub(super) const MAX_LAYOUT_CYCLES_PER_CHILD: usize = 10;

/// How far past each end of the scroll axis a viewport keeps content reachable
/// unless it is told otherwise, in logical pixels.
pub(super) const DEFAULT_CACHE_EXTENT: f64 = 250.0;

/// The cross-axis direction a viewport takes when nothing overrides it: the
/// left-to-right / top-to-bottom one perpendicular to `axis_direction`.
pub(super) const fn default_cross_axis_direction(axis_direction: AxisDirection) -> AxisDirection {
    match axis_direction {
        TopToBottom | BottomToTop => LeftToRight,
        LeftToRight | RightToLeft => TopToBottom,
    }
}

/// Parameters for one forward or reverse child walk,
/// [`ViewportCore::layout_child_sequence`].
#[derive(Debug, Clone, Copy)]
pub(super) struct LayoutChildSequenceParams {
    /// Whether no sliver precedes the first of these in the viewport.
    pub(super) starts_viewport: bool,
    pub(super) scroll_offset: f64,
    pub(super) overlap: f64,
    pub(super) layout_offset: f64,
    pub(super) remaining_paint_extent: f64,
    pub(super) main_axis_extent: f64,
    pub(super) cross_axis_extent: f64,
    pub(super) growth_direction: GrowthDirection,
    pub(super) remaining_cache_extent: f64,
    pub(super) cache_origin: f64,
    pub(super) child_start: usize,
    pub(super) child_end: usize,
    /// Whether this walk visits `[child_start, child_end)` back-to-front —
    /// a `RenderViewport`'s reverse group. `false` walks front-to-back, the
    /// only order `RenderShrinkWrappingViewport` ever uses.
    pub(super) reversed: bool,
}

/// Iterates `[start, end)` either front-to-back or back-to-front, so
/// [`ViewportCore::layout_child_sequence`] can share one loop body for both
/// the forward and reverse groups.
enum ChildIndexWalk {
    Forward(std::ops::Range<usize>),
    Reverse(std::iter::Rev<std::ops::Range<usize>>),
}

impl ChildIndexWalk {
    fn new(start: usize, end: usize, reversed: bool) -> Self {
        if reversed {
            Self::Reverse((start..end).rev())
        } else {
            Self::Forward(start..end)
        }
    }
}

impl Iterator for ChildIndexWalk {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Forward(range) => range.next(),
            Self::Reverse(range) => range.next(),
        }
    }
}

/// Where a pass decided a child goes, in the viewport's logical coordinates.
///
/// A pass stages these instead of positioning as it walks: the physical
/// offset needs the viewport's final size (a reverse axis measures from the
/// far edge), which a shrink-wrapping viewport only knows once its passes
/// have settled. Positioning once, from the accepted pass, is what lets that
/// viewport skip a second layout of every child.
#[derive(Debug, Clone, Copy)]
pub(super) struct StagedPosition {
    slot: usize,
    layout_offset: f64,
    growth_direction: GrowthDirection,
    paint_extent: f64,
    /// How far the leading edge of this child's paint clip is pushed in by
    /// the slivers ahead of it — the room a pinned header occupies. `0.0`
    /// when nothing overlaps it. Staged with the position because it belongs
    /// to the same accepted pass: a clip taken from a rejected pass would
    /// describe a layout the tree never adopted.
    paint_clip_correction: f64,
}

/// What one layout pass of a viewport accumulates: the staged positions and
/// child count every viewport keeps, and the extents its own sizing rule folds
/// from each child's geometry.
///
/// A viewport keeps two records and swaps them around a pass
/// ([`ViewportCore::begin_pass`], [`ViewportCore::discard_pass`]), so a
/// rejected pass cannot replace the metrics of the last published geometry.
pub(super) trait PassRecord: Default {
    /// How many children the pass laid out; hit testing walks this many.
    fn child_count(&self) -> usize;
    /// Whether some child reported visual overflow, which paint and the paint
    /// clip answer from.
    fn has_visual_overflow(&self) -> bool;
    /// The scroll offset the pass laid its children out at.
    fn scroll_offset(&self) -> f64;
    /// The positions the pass staged, drained by
    /// [`ViewportCore::commit_positions`].
    fn staged_positions_mut(&mut self) -> &mut Vec<StagedPosition>;
    /// Folds the geometry a child reported, growing in
    /// `growth_direction`, into the pass's extents.
    fn record_child(&mut self, growth_direction: GrowthDirection, geometry: &SliverGeometry);
}

/// How far content scrolls in one moved space. Past it the space starts over: a place in it is
/// kept as an `f32` in what is recorded there, which past this many pixels would step by more than
/// a thousandth of one.
const MOVED_SPACE_EXTENT: f64 = 8192.0;

/// How far the space of the scrolled content has moved at `scroll_offset`: what a paint of a
/// viewport holds in one layer, so that a scroll changes that layer and not what stands in it
/// (ADR-0622).
pub(super) fn scrolled_by(axis_direction: AxisDirection, scroll_offset: f64) -> Offset {
    let along = scroll_offset % MOVED_SPACE_EXTENT;
    match axis_direction {
        TopToBottom => Offset::new(0.0, -along),
        BottomToTop => Offset::new(0.0, along),
        LeftToRight => Offset::new(-along, 0.0),
        RightToLeft => Offset::new(along, 0.0),
    }
}

/// The track that moves content scrolled along `axis_direction` by `track`, if one does.
pub(super) fn scrolled_track(
    axis_direction: AxisDirection,
    track: Option<&Arc<ScrollTrack>>,
) -> Option<Arc<TransformTrack>> {
    let along = scrolled_by(axis_direction, 1.0);
    track.map(|track| Arc::new(TransformTrack::scrolled(Arc::clone(track), along)))
}

/// Per-child sliver constraint fields that vary during a viewport walk.
#[derive(Debug, Clone, Copy)]
struct ChildSliverLayoutFields {
    growth_direction: GrowthDirection,
    user_scroll_direction: ScrollDirection,
    scroll_offset: f64,
    preceding_scroll_extent: f64,
    overlap: f64,
    remaining_paint_extent: f64,
    remaining_cache_extent: f64,
    cache_origin: f64,
}

/// What the accepted pass left for [`ViewportCore::semantics_clip`]
/// and its paint-clip counterpart to answer from.
#[derive(Debug, Default, Clone)]
struct CommittedClipGeometry {
    /// The cache extent in pixels, already resolved from
    /// [`CacheExtentStyle`].
    cache_extent: f64,
    /// Slot-indexed; see [`CommittedChildClip`].
    child_clips: Vec<CommittedChildClip>,
}

/// What the accepted pass committed about ONE child's paint clip.
///
/// The growth direction rides along with the correction because the direction
/// the leading edge is pushed from depends on it, and the staged positions the
/// pass built it from are drained by `commit_positions` — reading them back
/// afterwards would find an empty vector and silently answer "forward" for
/// every reverse-group child.
#[derive(Debug, Default, Clone, Copy)]
struct CommittedChildClip {
    /// How far the leading edge of this child's paint clip is pushed in; see
    /// [`StagedPosition::paint_clip_correction`].
    correction: f64,
    /// Which end of the axis that edge is measured from.
    growth_direction: GrowthDirection,
}

/// Pushes `rect`'s leading edge in by `amount`, along `direction`.
///
/// The moved edge stops at the opposite one. An overlap wider than the
/// viewport would otherwise invert the rect, and `Rect` does not normalize:
/// an inverted clip is a value every consumer has to reason about separately,
/// where a collapsed one already means "nothing survives" everywhere.
fn shrink_leading_edge(rect: Rect<f64>, direction: AxisDirection, amount: f64) -> Rect<f64> {
    let (mut left, mut top) = (rect.min.x, rect.min.y);
    let (mut right, mut bottom) = (rect.max.x, rect.max.y);
    match direction {
        AxisDirection::TopToBottom => top = (top + amount).min(bottom),
        AxisDirection::BottomToTop => bottom = (bottom - amount).max(top),
        AxisDirection::LeftToRight => left = (left + amount).min(right),
        AxisDirection::RightToLeft => right = (right - amount).max(left),
    }
    Rect::from_ltrb(left, top, right, bottom)
}

/// Grows `rect` by `amount` at BOTH ends of `axis`.
pub(super) fn grow_along_axis(rect: Rect<f64>, axis: Axis, amount: f64) -> Rect<f64> {
    let (left, top) = (rect.min.x, rect.min.y);
    let (right, bottom) = (rect.max.x, rect.max.y);
    match axis {
        Axis::Vertical => Rect::from_ltrb(left, top - amount, right, bottom + amount),
        Axis::Horizontal => Rect::from_ltrb(left - amount, top, right + amount, bottom),
    }
}

/// The state both viewports of slivers hold and the operations that read it the same way
/// in each; `L` is the viewport's [`PassRecord`].
#[derive(Debug)]
pub(super) struct ViewportCore<O, L> {
    pub(super) axis_direction: AxisDirection,
    cross_axis_direction: AxisDirection,
    pub(super) scroll: SubscribedOffset<O>,
    cache_extent: f64,
    cache_extent_style: CacheExtentStyle,
    paint_order: SliverPaintOrder,
    /// The record of the pass being laid out, or of the last one when no
    /// layout is running.
    pub(super) layout: L,
    /// The other record: the last committed pass while a new one is laid out
    /// into `layout`, restored by [`discard_pass`](Self::discard_pass).
    spare_layout: L,
    /// How content that overflows this viewport is clipped when it paints.
    /// `Clip::None` clips nothing at all, so a child may paint outside the
    /// viewport's bounds (default hard-edge).
    clip_behavior: Clip,
    /// The size and cache extent the last pass laid out under, and the
    /// per-slot paint-clip corrections it committed — everything the
    /// semantics walk needs to answer what a child is clipped to, since it
    /// asks after layout has returned and no longer has a layout context.
    ///
    /// Size and cache extent come from this node's own constraints, which no
    /// descendant stand-in can move, so unlike the scroll dimensions they are
    /// written on every pass rather than only on an accepted one.
    committed_clips: CommittedClipGeometry,
    /// The scroll range the last attempt published, which the next one is laid out within.
    pub(super) range: ScrollRange,
    /// The rows laid out along the path of the run that scrolls it.
    pub(super) way: WayAhead,
}

impl<O: ViewportOffset + 'static, L: PassRecord> ViewportCore<O, L> {
    /// A viewport core with the default cache extent, paint order and clip,
    /// not yet attached.
    pub(super) fn new(
        axis_direction: AxisDirection,
        cross_axis_direction: AxisDirection,
        offset: O,
    ) -> Self {
        Self {
            axis_direction,
            cross_axis_direction,
            scroll: SubscribedOffset::new(offset),
            cache_extent: DEFAULT_CACHE_EXTENT,
            cache_extent_style: CacheExtentStyle::Pixel,
            paint_order: SliverPaintOrder::FirstIsTop,
            layout: L::default(),
            spare_layout: L::default(),
            clip_behavior: Clip::HardEdge,
            committed_clips: CommittedClipGeometry::default(),
            range: ScrollRange::UNKNOWN,
            way: WayAhead::new(),
        }
    }

    pub(super) fn set_clip_behavior(&mut self, clip_behavior: Clip) -> RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return RenderUpdateImpact::NONE;
        }
        let clips_semantics = (self.clip_behavior == Clip::None) != (clip_behavior == Clip::None);
        self.clip_behavior = clip_behavior;
        if clips_semantics {
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
        } else {
            RenderUpdateImpact::PAINT
        }
    }

    pub(super) const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    pub(super) fn set_paint_order(&mut self, paint_order: SliverPaintOrder) -> RenderUpdateImpact {
        if self.paint_order == paint_order {
            return RenderUpdateImpact::NONE;
        }
        self.paint_order = paint_order;
        RenderUpdateImpact::PAINT
    }

    pub(super) const fn set_cache_extent(
        &mut self,
        cache_extent: f64,
        style: CacheExtentStyle,
    ) -> RenderUpdateImpact {
        let same_style = matches!(
            (self.cache_extent_style, style),
            (CacheExtentStyle::Pixel, CacheExtentStyle::Pixel)
                | (CacheExtentStyle::Viewport, CacheExtentStyle::Viewport)
        );
        if self.cache_extent == cache_extent && same_style {
            return RenderUpdateImpact::NONE;
        }
        self.cache_extent = cache_extent;
        self.cache_extent_style = style;
        RenderUpdateImpact::LAYOUT
    }

    pub(super) fn set_axis_direction(
        &mut self,
        axis_direction: AxisDirection,
    ) -> RenderUpdateImpact {
        if self.axis_direction == axis_direction {
            return RenderUpdateImpact::NONE;
        }
        self.axis_direction = axis_direction;
        self.cross_axis_direction = default_cross_axis_direction(axis_direction);
        RenderUpdateImpact::LAYOUT
    }

    pub(super) fn set_cross_axis_direction(
        &mut self,
        cross_axis_direction: AxisDirection,
    ) -> RenderUpdateImpact {
        if self.cross_axis_direction == cross_axis_direction {
            return RenderUpdateImpact::NONE;
        }
        self.cross_axis_direction = cross_axis_direction;
        RenderUpdateImpact::LAYOUT
    }

    /// The cache extent in pixels for a main axis of `main_axis_extent`,
    /// resolved from [`CacheExtentStyle`] and never negative.
    pub(super) fn calculated_cache_extent(&self, main_axis_extent: f64) -> f64 {
        match self.cache_extent_style {
            CacheExtentStyle::Pixel => self.cache_extent.max(0.0),
            CacheExtentStyle::Viewport => (self.cache_extent * main_axis_extent).max(0.0),
        }
    }

    /// Hands the offset the track its content follows, now that the pass over `path` is accepted with
    /// rows `laid_out` past the edges.
    pub(super) fn follow_path(
        &mut self,
        path: Option<PathTrack>,
        laid_out: CacheExtents,
        ratio: DevicePixelRatio,
    ) {
        let pixels = self.scroll.offset.pixels();
        let track = self.way.commit(path, pixels, laid_out, self.range, ratio);
        self.scroll.offset.commit_track(track);
        self.scroll.offset.set_posed_by_offset(self.way.is_posed());
    }

    /// Has the content stand where a pass that was not accepted left it.
    pub(super) fn follow_no_path(&mut self) {
        self.way.stand();
        self.scroll.offset.commit_track(None);
    }

    /// Makes the spare record the one a new pass writes, keeping the last
    /// pass's record aside until the pass succeeds.
    pub(super) fn begin_pass(&mut self) {
        std::mem::swap(&mut self.layout, &mut self.spare_layout);
    }

    /// Restores the record of the last pass after a pass that failed.
    pub(super) fn discard_pass(&mut self) {
        std::mem::swap(&mut self.layout, &mut self.spare_layout);
    }

    /// Gives the offset itself `corrected`, the corrections of a pass whose proposal it does
    /// not accept: a pass that read a stand-in, or one that failed.
    ///
    /// A sliver that returns a correction has moved its own record to the corrected offset and
    /// does not return it again (ADR-0417 §2), so a correction is kept whatever becomes of the
    /// pass that asked for it. No listener hears it (`ViewportOffset::correct_by`).
    pub(super) fn keep_corrections(&mut self, corrected: f64) {
        if corrected != 0.0 {
            self.scroll.offset.correct_by(corrected);
        }
    }

    fn child_sliver_constraints(
        &self,
        main_axis_extent: f64,
        cross_axis_extent: f64,
        fields: ChildSliverLayoutFields,
    ) -> SliverConstraints {
        SliverConstraints::new(
            self.axis_direction,
            fields.growth_direction,
            fields.user_scroll_direction,
            fields.scroll_offset,
            fields.preceding_scroll_extent,
            fields.overlap,
            fields.remaining_paint_extent,
            cross_axis_extent,
            self.cross_axis_direction,
            main_axis_extent,
            fields.remaining_cache_extent,
            fields.cache_origin,
        )
    }

    /// Lays out the children `params` names in its order, staging each one's
    /// position and folding its geometry into the pass record. Returns the
    /// first scroll correction a child asks for, or `0.0` when the walk
    /// finished.
    #[must_use = "correction value must be checked; 0.0 means layout accepted"]
    pub(super) fn layout_child_sequence(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
        params: LayoutChildSequenceParams,
    ) -> RenderResult<f64> {
        let LayoutChildSequenceParams {
            starts_viewport,
            mut scroll_offset,
            overlap,
            mut layout_offset,
            remaining_paint_extent,
            main_axis_extent,
            cross_axis_extent,
            growth_direction,
            mut remaining_cache_extent,
            mut cache_origin,
            child_start,
            child_end,
            reversed,
        } = params;
        let initial_layout_offset = layout_offset;
        let adjusted_user_scroll_direction =
            flui_rendering::constraints::apply_growth_direction_to_scroll_direction(
                self.scroll.offset.user_scroll_direction(),
                growth_direction,
            );
        let mut max_paint_offset = layout_offset + overlap;
        let mut preceding_scroll_extent = 0.0;
        let mut preceding_obstruction = 0.0;

        for index in ChildIndexWalk::new(child_start, child_end, reversed) {
            let sliver_scroll_offset = if scroll_offset <= 0.0 {
                0.0
            } else {
                scroll_offset
            };
            let corrected_cache_origin = cache_origin.max(-sliver_scroll_offset);
            let cache_extent_correction = cache_origin - corrected_cache_origin;
            let child_remaining_paint_extent =
                (remaining_paint_extent - layout_offset + initial_layout_offset).max(0.0);
            let child_remaining_cache_extent =
                (remaining_cache_extent + cache_extent_correction).max(0.0);
            let constraints = self.child_sliver_constraints(
                main_axis_extent,
                cross_axis_extent,
                ChildSliverLayoutFields {
                    growth_direction,
                    user_scroll_direction: adjusted_user_scroll_direction,
                    scroll_offset: sliver_scroll_offset,
                    preceding_scroll_extent,
                    overlap: max_paint_offset - layout_offset,
                    remaining_paint_extent: child_remaining_paint_extent,
                    remaining_cache_extent: child_remaining_cache_extent,
                    cache_origin: corrected_cache_origin,
                },
            );
            // One past the cache is the same wherever it lies, so it is laid out once.
            let edge_distance = if child_remaining_cache_extent > 0.0 {
                initial_layout_offset - scroll_offset
            } else {
                f64::INFINITY
            };
            let mut constraints = constraints.with_edge(edge_distance, preceding_obstruction);
            constraints.starts_viewport = starts_viewport && preceding_scroll_extent == 0.0;

            let geometry = if let Some(geometry) = settled_geometry(ctx, index, constraints) {
                geometry
            } else {
                ctx.layout_sliver_child(index, constraints)?
            };

            if let Some(correction) = geometry.scroll_offset_correction {
                return Ok(correction);
            }

            let effective_layout_offset = layout_offset + geometry.paint_origin;
            let child_layout_offset = if geometry.visible || scroll_offset > 0.0 {
                effective_layout_offset
            } else {
                -scroll_offset + initial_layout_offset
            };
            // A child nothing overlaps is clipped to the whole viewport; one a pinned header overlaps has
            // its clip's leading edge pushed in to where that overlap starts.
            // Computed here, where the child's own constraints are still in
            // hand, and staged so only an accepted pass commits it.
            let child_overlap = max_paint_offset - layout_offset;
            let paint_clip_correction = if child_overlap == 0.0 || !main_axis_extent.is_finite() {
                0.0
            } else {
                (main_axis_extent - child_remaining_paint_extent) + child_overlap
            };
            self.layout.staged_positions_mut().push(StagedPosition {
                slot: index,
                layout_offset: child_layout_offset,
                growth_direction,
                paint_extent: geometry.paint_extent,
                paint_clip_correction,
            });

            max_paint_offset =
                max_paint_offset.max(effective_layout_offset + geometry.paint_extent);
            // A floating header over what is pinned takes that along as it leaves, at a pace of its own.
            let is_under_a_float = sliver_scroll_offset > 0.0
                && constraints.overlap > preceding_obstruction + 0.5
                && geometry.max_scroll_obstruction_extent > 0.0;
            let pushed = if is_under_a_float {
                MovesAlong::outside(0.0, f64::INFINITY)
            } else {
                MovesAlong::FREELY
            };
            scroll_offset -= geometry.scroll_extent;
            preceding_scroll_extent += geometry.scroll_extent;
            preceding_obstruction += geometry.pinned_extent;
            layout_offset += geometry.layout_extent;

            if geometry.cache_extent != 0.0 {
                remaining_cache_extent -= geometry.cache_extent - cache_extent_correction;
                cache_origin = (corrected_cache_origin + geometry.cache_extent).min(0.0);
            }

            self.layout.record_child(growth_direction, &geometry);
            self.way
                .meet(geometry.moves_along.and(pushed), growth_direction);
        }

        Ok(0.0)
    }

    /// Position every child the accepted pass staged, against the final size.
    pub(super) fn commit_positions(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
        size: Size,
        cache_extent: f64,
    ) {
        // The cache extent the semantics walk will ask about, recorded here
        // because it asks long after `perform_layout` has returned its
        // context. The SIZE is not recorded: the walk has the node's own size
        // and passes it in, so a committed copy would be a second answer to a
        // question that already has one, and a second thing to keep honest.
        // The extent derives from this viewport's own constraints, which no
        // descendant stand-in can move, so it is recorded on every pass —
        // unlike the scroll dimensions, which a degraded pass withholds.
        self.committed_clips.cache_extent = cache_extent;
        // Taken out and put back so the vector keeps its capacity across
        // frames: this runs on every scroll pixel.
        let mut staged = std::mem::take(self.layout.staged_positions_mut());
        // Slot-indexed: the walk may visit the reverse group first, so write
        // by absolute slot rather than in visit order.
        self.committed_clips
            .child_clips
            .resize(self.layout.child_count(), CommittedChildClip::default());
        self.committed_clips
            .child_clips
            .fill(CommittedChildClip::default());
        for position in &staged {
            if let Some(slot) = self.committed_clips.child_clips.get_mut(position.slot) {
                *slot = CommittedChildClip {
                    correction: position.paint_clip_correction,
                    growth_direction: position.growth_direction,
                };
            }
        }
        for position in staged.drain(..) {
            ctx.position_child(
                position.slot,
                self.compute_absolute_paint_offset(
                    position.layout_offset,
                    position.growth_direction,
                    position.paint_extent,
                    size,
                ),
            );
        }
        *self.layout.staged_positions_mut() = staged;
    }

    fn compute_absolute_paint_offset(
        &self,
        layout_offset: f64,
        growth_direction: GrowthDirection,
        paint_extent: f64,
        size: Size,
    ) -> Offset {
        match growth_direction.apply_to_axis_direction(self.axis_direction) {
            TopToBottom => Offset::new(0.0, layout_offset),
            BottomToTop => Offset::new(0.0, size.height - layout_offset - paint_extent),
            LeftToRight => Offset::new(layout_offset, 0.0),
            RightToLeft => Offset::new(size.width - layout_offset - paint_extent, 0.0),
        }
    }

    /// Reports the settings every viewport has, in the order both report them. The scroll
    /// offset is not one: the position owns it and moves it between layouts, so each
    /// viewport reports the offset its last layout used as a fact of that layout.
    pub(super) fn inspect(&self, out: &mut Fields<'_>) {
        out.field("axis_direction", &self.axis_direction);
        out.field("cross_axis_direction", &self.cross_axis_direction);
        out.field("cache_extent", &self.cache_extent)
            .unit(Unit::LogicalPx);
        out.field("cache_extent_style", &self.cache_extent_style);
        out.field("paint_order", &self.paint_order);
    }

    /// Whether what it shows is cut to its box: where its clip behaviour clips, and the last pass
    /// overflowed or a track may move what did not.
    fn clips(&self) -> bool {
        self.clip_behavior != Clip::None
            && (self.layout.has_visual_overflow() || self.way.track().is_some())
    }

    /// Paints the children in paint order, clipped to the viewport's bounds
    /// where it [clips](Self::clips).
    pub(super) fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let by = scrolled_by(self.axis_direction, self.layout.scroll_offset());
        let in_order = |ctx: &mut PaintContext<'_, Variable>| match self.paint_order {
            SliverPaintOrder::FirstIsTop => ctx.paint_children_reverse(),
            SliverPaintOrder::LastIsTop => ctx.paint_children(),
        };
        let paint_children = |ctx: &mut PaintContext<'_, Variable>| match scrolled_track(
            self.axis_direction,
            self.way.track(),
        ) {
            Some(track) => ctx.in_scrolled_space(by, track, in_order),
            None => ctx.in_moved_space(by, in_order),
        };

        if self.clips() {
            let clip_rect = Rect::from_origin_size(Point::ZERO, ctx.size());
            ctx.with_clip_rect(clip_rect, self.clip_behavior, paint_children);
        } else {
            paint_children(ctx);
        }
    }

    /// The viewport's own bounds, with the
    /// leading edge pushed in by whatever overlaps this child — the room a
    /// pinned header takes. Paint clips only content that overflows the
    /// viewport and never under `Clip::None`; otherwise this reports
    /// nothing, and content painted outside the viewport stays a fully present
    /// accessibility node.
    ///
    /// The direction the correction pushes from follows the child's growth
    /// direction: a reverse-group child is measured from the far edge.
    pub(super) fn describe_approximate_paint_clip(
        &self,
        child_slot: usize,
        size: Size,
    ) -> Option<Rect<f64>> {
        if !self.clips() {
            return None;
        }
        let clip = Rect::from_origin_size(Point::ZERO, size);
        let committed = self
            .committed_clips
            .child_clips
            .get(child_slot)
            .copied()
            .unwrap_or_default();
        if committed.correction == 0.0 {
            return Some(clip);
        }
        let effective = match committed.growth_direction {
            GrowthDirection::Forward => self.axis_direction,
            GrowthDirection::Reverse => self.axis_direction.opposite(),
        };
        Some(shrink_leading_edge(clip, effective, committed.correction))
    }

    /// The viewport's bounds grown by the cache extent along the scroll axis.
    ///
    /// Ordinary publication follows this cache. Materialized descendants with
    /// a reveal ancestor remain addressable beyond it; viewport paint clipping
    /// alone does not hide them from native ScrollIntoView requests. The same
    /// clip applies to every child.
    pub(super) fn semantics_clip(&self, size: Size) -> SemanticsClip {
        let bounds = Rect::from_origin_size(Point::ZERO, size);
        let along = self.axis_direction.axis();
        let cache = self.committed_clips.cache_extent;
        let bounds = if cache <= 0.0 {
            bounds
        } else {
            grow_along_axis(bounds, along, cache)
        };
        SemanticsClip::ScrollCache { bounds, along }
    }

    /// Whether the content is shown elsewhere than it was laid out, for want of a frame.
    pub(super) fn keeps_hits_at(&self, at: TrackTime) -> bool {
        self.way.track().is_some_and(|track| track.strays_at(at))
    }

    /// Hit tests the children in the reverse of paint order, the topmost
    /// first, inside the viewport's own size.
    pub(super) fn hit_test(
        &self,
        ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>,
    ) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }

        let child_count = self.layout.child_count();
        match self.paint_order {
            SliverPaintOrder::FirstIsTop => {
                for index in 0..child_count {
                    if ctx.hit_test_child_at_layout_offset(index) {
                        return true;
                    }
                }
            }
            SliverPaintOrder::LastIsTop => {
                for index in (0..child_count).rev() {
                    if ctx.hit_test_child_at_layout_offset(index) {
                        return true;
                    }
                }
            }
        }

        false
    }
}

/// The geometry of sliver child `index`'s last layout, when that layout stands: the child owes none,
/// it had these constraints, and it asked for no scroll offset correction. A sliver is no relayout
/// boundary, so a change of one marks the viewport, and this keeps the others out of its pass.
fn settled_geometry(
    ctx: &BoxLayoutContext<'_, Variable, BoxParentData>,
    index: usize,
    constraints: SliverConstraints,
) -> Option<SliverGeometry> {
    let (settled, geometry) = ctx.settled_sliver_child(index)?;
    (settled == constraints && geometry.scroll_offset_correction.is_none()).then_some(geometry)
}
