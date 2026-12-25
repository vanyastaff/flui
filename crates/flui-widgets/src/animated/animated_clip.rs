//! [`AnimatedClip`]: cuts its child to its box, and moves to another roundness of the corners.

use std::marker::PhantomData;
use std::rc::Rc;

use flui_animation::{MotionSpec, ProxyAnimation};
use flui_foundation::CreationSite;
use flui_foundation::geometry::{RRect, RSuperellipse};
use flui_layer::MotionTrack;
use flui_objects::{AnimatedClipShape, RenderAnimatedClip, ValueTrack};
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_view::element::ElementKind;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, RenderObjectContext, RenderView, View, ViewState};

use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::tracked_motion::TrackedMotion;

/// An [`AnimatedClip`] whose corners are arcs, as [`ClipRRect`](crate::ClipRRect)'s are.
pub type AnimatedClipRRect = AnimatedClip<RRect>;

/// An [`AnimatedClip`] whose corners blend continuously into the edges, as
/// [`ClipRSuperellipse`](crate::ClipRSuperellipse)'s do.
pub type AnimatedClipRSuperellipse = AnimatedClip<RSuperellipse>;

/// Cuts its child to the child's box with four corners alike, and moves to a new radius through a
/// transition: a thumbnail that opens into a page, an avatar that turns from a circle to a card.
///
/// The radius is in this widget's units; one past half of the shorter side is drawn as that half. A
/// new radius starts from the one shown now, at its speed. An ambient `VsyncScope` drives the
/// motion; an unbound presentation settles at its target synchronously.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the
/// motion is stated once as a motion track that the raster side draws with no frame from this
/// tree, as [`AnimatedSlide`](crate::AnimatedSlide) says; a refresh then damages the four
/// corners, not what the clip holds.
///
/// The layout is the child's. What the corners cut off is not hit; while a track runs, hits meet
/// the shape the clip moves to. It is named by its corners, [`AnimatedClipRRect`] or
/// [`AnimatedClipRSuperellipse`].
///
/// ```
/// use flui_widgets::{AnimatedClipRRect, Text};
///
/// let open = true;
/// let card = AnimatedClipRRect::new(if open { 0.0 } else { 24.0 }).child(Text::new("Lisbon"));
/// ```
#[derive(StatefulView)]
pub struct AnimatedClip<S: AnimatedClipShape> {
    radius: f64,
    clip_behavior: Clip,
    motion: MotionSpec,
    child: Child,
    shape: PhantomData<S>,
    #[view(site)]
    site: CreationSite,
}

impl<S: AnimatedClipShape> Clone for AnimatedClip<S> {
    fn clone(&self) -> Self {
        Self {
            motion: self.motion.clone(),
            child: self.child.clone(),
            ..*self
        }
    }
}

impl<S: AnimatedClipShape> AnimatedClip<S> {
    /// Move toward corners of `radius` with a 200 ms ease-in-out transition. A negative one leaves
    /// the corners square, and one that is not finite is not taken.
    #[track_caller]
    pub fn new(radius: f64) -> Self {
        Self {
            radius,
            clip_behavior: Clip::AntiAlias,
            motion: MotionSpec::default(),
            child: Child::empty(),
            shape: PhantomData,
            site: CreationSite::here(),
        }
    }

    /// Sets how the edge of the shape is drawn: [`Clip::AntiAlias`] by default. [`Clip::None`]
    /// cuts nothing.
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl<S: AnimatedClipShape> MotionBuilder for AnimatedClip<S> {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl<S: AnimatedClipShape> std::fmt::Debug for AnimatedClip<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedClip")
            .field("radius", &self.radius)
            .field("clip_behavior", &self.clip_behavior)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the run and the stable stream observed by the render object.
#[derive(Debug)]
pub struct AnimatedClipState {
    motion: TrackedMotion<f64>,
    proxy: ProxyAnimation<f64>,
    child: Child,
}

impl<S: AnimatedClipShape> StatefulView for AnimatedClip<S> {
    type State = AnimatedClipState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let motion = TrackedMotion::new("AnimatedClip", self.radius, 0.0, &self.motion, ctx);
        let proxy = ProxyAnimation::new(Rc::new(motion.stream()));
        AnimatedClipState {
            motion,
            proxy,
            child: self.child.clone(),
        }
    }
}

impl<S: AnimatedClipShape> ViewState<AnimatedClip<S>> for AnimatedClipState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, view: &AnimatedClip<S>, _ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedClipRenderView::<S> {
            proxy: self.proxy.clone(),
            track: self.motion.track(),
            clip_behavior: view.clip_behavior,
            child: self.child.clone(),
            shape: PhantomData,
        }
    }

    fn did_update_view(&mut self, _old_view: &AnimatedClip<S>, new_view: &AnimatedClip<S>) {
        self.child = new_view.child.clone();
        self.motion.retarget(new_view.radius, &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}

/// The persistent render object over the state's value stream.
struct AnimatedClipRenderView<S> {
    proxy: ProxyAnimation<f64>,
    track: Option<ValueTrack>,
    clip_behavior: Clip,
    child: Child,
    shape: PhantomData<S>,
}

impl<S> Clone for AnimatedClipRenderView<S> {
    fn clone(&self) -> Self {
        Self {
            proxy: self.proxy.clone(),
            child: self.child.clone(),
            ..*self
        }
    }
}

impl<S> std::fmt::Debug for AnimatedClipRenderView<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedClipRenderView")
            .finish_non_exhaustive()
    }
}

impl<S> AnimatedClipRenderView<S> {
    fn radius(&self) -> Option<MotionTrack> {
        match self.track? {
            ValueTrack::Scalar(track) => Some(track),
            ValueTrack::Pair(..) => None,
        }
    }
}

impl<S: AnimatedClipShape> View for AnimatedClipRenderView<S> {
    flui_view::__adopt_element!(flui_view::element::RenderElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

impl<S: AnimatedClipShape> RenderView for AnimatedClipRenderView<S> {
    type Protocol = BoxProtocol;
    type RenderObject = RenderAnimatedClip<S>;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        let mut clip = RenderAnimatedClip::new(self.proxy.clone(), self.clip_behavior);
        let _ = clip.set_track(self.radius());
        clip
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_track(self.radius()) | render_object.set_clip_behavior(self.clip_behavior)
    }

    flui_view::single_child_view_children!();
}
