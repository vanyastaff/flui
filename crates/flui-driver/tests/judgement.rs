//! Which answers are checks that did not pass, and what is said of them.

use flui_driver::rows::{ROWS, unmet};
use serde_json::{Value, json};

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
            "app.reload",
            json!({ "outcome": "unchanged", "elapsed_ms": 4 }),
            None,
        ),
        (
            "app.reload",
            json!({ "outcome": { "failed": { "diagnostics": [], "omitted": 0 } }, "elapsed_ms": 4 }),
            Some("the build failed"),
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
            || matches!(row.name, "perf.expect" | "app.reload" | "app.explore")
    });
    for row in checks {
        assert!(unmet(row.name, &Value::Null).is_some(), "{}", row.name);
    }
}
