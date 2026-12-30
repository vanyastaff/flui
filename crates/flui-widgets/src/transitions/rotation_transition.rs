//! [`RotationTransition`] — animates its child's rotation from an
//! [`Animation<f64>`] of turns.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::CreationSite;
use flui_layer::MotionTrack;
use flui_objects::{RenderAnimatedTransform, Turning};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Rotates its child about its center as an [`Animation<f64>`] of *turns*
/// changes (`1.0` turn = a full 360° revolution).
///
/// Backed by `RenderAnimatedTransform`, which listens to `turns` itself: a tick
/// patches the node's transform layer without rebuilding the element tree.
/// Rotation is paint-only; the child is laid out as if unrotated.
#[derive(Clone)]
pub struct RotationTransition {
    turns: Rc<dyn Animation<f64>>,
    /// The whole motion the raster side draws in place of `turns` (ADR-0439 §2); set by a
    /// widget that lowers its run to a track.
    track: Option<MotionTrack>,
    child: Child,
    site: CreationSite,
}

impl RotationTransition {
    /// A rotation driven by `turns` (1.0 = a full revolution), with no child yet.
    #[track_caller]
    pub fn new(turns: Rc<dyn Animation<f64>>) -> Self {
        Self {
            turns,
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
    /// `turns` at its run's target (`RenderAnimatedTransform::with_track`).
    pub(crate) fn track(mut self, track: Option<MotionTrack>) -> Self {
        self.track = track;
        self
    }
}

impl std::fmt::Debug for RotationTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RotationTransition")
            .field("turns", &self.turns.value())
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for RotationTransition {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedTransform<Turning>;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&Self::Render>,
    ) -> Self::Render {
        RenderAnimatedTransform::new(Rc::clone(&self.turns)).with_track(self.track)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(RotationTransition, site = site);
