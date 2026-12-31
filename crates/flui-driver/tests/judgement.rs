//! Which answers are checks that did not pass, and what is said of them.

use flui_driver::rows::{ROWS, unmet};
use serde_json::{Value, json};

#[test]
fn a_check_that_did_not_pass_says_why() {
    let judged = |verdict: &str| {
        let times = json!({ "p50": 4.0, "p90": 6.0, "p95": 7.5, "p99": 12.0, "max": 20.0 });
        json!({ "verdict": verdict, "median": { "frames": 3, "frame_time": times } })
    };
    let checked = |with: Value| {
        let part = json!({ "earned": 1, "of": 1, "says": "" });
        let mut report = json!({
            "score": 100, "verdict": "good", "steps": 9, "screens": 2,
            "failures": part, "speed": part, "screen": part, "memory": part,
        });
        let with = with.as_object().expect("the fields it has").clone();
        report.as_object_mut().expect("a report").extend(with);
        report
    };
    let table = [
        (
            "wait.until",
            json!({ "end": "satisfied", "frames": 2, "observation": { "revision": 4, "count": 1 } }),
            None,
        ),
        (
            "wait.until",
            json!({ "end": "unsatisfied", "frames": 1, "observation": { "revision": 4, "count": 0 } }),
            Some("the wait ended unsatisfied after 1 frame"),
        ),
        (
            "audit.screen",
            json!({ "verdict": "pass", "checked": ["unnamed"] }),
            None,
        ),
        (
            "audit.screen",
            json!({ "verdict": "fail", "checked": ["unnamed"], "truncated": 3 }),
            Some("the audit found 3 defect(s)"),
        ),
        (
            "audit.screen",
            json!({ "verdict": "cannot_verify", "checked": [] }),
            Some("the audit could not check 0 of its rules"),
        ),
        (
            "audit.text_scale",
            json!({ "verdict": "cannot_verify", "checked": ["text_cut"], "text_scales_not_checked": [
                { "scale": 1.5, "reason": "the window did not settle" },
                { "scale": 2.0, "reason": "the window did not settle" },
            ] }),
            Some("the audit could not judge the window at 2 of its text scales"),
        ),
        (
            "audit.text_scale",
            json!({ "verdict": "cannot_verify", "checked": ["text_cut"],
                "not_checked": [{ "rule": "unreachable", "reason": "at 1: a region is unread" }],
                "text_scales_not_checked": [{ "scale": 2.0, "reason": "the window did not settle" }] }),
            Some(
                "the audit could not judge the window at 1 of its text scales, nor check 1 of its \
                 rules at the others",
            ),
        ),
        (
            "app.reload",
            json!({ "outcome": "unchanged", "elapsed_ms": 4 }),
            None,
        ),
        (
            "app.reload",
            json!({ "outcome": { "failed": { "diagnostics": [], "omitted": 0 } }, "elapsed_ms": 4 }),
            Some("the build failed"),
        ),
        ("app.check", checked(json!({})), None),
        (
            "app.check",
            checked(json!({ "found": [{
                "what": "three is too many", "steps": ["tap Increment"], "is_minimal": true,
                "failed": 3, "runs": 3,
            }] })),
            Some("the check found a failure: three is too many"),
        ),
        (
            "app.check",
            checked(json!({ "cut_short": "the app did not start again" })),
            Some("the check was cut short: the app did not start again"),
        ),
        (
            "app.check",
            checked(json!({ "since": { "score": 90, "is_worse": false, "says": [] } })),
            None,
        ),
        (
            "app.check",
            checked(
                json!({ "since": { "score": 90, "is_worse": true, "says": ["new defect: x"] } }),
            ),
            Some("the check found what the last one had not: `since` names it"),
        ),
        (
            "app.explore",
            json!({ "seed": 0, "steps": 9, "launches": 1, "screens": 2, "places": 3 }),
            None,
        ),
        // A defect of a screen is told, and is no failure of the application.
        (
            "app.explore",
            json!({ "seed": 0, "steps": 9, "launches": 1, "screens": 2, "places": 3, "audits": 4,
                "defects": [{ "rule": "unnamed", "detail": "no name", "elements": 1, "is_seen_again": true }] }),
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
        (
            "references.accept",
            json!({ "project": "/app", "done": [{ "id": "00000000000000a3", "reference": "a.png" }], "failed": [] }),
            None,
        ),
        (
            "references.refuse",
            json!({ "project": "/app", "done": [{ "id": "00000000000000a3", "reference": "a.png" }], "failed": [
                { "id": "00000000000000a2", "error": { "code": "not_found", "message": "no such change", "retry": "never" } },
            ] }),
            Some("the change 00000000000000a2 was not refused: no such change"),
        ),
        (
            "references.accept",
            json!({ "project": "/app", "done": [], "failed": [
                { "id": "00000000000000a1", "error": { "code": "not_found", "message": "it is stale", "retry": "never" } },
                { "id": "00000000000000a2", "error": { "code": "not_found", "message": "no such change", "retry": "never" } },
            ] }),
            Some("the change 00000000000000a1 was not taken: it is stale, and 1 more with it"),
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
    let checks = ROWS.iter().filter(|row| {
        matches!(row.method().group(), "wait" | "audit")
            || matches!(
                row.name,
                "perf.expect"
                    | "app.reload"
                    | "app.explore"
                    | "app.check"
                    | "references.accept"
                    | "references.refuse"
            )
    });
    for row in checks {
        assert!(unmet(row.name, &Value::Null).is_some(), "{}", row.name);
    }
}
