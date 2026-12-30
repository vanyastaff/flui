//! [`ScaleTransition`] — animates its child's scale from an [`Animation<f64>`].

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::CreationSite;
use flui_layer::MotionTrack;
use flui_objects::{RenderAnimatedTransform, Scaling};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Scales its child about its center as an [`Animation<f64>`] (the scale factor)
/// changes.
///
/// Backed by `RenderAnimatedTransform`, which listens to `scale` itself: a tick
/// patches the node's transform layer without rebuilding the element tree.
/// `1.0` is the child's natural size; `0.0` collapses it — nothing is painted
/// and nothing is hit. Scaling is paint-only; the child is laid out as if
/// untransformed.
#[derive(Clone)]
pub struct ScaleTransition {
    scale: Rc<dyn Animation<f64>>,
    /// The whole motion the raster side draws in place of `scale` (ADR-0439 §2); set by a
    /// widget that lowers its run to a track.
    track: Option<MotionTrack>,
    child: Child,
    site: CreationSite,
}

impl ScaleTransition {
    /// A scale driven by `scale`, with no child yet.
    #[track_caller]
    pub fn new(scale: Rc<dyn Animation<f64>>) -> Self {
        Self {
            scale,
            track: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child the transition animates.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Hands over an optional child as it is, for a widget that wraps this
    /// transition and keeps its own child slot.
    pub(crate) fn child_slot(mut self, child: Child) -> Self {
        self.child = child;
        self
    }

    /// States the whole motion as a track the raster side draws, for a widget that holds
    /// `scale` at its run's target (`RenderAnimatedTransform::with_track`).
    pub(crate) fn track(mut self, track: Option<MotionTrack>) -> Self {
        self.track = track;
        self
    }
}

impl std::fmt::Debug for ScaleTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScaleTransition")
            .field("scale", &self.scale.value())
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for ScaleTransition {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedTransform<Scaling>;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&Self::Render>,
    ) -> Self::Render {
        RenderAnimatedTransform::new(Rc::clone(&self.scale)).with_track(self.track)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ScaleTransition, site = site);
