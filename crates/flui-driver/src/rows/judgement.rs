//! Whether an answer is a check that did not pass, and why.

use flui_protocol::audit::AuditReport;
use flui_protocol::check::CheckReport;
use flui_protocol::explore::ExploreReport;
use flui_protocol::perf::PerfVerdict;
use flui_protocol::references::ReferencesOutcome;
use flui_protocol::reload::{ReloadReply, ReloadReport};
use flui_protocol::verdict::Verdict;
use flui_protocol::wait::{WaitEnd, WaitOutcome};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Why `answer`, one of `method`, is a check that did not pass, when it is one. An answer this version
/// cannot read passes nothing.
///
/// A command that checks something answers all the same when what it checks is not so: a wait that
/// ran out, an audit with findings, a build that failed. A front end whose reader branches on the
/// outcome, as a script does on an exit code, asks here.
#[must_use]
pub fn unmet(method: &str, answer: &Value) -> Option<String> {
    judge(method, answer).unwrap_or_else(|error| {
        Some(format!(
            "this version of flui does not read the answer to `{method}`: {error}"
        ))
    })
}

/// Whether `method` checks something, so that its answer may be one that did not pass.
#[must_use]
pub fn is_check(method: &str) -> bool {
    !matches!(judge(method, &Value::Null), Ok(None))
}

fn read<T: DeserializeOwned>(answer: &Value) -> serde_json::Result<T> {
    T::deserialize(answer)
}

/// The judgement of a method that checks something; an error when its answer does not read
/// as the method's.
fn judge(method: &str, answer: &Value) -> serde_json::Result<Option<String>> {
    Ok(match method {
        "wait.until" | "wait.settled" | "wait.frames" => {
            let outcome = read::<WaitOutcome>(answer)?;
            (outcome.end != WaitEnd::Satisfied).then(|| {
                let (end, frames) = (outcome.end.name(), outcome.frames);
                let unit = if frames == 1 { "frame" } else { "frames" };
                format!("the wait ended {end} after {frames} {unit}")
            })
        }
        "audit.screen" | "audit.text_scale" => {
            let report = read::<AuditReport>(answer)?;
            let found = report.findings.len() as u64 + u64::from(report.truncated);
            let (rules, scales) = (
                report.not_checked.len(),
                report.text_scales_not_checked.len(),
            );
            match report.verdict {
                Verdict::Pass => None,
                Verdict::Fail => Some(format!("the audit found {found} defect(s)")),
                _ if scales > 0 && rules > 0 => Some(format!(
                    "the audit could not judge the window at {scales} of its text scales, nor check \
                     {rules} of its rules at the others"
                )),
                _ if scales > 0 => Some(format!(
                    "the audit could not judge the window at {scales} of its text scales"
                )),
                _ => Some(format!("the audit could not check {rules} of its rules")),
            }
        }
        "references.accept" | "references.refuse" => {
            let failed = read::<ReferencesOutcome>(answer)?.failed;
            failed.first().map(|first| {
                let what = if method == "references.accept" {
                    "taken"
                } else {
                    "refused"
                };
                let more = match failed.len() - 1 {
                    0 => String::new(),
                    more => format!(", and {more} more with it"),
                };
                format!(
                    "the change {} was not {what}: {}{more}",
                    first.id, first.error.message
                )
            })
        }
        "app.reload" => match read::<ReloadReport>(answer)?.outcome {
            ReloadReply::Failed(_) => Some("the build failed".into()),
            _ => None,
        },
        "app.check" => {
            let report = read::<CheckReport>(answer)?;
            let is_worse = report.since.is_some_and(|since| since.is_worse);
            match (report.found.first(), report.cut_short) {
                (Some(found), _) => Some(format!("the check found a failure: {}", found.what)),
                (None, Some(why)) => Some(format!("the check was cut short: {why}")),
                (None, None) => is_worse.then(|| {
                    "the check found what the last one had not: `since` names it".to_owned()
                }),
            }
        }
        "app.explore" => {
            let report = read::<ExploreReport>(answer)?;
            match (report.found, report.cut_short) {
                (Some(found), _) => {
                    Some(format!("the exploration found a failure: {}", found.what))
                }
                // A run answers an error in its place; what the answer may say is judged all the same.
                (None, Some(why)) => Some(format!("the exploration was cut short: {why}")),
                (None, None) => None,
            }
        }
        "perf.expect" => {
            let verdict = read::<PerfVerdict>(answer)?.verdict;
            (verdict != Verdict::Pass)
                .then(|| format!("the budget's verdict is {}", verdict.name()))
        }
        _ => None,
    })
}
