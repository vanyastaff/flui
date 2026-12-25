//! [`RotationTransition`] — animates its child's rotation from an
//! [`Animation<f64>`] of turns.

use flui_view::LifecycleContext;
use std::rc::Rc;

use flui_animation::{Animation, ProxyAnimation};
use flui_foundation::{CreationSite, TextDirection};
use flui_objects::{TransformMotion, ValueTrack};
use flui_view::prelude::{BuildContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use super::transform_view::AnimatedTransformView;

/// Rotates its child about its center as an [`Animation<f64>`] of *turns*
/// changes (`1.0` turn = a full 360° revolution).
///
/// Backed by `RenderAnimatedTransform`, which listens to `turns` itself: a tick
/// patches the node's transform layer without rebuilding the element tree.
/// Rotation is paint-only; the child is laid out as if unrotated.
#[derive(Clone, StatefulView)]
pub struct RotationTransition {
    turns: std::rc::Rc<dyn Animation<f64>>,
    /// The whole motion the raster side draws in place of `turns` (ADR-0439 §2); set by a
    /// widget that lowers its run to a track.
    track: Option<ValueTrack>,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl RotationTransition {
    /// A rotation driven by `turns` (1.0 = a full revolution), with no child yet.
    #[track_caller]
    pub fn new(turns: std::rc::Rc<dyn Animation<f64>>) -> Self {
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
    /// `turns` at its run's target (`RenderAnimatedTransform::set_track`).
    pub(crate) fn track(mut self, track: Option<ValueTrack>) -> Self {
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

/// State for [`RotationTransition`]: the proxy the render object listens to,
/// kept across rebuilds so a new `turns` retargets it in place.
#[derive(Debug)]
pub struct RotationTransitionState {
    proxy: ProxyAnimation<f64>,
    turns: std::rc::Rc<dyn Animation<f64>>,
}

impl ViewState<RotationTransition> for RotationTransitionState {
    fn build(&self, view: &RotationTransition, _ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedTransformView {
            motion: TransformMotion::Rotation {
                turns: self.proxy.clone(),
            },
            transform_hit_tests: true,
            text_direction: TextDirection::Ltr,
            track: view.track,
            child: view.child.clone(),
        }
    }

    fn did_update_view(&mut self, _old_view: &RotationTransition, new_view: &RotationTransition) {
        if !Rc::ptr_eq(&self.turns, &new_view.turns) {
            self.turns = Rc::clone(&new_view.turns);
            self.proxy.set_parent(Rc::clone(&new_view.turns));
        }
    }
}

impl StatefulView for RotationTransition {
    type State = RotationTransitionState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RotationTransitionState {
            proxy: ProxyAnimation::new(Rc::clone(&self.turns)),
            turns: Rc::clone(&self.turns),
        }
    }
}
