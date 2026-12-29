//! [`AnimatedScale`] — scales its child about its center, animating to each
//! new scale while keeping the velocity it had.

use std::rc::Rc;

use flui_animation::{MotionSpec, ProxyAnimation};
use flui_foundation::CreationSite;
use flui_objects::ValueTrack;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use crate::ScaleTransition;
use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::tracked_motion::TrackedMotion;

/// Scales its child about its center, animating to each new scale it is given.
///
/// The first build shows the child at `scale` with no motion; a later build
/// with a different scale moves from the scale currently shown. Scaling is
/// paint-only: the child is laid out at its own size. A non-finite first
/// scale is shown as `1.0`; a later non-finite scale is refused and the
/// current motion continues.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the
/// move is stated once as a motion track that the raster side draws with no frame from this
/// tree, as [`AnimatedSlide`](crate::AnimatedSlide) says.
///
/// ```
/// use flui_widgets::{AnimatedScale, MotionBuilder, SizedBox};
/// use std::time::Duration;
///
/// let pressed = AnimatedScale::new(0.95).child(SizedBox::new(40.0, 40.0))
///     .duration(Duration::from_millis(100));
/// # let _ = pressed;
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedScale {
    scale: f64,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedScale {
    /// Scale toward `scale` with the default motion, with no child yet.
    #[track_caller]
    pub fn new(scale: f64) -> Self {
        Self {
            scale,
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

impl MotionBuilder for AnimatedScale {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedScale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedScale")
            .field("scale", &self.scale)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the scale motion and the stable stream the transition observes.
#[derive(Debug)]
pub struct AnimatedScaleState {
    motion: TrackedMotion<f64>,
    proxy: ProxyAnimation<f64>,
    child: Child,
}

impl StatefulView for AnimatedScale {
    type State = AnimatedScaleState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let motion = TrackedMotion::new("AnimatedScale", self.scale, 1.0, &self.motion, ctx);
        let proxy = ProxyAnimation::new(Rc::new(motion.stream()));
        AnimatedScaleState {
            motion,
            proxy,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedScale> for AnimatedScaleState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, _view: &AnimatedScale, _ctx: &dyn BuildContext) -> impl IntoView {
        ScaleTransition::new(Rc::new(self.proxy.clone()))
            .track(self.motion.track().map(ValueTrack::Scalar))
            .child_slot(self.child.clone())
    }

    fn did_update_view(&mut self, _old_view: &AnimatedScale, new_view: &AnimatedScale) {
        self.child = new_view.child.clone();
        self.motion.retarget(new_view.scale, &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}
