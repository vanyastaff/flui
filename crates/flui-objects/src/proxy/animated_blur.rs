//! [`RenderAnimatedBlur`]: blurs its child as strongly as an animation says.

use flui_animation::ProxyAnimation;
use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{BlurTrack, MotionTrack, TrackTime};
use flui_painting::paint::{FilterLength, ImageFilter};
use flui_rendering::{
    RenderUpdateImpact,
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::{PaintEffects, PaintFilter, RenderBox},
};

use crate::animation_sample::AnimationSample;

/// A render object that blurs the picture its child paints, the standard deviation of the blur
/// the value of an animation, in this node's units along both axes.
///
/// A new value reaches the frame as a layer update and the child is not painted again, except
/// where the blur takes another step of its reach
/// ([`ReachStep`](flui_painting::paint::ReachStep)). The whole motion can be stated at once with
/// [`set_track`](Self::set_track) (ADR-0439 §2): the raster side then draws it with no frame from
/// this tree, and the paint of the child holds for the strongest blur of the motion. Once the
/// raster side reports the track settled the node states the animation's value alone again.
///
/// A deviation that is not finite is not taken, and a negative one blurs nothing. Layout and hit
/// testing are the child's. The blur of a filter that does not move is
/// [`RenderImageFiltered`](super::RenderImageFiltered)'s.
#[derive(Debug)]
pub struct RenderAnimatedBlur {
    sigma: AnimationSample<f64>,
    /// The motion as [`set_track`](Self::set_track) stated it, kept after it settles, so the same
    /// track stated again changes nothing.
    track: Option<BlurTrack>,
    /// Whether the layer carries `track`: until the raster side reported it settled.
    drawn: bool,
}

impl RenderAnimatedBlur {
    /// Blurs by the value of `sigma`; one that is not finite at the start is zero.
    #[must_use]
    pub fn new(sigma: ProxyAnimation<f64>) -> Self {
        Self {
            sigma: AnimationSample::new(sigma, 0.0, |sigma| sigma.is_finite()),
            track: None,
            drawn: false,
        }
    }

    /// The standard deviation the animation states, where a drawn track rests.
    #[must_use]
    pub fn sigma(&self) -> f64 {
        self.sigma.get()
    }

    /// States the whole motion of the standard deviation, or takes it back with `None`
    /// (ADR-0439 §2). It takes the place of the animation's value until it settles: a widget that
    /// lowers a run to a track holds its animation at the run's target. The same track stated
    /// again changes nothing, also after it settled.
    pub fn set_track(&mut self, track: Option<MotionTrack>) -> RenderUpdateImpact {
        if self.track.as_ref().map(BlurTrack::sigma) == track.as_ref() {
            return RenderUpdateImpact::NONE;
        }
        let shown = self.drawn;
        self.drawn = track.is_some();
        self.track = track.map(BlurTrack::new);
        if shown || self.drawn {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::NONE
        }
    }

    /// The track the node's layer carries: `None` without one, and once the raster side drew it
    /// settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&BlurTrack> {
        self.track.as_ref().filter(|_| self.drawn)
    }

    /// The blur the animation states.
    fn blur(&self) -> ImageFilter {
        // The sample is finite, and one below zero is no length: it blurs nothing.
        ImageFilter::blur(FilterLength::try_new(self.sigma.get()).unwrap_or(FilterLength::ZERO))
    }
}

impl Inspect for RenderAnimatedBlur {
    fn kind(&self) -> &'static str {
        "RenderAnimatedBlur"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("sigma", &self.sigma())
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
    }
}

impl RenderBox for RenderAnimatedBlur {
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
        ctx.is_within_own_size() && ctx.hit_test_child_at_offset(0, Offset::ZERO)
    }

    fn paint_effects(&self, _size: Size) -> PaintEffects {
        PaintEffects::NONE.with_filter(match self.drawn_track() {
            Some(track) => PaintFilter::tracked_blur(track.clone()),
            None => PaintFilter::image(self.blur()),
        })
    }

    fn track_settled(&mut self, at: TrackTime) -> RenderUpdateImpact {
        // The animation holds the value the track rests at; one that rests elsewhere stays
        // drawn, or dropping it would change the picture.
        let rests = self.drawn_track().is_some_and(|track| {
            track.sigma().is_settled(at) && track.filter_at(TrackTime::REST) == self.blur()
        });
        if !rests {
            return RenderUpdateImpact::NONE;
        }
        self.drawn = false;
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.sigma
            .attach(&handle, RenderUpdateImpact::COMPOSITED_LAYER_UPDATE);
    }

    fn detach(&mut self) {
        self.sigma.detach();
    }
}
