//! [`RenderAnimatedBackdropBlur`]: blurs what is behind its child as strongly as an animation says.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{BackdropGroupKey, BlurTrack, MotionTrack};
use flui_painting::paint::{BlendMode, TileMode};
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through, Tracked};

use super::blur_motion::{self, Sigma};

/// How the blur reads past the edges of the surface behind the glass.
const EDGES: TileMode = TileMode::Mirror;

/// A render object that blurs what is already painted behind its child, inside its own box: glass
/// that frosts and clears. The standard deviation is the value of an animation, in this node's
/// units along both axes.
///
/// Each new value paints the enclosing boundary again. The whole motion can be stated at once with
/// [`with_track`](Self::with_track) (ADR-0439 §2): the raster side then draws it with no frame from
/// this tree, and the boundary is painted as the motion starts and as it settles.
///
/// Past the edges of the surface behind it the blur reads that surface mirrored, so glass at the edge
/// of a window is as opaque as elsewhere. A deviation that is not finite is not taken. At zero or
/// under it the child is painted alone and no backdrop is read, but for a pane of a group: the first
/// of a group reads the backdrop for all, and its leaving would change what the others show. Layout
/// and hit testing are the child's. With no child it paints nothing. Another filter, or one that
/// does not move, is [`RenderBackdropFilter`](super::RenderBackdropFilter)'s.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedBackdropBlur {
    #[affects(paint)]
    sigma: Tracked<f64, BlurTrack>,
    #[affects(paint)]
    group: Option<BackdropGroupKey>,
}

impl RenderAnimatedBackdropBlur {
    /// Blurs by the value of `sigma`; zero until the node is mounted, and while no finite one
    /// was read.
    #[must_use]
    pub fn new(sigma: Rc<dyn Animation<f64>>) -> Self {
        Self {
            sigma: Sigma::new(sigma),
            group: None,
        }
    }

    /// The backdrop the glass reads: the one shared by `group`, or its own with `None`, the
    /// default.
    #[must_use]
    pub fn with_group(mut self, group: impl Into<Option<BackdropGroupKey>>) -> Self {
        self.group = group.into();
        self
    }

    /// The whole motion of the standard deviation, as
    /// [`RenderAnimatedBlur::with_track`](super::RenderAnimatedBlur::with_track).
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

impl Inspect for RenderAnimatedBackdropBlur {
    fn kind(&self) -> &'static str {
        "RenderAnimatedBackdropBlur"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("sigma", &self.sigma())
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
    }
}

impl Render for RenderAnimatedBackdropBlur {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
        let node = shown.node;
        if ctx.child_count() == 0 || (blur_motion::is_clear(&node.sigma) && node.group.is_none()) {
            ctx.paint_child();
            return;
        }
        ctx.with_backdrop_filter(
            blur_motion::filter(&node.sigma, EDGES),
            BlendMode::SrcOver,
            node.group.clone(),
            None,
            PaintContext::paint_children_in_order,
        );
    });
}
