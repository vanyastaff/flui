//! `content_overflow` and `text_cut`: what of the window's last frame had no room, as
//! `flui-rendering` reads it ([`PipelineOwner::audit_content_fit`]), said for people.
//!
//! [`PipelineOwner::audit_content_fit`]: flui_rendering::PipelineOwner::audit_content_fit

use flui_foundation::geometry::EdgeInsets;
use flui_protocol::audit::{AuditFinding, AuditRule};
use flui_protocol::tree::{ElementId, ElementRef, WindowId};
use flui_rendering::audit::{Misfit, MisfitContent};
use flui_rendering::traits::{UnfitPart, UnfitText};

use super::{RuleOutcome, quoted};
use crate::presentation::PresentationState;

/// What had no room in one frame, read once for both rules.
pub(super) struct Reading {
    misfits: Vec<ReportedMisfit>,
    awaiting_layout: usize,
}

/// One misfit, as the report says it.
struct ReportedMisfit {
    rule: AuditRule,
    /// The element an agent reads that names it.
    element: Option<ElementId>,
    detail: String,
}

/// What of `state`'s last frame had no room; `None` where no painted frame stands.
pub(super) fn read(state: &PresentationState) -> Option<Reading> {
    state.pipeline().with(|pipeline| {
        let reading = pipeline.audit_content_fit()?;
        let owner = pipeline.semantics_owner();
        let misfits = reading
            .misfits
            .iter()
            .map(|misfit| {
                let (rule, detail) = match &misfit.content {
                    MisfitContent::Text(text) if text.rest == UnfitPart::PaintedPast => {
                        (AuditRule::ContentOverflow, text_detail(misfit, text))
                    }
                    MisfitContent::Text(text) => (AuditRule::TextCut, text_detail(misfit, text)),
                    &MisfitContent::Children {
                        past, count, first, ..
                    } => (
                        AuditRule::ContentOverflow,
                        overflow_detail(misfit, past, count, first),
                    ),
                };
                ReportedMisfit {
                    rule,
                    element: misfit
                        .element
                        .map(flui_semantics::element_id_of)
                        .and_then(|element| owner?.read_element_at(element)),
                    detail,
                }
            })
            .collect();
        Some(Reading {
            misfits,
            awaiting_layout: reading.awaiting_layout,
        })
    })
}

/// `rule`, [`AuditRule::ContentOverflow`] or [`AuditRule::TextCut`], over `reading`.
pub(super) fn run(reading: Option<&Reading>, window: WindowId, rule: AuditRule) -> RuleOutcome {
    let Some(reading) = reading else {
        return RuleOutcome::NotChecked(
            "the window has painted no frame yet, or all of it awaits its layout".to_owned(),
        );
    };
    let mut findings = Vec::new();
    let mut unnamed = 0_usize;
    for misfit in reading.misfits.iter().filter(|misfit| misfit.rule == rule) {
        match misfit.element {
            Some(element) => findings.push(AuditFinding::new(
                rule,
                ElementRef::new(window, element),
                misfit.detail.clone(),
            )),
            None => unnamed += 1,
        }
    }
    let mut skipped = Vec::new();
    if reading.awaiting_layout > 0 {
        skipped.push(format!(
            "{} box(es) changed since the last frame and await their layout",
            reading.awaiting_layout
        ));
    }
    if unnamed > 0 {
        skipped.push(format!(
            "{unnamed} box(es) whose content had no room have no element to name"
        ));
    }
    if skipped.is_empty() {
        RuleOutcome::Checked(findings)
    } else {
        RuleOutcome::Partly(findings, skipped.join("; "))
    }
}

/// A finding's detail for a box whose children stand past its edges.
fn overflow_detail(misfit: &Misfit, past: EdgeInsets, count: usize, first: usize) -> String {
    let sides = [
        (past.right, "right"),
        (past.bottom, "bottom"),
        (past.left, "left"),
        (past.top, "top"),
    ]
    .into_iter()
    .filter(|&(past, _)| past > 0.0)
    .map(|(past, side)| format!("{} px past its {side} edge", px(past)))
    .collect::<Vec<String>>()
    .join(" and ");
    format!(
        "its content does not fit: a {} of {} × {} px{} holds {count} child(ren) standing up to \
         {sides}, child {first} (from 0) the first of them",
        misfit.kind,
        px(misfit.size.width),
        px(misfit.size.height),
        made_at(misfit),
    )
}

/// A finding's detail for a text its box has no room for.
fn text_detail(misfit: &Misfit, text: &UnfitText) -> String {
    let room = format!(
        "its lines take {} × {} px in a box of {} × {}",
        px(text.lines.width),
        px(text.lines.height),
        px(misfit.size.width),
        px(misfit.size.height),
    );
    let what = match text.rest {
        UnfitPart::LeftOut => "lines past the most it may keep are left out".to_owned(),
        UnfitPart::Clipped => format!("{room}, which clips them"),
        UnfitPart::PaintedPast => format!("{room}, and are painted past it"),
    };
    format!(
        "the text \"{}\"{} has no room, and no ellipsis says so: {what}",
        quoted(&text.text),
        made_at(misfit),
    )
}

/// Where the application made the box, where the build keeps it.
fn made_at(misfit: &Misfit) -> String {
    misfit.made_at.location().map_or_else(String::new, |at| {
        format!(" made at {}:{}", at.file(), at.line())
    })
}

/// `value` logical pixels as a finding prints them: at most two decimals.
fn px(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
