//! What `flui drive` prints of an answer, and whether the answer is a check that did not pass.

use std::io::{self, Write as _};
use std::path::Path;

use flui_protocol::audit::AuditReport;
use flui_protocol::locator::Matches;
use flui_protocol::perf::PerfVerdict;
use flui_protocol::reload::{ReloadReport, Reloaded};
use flui_protocol::tree::{Tree, outline};
use flui_protocol::verdict::Verdict;
use flui_protocol::wait::{WaitEnd, WaitOutcome};
use flui_protocol::window::{CaptureSource, Screenshot};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::CliResult;
use crate::ui;

/// Prints `answer` of `method` on standard output: a `drive.answer` event with `--json`, else
/// text a person reads. `file` is where the image that followed it was written.
pub(super) fn print(method: &str, answer: &Value, file: Option<&Path>) -> CliResult<()> {
    if ui::is_json() {
        let mut event = json!({ "method": method, "result": answer });
        if let Some(file) = file {
            event["file"] = json!(file);
        }
        ui::emit("drive.answer", &event);
        return Ok(());
    }
    let said = match file.zip(read::<Screenshot>(answer).ok()) {
        Some((file, shot)) => image_text(file, &shot),
        None => text(method, answer),
    };
    let mut out = io::stdout().lock();
    match out.write_all(said.as_bytes()).and_then(|()| out.flush()) {
        // Whoever read it has what they wanted (`flui drive … | head`).
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => Ok(written?),
    }
}

/// `answer` as text: a tree as its outline, the matches of a locator a line each, anything else
/// as indented JSON.
fn text(method: &str, answer: &Value) -> String {
    let brief = match method {
        "window.snapshot" => read::<Tree>(answer).ok().map(|tree| tree_text(&tree)),
        "element.locate" => read::<Matches>(answer)
            .ok()
            .map(|found| matches_text(&found)),
        _ => None,
    };
    brief.unwrap_or_else(|| {
        let mut whole = serde_json::to_string_pretty(answer).expect("BUG: JSON serializes");
        whole.push('\n');
        whole
    })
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

fn tree_text(tree: &Tree) -> String {
    let mut text = outline(&tree.roots);
    if tree.truncated {
        text.push_str(
            "(some elements were left out: read one of the elements above with --root, or more \
             with --max-nodes)\n",
        );
    }
    for diagnostic in &tree.diagnostics {
        let read = serde_json::to_string(diagnostic).expect("BUG: a diagnostic serializes");
        text.extend(["(the published tree is wrong: ", &read, ")\n"]);
    }
    text
}

fn matches_text(found: &Matches) -> String {
    let mut text = String::new();
    for one in &found.matches {
        // The handle an action takes comes first; the outline's line says what it is.
        let line = outline(std::slice::from_ref(&one.node));
        let line = line.trim_start_matches("- ").trim_end();
        text.extend([one.element.to_string().as_str(), " ", line, "\n"]);
    }
    if found.omitted > 0 {
        text.extend(["(", &found.omitted.to_string(), " more)\n"]);
    } else if found.matches.is_empty() {
        text.push_str("(no element matches)\n");
    }
    text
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
        let checks = super::super::row::ROWS.iter().filter(|row| {
            matches!(row.method().group(), "wait" | "audit")
                || matches!(row.name, "perf.expect" | "app.reload")
        });
        for row in checks {
            assert!(unmet(row.name, &Value::Null).is_some(), "{}", row.name);
        }
    }

    #[test]
    fn a_tree_and_the_matches_of_a_locator_are_read_as_lines() {
        let node = |id: &str, name: &str| json!({ "id": id, "role": "button", "native_role": "button", "name": name });
        assert_eq!(
            text(
                "window.snapshot",
                &json!({ "roots": [node("e1", "Save")], "count": 1, "truncated": true })
            ),
            "- button \"Save\" [ref=e1]\n(some elements were left out: read one of the elements \
             above with --root, or more with --max-nodes)\n"
        );
        assert_eq!(
            text(
                "element.locate",
                &json!({
                    "matches": [{ "element": "w2/e1", "revision": 3, "node": node("e1", "Save") }],
                    "omitted": 2,
                })
            ),
            "w2/e1 button \"Save\" [ref=e1]\n(2 more)\n"
        );
        assert_eq!(
            text("element.locate", &json!({ "matches": [] })),
            "(no element matches)\n"
        );
        assert_eq!(
            text(
                "window.snapshot",
                &json!({
                    "roots": [node("e1", "Save")],
                    "count": 1,
                    "truncated": false,
                    "diagnostics": [
                        { "kind": "duplicate_identifier", "identifier": "a", "parent": "e1", "elements": [] },
                    ],
                })
            ),
            "- button \"Save\" [ref=e1]\n(the published tree is wrong: \
             {\"kind\":\"duplicate_identifier\",\"identifier\":\"a\",\"parent\":\"e1\",\
             \"elements\":[]})\n"
        );
        let one = json!({ "element": "w2/e1", "revision": 3, "node": node("e1", "Save") });
        assert_eq!(
            text("element.locate", &json!({ "matches": [one], "omitted": 1 })),
            "w2/e1 button \"Save\" [ref=e1]\n(1 more)\n"
        );
        assert_eq!(
            text("element.locate", &json!({ "matches": [one] })),
            "w2/e1 button \"Save\" [ref=e1]\n"
        );
        assert_eq!(
            text("window.list", &json!({ "windows": ["w1"] })),
            "{\n  \"windows\": [\n    \"w1\"\n  ]\n}\n"
        );
    }
}
