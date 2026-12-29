//! [`AnimatedMeshGradient`]: fills its box with a mesh gradient, and moves to a new one.

use std::rc::Rc;

use flui_animation::{Animation, MotionSpec};
use flui_foundation::CreationSite;
use flui_layer::MeshTrack;
use flui_objects::RenderAnimatedMeshGradient;
use flui_painting::styling::MeshGradient;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{
    Child, ConfiguredView, IntoView, RenderObjectContext, ViewState, impl_render_view,
};

use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::sent_motion::SentMotion;

/// Fills its bounds with a [`MeshGradient`] behind its child, and moves to a new one through a
/// transition: each point goes to its new place and each colour, in Oklab, to its new one.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the whole
/// motion is stated once as a motion track (ADR-0439 §2): the raster side draws every frame of it,
/// with none from this tree. A mesh sent elsewhere midway goes on from where each point is, at the
/// speed it has. Under another motion, or a clock slowed or paused, the tree moves the mesh, and a
/// new target starts from the mesh shown, at rest. A mesh of another grid is shown at once.
///
/// The box is laid out, cut and hit as [`MeshGradientBox`](crate::MeshGradientBox)'s, which is the
/// one for a mesh that stays.
///
/// ```
/// use std::time::Duration;
///
/// use flui_foundation::geometry::Point;
/// use flui_painting::styling::{Color, MeshGradient};
/// use flui_widgets::{AnimatedMeshGradient, MotionBuilder};
///
/// fn backdrop(lifted: bool) -> AnimatedMeshGradient {
///     let [dusk, rose, sky] =
///         [Color::rgb(48, 25, 120), Color::rgb(240, 110, 150), Color::rgb(90, 180, 250)];
///     let mesh = MeshGradient::try_even(3, [dusk, rose, sky, sky, rose, dusk, dusk, rose, sky])
///         .expect("three rows of three colors");
///     let middle = if lifted { Point::new(0.3, 0.2) } else { Point::new(0.6, 0.7) };
///     AnimatedMeshGradient::new(mesh.with_point_at(1, 1, middle))
///         .duration(Duration::from_millis(600))
/// }
/// # let _ = backdrop(true);
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedMeshGradient {
    mesh: MeshGradient,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedMeshGradient {
    /// Move toward `mesh` with a 200 ms ease-in-out transition.
    #[track_caller]
    pub fn new(mesh: MeshGradient) -> Self {
        Self {
            mesh,
            motion: MotionSpec::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child painted over the gradient.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl MotionBuilder for AnimatedMeshGradient {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedMeshGradient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedMeshGradient")
            .field("mesh", &self.mesh)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the run, as a track or as the progress between two meshes.
#[derive(Debug)]
pub struct AnimatedMeshGradientState {
    motion: SentMotion<MeshTrack>,
}

impl StatefulView for AnimatedMeshGradient {
    type State = AnimatedMeshGradientState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let mesh = self.mesh.clone();
        AnimatedMeshGradientState {
            motion: SentMotion::new("AnimatedMeshGradient", mesh, &self.motion, ctx),
        }
    }
}

impl ViewState<AnimatedMeshGradient> for AnimatedMeshGradientState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, view: &AnimatedMeshGradient, _ctx: &dyn BuildContext) -> impl IntoView {
        let (source, shown) = (self.motion.source(), self.motion.begin().clone());
        MovingMeshView::new(source, shown, view.child.clone()).with_track(self.motion.track())
    }

    fn did_update_view(&mut self, _old: &AnimatedMeshGradient, new_view: &AnimatedMeshGradient) {
        (self.motion).retarget(new_view.mesh.clone(), &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}

/// The render object over a mesh that a state moves.
#[derive(Clone)]
pub(crate) struct MovingMeshView {
    source: Rc<dyn Animation<MeshGradient>>,
    shown: MeshGradient,
    track: Option<MeshTrack>,
    child: Child,
}

impl MovingMeshView {
    /// What `source` holds behind `child`, and `shown` until the node is mounted.
    pub(crate) fn new(
        source: Rc<dyn Animation<MeshGradient>>,
        shown: MeshGradient,
        child: Child,
    ) -> Self {
        Self {
            source,
            shown,
            track: None,
            child,
        }
    }

    /// The motion the raster side draws in place of the source, which holds the mesh it rests at.
    pub(crate) fn with_track(mut self, track: Option<MeshTrack>) -> Self {
        self.track = track;
        self
    }
}

impl std::fmt::Debug for MovingMeshView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MovingMeshView").finish_non_exhaustive()
    }
}

impl ConfiguredView for MovingMeshView {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedMeshGradient;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedMeshGradient>,
    ) -> RenderAnimatedMeshGradient {
        RenderAnimatedMeshGradient::new(Rc::clone(&self.source), self.shown.clone())
            .with_track(self.track.clone())
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(MovingMeshView);
