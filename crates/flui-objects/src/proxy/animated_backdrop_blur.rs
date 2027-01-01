//! [`RenderAnimatedBackdropBlur`]: blurs what is behind its child as strongly as an animation says.

use std::rc::Rc;

use flui_animation::{Animation, ConstantAnimation};
use flui_foundation::inspect::{DebugField, Fields, Inspect, Unit, Value};
use flui_layer::{BackdropGroupKey, BlurTrack, LensMix, LensTrack, MotionTrack};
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
/// under it the child is painted alone and no backdrop is read, but for one with a
/// [lens](Self::with_lens) and for a pane of a group: the first
/// of a group reads the backdrop for all, and its leaving would change what the others show. Layout
/// and hit testing are the child's. With no child it paints nothing. Another filter, or one that
/// does not move, is [`RenderBackdropFilter`](super::RenderBackdropFilter)'s.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedBackdropBlur {
    #[affects(paint)]
    sigma: Tracked<f64, BlurTrack>,
    #[affects(paint)]
    group: Option<BackdropGroupKey>,
    #[affects(paint)]
    lens: Tracked<Option<LensMix>, LensTrack>,
}

impl RenderAnimatedBackdropBlur {
    /// Blurs by the value of `sigma`; zero until the node is mounted, and while no finite one
    /// was read.
    #[must_use]
    pub fn new(sigma: Rc<dyn Animation<f64>>) -> Self {
        Self {
            sigma: Sigma::new(sigma),
            group: None,
            lens: Tracked::new(Rc::new(ConstantAnimation::new(None))),
        }
    }

    /// The backdrop the glass reads: the one shared by `group`, or its own with `None`, the
    /// default.
    #[must_use]
    pub fn with_group(mut self, group: impl Into<Option<BackdropGroupKey>>) -> Self {
        self.group = group.into();
        self
    }

    /// Shows the blurred backdrop through the pane of glass `lens` holds, flat while it holds `None`, the
    /// default, and through `shown` until the node is mounted. Behind glass the backdrop is read at a
    /// blur of zero too.
    #[must_use]
    pub fn with_lens(
        mut self,
        lens: Rc<dyn Animation<Option<LensMix>>>,
        shown: Option<LensMix>,
    ) -> Self {
        self.lens = Tracked::showing(lens, shown);
        self
    }

    /// The whole motion of the lens, drawn in place of the value given to [`Self::with_lens`], which is
    /// held where `track` rests; state it after that.
    #[must_use]
    pub fn with_lens_track(mut self, track: Option<LensTrack>) -> Self {
        self.lens = self.lens.with_track(track);
        self
    }

    /// The lens the animation states, where a drawn track rests.
    #[must_use]
    pub fn lens(&self) -> Option<&LensMix> {
        self.lens.value().as_ref()
    }

    /// The motion of the lens the node's layer carries, as [`Self::drawn_track`] is that of the blur.
    #[must_use]
    pub fn drawn_lens_track(&self) -> Option<&LensTrack> {
        self.lens.track()
    }

    /// What the node's layer sees the backdrop through.
    fn glass(&self) -> Option<LensTrack> {
        (self.lens.track().cloned()).or_else(|| self.lens().map(|lens| LensTrack::still(*lens)))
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
        if let Some(lens) = self.lens() {
            #[expect(deprecated, reason = "a lens is a composite with no typed value")]
            out.value("lens", Value::Debug(DebugField::new(lens)));
        }
    }
}

impl Render for RenderAnimatedBackdropBlur {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
        let node = shown.node;
        let glass = node.glass();
        let shows_all = glass.is_none() && node.group.is_none();
        if ctx.child_count() == 0 || (blur_motion::is_clear(&node.sigma) && shows_all) {
            ctx.paint_child();
            return;
        }
        ctx.with_backdrop_filter(
            blur_motion::filter(&node.sigma, EDGES),
            BlendMode::SrcOver,
            node.group.clone(),
            glass,
            PaintContext::paint_children_in_order,
        );
    });
}
