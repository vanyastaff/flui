//! `near_miss`: the neighbours a frame shows a few pixels off a line they would share, as
//! `flui-rendering` finds them ([`PipelineOwner::near_misses`]), said for people.
//!
//! [`PipelineOwner::near_misses`]: flui_rendering::PipelineOwner::near_misses

use std::fmt::Write as _;

use flui_foundation::RenderId;
use flui_protocol::audit::{AuditFinding, AuditRule};
use flui_protocol::tree::{ElementRef, WindowId};
use flui_rendering::PipelineOwner;
use flui_rendering::standing::{NearMiss, SharedLine};

use super::RuleOutcome;
use crate::presentation::PresentationState;
use crate::ui_runtime::agent_layout::{hundredths as px, part_of};

/// `near_miss` over `state`'s last frame.
pub(super) fn run(state: &PresentationState, window: WindowId) -> RuleOutcome {
    let Ok(version) = state.scene.current_version() else {
        return RuleOutcome::NotChecked("a frame holds the window's scene".to_owned());
    };
    state.pipeline().with(|pipeline| {
        let Some(misses) = pipeline.near_misses(&version) else {
            return RuleOutcome::NotChecked("the window has not painted a frame yet".to_owned());
        };
        let read = |id: RenderId| {
            pipeline
                .semantics_owner()?
                .read_element_at(flui_semantics::element_id_of(id))
        };
        let mut unnamed = 0_usize;
        let mut findings = Vec::new();
        for miss in &misses {
            match miss.element.and_then(read) {
                Some(element) => findings.push(AuditFinding::new(
                    AuditRule::NearMiss,
                    ElementRef::new(window, element),
                    detail(pipeline, miss),
                )),
                None => unnamed += 1,
            }
        }
        if unnamed == 0 {
            RuleOutcome::Checked(findings)
        } else {
            RuleOutcome::Partly(
                findings,
                format!("{unnamed} neighbour(s) that nearly line up have no element to name"),
            )
        }
    })
}

/// How far off the neighbour is, and by whose doing.
fn detail(pipeline: &PipelineOwner, miss: &NearMiss) -> String {
    let (line, [past, before]) = match miss.line {
        SharedLine::Left => ("left edge", ["right of", "left of"]),
        SharedLine::MiddleAcross => ("middle", ["right of", "left of"]),
        SharedLine::Right => ("right edge", ["right of", "left of"]),
        SharedLine::Top => ("top", ["below", "above"]),
        SharedLine::MiddleDown => ("middle", ["below", "above"]),
        SharedLine::Bottom => ("bottom", ["below", "above"]),
        SharedLine::Baseline => ("baseline", ["below", "above"]),
        _ => ("line", ["past", "before"]),
    };
    let mut text = format!(
        "its {line} stands {} px {} the one its neighbours share, and no other line of it meets theirs",
        px(miss.off.abs()),
        if miss.off > 0.0 { past } else { before },
    );
    for kept in miss.parts.iter().filter(|kept| px(kept.size) != 0.0) {
        let part = part_of(pipeline, kept.by);
        let _ = write!(text, "; {} px by {}", px(kept.size), part.kind);
        if !part.set.is_empty() {
            let _ = write!(text, " ({})", part.set);
        }
        if let Some(at) = &part.made_at {
            let _ = write!(text, " made at {}:{}", at.file, at.line);
        }
    }
    text
}
