//! [`AnimatedBlur`]: blurs its child, and moves to a new blur.

use std::rc::Rc;

use flui_animation::{MotionSpec, ProxyAnimation};
use flui_foundation::CreationSite;
use flui_layer::MotionTrack;
use flui_objects::{RenderAnimatedBlur, ValueTrack};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, RenderObjectContext, RenderView, ViewState, impl_render_view};

use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::tracked_motion::TrackedMotion;

/// Blurs its child, and moves to a new blur through a transition: content that comes into focus
/// or steps back behind a dialog.
///
/// The blur is a Gaussian, as strong along both axes, its standard deviation in this widget's
/// units; it spills past the child's box, up to the nearest clip. At zero the child is drawn as it
/// is. A new deviation starts from the one shown now, at its speed. An ambient `VsyncScope` drives
/// the motion; an unbound presentation settles at its target synchronously.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the
/// motion is stated once as a motion track that the raster side draws with no frame from this
/// tree, as [`AnimatedSlide`](crate::AnimatedSlide) says.
///
/// Layout and hit testing are the child's. A filter of another kind, or one that does not move, is
/// [`ImageFiltered`](crate::ImageFiltered)'s; for what is *behind* a child, use
/// [`AnimatedBackdropBlur`](crate::AnimatedBackdropBlur).
///
/// ```
/// use flui_widgets::{AnimatedBlur, Text};
///
/// let dialog_open = true;
/// let page = AnimatedBlur::new(if dialog_open { 6.0 } else { 0.0 }).child(Text::new("Inbox"));
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedBlur {
    sigma: f64,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedBlur {
    /// Move toward a blur of standard deviation `sigma` with a 200 ms ease-in-out transition. A
    /// negative one blurs nothing, and one that is not finite is not taken.
    #[track_caller]
    pub fn new(sigma: f64) -> Self {
        Self {
            sigma,
            motion: MotionSpec::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl MotionBuilder for AnimatedBlur {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedBlur {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedBlur")
            .field("sigma", &self.sigma)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the run and the stable stream observed by the render object.
#[derive(Debug)]
pub struct AnimatedBlurState {
    motion: TrackedMotion<f64>,
    proxy: ProxyAnimation<f64>,
    child: Child,
}

impl StatefulView for AnimatedBlur {
    type State = AnimatedBlurState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let motion = TrackedMotion::new("AnimatedBlur", self.sigma, 0.0, &self.motion, ctx);
        let proxy = ProxyAnimation::new(Rc::new(motion.stream()));
        AnimatedBlurState {
            motion,
            proxy,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedBlur> for AnimatedBlurState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, _view: &AnimatedBlur, _ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedBlurRenderView {
            proxy: self.proxy.clone(),
            track: self.motion.track(),
            child: self.child.clone(),
        }
    }

    fn did_update_view(&mut self, _old_view: &AnimatedBlur, new_view: &AnimatedBlur) {
        self.child = new_view.child.clone();
        self.motion.retarget(new_view.sigma, &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}

/// The persistent render object over the state's value stream.
#[derive(Clone)]
struct AnimatedBlurRenderView {
    proxy: ProxyAnimation<f64>,
    track: Option<ValueTrack>,
    child: Child,
}

impl std::fmt::Debug for AnimatedBlurRenderView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedBlurRenderView")
            .finish_non_exhaustive()
    }
}

impl AnimatedBlurRenderView {
    fn sigma(&self) -> Option<MotionTrack> {
        match self.track? {
            ValueTrack::Scalar(track) => Some(track),
            ValueTrack::Pair(..) => None,
        }
    }
}

impl RenderView for AnimatedBlurRenderView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderAnimatedBlur;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        let mut blur = RenderAnimatedBlur::new(self.proxy.clone());
        let _ = blur.set_track(self.sigma());
        blur
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_track(self.sigma())
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AnimatedBlurRenderView);
