//! The actions that answer [`ZoomIntent`] and [`PanIntent`] inside a scene, and
//! the mount that places the scene's gesture alternatives around its content.

use std::rc::Rc;

use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{BoxedView, IntoView, View, ViewState};

use super::input::{PanIntent, ZoomIntent};
use super::mounted::MountedScene;
use super::rules::SceneRules;
use crate::{Action, ActionOutcome, Focus, GestureAlternatives};

/// Answers [`ZoomIntent`] for everything inside the scene.
pub(super) struct ZoomAction<R: SceneRules>(pub(super) Rc<MountedScene<R>>);

impl<R: SceneRules> Action<ZoomIntent> for ZoomAction<R> {
    fn is_enabled(&self, _intent: &ZoomIntent) -> bool {
        self.0.input.get().scale_enabled
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, intent: &ZoomIntent) -> ActionOutcome {
        ActionOutcome::performed_if(self.0.zoom_step(*intent))
    }
}

/// Answers [`PanIntent`] for everything inside the scene.
pub(super) struct PanAction<R: SceneRules>(pub(super) Rc<MountedScene<R>>);

impl<R: SceneRules> Action<PanIntent> for PanAction<R> {
    fn invoke(&self, _ctx: &mut EventContext<'_>, intent: &PanIntent) -> ActionOutcome {
        ActionOutcome::performed_if(self.0.pan_step(*intent))
    }
}

/// Mounts the alternatives around the scene's content, and resolves their
/// first command from below the scene's own actions for the double tap.
#[derive(Clone)]
pub(super) struct AlternativesMount<R: SceneRules> {
    pub(super) alternatives: GestureAlternatives,
    pub(super) core: Rc<MountedScene<R>>,
    pub(super) content: BoxedView,
}

impl<R: SceneRules> std::fmt::Debug for AlternativesMount<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlternativesMount")
            .field("alternatives", &self.alternatives)
            .finish_non_exhaustive()
    }
}

impl<R: SceneRules> View for AlternativesMount<R> {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

/// Keeps nothing between builds; its state holds the view-to-slot write out
/// of `build`.
pub(super) struct AlternativesMountState;

impl<R: SceneRules> StatefulView for AlternativesMount<R> {
    type State = AlternativesMountState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AlternativesMountState
    }
}

impl<R: SceneRules> ViewState<AlternativesMount<R>> for AlternativesMountState {
    fn apply_view(&mut self, view: &AlternativesMount<R>, ctx: &dyn BuildContext) {
        let outgoing = view
            .core
            .command
            .replace(Some(view.alternatives.handle(ctx)));
        drop(outgoing);
    }

    fn build(&self, view: &AlternativesMount<R>, _ctx: &dyn BuildContext) -> impl IntoView {
        view.alternatives.clone().child(RowFocusProbe {
            core: Rc::clone(&view.core),
            child: view.content.clone(),
        })
    }
}

/// Records the focus node of the alternatives' row the scene sits in.
#[derive(Clone)]
pub(super) struct RowFocusProbe<R: SceneRules> {
    pub(super) core: Rc<MountedScene<R>>,
    pub(super) child: BoxedView,
}

impl<R: SceneRules> std::fmt::Debug for RowFocusProbe<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowFocusProbe").finish_non_exhaustive()
    }
}

impl<R: SceneRules> View for RowFocusProbe<R> {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

/// Keeps nothing between builds; its state holds the focus-node write out of
/// `build`.
pub(super) struct RowFocusProbeState;

impl<R: SceneRules> StatefulView for RowFocusProbe<R> {
    type State = RowFocusProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RowFocusProbeState
    }
}

impl<R: SceneRules> ViewState<RowFocusProbe<R>> for RowFocusProbeState {
    fn apply_view(&mut self, view: &RowFocusProbe<R>, ctx: &dyn BuildContext) {
        let outgoing = view.core.row_focus.replace(Focus::maybe_of(ctx));
        drop(outgoing);
    }

    fn build(&self, view: &RowFocusProbe<R>, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}
