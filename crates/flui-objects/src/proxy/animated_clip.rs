//! [`RenderAnimatedClip`]: cuts its child to a shape in its box, as an animation says.

use std::marker::PhantomData;
use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::geometry::{EdgeInsets, Point, RRect, RSuperellipse, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{ClipMotion, ClipTrack, LayerClip, RoundedShape, TrackTime, inset_shape};
use flui_painting::paint::Clip;
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hooks, Reading, Render, RenderConfig, Through, Tracked},
    traits::PaintClip,
};

use super::clip::behavior_change;
use super::inset_clip::InsetClip;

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
/// motion can be stated at once with [`with_track`](Self::with_track) (ADR-0439 §2): the raster side
/// then draws it with no frame from this tree, and a refresh damages a strip along each side that
/// moved and the corners that did, not what the clip holds, while each corner is square or its
/// radius spans two device pixels or more, a pixel of each side is left between the radii, and the
/// map above scales both axes alike. Once the raster side reports the track settled the node
/// states the animation's value alone again.
///
/// A value that is not finite is not taken. Radii that do not fit the sides between them shrink by
/// one factor. The layout is the child's. What is cut off is not hit; while a track runs, hits and
/// semantics meet the shape it comes to rest at. A clip whose shape does not move is
/// [`RenderClip`](super::RenderClip)'s.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedClip<S: AnimatedClipShape> {
    #[affects(by = shown_change)]
    shown: Tracked<InsetClip, ClipMotion>,
    #[affects(by = behavior_change)]
    behavior: Clip,
    #[affects(none)]
    shape: PhantomData<S>,
}

/// The layer, and the semantics where a side comes to rest elsewhere, by the track or by the value: what
/// it cuts off is hidden from assistive technology too.
fn shown_change(
    shown: Reading<'_, InsetClip, ClipMotion>,
    next: Reading<'_, InsetClip, ClipMotion>,
) -> RenderUpdateImpact {
    let resting = |of: Reading<'_, InsetClip, ClipMotion>| {
        (of.track).map_or(of.value.insets, |track| track.at(TrackTime::REST).0)
    };
    if resting(shown) == resting(next) {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    } else {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    }
}

impl<S: AnimatedClipShape> RenderAnimatedClip<S> {
    /// Cuts to the value of `shown`; one that is not finite at the start is the whole box.
    /// [`Clip::None`] cuts nothing.
    #[must_use]
    pub fn new(shown: Rc<dyn Animation<InsetClip>>, behavior: Clip) -> Self {
        Self {
            shown: Tracked::new(shown),
            behavior,
            shape: PhantomData,
        }
    }

    /// The whole motion of the clip, drawn in place of the animation's value until it settles, as
    /// [`RenderAnimatedBlur::with_track`](super::RenderAnimatedBlur::with_track).
    #[must_use]
    pub fn with_track(mut self, track: Option<ClipMotion>) -> Self {
        self.shown = self.shown.with_track(track);
        self
    }

    /// What the animation states, where a drawn track rests.
    #[must_use]
    pub const fn shown(&self) -> &InsetClip {
        self.shown.value()
    }

    /// The track the node's layer carries: `None` without one, under [`Clip::None`], where it would
    /// move nothing, and once the raster side drew it settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&ClipMotion> {
        (self.shown.track()).filter(|_| self.behavior.is_clipping())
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
        let &InsetClip { insets, radii } = self.shown();
        S::like(inset_shape(rect, insets, radii))
    }
}

impl<S: AnimatedClipShape> Inspect for RenderAnimatedClip<S> {
    fn kind(&self) -> &'static str {
        S::KIND
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        let &InsetClip { insets, radii } = self.shown();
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

impl<S: AnimatedClipShape> Render for RenderAnimatedClip<S> {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.clip(|shown| {
        Some(S::paint_clip(
            shown.node.clip(shown.size),
            shown.node.behavior,
        ))
    });
}
