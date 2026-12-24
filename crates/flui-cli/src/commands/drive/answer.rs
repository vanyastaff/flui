//! What `flui drive` prints of an answer, and whether the answer is a check that did not pass.

use std::io::{self, Write as _};
use std::path::Path;

use flui_driver::rows::Row;
use flui_protocol::audit::AuditReport;
use flui_protocol::explore::ExploreReport;
use flui_protocol::perf::PerfVerdict;
use flui_protocol::reload::{ReloadReport, Reloaded};
use flui_protocol::session::RunMark;
use flui_protocol::verdict::Verdict;
use flui_protocol::wait::{WaitEnd, WaitOutcome};
use flui_protocol::window::{CaptureSource, Screenshot};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::CliResult;
use crate::ui;

/// Prints `answer`, which `run` of the app gave to `row`, on standard output, the handles in it
/// written as that run's: a `drive.answer` event with `--json`, else text a person reads. `file` is
/// where the image that followed it was written.
pub(super) fn print(
    row: &Row,
    mut answer: Value,
    run: Option<RunMark>,
    file: Option<&Path>,
) -> CliResult<()> {
    if ui::is_json() {
        row.qualify(&mut answer, run);
        let mut event = json!({ "method": row.name, "result": answer });
        if let Some(file) = file {
            event["file"] = json!(file);
        }
        ui::emit("drive.answer", &event);
        return Ok(());
    }
    let said = match file.zip(read::<Screenshot>(&answer).ok()) {
        Some((file, shot)) => image_text(file, &shot),
        None => text(row, answer, run),
    };
    to_stdout(&said)
}

/// Writes `text` on standard output.
pub(super) fn to_stdout(text: &str) -> CliResult<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        // Whoever read it has what they wanted (`flui drive … | head`).
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => Ok(written?),
    }
}

/// `answer` as text: elements as their lines, anything else as indented JSON.
fn text(row: &Row, mut answer: Value, run: Option<RunMark>) -> String {
    if let Some(lines) = row.text(&answer, run, usize::MAX) {
        return lines;
    }
    row.qualify(&mut answer, run);
    let mut whole = serde_json::to_string_pretty(&answer).expect("BUG: JSON serializes");
    whole.push('\n');
    whole
}

fn read<T: DeserializeOwned>(answer: &Value) -> serde_json::Result<T> {
    T::deserialize(answer)
}

fn image_text(file: &Path, shot: &Screenshot) -> String {
    let of = match shot.source {
        CaptureSource::Presented => "what the window presents",
        _ => "the window drawn again",
    };
    let Screenshot { width, height, .. } = shot;
    format!("{}: {width} x {height} pixels of {of}\n", file.display())
}

/// Why `answer` is a check that did not pass, when it is one: the command then exits 1, so a
/// script branches on it without reading the text. An answer this version cannot read passes
/// nothing.
pub(super) fn unmet(method: &str, answer: &Value) -> Option<String> {
    judge(method, answer).unwrap_or_else(|error| {
        Some(format!(
            "this version of flui does not read the answer to `{method}`: {error}"
        ))
    })
}

/// Whether `method` checks something, so that its answer may be one that did not pass.
pub(super) fn is_check(method: &str) -> bool {
    !matches!(judge(method, &Value::Null), Ok(None))
}

/// The judgement of a method that checks something; an error when its answer does not read
/// as the method's.
fn judge(method: &str, answer: &Value) -> serde_json::Result<Option<String>> {
    Ok(match method {
        "wait.until" | "wait.settled" | "wait.frames" => {
            let outcome = read::<WaitOutcome>(answer)?;
            (outcome.end != WaitEnd::Satisfied).then(|| {
                format!(
                    "the wait ended {} after {} frames",
                    outcome.end.name(),
                    outcome.frames
                )
            })
        }
        "audit.accessibility" | "audit.screen" => {
            let report = read::<AuditReport>(answer)?;
            let found = report.findings.len() + usize::try_from(report.truncated).unwrap_or(0);
            match report.verdict {
                Verdict::Pass => None,
                Verdict::Fail => Some(format!("the audit found {found} defect(s)")),
                _ => Some(format!(
                    "the audit could not check {} of its rules",
                    report.not_checked.len()
                )),
            }
        }
        "app.reload" => match read::<ReloadReport>(answer)?.outcome {
            Reloaded::Failed(_) => Some("the build failed; the errors are above".into()),
            _ => None,
        },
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

#[cfg(test)]
mod tests {
    use super::*;
    use flui_protocol::session::Epoch;

    #[test]
    fn a_check_that_did_not_pass_says_why() {
        let judged = |verdict: &str| {
            let times = json!({ "p50": 4.0, "p90": 6.0, "p95": 7.5, "p99": 12.0, "max": 20.0 });
            json!({ "verdict": verdict, "median": { "frames": 3, "frame_time": times } })
        };
        let table = [
            (
                "wait.until",
                json!({ "end": "satisfied", "frames": 2, "observation": { "revision": 4, "count": 1 } }),
                None,
            ),
            (
                "audit.accessibility",
                json!({ "verdict": "pass", "checked": ["unnamed"] }),
                None,
            ),
            (
                "audit.accessibility",
                json!({ "verdict": "fail", "checked": ["unnamed"], "truncated": 3 }),
                Some("the audit found 3 defect(s)"),
            ),
            (
                "audit.accessibility",
                json!({ "verdict": "cannot_verify", "checked": [] }),
                Some("the audit could not check 0 of its rules"),
            ),
            (
                "app.reload",
                json!({ "outcome": "unchanged", "elapsed_ms": 4 }),
                None,
            ),
            (
                "app.reload",
                json!({ "outcome": { "failed": { "diagnostics": [], "omitted": 0 } }, "elapsed_ms": 4 }),
                Some("the build failed; the errors are above"),
            ),
            (
                "app.explore",
                json!({ "seed": 0, "steps": 9, "launches": 1, "screens": 2, "places": 3 }),
                None,
            ),
            (
                "app.explore",
                json!({ "seed": 0, "steps": 9, "launches": 4, "screens": 2, "places": 3, "found": {
                    "what": "three is too many", "steps": ["tap Increment"], "is_minimal": true,
                    "failed": 3, "runs": 3,
                } }),
                Some("the exploration found a failure: three is too many"),
            ),
            (
                "app.explore",
                json!({ "seed": 0, "steps": 1, "launches": 1, "screens": 1, "places": 1, "cut_short": "the app did not start again" }),
                Some("the exploration was cut short: the app did not start again"),
            ),
            (
                "audit.screen",
                json!({ "verdict": "fail", "checked": ["unnamed"], "findings": [
                    { "rule": "unnamed", "node": "w1/e5", "detail": "no name" },
                ] }),
                Some("the audit found 1 defect(s)"),
            ),
            ("window.list", json!({ "windows": [] }), None),
            ("perf.expect", judged("pass"), None),
            (
                "perf.expect",
                judged("fail"),
                Some("the budget's verdict is fail"),
            ),
        ];
        for (method, answer, why) in table {
            assert_eq!(unmet(method, &answer).as_deref(), why, "{method} {answer}");
        }
    }

    /// Every method that answers a judgement is judged: an answer that reads as nothing passes
    /// none of them.
    #[test]
    fn an_unreadable_answer_passes_no_check() {
        let checks = flui_driver::rows::ROWS.iter().filter(|row| {
            matches!(row.method().group(), "wait" | "audit")
                || matches!(row.name, "perf.expect" | "app.reload" | "app.explore")
        });
        for row in checks {
            assert!(unmet(row.name, &Value::Null).is_some(), "{}", row.name);
        }
    }

    /// The text `flui mcp` answers with, whole, since a shell has no context to spare; what holds
    /// no element is its JSON. Either names the run its handles are of, where a run gave it.
    #[test]
    fn elements_are_printed_as_lines_and_anything_else_as_json() {
        let button = |id: u32| {
            json!({
                "depth": 0, "id": format!("e{id}"), "role": "button", "native_role": "button",
            })
        };
        let row = |name| Row::find(name).expect("a method of the table");
        let tree = json!({
            "truncated": false, "nodes": (1..=5000).map(button).collect::<Vec<_>>(),
        });
        let run = "3k77f2m".parse::<Epoch>().expect("an epoch").mark();
        let said = text(row("window.snapshot"), tree, Some(run));
        assert_eq!(said.lines().count(), 5000);
        assert!(said.ends_with("- button [ref=e5000@7f2m]\n"));
        let ran = json!({ "via": "synthetic", "effect": { "kind": "ran" } });
        assert_eq!(
            text(row("element.tap"), ran, Some(run)),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n"
        );
        assert_eq!(
            text(row("window.list"), json!({ "windows": ["w1"] }), Some(run)),
            "{\n  \"windows\": [\n    \"w1@7f2m\"\n  ]\n}\n"
        );
        assert_eq!(
            text(row("app.process"), json!({ "pid": 7 }), None),
            "{\n  \"pid\": 7\n}\n"
        );
    }
}
