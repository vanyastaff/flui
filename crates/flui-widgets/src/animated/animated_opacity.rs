//! `AnimatedOpacity` paints a persistent child through one owning value stream.
//! Retargeting preserves its published position and velocity. Frame samples
//! repaint the existing render object without rebuilding its child.

use std::rc::Rc;

use flui_animation::{MotionSpec, ProxyAnimation};
use flui_foundation::CreationSite;
use flui_layer::MotionTrack;
use flui_objects::{RenderAnimatedOpacity, ValueTrack};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, RenderObjectContext, RenderView, ViewState, impl_render_view};

use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::tracked_motion::TrackedMotion;

/// Animates its child's opacity while preserving velocity on interruption.
/// The child stays laid out throughout a fade. An ambient `VsyncScope` drives
/// the motion; an unbound presentation settles at its target synchronously.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the
/// fade is stated once as a motion track that the raster side draws with no frame from this
/// tree, as [`AnimatedSlide`](crate::AnimatedSlide) says. Semantics read the new opacity, so a
/// child that fades out leaves them as the fade begins.
#[derive(Clone, StatefulView)]
pub struct AnimatedOpacity {
    opacity: f64,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedOpacity {
    /// Animate toward `opacity` with a 200 ms ease-in-out transition.
    #[track_caller]
    pub fn new(opacity: f64) -> Self {
        Self {
            opacity,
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

impl MotionBuilder for AnimatedOpacity {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedOpacity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedOpacity")
            .field("opacity", &self.opacity)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the run and the stable stream observed by the render object.
#[derive(Debug)]
pub struct AnimatedOpacityState {
    motion: TrackedMotion<f64>,
    proxy: ProxyAnimation<f64>,
    child: Child,
}

impl StatefulView for AnimatedOpacity {
    type State = AnimatedOpacityState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // A non-finite opacity paints as transparent.
        let motion = TrackedMotion::new("AnimatedOpacity", self.opacity, 0.0, &self.motion, ctx);
        let proxy = ProxyAnimation::new(Rc::new(motion.stream()));
        AnimatedOpacityState {
            motion,
            proxy,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedOpacity> for AnimatedOpacityState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, _view: &AnimatedOpacity, _ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedOpacityRenderView {
            proxy: self.proxy.clone(),
            track: self.motion.track(),
            child: self.child.clone(),
        }
    }

    fn did_update_view(&mut self, _old_view: &AnimatedOpacity, new_view: &AnimatedOpacity) {
        self.child = new_view.child.clone();
        self.motion.retarget(new_view.opacity, &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}

/// Injects the persistent value stream into a persistent render object.
#[derive(Clone)]
struct AnimatedOpacityRenderView {
    proxy: ProxyAnimation<f64>,
    track: Option<ValueTrack>,
    child: Child,
}

impl std::fmt::Debug for AnimatedOpacityRenderView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedOpacityRenderView")
            .finish_non_exhaustive()
    }
}

impl AnimatedOpacityRenderView {
    fn fade(&self) -> Option<MotionTrack> {
        match self.track? {
            ValueTrack::Scalar(track) => Some(track),
            ValueTrack::Pair(..) => None,
        }
    }
}

impl RenderView for AnimatedOpacityRenderView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderAnimatedOpacity;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        // `always_include_semantics` is false. `AnimatedOpacity`
        // does not expose a builder for it yet — no call site needs it — so
        // this is not a widget-configurable knob today.
        let mut fade = RenderAnimatedOpacity::new(self.proxy.clone(), false);
        let _ = fade.set_track(self.fade());
        fade
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_track(self.fade())
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AnimatedOpacityRenderView);
