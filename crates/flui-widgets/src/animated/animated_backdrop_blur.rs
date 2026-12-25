//! [`AnimatedBackdropBlur`]: blurs what is behind its child, and moves to a new blur.

use std::rc::Rc;

use flui_animation::{MotionSpec, ProxyAnimation};
use flui_foundation::CreationSite;
use flui_layer::{BackdropGroupKey, MotionTrack};
use flui_objects::{RenderAnimatedBackdropBlur, ValueTrack};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, RenderObjectContext, RenderView, ViewState, impl_render_view};

use crate::BackdropGroup;
use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::tracked_motion::TrackedMotion;

/// Blurs what is already painted behind its child, inside the child's box, and moves to a new blur
/// through a transition: a bar that frosts as content scrolls under it, a scrim behind a dialog.
///
/// The blur is a Gaussian, as strong along both axes, its standard deviation in this widget's
/// units; at the edge of the window it reads what is behind mirrored, so a bar there frosts whole. At
/// zero nothing behind the child is read, unless it is grouped. A new deviation starts from the one shown now,
/// at its speed. An ambient `VsyncScope` drives the motion; an unbound presentation settles at its
/// target synchronously. With [`grouped`](Self::grouped), it samples the backdrop shared by its
/// nearest [`BackdropGroup`] instead of the live one.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the
/// motion is stated once as a motion track that the raster side draws with no frame from this
/// tree, as [`AnimatedSlide`](crate::AnimatedSlide) says.
///
/// Layout and hit testing are the child's. A filter of another kind, or one that does not move, is
/// [`BackdropFilter`](crate::BackdropFilter)'s; for a blur of the child itself, use
/// [`AnimatedBlur`](crate::AnimatedBlur).
///
/// ```
/// use flui_widgets::{AnimatedBackdropBlur, Text};
///
/// let scrolled = true;
/// let bar = AnimatedBackdropBlur::new(if scrolled { 12.0 } else { 0.0 }).child(Text::new("Inbox"));
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedBackdropBlur {
    sigma: f64,
    motion: MotionSpec,
    grouped: bool,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedBackdropBlur {
    /// Move toward a blur of standard deviation `sigma` with a 200 ms ease-in-out transition. A
    /// negative one blurs nothing, and one that is not finite is not taken.
    #[track_caller]
    pub fn new(sigma: f64) -> Self {
        Self {
            sigma,
            motion: MotionSpec::default(),
            grouped: false,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Samples the backdrop shared by the nearest [`BackdropGroup`]; without one, it reads the live
    /// backdrop as usual.
    #[must_use]
    pub fn grouped(mut self) -> Self {
        self.grouped = true;
        self
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl MotionBuilder for AnimatedBackdropBlur {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedBackdropBlur {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedBackdropBlur")
            .field("sigma", &self.sigma)
            .field("motion", &self.motion)
            .field("grouped", &self.grouped)
            .finish_non_exhaustive()
    }
}

/// Owns the run and the stable stream observed by the render object.
#[derive(Debug)]
pub struct AnimatedBackdropBlurState {
    motion: TrackedMotion<f64>,
    proxy: ProxyAnimation<f64>,
    child: Child,
}

impl StatefulView for AnimatedBackdropBlur {
    type State = AnimatedBackdropBlurState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let motion = TrackedMotion::new("AnimatedBackdropBlur", self.sigma, 0.0, &self.motion, ctx);
        let proxy = ProxyAnimation::new(Rc::new(motion.stream()));
        AnimatedBackdropBlurState {
            motion,
            proxy,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedBackdropBlur> for AnimatedBackdropBlurState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, view: &AnimatedBackdropBlur, ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedBackdropBlurRenderView {
            proxy: self.proxy.clone(),
            track: self.motion.track(),
            group: view.grouped.then(|| BackdropGroup::maybe_of(ctx)).flatten(),
            child: self.child.clone(),
        }
    }

    fn did_update_view(
        &mut self,
        _old_view: &AnimatedBackdropBlur,
        new_view: &AnimatedBackdropBlur,
    ) {
        self.child = new_view.child.clone();
        self.motion.retarget(new_view.sigma, &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}

/// The persistent render object over the state's value stream.
#[derive(Clone)]
struct AnimatedBackdropBlurRenderView {
    proxy: ProxyAnimation<f64>,
    track: Option<ValueTrack>,
    group: Option<BackdropGroupKey>,
    child: Child,
}

impl std::fmt::Debug for AnimatedBackdropBlurRenderView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedBackdropBlurRenderView")
            .finish_non_exhaustive()
    }
}

impl AnimatedBackdropBlurRenderView {
    fn sigma(&self) -> Option<MotionTrack> {
        match self.track? {
            ValueTrack::Scalar(track) => Some(track),
            ValueTrack::Pair(..) => None,
        }
    }
}

impl RenderView for AnimatedBackdropBlurRenderView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderAnimatedBackdropBlur;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        let mut blur = RenderAnimatedBackdropBlur::new(self.proxy.clone());
        let _ = blur.set_track(self.sigma());
        let _ = blur.set_group(self.group.clone());
        blur
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_track(self.sigma()) | render_object.set_group(self.group.clone())
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AnimatedBackdropBlurRenderView);
