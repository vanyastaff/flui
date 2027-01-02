//! `off_centre`: the labels a frame shows a little above or below the middle of their controls, as
//! `flui-rendering` finds them ([`PipelineOwner::labels_off_centre`]), said for people.
//!
//! [`PipelineOwner::labels_off_centre`]: flui_rendering::PipelineOwner::labels_off_centre

use std::fmt::Write as _;

use flui_foundation::RenderId;
use flui_protocol::audit::{AuditFinding, AuditRule};
use flui_protocol::tree::{ElementRef, WindowId};
use flui_rendering::PipelineOwner;
use flui_rendering::standing::RelativePlacement;
use rustc_hash::FxHashMap;

use super::{RuleOutcome, semantics_outcome};
use crate::presentation::PresentationState;
use crate::ui_runtime::agent_layout::{hundredths as px, part_of};

/// `off_centre` over `state`'s last frame.
pub(super) fn run(state: &PresentationState, window: WindowId) -> RuleOutcome {
    let Ok(version) = state.scene.current_version() else {
        return RuleOutcome::NotChecked("a frame holds the window's scene".to_owned());
    };
    state.pipeline().with(|pipeline| {
        let controls = match pipeline
            .semantics_owner()
            .map(|owner| owner.pressed_controls(window))
        {
            Some(Ok(controls)) => controls,
            Some(Err(why)) => return semantics_outcome(Some(Err(why))),
            None => return semantics_outcome(None),
        };
        let renders = controls.iter().map(|&(_, render)| render);
        let Some(off) = pipeline.labels_off_centre(&version, renders) else {
            return RuleOutcome::NotChecked("the window has not painted a frame yet".to_owned());
        };
        let named: FxHashMap<RenderId, ElementRef> = controls
            .iter()
            .map(|&(element, render)| (render, element))
            .collect();
        RuleOutcome::Checked(
            off.iter()
                .map(|(control, relative_placement)| {
                    AuditFinding::new(
                        AuditRule::OffCentre,
                        named[control],
                        detail(pipeline, relative_placement),
                    )
                })
                .collect(),
        )
    })
}

/// How far off the label is, and by whose doing.
fn detail(pipeline: &PipelineOwner, placement: &RelativePlacement) -> String {
    let down = placement.off_centre.dy;
    let mut text = format!(
        "its label stands {} px {} the middle of the {} × {} px box drawn around it, {} px from its \
         top and {} px from its bottom",
        px(down.abs()),
        if down > 0.0 { "below" } else { "above" },
        px(placement.around.width()),
        px(placement.around.height()),
        px(placement.insets.top),
        px(placement.insets.bottom),
    );
    for shift in (placement.shifts.iter()).filter(|shift| px(shift.offset.dy.abs()) > 0.0) {
        let part = part_of(pipeline, shift.by);
        let side = if shift.offset.dy > 0.0 { "down" } else { "up" };
        let _ = write!(
            text,
            "; {} px {side} by {}",
            px(shift.offset.dy.abs()),
            part.kind
        );
        if !part.set.is_empty() {
            let _ = write!(text, " ({})", part.set);
        }
        if let Some(at) = &part.made_at {
            let _ = write!(text, " made at {}:{}", at.file, at.line);
        }
    }
    text
}
