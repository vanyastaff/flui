//! The audit of a window as its text grows (`audit.text_scale`, ADR-0605 §3), written once over a
//! [`Connection`]: the window is laid out at each scale, audited there, and given back what was
//! emulated in it before.

use std::fmt::Write as _;

use super::{CallError, Connection};
use crate::audit::{
    AuditFinding, AuditParams, AuditReport, AuditRule, NotChecked, TextScaleParams, sources_of,
    without_measures,
};
use crate::emulation::{EmulatedPreferences, EmulationParams, TextScale};
use crate::error::{ErrorCode, ErrorObject};
use crate::method::{AuditScreen, EmulationSetPreferences, WindowEnvironment};
use crate::session::WindowParams;
use crate::wait::{Condition, WaitEnd};

/// Lay the window out at each scale of `params`, audit it there and answer each defect once, with
/// the smallest scale that shows it. A defect found above a scale that was not judged whole names no scale:
/// its detail says at which it was found.
///
/// A scale is judged only where the window settled at it and the frame audited was laid out at it:
/// a hidden window, which lays out none, and one that never comes to rest are answered as not
/// checked, and such a report never passes. What the window emulated before is set again on every
/// return, an error's included, and its own frame is waited for as long as a scale may take, at most.
/// A panic leaves it to the end of the lease.
///
/// # Errors
///
/// `invalid_argument` for more than [`TextScaleParams::MAX_SCALES`] scales, and what a call of the
/// window failed with.
pub fn audit_text_scale(
    connection: &mut impl Connection,
    params: &TextScaleParams,
) -> Result<AuditReport, CallError> {
    let mut scales = if params.scales.is_empty() {
        TextScaleParams::DEFAULT_SCALES.to_vec()
    } else {
        params.scales.clone()
    };
    scales.sort_unstable();
    scales.dedup();
    if scales.len() > TextScaleParams::MAX_SCALES {
        return Err(CallError::Failed(ErrorObject::new(
            ErrorCode::InvalidArgument,
            format!(
                "`scales` names {} scales, and one audit runs at most {}",
                scales.len(),
                TextScaleParams::MAX_SCALES
            ),
        )));
    }
    let window = params.window;
    let before = connection
        .call::<WindowEnvironment>(WindowParams::new(window))?
        .emulated
        .unwrap_or_default();
    let judged = judge_each(connection, params, &scales, before);
    let given_back = connection
        .give_back::<EmulationSetPreferences>(EmulationParams::new(window, before))
        .map(|_| ())
        .and_then(|()| shows_its_own(connection, params));
    // What failed first is what the caller hears of.
    judged.and_then(|report| given_back.map(|()| report))
}

/// Waits for the window's own frame, which a screenshot after the audit shows. A window that does not
/// settle in the time, and a caller that waits no longer, change nothing of what the scales came to; what
/// else fails here is heard of nowhere but in this answer.
fn shows_its_own(
    connection: &mut impl Connection,
    params: &TextScaleParams,
) -> Result<(), CallError> {
    match connection.wait(&Condition::Settled, params.effective_settle()) {
        Err(CallError::Unanswered { .. }) if connection.is_withdrawn() => Ok(()),
        waited => waited.map(|_| ()),
    }
}

/// The report over `scales`, each set over `before`.
fn judge_each(
    connection: &mut impl Connection,
    params: &TextScaleParams,
    scales: &[TextScale],
    before: EmulatedPreferences,
) -> Result<AuditReport, CallError> {
    let rules = if params.rules.is_empty() {
        AuditRule::LAYOUT
    } else {
        &params.rules
    };
    let settle = params.effective_settle();
    let mut merged_reports = MergedReports::default();
    for &scale in scales {
        connection.call::<EmulationSetPreferences>(EmulationParams::new(
            params.window,
            before.text_scale(scale),
        ))?;
        let waited = connection.wait(&Condition::Settled, settle)?;
        if waited.end != WaitEnd::Satisfied {
            merged_reports.skip(
                scale,
                format!("the window did not settle within {settle:?}"),
            );
            continue;
        }
        let mut audit = AuditParams::new(params.window);
        audit.rules = rules.to_vec();
        let report = connection.call::<AuditScreen>(audit)?;
        match report.text_scale {
            Some(laid_out) if laid_out == scale => merged_reports.take(scale, report),
            Some(laid_out) => merged_reports.skip(
                scale,
                format!(
                    "the last frame of the window is laid out at {laid_out}: it drew none since, as \
                     a hidden window does"
                ),
            ),
            None => merged_reports.skip(
                scale,
                "the text of the window's last frame is not sized by one factor".to_owned(),
            ),
        }
    }
    Ok(merged_reports.into_report())
}

/// A defect as the first scale to name it told it.
struct Defect {
    /// Its wording without its measures ([`without_measures`]).
    kind: String,
    /// The lines that made its boxes, where the build keeps them ([`sources_of`]).
    sources: Vec<String>,
    finding: AuditFinding,
}

impl Defect {
    fn of(finding: AuditFinding) -> Self {
        Self {
            kind: without_measures(&finding.detail),
            sources: sources_of(&finding.detail).map(str::to_owned).collect(),
            finding,
        }
    }

    /// Whether `other` breaks the same rule in the same way in a box made at the same line.
    fn is_like(&self, other: &Self) -> bool {
        (self.finding.rule, &self.kind, &self.sources)
            == (other.finding.rule, &other.kind, &other.sources)
    }
}

/// The reports of the scales run so far, as one.
#[derive(Default)]
struct MergedReports {
    /// Each defect once.
    defects: Vec<Defect>,
    /// The most findings one scale left out of its report.
    truncated: u32,
    /// The rules a scale ran.
    checked: Vec<AuditRule>,
    /// The rules some scale did not run whole, each with the first scale's reason.
    not_checked: Vec<NotChecked>,
    judged: Vec<(TextScale, u32)>,
    skipped: Vec<(TextScale, String)>,
}

impl MergedReports {
    fn skip(&mut self, scale: TextScale, reason: String) {
        self.skipped.push((scale, reason));
    }

    fn take(&mut self, scale: TextScale, report: AuditReport) {
        // What the smaller scales showed is judged before this one adds to what they left open.
        self.take_findings(scale, report.findings, report.truncated);
        self.truncated = self.truncated.max(report.truncated);
        for rule in report.checked {
            if !self.checked.contains(&rule) {
                self.checked.push(rule);
            }
        }
        for mut skipped in report.not_checked {
            if !(self.not_checked.iter()).any(|known| known.rule == skipped.rule) {
                skipped.reason = format!("at {scale}: {}", skipped.reason);
                self.not_checked.push(skipped);
            }
        }
    }

    /// Adds the findings of `scale` that no smaller one told, `truncated` more left out of its
    /// report. A finding is one told before where its element breaks the same rule in the same way. A
    /// lazy list mounts other children at another scale, so one whose element is new stands for a
    /// defect of its kind made at the same line whose element this scale no longer names; one whose
    /// line is not told is kept, since it may be another.
    fn take_findings(&mut self, scale: TextScale, findings: Vec<AuditFinding>, truncated: u32) {
        let found = u32::try_from(findings.len()).unwrap_or(u32::MAX);
        (self.judged).push((scale, found.saturating_add(truncated)));
        let mut seen = vec![false; self.defects.len()];
        let mut again = |same: &dyn Fn(&Defect) -> bool| {
            let known =
                (self.defects.iter().zip(&mut seen)).find(|(defect, seen)| !**seen && same(defect));
            known.map(|(_, seen)| *seen = true).is_some()
        };
        let mut unmatched = Vec::new();
        for finding in findings {
            let new = Defect::of(finding);
            if !again(&|known| known.finding.node == new.finding.node && known.is_like(&new)) {
                unmatched.push(new);
            }
        }
        unmatched.retain(|new| new.sources.is_empty() || !again(&|known| known.is_like(new)));
        let is_open = self.truncated > 0 || !self.skipped.is_empty();
        for mut new in unmatched {
            let rule = new.finding.rule;
            if is_open || self.not_checked.iter().any(|not| not.rule == rule) {
                let _ = write!(
                    new.finding.detail,
                    "; found at the text scale {scale}, and a smaller one was not judged whole"
                );
            } else {
                new.finding.text_scale = Some(scale);
            }
            self.defects.push(new);
        }
    }

    fn into_report(self) -> AuditReport {
        let is_whole = |rule: &AuditRule| !self.not_checked.iter().any(|not| not.rule == *rule);
        let checked = self.checked.iter().copied().filter(is_whole).collect();
        let findings = self.defects.into_iter().map(|defect| defect.finding);
        let mut report = AuditReport::new(checked, findings.collect());
        report.truncated = report.truncated.saturating_add(self.truncated);
        for NotChecked { rule, reason } in self.not_checked {
            report = report.not_checked(rule, reason);
        }
        for (scale, findings) in self.judged {
            report = report.text_scale_checked(scale, findings);
        }
        for (scale, reason) in self.skipped {
            report = report.text_scale_not_checked(scale, reason);
        }
        report
    }
}
