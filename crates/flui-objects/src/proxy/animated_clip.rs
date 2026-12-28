//! [`RenderAnimatedClip`]: cuts its child to a shape in its box, as an animation says.

use std::marker::PhantomData;

use flui_animation::ProxyAnimation;
use flui_foundation::Single;
use flui_foundation::geometry::{EdgeInsets, Offset, Point, RRect, RSuperellipse, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{ClipMotion, ClipTrack, LayerClip, RoundedShape, TrackTime, inset_shape};
use flui_painting::paint::Clip;
use flui_rendering::{
    RenderUpdateImpact,
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::{PaintClip, PaintEffects, RenderBox},
};

use super::inset_clip::InsetClip;
use super::sampled_motion::SampledMotion;

/// The shape a [`RenderAnimatedClip`] cuts to: [`RRect`], corners that are arcs, or
/// [`RSuperellipse`], corners that blend into the edges.
pub trait AnimatedClipShape: RoundedShape {
    /// The name of the render object in diagnostics.
    const KIND: &'static str;

    /// The clip of the node to `shape`.
    fn paint_clip(shape: LayerClip<Self>, behavior: Clip) -> PaintClip;
}

impl AnimatedClipShape for RRect {
    const KIND: &'static str = "RenderAnimatedClipRRect";

    fn paint_clip(rrect: LayerClip<Self>, behavior: Clip) -> PaintClip {
        PaintClip::RRect { rrect, behavior }
    }
}

impl AnimatedClipShape for RSuperellipse {
    const KIND: &'static str = "RenderAnimatedClipRSuperellipse";

    fn paint_clip(rsuperellipse: LayerClip<Self>, behavior: Clip) -> PaintClip {
        PaintClip::RSuperellipse {
            rsuperellipse,
            behavior,
        }
    }
}

/// A [`RenderAnimatedClip`] whose corners are arcs.
pub type RenderAnimatedClipRRect = RenderAnimatedClip<RRect>;

/// A [`RenderAnimatedClip`] whose corners blend continuously into the edges.
pub type RenderAnimatedClipRSuperellipse = RenderAnimatedClip<RSuperellipse>;

/// A render object that cuts its child to an [`InsetClip`] of its own box, the value of an animation
/// in this node's units.
///
/// A new value reaches the frame as a layer update and the child is not painted again. The whole
/// motion can be stated at once with [`set_track`](Self::set_track) (ADR-0439 §2): the raster side
/// then draws it with no frame from this tree, and a refresh damages a strip along each side that
/// moved and the corners that did, not what the clip holds, while each corner is square or its
/// radius spans two device pixels or more. Once the raster side reports the track settled the node
/// states the animation's value alone again.
///
/// A value that is not finite is not taken. Radii that do not fit the sides between them shrink by
/// one factor. The layout is the child's. What is cut off is not hit; while a track runs, hits and
/// semantics meet the shape it comes to rest at. A clip whose shape does not move is
/// [`RenderClip`](super::RenderClip)'s.
#[derive(Debug)]
pub struct RenderAnimatedClip<S> {
    shown: SampledMotion<ClipMotion>,
    behavior: Clip,
    shape: PhantomData<S>,
}

impl<S: AnimatedClipShape> RenderAnimatedClip<S> {
    /// Cuts to the value of `shown`; one that is not finite at the start is the whole box.
    #[must_use]
    pub fn new(shown: ProxyAnimation<InsetClip>, behavior: Clip) -> Self {
        Self {
            shown: SampledMotion::new(shown),
            behavior,
            shape: PhantomData,
        }
    }

    /// What the animation states, where a drawn track rests.
    #[must_use]
    pub fn shown(&self) -> InsetClip {
        self.shown.value()
    }

    /// How the edge of the shape is drawn; [`Clip::None`] cuts nothing.
    pub fn set_clip_behavior(&mut self, behavior: Clip) -> RenderUpdateImpact {
        if self.behavior == behavior {
            return RenderUpdateImpact::NONE;
        }
        let cuts = self.behavior.is_clipping();
        self.behavior = behavior;
        if cuts == behavior.is_clipping() {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            // What the box cuts off is hidden from assistive technology too.
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
        }
    }

    /// States the whole motion of the clip, or takes it back with `None`, as
    /// [`RenderAnimatedBlur::set_track`](super::RenderAnimatedBlur::set_track).
    pub fn set_track(&mut self, track: Option<ClipMotion>) -> RenderUpdateImpact {
        if self.shown.set_track(track) {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::NONE
        }
    }

    /// The track the node's layer carries: `None` without one, under [`Clip::None`], where it would
    /// move nothing, and once the raster side drew it settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&ClipMotion> {
        (self.shown.drawn_track()).filter(|_| self.behavior.is_clipping())
    }

    fn clip(&self, size: Size) -> LayerClip<S> {
        match self.drawn_track() {
            Some(motion) => {
                let rect = Rect::from_origin_size(Point::ZERO, size);
                ClipTrack::new(rect, motion.clone()).into()
            }
            None => LayerClip::still(self.shape(size)),
        }
    }

    /// The shape the animation states in a box of `size`.
    fn shape(&self, size: Size) -> S {
        let rect = Rect::from_origin_size(Point::ZERO, size);
        let InsetClip { insets, radii } = self.shown();
        S::like(inset_shape(rect, insets, radii))
    }
}

impl<S: AnimatedClipShape> Inspect for RenderAnimatedClip<S> {
    fn kind(&self) -> &'static str {
        S::KIND
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        let InsetClip { insets, radii } = self.shown();
        out.field("insets", &insets)
            .unit(Unit::LogicalPx)
            .default(&EdgeInsets::ZERO);
        let corners = [
            ("top_left", radii.top_left),
            ("top_right", radii.top_right),
            ("bottom_right", radii.bottom_right),
            ("bottom_left", radii.bottom_left),
        ];
        for (corner, radius) in corners {
            out.field(corner, &radius)
                .unit(Unit::LogicalPx)
                .default(&0.0_f64);
        }
        out.field("clip_behavior", &self.behavior);
    }
}

impl<S: AnimatedClipShape> RenderBox for RenderAnimatedClip<S> {
    type Arity = Single;
    type ParentData = BoxParentData;

    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        if ctx.child_count() > 0 {
            ctx.layout_child(0, constraints)
        } else {
            Ok(constraints.smallest())
        }
    }

    flui_rendering::forward_single_child_box_queries!();

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        let at = Point::ZERO + *ctx.position();
        ctx.is_within_own_size()
            && (!self.behavior.is_clipping() || self.shape(ctx.own_size()).holds(at))
            && ctx.hit_test_child_at_offset(0, Offset::ZERO)
    }

    fn paint_effects(&self, size: Size) -> PaintEffects {
        PaintEffects::NONE.with_clip(S::paint_clip(self.clip(size), self.behavior))
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        (self.behavior.is_clipping()).then(|| self.shape(size).outer())
    }

    fn track_settled(&mut self, at: TrackTime) -> RenderUpdateImpact {
        if self.shown.settle(at) {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::NONE
        }
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        // A side that moves hides another part of the child from assistive technology.
        self.shown.attach(
            &handle,
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS,
        );
    }

    fn detach(&mut self) {
        self.shown.detach();
    }
}
