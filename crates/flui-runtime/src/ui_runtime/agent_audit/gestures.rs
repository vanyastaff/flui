//! `no_alternative`: the gestures the window's detectors take that nothing else does the same as.
//!
//! The rule is `flui-semantics`' ([`SemanticsOwner::audit_no_alternative`]). What a detector takes its recognizers
//! say, and one of them may be the application's, so they are asked with the pipeline borrowed by nobody
//! (ADR-0596 §1).
//!
//! [`SemanticsOwner::audit_no_alternative`]: flui_semantics::SemanticsOwner::audit_no_alternative

use flui_protocol::tree::WindowId;
use flui_semantics::GestureClaim;

use super::{RuleOutcome, semantics_outcome};
use crate::presentation::PresentationState;
use crate::ui_runtime::agent::placement_of;
use crate::ui_runtime::agent_gesture::primary_pointer;

/// `no_alternative` over what `state`'s last frame shows.
pub(super) fn run(state: &PresentationState, window: WindowId) -> RuleOutcome {
    let Some(shown) = state
        .pipeline()
        .with(flui_rendering::PipelineOwner::shown_pointer_targets)
    else {
        return RuleOutcome::NotChecked("the window has not painted a frame yet".to_owned());
    };
    let Some(input) = state.interaction_dispatch() else {
        return RuleOutcome::NotChecked("the window takes no input".to_owned());
    };
    let probe = input.press_probe();
    let mut taken = Vec::new();
    for target in shown {
        let Ok(gestures) = probe.gestures(&target.target) else {
            return RuleOutcome::NotChecked("the window's input is shut down".to_owned());
        };
        if !gestures.is_empty() {
            taken.push((target, gestures));
        }
    }
    let placement = placement_of(state, window);
    let pointer = primary_pointer(state);
    state.pipeline().with(|pipeline| {
        let nodes: Vec<_> = taken.iter().map(|(target, _)| target.node).collect();
        let elements = pipeline.elements_at(&nodes);
        let (targets, claims): (Vec<_>, Vec<_>) = taken
            .iter()
            .zip(elements)
            .filter_map(|((target, gestures), element)| {
                let element = element?;
                let claim = GestureClaim {
                    element: flui_semantics::element_id_of(element.node),
                    is_held: element.is_held,
                    gestures: *gestures,
                    shown: target.shown.size(),
                };
                Some((target, claim))
            })
            .unzip();
        semantics_outcome(pipeline.semantics_owner().map(|owner| {
            owner.audit_no_alternative(placement, &claims, |nth| {
                pipeline.is_reached(targets[nth], pointer)
            })
        }))
    })
}
