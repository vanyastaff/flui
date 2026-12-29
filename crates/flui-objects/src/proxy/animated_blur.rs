//! [`RenderAnimatedBlur`]: blurs its child as strongly as an animation says.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{BlurTrack, MotionTrack};
use flui_painting::paint::TileMode;
use flui_rendering::{
    layout::{Hooks, Render, RenderConfig, Through, Tracked},
    traits::{PaintEffects, PaintFilter},
};

use super::blur_motion::{self, Sigma};

/// How the blur reads past the edges of the child's picture.
const EDGES: TileMode = TileMode::Decal;

/// A render object that blurs the picture its child paints, the standard deviation of the blur
/// the value of an animation, in this node's units along both axes.
///
/// A new value reaches the frame as a layer update and the child is not painted again, except
/// where the blur takes another step of its reach
/// ([`ReachStep`](flui_painting::paint::ReachStep)). The whole motion can be stated at once with
/// [`with_track`](Self::with_track) (ADR-0439 §2): the raster side then draws it with no frame from
/// this tree, and the paint of the child holds for the strongest blur of the motion. Once the
/// track has settled the node states the animation's value alone again.
///
/// A deviation that is not finite is not taken, and a negative one blurs nothing. Layout and hit
/// testing are the child's. The blur of a filter that does not move is
/// [`RenderImageFiltered`](super::RenderImageFiltered)'s.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedBlur {
    #[affects(layer)]
    sigma: Tracked<f64, BlurTrack>,
}

impl RenderAnimatedBlur {
    /// Blurs by the value of `sigma`; zero until the node is mounted, and while no finite one
    /// was read.
    #[must_use]
    pub fn new(sigma: Rc<dyn Animation<f64>>) -> Self {
        Self {
            sigma: Sigma::new(sigma),
        }
    }

    /// The whole motion of the standard deviation, drawn in place of the animation's value until
    /// it settles: a widget that lowers a run to a track holds its animation at the run's target.
    #[must_use]
    pub fn with_track(mut self, track: Option<MotionTrack>) -> Self {
        self.sigma = self.sigma.with_track(blur_motion::track(track, EDGES));
        self
    }

    /// The standard deviation the animation states, where a drawn track rests.
    #[must_use]
    pub const fn sigma(&self) -> f64 {
        *self.sigma.value()
    }

    /// The track the node's layer carries: `None` without one, and once the raster side drew it
    /// settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&BlurTrack> {
        self.sigma.track()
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

impl Render for RenderAnimatedBlur {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|shown| {
        let filter = blur_motion::filter(&shown.node.sigma, EDGES);
        PaintEffects::NONE.with_filter(PaintFilter::image(filter))
    });
}
