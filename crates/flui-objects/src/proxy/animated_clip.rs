//! [`RenderAnimatedClip`]: cuts its child to its box, the corners as round as an animation says.

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

use flui_animation::Animation;
use flui_foundation::geometry::{Point, RRect, RSuperellipse, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{CornerTrack, LayerClip, MotionTrack, RoundedShape};
use flui_painting::paint::Clip;
use flui_rendering::{
    layout::{Hooks, Render, RenderConfig, Through, Tracked},
    traits::PaintClip,
};

use super::clip::behavior_change;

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

/// A render object that cuts its child to its own box with four corners alike, their radius the
/// value of an animation, in this node's units.
///
/// A new value reaches the frame as a layer update and the child is not painted again. The whole
/// motion can be stated at once with [`with_track`](Self::with_track) (ADR-0439 §2): the raster
/// side then draws it with no frame from this tree, and a refresh damages the four corners alone
/// while their radius spans two device pixels or more. Once the raster side reports the track
/// settled the node states the animation's value alone again.
///
/// A radius that is not finite is not taken, a negative one leaves the corners square, and one
/// past half of the shorter side is drawn as that half. The layout is the child's. What the corners
/// cut off is not hit; while a track runs, hits meet the shape it comes to rest at. A clip whose
/// shape does not move, or with corners that differ, is [`RenderClip`](super::RenderClip)'s.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedClip<S: AnimatedClipShape> {
    #[affects(layer)]
    radius: Tracked<f64, Arc<MotionTrack>>,
    #[affects(by = behavior_change)]
    behavior: Clip,
    #[affects(none)]
    shape: PhantomData<S>,
}

impl<S: AnimatedClipShape> RenderAnimatedClip<S> {
    /// Rounds the corners by the value of `radius`; zero until the node is mounted, and while no finite one
    /// was read.
    /// [`Clip::None`] cuts nothing.
    #[must_use]
    pub fn new(radius: Rc<dyn Animation<f64>>, behavior: Clip) -> Self {
        Self {
            radius: Tracked::new(radius),
            behavior,
            shape: PhantomData,
        }
    }

    /// The whole motion of the radius, drawn in place of the animation's value until it settles, as
    /// [`RenderAnimatedBlur::with_track`](super::RenderAnimatedBlur::with_track). A motion that
    /// never rises above zero is not drawn: the animation's value shows the same.
    #[must_use]
    pub fn with_track(mut self, track: Option<MotionTrack>) -> Self {
        let track = track.filter(|track| track.extent().1 > 0.0);
        self.radius = self.radius.with_track(track.map(Arc::new));
        self
    }

    /// The radius the animation states, where a drawn track rests.
    #[must_use]
    pub const fn radius(&self) -> f64 {
        *self.radius.value()
    }

    /// The track the node's layer carries: `None` without one, under [`Clip::None`], where it would
    /// move nothing, and once the raster side drew it settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&MotionTrack> {
        (self.radius.track().map(Arc::as_ref)).filter(|_| self.behavior.is_clipping())
    }

    fn clip(&self, size: Size) -> LayerClip<S> {
        let rect = Rect::from_origin_size(Point::ZERO, size);
        match self.drawn_track() {
            Some(&track) => CornerTrack::new(rect, track).into(),
            None => LayerClip::still(S::rounded(rect, self.radius().max(0.0))),
        }
    }
}

impl<S: AnimatedClipShape> Inspect for RenderAnimatedClip<S> {
    fn kind(&self) -> &'static str {
        S::KIND
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("radius", &self.radius())
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("clip_behavior", &self.behavior);
    }
}

impl<S: AnimatedClipShape> Render for RenderAnimatedClip<S> {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| S::paint_clip(shown.node.clip(shown.size), shown.node.behavior));
}
