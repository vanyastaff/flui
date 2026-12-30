//! Codegen: the test a trace is written as, from traces a run left and from rows written by hand.

use std::path::Path;
use std::time::Duration;

use flui_driver::pixels::CaptureSource;
use flui_driver::protocol::input::{ActionSequence, InputSource};
use flui_driver::protocol::input_recording::REDACTED;
use flui_driver::protocol::locator::StateFilter;
use flui_driver::protocol::version::PROTOCOL_VERSION;
use flui_driver::protocol::wait::{Condition, Expectation};
use flui_driver::testing::ScriptedLane;
use flui_driver::trace::{self, CodegenOptions, Trace, TraceOptions};
use flui_driver::{
    Driver, Error, Isolation, Launch, Locator, PressKeysParams, Role, TapParams, TextMatch,
    TypeTextParams, method,
};
use serde_json::{Value, json};

use crate::fixtures::{self, Counter, Probe};
use crate::scenarios::element_of;
use crate::trace::{count, flat_screen, notes, record, tap_once, trace_dir};
use crate::waits::{holds, holds_within, is_named, meets};

/// A trace written by hand: an app of the name `app`, its text kept or redacted as `privacy`
/// says, and `rows`.
fn written(app: &str, privacy: &str, rows: &[Value]) -> Trace {
    written_at(&PROTOCOL_VERSION.to_string(), app, privacy, rows)
}

/// As [`written`], recorded at `protocol`.
fn written_at(protocol: &str, app: &str, privacy: &str, rows: &[Value]) -> Trace {
    let header = json!({
        "flui_trace": 2, "protocol": protocol, "isolation": "in_process", "started_unix_ms": 0,
        "target": { "kind": "headless", "os": "any", "app": app },
        "fidelity": { "positions": "exact" }, "privacy": privacy,
    });
    opened(&header, rows)
}

/// The trace of `header` and `rows`.
fn opened(header: &Value, rows: &[Value]) -> Trace {
    let root = tempfile::tempdir().expect("a temporary directory");
    let text = std::iter::once(header)
        .chain(rows)
        .fold(String::new(), |text, row| format!("{text}{row}\n"));
    std::fs::write(root.path().join("trace.jsonl"), text).expect("the rows");
    Trace::open(root.path()).expect("it reads")
}

/// The test codegen writes from `trace`.
fn generated(trace: &Trace) -> String {
    trace::codegen(
        trace,
        &CodegenOptions::new("generated", "Launch::headless(app)"),
    )
    .expect("a test")
}

/// The test codegen writes from `rows`, of the app `counter` that kept its text.
fn generate(rows: &[Value]) -> String {
    generated(&written("counter", "keep_text", rows))
}

fn command(seq: u64, method: &str, params: Value) -> Value {
    json!({ "command": { "seq": seq, "t_ms": 0, "method": method, "params": params } })
}

fn ok(seq: u64, value: Value) -> Value {
    json!({ "result": { "seq": seq, "t_ms": 0, "ok": value } })
}

/// The rows of the trace in `dir`, as if recorded in a window of this width, height and scale; in none it
/// names for null.
fn seen_in(dir: &Path, window: &Value) -> Trace {
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    let mut rows = rows
        .lines()
        .map(|row| serde_json::from_str::<Value>(row).expect("a row"));
    let mut header = rows.next().expect("a header");
    header["window"] = match window {
        Value::Null => Value::Null,
        of => json!({ "width": of[0], "height": of[1], "scale": of[2] }),
    };
    opened(&header, &rows.collect::<Vec<_>>())
}

/// The app's list of windows, `w5` its first and main one.
fn windows() -> [Value; 2] {
    [
        command(1, "window.list", json!({})),
        ok(1, json!({ "windows": ["w5", "w8"] })),
    ]
}

/// `windows()`, then the command `method` of `params` answered with `answer`.
fn once(method: &str, params: Value, answer: Value) -> String {
    let [list, listed] = windows();
    generate(&[list, listed, command(2, method, params), ok(2, answer)])
}

/// The statements of `test`'s scenario.
fn code(test: &str) -> Vec<&str> {
    test.lines()
        .skip_while(|line| !line.starts_with("fn "))
        .skip(1)
        .take_while(|line| *line != "}")
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect()
}

/// The names `test` imports from the testing kit.
fn of_the_kit(test: &str) -> &str {
    let mut imports = test
        .lines()
        .filter(|line| line.starts_with("use flui::testing"));
    imports.next().expect("the kit is imported")
}

/// The statements of a scenario that does nothing.
const NOTHING: [&str; 0] = [];

#[test]
fn codegen_marks_what_it_cannot_write_and_writes_the_main_window_as_the_tests_own() {
    let [list, listed] = windows();
    let plain = generate(&[
        list.clone(),
        listed.clone(),
        command(
            2,
            "element.tap",
            json!({ "target": { "locator": { "identifier": "increment", "window": "w5" } } }),
        ),
        ok(
            2,
            json!({ "via": "synthetic", "effect": { "kind": "ran" } }),
        ),
        command(
            3,
            "overlay.show_build_status",
            json!({ "window": "w5", "state": "building" }),
        ),
        ok(3, json!({})),
        json!({ "end": {} }),
    ]);
    assert!(
        plain.contains("t.tap(&find::id(\"increment\"));"),
        "{plain}"
    );
    assert!(
        !plain.contains("window.list"),
        "a read is left out: {plain}"
    );
    assert!(
        !plain.contains("overlay.show_build_status"),
        "a build status, which repeats, is left out: {plain}"
    );
    assert!(
        !plain.contains("serde_json"),
        "nothing sent as recorded: {plain}"
    );
    assert!(
        !plain.contains("Not generated") && !plain.contains("cut short"),
        "nothing left out: {plain}"
    );
    assert!(!plain.contains("let window"), "no window to name: {plain}");
    assert!(
        plain.contains(
            "use flui_driver::{Driver, Launch};\n\
             use flui::testing::scenario::{Connection, Tester, WindowSpec, find};\n"
        ),
        "only what the test uses is imported: {plain}"
    );

    let marked = generate(&[
        list,
        listed,
        command(
            2,
            "input.inject",
            json!({
                "window": "w5", "actions": { "sources": [{ "type": "text", "text": "w5" }] },
                "nothing": null,
            }),
        ),
        ok(2, json!({})),
        command(3, "session.close", json!({})),
        ok(3, json!({})),
        command(4, "pixels.check", json!({ "window": "w5", "source": "os" })),
    ]);
    assert_eq!(
        code(&marked)[..2],
        [
            "let window = t.window();",
            "call_by_name(t.connection_mut(), \"input.inject\", serde_json::json!({\"actions\": \
             {\"sources\": [{\"text\": \"w5\", \"type\": \"text\"}]}, \
             \"nothing\": null, \"window\": window})).expect(\"it is answered\");",
        ],
        "only the field the schema says holds a window is the test's own: {marked}"
    );
    assert!(
        marked.contains("// not generated: session.close (seq 3): it begins or ends a session"),
        "{marked}"
    );
    assert!(
        marked.contains("// not generated: pixels.check (seq 4)"),
        "{marked}"
    );
    assert!(
        marked.contains("//! Not generated: 2 command(s)"),
        "{marked}"
    );
    assert!(
        marked.contains("`flui` with its feature `testing`, `flui-driver`, `serde_json`."),
        "{marked}"
    );
    assert!(
        marked.contains("//! The trace was cut short"),
        "the trace has no end: {marked}"
    );
}

/// A command that did not do in the trace what its statement would claim is a comment that quotes
/// the statement: one that failed, one the trace holds no answer to, and a wait that ended
/// any way but satisfied.
#[test]
fn codegen_writes_no_statement_the_trace_does_not_bear_out() {
    let tap = json!({ "target": { "locator": { "identifier": "save" } } });
    let named = json!({ "window": "w5", "condition": { "matches": {
        "locator": { "identifier": "total" },
        "expect": { "name": { "match": "exact", "text": "Count: 9\n" } },
    } } });
    let statement = "t.tap(&find::id(\"save\"));";
    let assertion = "t.expect(&find::id(\"total\").all(), matcher::name(\"Count: 9\\n\"));";
    let [list, listed] = windows();
    let failed = |error: Value| json!({ "result": { "seq": 2, "t_ms": 0, "error": error } });
    let cases = [
        (
            "element.tap",
            &tap,
            Some(failed(
                json!({ "code": "not_actionable", "message": "covered" }),
            )),
            "it failed in the trace with `not_actionable`",
            statement,
        ),
        (
            "element.tap",
            &tap,
            Some(failed(json!({ "message": "no lane" }))),
            "it failed in the trace;",
            statement,
        ),
        (
            "element.tap",
            &tap,
            None,
            "the trace holds no answer to it",
            statement,
        ),
        (
            "element.tap",
            &tap,
            Some(ok(
                2,
                json!({ "via": "semantic", "effect": { "kind": "declined" } }),
            )),
            "the app was asked in the trace and did not do it",
            statement,
        ),
        (
            "wait.until",
            &named,
            Some(ok(2, json!({ "end": "unsatisfied" }))),
            "its `end` was `unsatisfied` in the trace, not `satisfied`",
            assertion,
        ),
        (
            "wait.until",
            &named,
            Some(ok(2, json!({ "end": "idle" }))),
            "its `end` was `idle` in the trace, not `satisfied`",
            assertion,
        ),
        (
            "wait.until",
            &named,
            Some(ok(2, json!({ "end": "some day" }))),
            "its `end` was `some day` in the trace, not `satisfied`",
            assertion,
        ),
        (
            "wait.until",
            &named,
            Some(ok(2, json!({}))),
            "its answer in the trace has no `end`",
            assertion,
        ),
    ];
    for (method, params, result, reason, quoted) in cases {
        let mut rows = vec![
            list.clone(),
            listed.clone(),
            command(2, method, params.clone()),
        ];
        rows.extend(result);
        let test = generate(&rows);
        assert_eq!(code(&test), NOTHING, "{reason}: {test}");
        let line = test
            .lines()
            .find(|line| line.starts_with("    // not generated:"))
            .expect("a marked line");
        assert!(
            line.contains(&format!("{method} (seq 2): {reason}"))
                && line.ends_with(&format!("; it would be `{quoted}`")),
            "{reason}: {line}"
        );
        assert!(
            of_the_kit(&test).ends_with("{Connection, Tester, WindowSpec};"),
            "a quoted statement imports nothing: {test}"
        );
    }

    let sent = json!({ "window": "w5", "condition": "settled" });
    let test = once("wait.until", sent, json!({ "end": "idle" }));
    assert_eq!(code(&test), NOTHING, "{test}");
    assert!(
        !test.contains("it would be") && !test.contains("`serde_json`"),
        "a statement of several lines is not quoted: {test}"
    );
}

/// A wait is an expectation of the scenario whichever form it takes: the matcher that asks the same, or the
/// condition sent as recorded and its end asserted.
#[test]
fn codegen_asserts_every_wait_it_writes() {
    let met = json!({ "end": "satisfied", "observation": { "count": 1, "matched": [] } });
    let total = json!({ "identifier": "total" });
    let matches = |expect: Value| json!({ "matches": { "locator": total, "expect": expect } });
    let text = |how: &str| json!({ "match": how, "text": "1" });
    let one = "&find::id(\"total\")";
    let assertions = [
        (json!({ "appears": total }), one, "exists()"),
        (json!({ "gone": total }), one, "gone()"),
        (
            matches(json!({ "name": text("exact") })),
            one,
            "name(\"1\")",
        ),
        (
            matches(json!({ "value": text("exact") })),
            one,
            "value(\"1\")",
        ),
        (
            matches(json!({ "value": text("contains") })),
            one,
            "value_contains(\"1\")",
        ),
        (
            matches(json!({ "description": text("exact") })),
            one,
            "description(\"1\")",
        ),
        (
            matches(json!({ "count": 3 })),
            "&find::id(\"total\").all()",
            "count(3)",
        ),
        (matches(json!("focused")), one, "focused()"),
        (
            matches(json!({ "state": { "checked": true } })),
            one,
            "checked()",
        ),
        (
            matches(json!({ "state": { "disabled": false } })),
            one,
            "enabled()",
        ),
        (
            matches(json!({ "state": { "disabled": true } })),
            one,
            "disabled()",
        ),
    ];
    for (condition, find, matcher) in assertions {
        let params = json!({ "window": "w5", "condition": condition, "timeout_ms": 700 });
        let test = once("wait.until", params, met.clone());
        assert_eq!(
            code(&test),
            [format!("t.expect({find}, matcher::{matcher});")],
            "{test}"
        );
    }

    // More than one was there, so the test does not ask for one alone; one that a pick names is one.
    let several = json!({ "end": "satisfied", "observation": { "count": 2, "matched": [] } });
    let first = json!({ "identifier": "total", "pick": "first" });
    let strict = json!({ "identifier": "total", "pick": "strict" });
    for (locator, find) in [
        (&total, "&find::id(\"total\").all()"),
        (&strict, "&find::id(\"total\").all()"),
        (
            &first,
            "&Find::from_locator(Locator::identifier(\"total\").pick(Pick::First))",
        ),
    ] {
        let params = json!({ "window": "w5", "condition": { "appears": locator } });
        let test = once("wait.until", params, several.clone());
        assert_eq!(
            code(&test),
            [format!("t.expect({find}, matcher::exists());")],
            "{test}"
        );
    }

    // A wait the tester would give up on before the trace did is sent with its own limit.
    let slow = json!({ "window": "w5", "condition": { "appears": total }, "timeout_ms": 5001 });
    let test = once("wait.until", slow, met.clone());
    assert!(
        code(&test)[1].contains("\"timeout_ms\": 5001") && !test.contains("t.expect("),
        "{test}"
    );

    let sent = [
        json!("settled"),
        json!({ "any": [{ "appears": total }, { "gone": total }] }),
        matches(json!("visible")),
        matches(json!({ "name": { "match": "contains", "text": "1" } })),
        matches(json!({ "name": { "match": "exact", "text": "1", "ignore_case": true } })),
        matches(json!({ "state": { "checked": false } })),
        matches(json!({ "state": { "checked": true, "disabled": false } })),
    ];
    for condition in sent {
        let params = json!({ "window": "w5", "condition": condition });
        let test = once("wait.until", params, met.clone());
        let lines = code(&test);
        assert_eq!(lines[0], "let window = t.window();");
        assert!(
            lines[1].starts_with("let answer = call_by_name(t.connection_mut(), \"wait.until\", "),
            "{condition}: {test}"
        );
        assert_eq!(
            lines[2..],
            ["assert_eq!(answer[\"end\"], \"satisfied\", \"{answer}\");",],
            "{condition}: {test}"
        );
    }
}

/// A call that repeats and says whether something held is an assertion too, though a read is left
/// out: a wait for the app to settle, one for its frames and an audit.
#[test]
fn codegen_asserts_every_check_that_held() {
    let checks = [
        (
            "wait.frames",
            json!({ "window": "w5", "frames": 2 }),
            "end",
            "satisfied",
            "unsatisfied",
        ),
        (
            "audit.screen",
            json!({ "window": "w5" }),
            "verdict",
            "pass",
            "cannot_verify",
        ),
    ];
    let settled = |end: &str| {
        once(
            "wait.settled",
            json!({ "window": "w5" }),
            json!({ "end": end }),
        )
    };
    assert_eq!(code(&settled("satisfied")), ["t.wait_settled();"]);
    assert_eq!(code(&settled("idle")), NOTHING);
    for (method, params, field, held, other) in checks {
        let test = once(method, params.clone(), json!({ field: held }));
        let lines = code(&test);
        assert_eq!(lines[0], "let window = t.window();");
        assert!(
            lines[1].starts_with(&format!(
                "let answer = call_by_name(t.connection_mut(), {method:?}, "
            )),
            "{test}"
        );
        assert_eq!(
            lines[2],
            format!("assert_eq!(answer[{field:?}], {held:?}, \"{{answer}}\");"),
            "{test}"
        );
        let test = once(method, params, json!({ field: other }));
        assert_eq!(code(&test), NOTHING, "{test}");
        assert!(
            test.contains(&format!(
                "// not generated: {method} (seq 2): its `{field}` was `{other}` in the trace, \
                 not `{held}`"
            )),
            "{test}"
        );
    }
}

/// A recording and a subscription have the number their start answered, which another run answers
/// anew: a stop names the one the test's own start answered, and nothing when it started none.
#[test]
fn codegen_stops_what_the_test_started() {
    let [list, listed] = windows();
    let subscribe = json!({ "events": [{ "event": "window.frame", "window": "w5" }] });
    let test = generate(&[
        list,
        listed,
        command(
            2,
            "recording.start",
            json!({ "window": "w5", "layers": ["input"] }),
        ),
        ok(2, json!({ "window": "w5", "recording": 7 })),
        command(3, "events.subscribe", subscribe.clone()),
        ok(3, json!({ "window": "w5", "subscription": 7 })),
        command(4, "events.subscribe", subscribe),
        ok(4, json!({ "window": "w5", "subscription": 8 })),
        command(
            5,
            "recording.stop",
            json!({ "window": "w5", "recording": 7 }),
        ),
        ok(5, json!({})),
        command(
            6,
            "events.unsubscribe",
            json!({ "window": "w5", "subscription": 7 }),
        ),
        ok(6, json!({})),
        // One that started before the trace did.
        command(
            7,
            "recording.stop",
            json!({ "window": "w5", "recording": 1 }),
        ),
        ok(7, json!({})),
    ]);
    let calls: Vec<&str> = code(&test)
        .into_iter()
        .filter(|line| line.contains("call_by_name"))
        .collect();
    let starts = [
        "let recording_2 = call_by_name(t.connection_mut(), \"recording.start\", ",
        "let subscription_3 = call_by_name(t.connection_mut(), \"events.subscribe\", ",
        "call_by_name(t.connection_mut(), \"events.subscribe\", ",
    ];
    for (call, start) in calls.iter().zip(starts) {
        assert!(call.starts_with(start), "{start}: {test}");
    }
    assert_eq!(
        calls[starts.len()..],
        [
            "call_by_name(t.connection_mut(), \"recording.stop\", serde_json::json!({\"recording\": \
             recording_2[\"recording\"], \"window\": window})).expect(\"it is answered\");",
            "call_by_name(t.connection_mut(), \"events.unsubscribe\", serde_json::json!({\"subscription\": \
             subscription_3[\"subscription\"], \"window\": window})).expect(\"it is answered\");",
        ],
        "{test}"
    );
    assert!(
        test.contains(
            "// not generated: recording.stop (seq 7): it stops a recording, a subscription or a \
             perf span the test does not start"
        ),
        "{test}"
    );
}

/// A window has one perf span, stopped by the window alone: a stop is written after the test's own
/// start of one, and marked when a span ran before the trace.
#[test]
fn codegen_stops_the_perf_span_the_test_started() {
    let window = json!({ "window": "w5" });
    let stop = [
        command(3, "perf.stop", window.clone()),
        ok(3, json!({ "frames": 2 })),
    ];
    let [list, listed] = windows();
    let mut rows = vec![list, listed];
    rows.extend(stop.clone());
    let test = generate(&rows);
    assert_eq!(code(&test), NOTHING, "{test}");
    assert!(
        test.contains("// not generated: perf.stop (seq 3): it stops a recording, a subscription"),
        "{test}"
    );

    let [list, listed] = windows();
    let mut rows = vec![
        list,
        listed,
        command(2, "perf.start", window),
        ok(2, json!({})),
    ];
    rows.extend(stop);
    let test = generate(&rows);
    let calls: Vec<&str> = code(&test)
        .into_iter()
        .filter(|line| line.contains("call_by_name"))
        .collect();
    assert_eq!(
        calls,
        [
            "call_by_name(t.connection_mut(), \"perf.start\", serde_json::json!({\"window\": window})).expect(\"it is answered\");",
            "call_by_name(t.connection_mut(), \"perf.stop\", serde_json::json!({\"window\": window})).expect(\"it is answered\");",
        ],
        "{test}"
    );
}

/// An answer no statement of the test reads is held by no variable, which `-D warnings` refuses.
#[test]
fn codegen_names_no_answer_the_test_does_not_use() {
    let [list, listed] = windows();
    let test = generate(&[
        list,
        listed,
        command(
            2,
            "recording.start",
            json!({ "window": "w5", "layers": ["input"] }),
        ),
        ok(2, json!({ "window": "w5", "recording": 7 })),
        command(
            3,
            "recording.stop",
            json!({ "window": "w5", "recording": 7 }),
        ),
        json!({ "result": { "seq": 3, "t_ms": 0, "error": { "code": "gone", "message": "it closed" } } }),
    ]);
    assert!(
        code(&test)[1].starts_with("call_by_name(t.connection_mut(), \"recording.start\", "),
        "{test}"
    );
    assert!(
        test.contains("// not generated: recording.stop (seq 3): it failed in the trace"),
        "{test}"
    );
}

/// The generated test sends its input to the app unless a command says otherwise, so it says when
/// the trace's went through the operating system, and when the test needs a lane for its own.
#[test]
fn a_generated_test_says_when_input_goes_through_the_system() {
    let target = json!({ "locator": { "identifier": "save" } });
    let tapped = |via: &str, params: Value| {
        once(
            "element.tap",
            params,
            json!({ "via": via, "effect": { "kind": "ran" } }),
        )
    };
    let plain = json!({ "target": target });
    let went = "//! 1 of its command(s) went through the operating system's input in the trace";
    let needs = "//! 1 of its command(s) require the operating system's input";
    let test = tapped("os", plain.clone());
    assert!(test.contains(went) && !test.contains(needs), "{test}");
    let test = tapped("synthetic", plain);
    assert!(!test.contains("operating system"), "{test}");

    let required = json!({ "target": target, "via": { "prefer": "os", "require": true } });
    let test = tapped("os", required);
    assert!(test.contains(needs) && !test.contains(went), "{test}");
    assert!(
        code(&test)[0].contains("\"via\": {\"prefer\": \"os\", \"require\": true}"),
        "it is sent as recorded: {test}"
    );

    // One that prefers the system's input goes to the app itself with no lane, whichever way the
    // trace's went.
    let preferred = json!({ "target": target, "via": { "prefer": "os" } });
    for via in ["os", "synthetic"] {
        let test = tapped(via, preferred.clone());
        assert!(
            test.contains("//! 1 of its command(s) prefer the operating system's input"),
            "{test}"
        );
        assert!(!test.contains(went) && !test.contains(needs), "{test}");
    }

    // A command the test does not send says nothing of its input.
    let test = tapped("os", json!({ "target": { "element": "w5/e4" } }));
    assert_eq!(code(&test), NOTHING, "{test}");
    assert!(!test.contains("operating system"), "{test}");
}

/// The main window is known from the first list of windows, also for a command before it.
#[test]
fn a_window_named_before_the_first_list_is_the_main_one() {
    let [list, listed] = windows();
    let release = json!({ "window": "w5" });
    let test = generate(&[
        command(0, "input.release_actions", release),
        ok(0, json!({})),
        list,
        listed,
    ]);
    assert_eq!(
        code(&test)[..2],
        [
            "let window = t.window();",
            "call_by_name(t.connection_mut(), \"input.release_actions\", \
             serde_json::json!({\"window\": window})).expect(\"it is answered\");",
        ],
        "{test}"
    );
}

/// What a trace holds reaches the test only inside a literal or, escaped, inside a comment: a name
/// that ends the line it is written on, or shows it in another order, writes no code.
#[test]
fn a_traces_text_never_becomes_code_of_the_test() {
    let evil = "a\nfn b() { std::process::exit(1) }\r//\u{202e}\u{2028}\"";
    let tap = |locator: Value| json!({ "target": { "locator": locator }, "text": evil });
    let [list, listed] = windows();
    let trace = written(
        evil,
        "keep_text",
        &[
            list,
            listed,
            command(2, evil, json!({})),
            ok(2, json!({})),
            command(
                3,
                "element.type_text",
                json!({ "target": { "locator": { "identifier": evil } }, "text": evil }),
            ),
            ok(3, json!({})),
            command(
                4,
                "element.type_text",
                tap(json!({ "identifier": evil, "role": "button" })),
            ),
            ok(4, json!({})),
            command(5, "element.tap", tap(json!({ "identifier": evil }))),
        ],
    );
    let test = generated(&trace);
    assert!(
        !test.contains(['\r', '\u{202e}', '\u{2028}']),
        "no mark that reorders or ends a line: {test:?}"
    );
    for line in test.lines().filter(|line| line.contains("exit")) {
        let line = line.trim_start();
        let literal = r#""a\nfn b() { std::process::exit(1) }\r//\u{202e}\u{2028}\"""#;
        assert!(
            line.starts_with("//") || !line.replace(literal, "").contains("exit"),
            "outside a comment only as a literal: {line}"
        );
    }
    assert_eq!(
        code(&test).len(),
        3,
        "a statement, and a call with what is asserted of it: {test}"
    );
}

/// A trace that redacted its text does not hold what was typed, so the test does not type the
/// mark in its place; what it does hold is written.
#[test]
fn codegen_does_not_type_what_a_trace_redacted() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "redacted");
    let trace = record(&mut notes(), &dir, TraceOptions::new(&dir), |driver| {
        let mut window = driver.main_window()?;
        window.act::<method::ElementTypeText>(TypeTextParams::new(
            Locator::identifier("note"),
            "hunter2",
        ))?;
        window.act::<method::ElementPressKeys>(PressKeysParams::on(
            Locator::identifier("note"),
            ["h", "u"],
        ))?;
        window
            .act::<method::ElementPressKeys>(PressKeysParams::on(
                Locator::identifier("note"),
                ["Enter"],
            ))
            .map(drop)
    });
    let test = generated(&trace);
    assert!(
        !test.contains(flui_driver::protocol::input_recording::REDACTED),
        "{test}"
    );
    assert_eq!(
        test.matches("its text was redacted").count(),
        2,
        "the text and the keys that spell it: {test}"
    );
    assert_eq!(
        code(&test)[..1],
        ["t.press_keys_on(&find::id(\"note\"), &[\"Enter\"]);"],
        "{test}"
    );
}

/// Where text is kept, the redaction mark is a character someone typed.
#[test]
fn codegen_types_the_mark_a_trace_kept() {
    let typed = flui_driver::protocol::input_recording::REDACTED;
    let test = once(
        "element.type_text",
        json!({ "target": { "locator": { "identifier": "save" } }, "text": typed }),
        json!({}),
    );
    assert!(
        code(&test)[0].ends_with(&format!(", {typed:?});")),
        "{test}"
    );
}

/// A trace names how its text went in: in place of the field's, or at the caret.
#[test]
fn codegen_types_text_as_the_trace_says() {
    let typed = |mode: Option<&str>| {
        let mut params =
            json!({ "target": { "locator": { "identifier": "save" } }, "text": "Notes" });
        if let Some(mode) = mode {
            params["mode"] = mode.into();
        }
        once("element.type_text", params, json!({}))
    };
    for mode in [None, Some("replace")] {
        let test = typed(mode);
        assert!(
            code(&test)[0].ends_with("t.type_text(&find::id(\"save\"), \"Notes\");"),
            "{mode:?}: {test}"
        );
        assert!(!test.contains("TypeMode"), "{mode:?}: {test}");
    }
    let test = typed(Some("insert"));
    assert!(
        code(&test)[0]
            .ends_with("t.type_text_with(&find::id(\"save\"), \"Notes\", TypeMode::Insert);"),
        "{test}"
    );
    assert!(of_the_kit(&test).contains("TypeMode"), "{test}");
}

/// Every gesture the tester has a verb for is written as that verb, in the recorded window where it
/// is the main one, and with its parameters; one with a parameter the call does not take is sent as
/// recorded, so that nothing it asked for is lost.
#[test]
fn codegen_writes_a_gesture_as_its_call() {
    let on_card = |more: Value| {
        let mut params = json!({ "target": { "locator": { "identifier": "card" } } });
        let fields = params.as_object_mut().expect("the parameters");
        fields.extend(more.as_object().cloned().unwrap_or_default());
        params
    };
    for (method, params, call) in [
        (
            "element.long_press",
            on_card(json!({})),
            "long_press(&find::id(\"card\"))",
        ),
        (
            "element.swipe",
            on_card(json!({ "direction": "left" })),
            "swipe(&find::id(\"card\"), Direction::Left)",
        ),
        (
            "element.fling",
            on_card(json!({ "direction": "down", "via": {} })),
            "fling(&find::id(\"card\"), Direction::Down)",
        ),
        (
            "element.drag_to",
            on_card(json!({ "to": { "locator": { "identifier": "bin" } } })),
            "drag(&find::id(\"card\"), &find::id(\"bin\"))",
        ),
        (
            "element.press_keys",
            json!({ "keys": ["Tab", "\""] }),
            "press_keys(&[\"Tab\", \"\\\"\"])",
        ),
        // As the driver sends it.
        (
            "element.press_keys",
            json!({ "window": "w5", "keys": ["Tab"], "via": {} }),
            "press_keys(&[\"Tab\"])",
        ),
    ] {
        let test = once(method, params, json!({}));
        assert_eq!(code(&test)[0], format!("t.{call};"), "{test}");
        let imports_direction = of_the_kit(&test).contains("Direction");
        assert_eq!(imports_direction, call.contains("Direction::"), "{test}");
    }
    for (method, params) in [
        ("element.long_press", on_card(json!({ "duration_ms": 900 }))),
        (
            "element.swipe",
            on_card(json!({ "direction": "left", "distance": 40.0 })),
        ),
        (
            "element.press_keys",
            json!({ "keys": ["Tab"], "via": { "prefer": "os" } }),
        ),
    ] {
        let test = once(method, params, json!({}));
        assert!(
            test.contains(&format!("call_by_name(t.connection_mut(), \"{method}\", ")),
            "{test}"
        );
    }
}

/// A command of an older protocol can mean something else now, so the test says which one its
/// trace was recorded at.
#[test]
fn a_generated_test_says_when_its_trace_is_of_an_older_protocol() {
    let at = |protocol: &str| generated(&written_at(protocol, "counter", "keep_text", &[]));
    for older in ["0.41", "0.28", "not a version"] {
        let test = at(older);
        assert!(
            test.contains(&format!("//! The trace was recorded at protocol {older}, ")),
            "{test}"
        );
    }
    let test = at(&PROTOCOL_VERSION.to_string());
    assert!(!test.contains("recorded at protocol"), "{test}");
}

/// A handle is the recorded run's: a command that names an element by one, or acts in a window
/// other than the main one, is marked rather than sent to whatever the test's run gives it.
#[test]
fn codegen_sends_no_handle_of_the_recorded_run() {
    let locator = |window: &str| json!({ "identifier": "save", "window": window });
    let wait = |window: &str| json!({ "window": window, "condition": { "gone": locator(window) } });
    let foreign = [
        (
            "element.tap",
            json!({ "target": { "element": "w5/e4" } }),
            json!({}),
        ),
        (
            "element.tap",
            json!({ "target": { "locator": locator("w8") } }),
            json!({}),
        ),
        (
            "element.tap",
            json!({ "target": { "locator": { "identifier": "save", "within": locator("w8") } } }),
            json!({}),
        ),
        ("wait.until", wait("w8"), json!({ "end": "satisfied" })),
        (
            "input.release_actions",
            json!({ "window": "w8" }),
            json!({ "keys": [] }),
        ),
    ];
    for (method, params, answer) in foreign {
        let test = once(method, params.clone(), answer);
        assert_eq!(code(&test), NOTHING, "{params}: {test}");
        assert!(
            test.contains(&format!(
                "// not generated: {method} (seq 2): it names an element, a window or a dialog by the \
                 recorded run's handle"
            )),
            "{params}: {test}"
        );
    }

    // The main window is the first of the last list the app answered.
    let tap = |window: &str| json!({ "target": { "locator": locator(window) } });
    let [list, listed] = windows();
    let test = generate(&[
        list,
        listed,
        command(2, "element.tap", tap("w5")),
        ok(2, json!({})),
        command(3, "window.list", json!({})),
        ok(3, json!({ "windows": ["w8"] })),
        command(4, "element.tap", tap("w8")),
        ok(4, json!({})),
        command(5, "element.tap", tap("w5")),
        ok(5, json!({})),
    ]);
    let statement = "t.tap(&find::id(\"save\"));";
    assert_eq!(code(&test), [statement, statement]);
    assert!(test.contains("// not generated: element.tap (seq 5)"));
}

/// An element acted on by its handle is written by the locator the trace holds beside it, in the
/// main window alone: the header's until the app lists its windows. One the trace holds redacted, or
/// not at all, is marked.
#[test]
fn codegen_names_an_element_by_the_locator_its_trace_holds() {
    let button =
        |name: &str| json!({ "role": "button", "name": { "match": "exact", "text": name } });
    let aimed = |method: &str, params: Value, locators: Value| {
        let mut row = command(1, method, params);
        row["command"]["locators"] = locators;
        row
    };
    let of = |privacy: &str, row: Value| {
        let root = tempfile::tempdir().expect("a temporary directory");
        let header = json!({
            "flui_trace": 2, "protocol": PROTOCOL_VERSION.to_string(), "isolation": "in_process",
            "started_unix_ms": 0, "target": { "kind": "headless", "os": "any", "app": "counter" },
            "window": { "id": "w5", "width": 800.0, "height": 600.0, "scale": 1.0 },
            "fidelity": { "positions": "exact" }, "privacy": privacy,
        });
        let text = format!("{header}\n{row}\n{}\n", ok(1, json!({})));
        std::fs::write(root.path().join("trace.jsonl"), text).expect("the rows");
        generated(&Trace::open(root.path()).expect("it reads"))
    };
    let kept = |method: &str, params: Value, locators: Value| {
        of("keep_text", aimed(method, params, locators))
    };

    let test = kept(
        "element.tap",
        // As the command line sends it.
        json!({ "target": { "element": "w5/e4" }, "via": {} }),
        json!({ "/target": button("Save") }),
    );
    assert_eq!(code(&test)[0], "t.tap(&find::button(\"Save\"));");
    let test = kept(
        "element.drag_to",
        json!({ "target": { "element": "w5/e4" }, "to": { "element": "w5/e7" } }),
        json!({ "/target": button("Card"), "/to": { "identifier": "bin" } }),
    );
    assert_eq!(
        code(&test)[0],
        "t.drag(&find::button(\"Card\"), &find::id(\"bin\"));"
    );

    let by_handle = "it names an element, a window or a dialog by the recorded run's handle";
    let marked = [
        // Another window's element, which the main window does not have.
        (
            kept(
                "element.tap",
                json!({ "target": { "element": "w8/e4" } }),
                json!({ "/target": button("Save") }),
            ),
            by_handle,
        ),
        // One of the two has no locator.
        (
            kept(
                "element.drag_to",
                json!({ "target": { "element": "w5/e4" }, "to": { "element": "w5/e7" } }),
                json!({ "/target": button("Card") }),
            ),
            by_handle,
        ),
        (
            of(
                "redact",
                aimed(
                    "element.tap",
                    json!({ "target": { "element": "w5/e4" } }),
                    json!({ "/target": button(REDACTED) }),
                ),
            ),
            "its text was redacted, so the trace does not hold it; record with `keep_text`",
        ),
    ];
    for (test, reason) in marked {
        assert_eq!(code(&test), NOTHING, "{test}");
        assert!(test.contains(reason), "{reason}: {test}");
    }
}

/// An element is found by the function of `find` that says its locator, and by the locator's builder where
/// none does, criterion for criterion.
#[test]
fn codegen_writes_a_locator_as_the_find_that_says_it() {
    let exact = |text: &str| json!({ "match": "exact", "text": text });
    let written = [
        (json!({ "identifier": "a" }), "find::id(\"a\")"),
        (json!({ "name": exact("Save") }), "find::text(\"Save\")"),
        (
            json!({ "role": "button", "name": exact("Save"), "window": "w5" }),
            "find::button(\"Save\")",
        ),
        (json!({ "role": "list" }), "find::role(Role::List)"),
        (json!({ "root": true }), "find::root()"),
        (
            json!({ "name": { "match": "prefix", "text": "Count:" } }),
            "Find::from_locator(Locator::default().name_matching(TextMatch::prefix(\"Count:\")))",
        ),
        (
            json!({ "identifier": "a", "name": exact("Save"), "window": "w5" }),
            "Find::from_locator(Locator::identifier(\"a\").name(\"Save\"))",
        ),
        (
            json!({ "role": "button", "name": { "match": "contains", "text": "ave", "ignore_case": true } }),
            "Find::from_locator(Locator::role(Role::Button)\
             .name_matching(TextMatch::contains(\"ave\").ignoring_case()))",
        ),
        (
            json!({ "value": exact("1"), "description": exact("one") }),
            "Find::from_locator(Locator::default()\
             .value(TextMatch::exact(\"1\")).description(TextMatch::exact(\"one\")))",
        ),
        (
            json!({ "role": "button", "pick": { "nth": 2 } }),
            "Find::from_locator(Locator::role(Role::Button).pick(Pick::Nth(2)))",
        ),
        (
            json!({
                "role": "button",
                "within": { "root": true },
                "has": { "name": exact("Save"), "pick": "last" },
            }),
            "find::role(Role::Button).within(find::root())\
             .has(Find::from_locator(Locator::named(\"Save\").pick(Pick::Last)))",
        ),
        // The whole of what no find says is one locator, its relations among it.
        (
            json!({ "role": "button", "pick": "first", "within": { "root": true } }),
            "Find::from_locator(Locator::role(Role::Button).within(Locator::root()).pick(Pick::First))",
        ),
    ];
    let tap = |locator: &Value| {
        once(
            "element.tap",
            json!({ "target": { "locator": locator } }),
            json!({}),
        )
    };
    for (locator, find) in &written {
        let test = tap(locator);
        assert_eq!(code(&test), [format!("t.tap(&{find});")], "{test}");
        let imports: Vec<&str> = of_the_kit(&test)
            .split(|c: char| !c.is_alphanumeric())
            .collect();
        for name in ["Find", "Locator", "Pick", "Role", "TextMatch", "find"] {
            assert_eq!(
                imports.contains(&name),
                find.contains(&format!("{name}::")),
                "{name} is imported when it is used: {test}"
            );
        }
    }
    // What the builder does not write is sent as recorded, criterion for criterion as well.
    let sent = [
        json!({}),
        json!({ "state": { "checked": true } }),
        json!({ "identifier": "a", "role": "button" }),
        json!({ "root": true, "identifier": "a" }),
        json!({ "role": "button", "within": { "state": { "checked": true } } }),
    ];
    for locator in &sent {
        let test = tap(locator);
        assert!(
            code(&test)[0]
                .starts_with("let answer = call_by_name(t.connection_mut(), \"element.tap\", "),
            "{locator}: {test}"
        );
        assert!(
            test.contains("use flui_driver::{Driver, Launch, call_by_name};\n")
                && of_the_kit(&test).ends_with("{Connection, Tester, WindowSpec};"),
            "{locator}: {test}"
        );
    }
}

/// A field another version of the protocol has would be passed over as the test sends it, and the element found,
/// or what is done to it, would be another: the command is marked, wherever in it the field is.
#[test]
fn codegen_sends_no_field_the_protocol_does_not_have() {
    let target = json!({ "locator": { "identifier": "a" } });
    let later = json!({ "locator": { "identifier": "a", "a_later_criterion": 1 } });
    let text = json!([{ "type": "text", "text": "x", "later": true }]);
    for (method, params) in [
        ("element.tap", json!({ "target": later })),
        ("element.tap", json!({ "target": target, "later": 1 })),
        (
            "element.tap",
            json!({ "target": { "locator": { "identifier": "a" }, "later": 1 } }),
        ),
        (
            "element.tap",
            json!({ "target": { "locator": {
                "name": { "match": "exact", "text": "Save", "later": 1 },
            } } }),
        ),
        (
            "element.tap",
            json!({ "target": target, "via": { "prefer": "synthetic", "later": 1 } }),
        ),
        // A field of another kind of source than the one it is given for.
        (
            "input.inject",
            json!({ "window": "w5", "actions": { "sources": [
                { "type": "text", "text": "x", "id": "k" },
            ] } }),
        ),
        (
            "wait.until",
            json!({ "window": "w5", "condition": { "appears": later["locator"] } }),
        ),
        (
            "input.inject",
            json!({ "window": "w5", "actions": { "sources": text } }),
        ),
    ] {
        let test = once(method, params.clone(), json!({ "end": "satisfied" }));
        assert_eq!(code(&test), NOTHING, "{params}: {test}");
        assert!(
            test.contains("a field of its parameters is not this protocol's"),
            "{params}: {test}"
        );
    }
}

/// The scenario is fixed to the window the trace was recorded in, and the file says so where the trace names
/// none, or one that cannot be.
#[test]
fn a_generated_test_asks_for_the_window_of_its_trace() {
    let ratio =
        |scale: &str| format!(".scale(DevicePixelRatio::try_new({scale}).expect(\"a ratio\"))");
    let usual = "WindowSpec::new(800, 600)".to_owned();
    let table = [
        (
            json!([390, 844, 3]),
            format!("WindowSpec::new(390, 844){}", ratio("3.0")),
            true,
        ),
        (
            json!([640.4, 480, 1]),
            "WindowSpec::new(640, 480)".to_owned(),
            true,
        ),
        (json!([640, 480, 0]), usual.clone(), false),
        (json!([640, 480, 100]), usual.clone(), false),
        (json!([0, 480, 1]), usual.clone(), false),
        (json!([640, 70_000, 1]), usual.clone(), false),
        (Value::Null, usual, false),
    ];
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "shown");
    let mut driver =
        Driver::launch(Launch::headless(fixtures::counter)).expect("the counter starts");
    record(&mut driver, &dir, TraceOptions::new(&dir), tap_once);
    for (window, spec, is_named) in table {
        let trace = seen_in(&dir, &window);
        for options in [
            CodegenOptions::new("shown", "app()"),
            CodegenOptions::mounted("shown", "app"),
        ] {
            let test = trace::codegen(&trace, &options).expect("a test");
            assert!(test.contains(&format!("{spec},\n")), "{window}: {test}");
            assert_eq!(
                test.contains("//! The trace names no window a test can ask for"),
                !is_named,
                "{window}: {test}"
            );
            assert_eq!(
                of_the_kit(&test).contains("DevicePixelRatio"),
                spec.contains("DevicePixelRatio"),
                "{test}"
            );
        }
    }
}

/// A test in memory has no operating system to send input through: what requires it is marked, and nothing
/// tells of a lane it cannot be given.
#[test]
fn a_test_in_memory_sends_nothing_through_the_system() {
    let [list, listed] = windows();
    let tap = |seq: u64, via: Value| {
        let target = json!({ "locator": { "identifier": "save" } });
        command(seq, "element.tap", json!({ "target": target, "via": via }))
    };
    let trace = written(
        "counter",
        "keep_text",
        &[
            list,
            listed,
            tap(2, json!({ "prefer": "os", "require": true })),
            ok(2, json!({ "via": "os" })),
            tap(3, json!({ "prefer": "os" })),
            ok(3, json!({ "via": "os" })),
        ],
    );
    let options = CodegenOptions::mounted("saves", "app");
    let test = trace::codegen(&trace, &options).expect("a test");
    assert!(
        test.contains("element.tap (seq 2): it requires the operating system's input"),
        "{test}"
    );
    assert_eq!(code(&test), ["t.tap(&find::id(\"save\"));"], "{test}");
    assert!(
        !test.contains("lane") && test.contains("//! 1 of its command(s) went through"),
        "{test}"
    );
    let launched = generated(&trace);
    assert!(launched.contains("Driver::with_lane"), "{launched}");
}

/// Codegen writes a call that does not repeat and leaves out one that does (ADR-0421 §4): a
/// `recording.start`, which makes a recording a later stop names, is sent as recorded, and the
/// read before it is left out.
#[test]
fn codegen_writes_a_call_that_does_not_repeat() {
    let test = once(
        "recording.start",
        json!({ "window": "w5", "layers": ["input"] }),
        json!({}),
    );
    assert!(
        test.contains("call_by_name(t.connection_mut(), \"recording.start\""),
        "a start, which does not repeat, is written: {test}"
    );
    assert!(
        !test.contains("window.list"),
        "a read, which repeats, is left out: {test}"
    );
}

/// A call the builders cannot write is sent as it was recorded, and imports nothing a builder of it
/// would have named.
#[test]
fn codegen_imports_only_what_the_test_names() {
    let test = once(
        "wait.until",
        json!({ "window": "w5", "condition": { "matches": {
            "locator": { "role": "button", "within": {} },
            "expect": { "name": { "match": "exact", "text": "Save" } },
        } } }),
        json!({ "end": "satisfied" }),
    );
    assert!(
        test.contains("call_by_name(t.connection_mut(), \"wait.until\""),
        "{test}"
    );
    assert!(
        of_the_kit(&test).ends_with("{Connection, Tester, WindowSpec};"),
        "{test}"
    );
}

/// A recorded drag has more moves than `json!` takes in one list, and a number past an `i32` is
/// no integer literal without its type: the call is written so that it compiles.
#[test]
fn codegen_writes_a_long_drag_and_a_large_number_as_rust_that_compiles() {
    let drag = |moves: u64| {
        let actions: Vec<Value> = (0..moves)
            .map(|x| json!({ "to": { "x": x, "y": 0.5 }, "type": "move" }))
            .collect();
        let params = json!({
            "window": "w5",
            "actions": { "sources": [{ "type": "pointer", "id": "m", "actions": actions }] },
        });
        let test = once("input.perform_actions", params, json!({}));
        let call = code(&test)
            .into_iter()
            .find(|line| line.contains("call_by_name"));
        call.unwrap_or_else(|| panic!("it is sent: {test}"))
            .to_owned()
    };
    let short = drag(16);
    assert!(
        short.contains("\"actions\": [{\"to\": {\"x\": 0, \"y\": 0.5}, \"type\": \"move\"}, {"),
        "{short}"
    );
    let long = drag(200);
    assert!(
        long.contains("\"actions\": vec![serde_json::json!({\"to\": {\"x\": 0, "),
        "{long}"
    );
    assert_eq!(long.matches("serde_json::json!({\"to\"").count(), 200);

    let paused = |ms: u64| {
        let pause = json!([{ "duration_ms": ms, "type": "pause" }]);
        once(
            "input.perform_actions",
            json!({
                "window": "w5",
                "actions": { "sources": [{ "type": "keys", "id": "k", "actions": pause }] },
            }),
            json!({}),
        )
    };
    let largest = u64::from(i32::MAX.unsigned_abs());
    for (ms, written) in [
        (largest, "\"duration_ms\": 2147483647,".to_owned()),
        (largest + 1, "\"duration_ms\": 2147483648_i64,".to_owned()),
        (u64::MAX, format!("\"duration_ms\": {}_u64,", u64::MAX)),
    ] {
        let test = paused(ms);
        assert!(test.contains(&written), "{written}: {test}");
    }
}

/// Parameters nested past what `json!` takes would not compile, so the call is marked.
#[test]
fn codegen_marks_a_call_nested_deeper_than_the_macro_takes() {
    let tap = |depth: usize| {
        // A state has no builder, so the locator is sent as recorded.
        let innermost = json!({ "state": { "checked": true } });
        let locator = (0..depth).fold(
            innermost,
            |within, _| json!({ "role": "button", "within": within }),
        );
        once(
            "element.tap",
            json!({ "target": { "locator": locator } }),
            json!({}),
        )
    };
    let test = tap(4);
    assert!(
        code(&test)[0]
            .starts_with("let answer = call_by_name(t.connection_mut(), \"element.tap\", "),
        "{test}"
    );
    let test = tap(16);
    assert_eq!(code(&test), NOTHING, "{test}");
    assert!(
        test.contains(
            "// not generated: element.tap (seq 2): its parameters are nested deeper or wider \
             than `serde_json::json!` takes"
        ),
        "{test}"
    );
}

/// Codegen reads a row's parameters before it writes the call (ADR-0421 §4): a recorded read whose
/// parameters this protocol no longer reads is left out, as any read is, and a recorded start or
/// wait whose parameters it does not read is marked, never sent as recorded to fail on them.
#[test]
fn codegen_does_not_send_a_call_whose_recorded_parameters_are_not_this_protocols() {
    let [list, listed] = windows();
    let test = generate(&[
        list,
        listed,
        command(2, "inspect.layer_tree", json!({ "window": 7 })),
        ok(2, json!({})),
        command(
            3,
            "recording.start",
            json!({ "window": "w5", "layers": "input" }),
        ),
        ok(3, json!({})),
        command(
            4,
            "wait.until",
            json!({ "window": "w5", "condition": "a_later_condition" }),
        ),
        ok(4, json!({ "end": "satisfied" })),
    ]);
    assert!(
        !test.contains("inspect.layer_tree"),
        "a read is left out whatever its parameters: {test}"
    );
    assert_eq!(
        code(&test),
        NOTHING,
        "parameters this protocol does not read are not sent: {test}"
    );
    for marked in ["recording.start (seq 3)", "wait.until (seq 4)"] {
        assert!(
            test.contains(&format!(
                "// not generated: {marked}: its recorded parameters are not this protocol's"
            )),
            "it is marked where it was sent: {test}"
        );
    }
    assert!(test.contains("//! Not generated: 2 command(s)"), "{test}");
}

/// The label of a command is written where a command was done: a call that carried one beside another
/// action did something else, and is sent as it was recorded. The test holds of each act on an element sent so
/// that it was done, whichever act it is.
#[test]
fn codegen_writes_a_label_for_the_action_that_reads_one() {
    let done = |action: &str| {
        let target = json!({ "locator": { "identifier": "row" } });
        let params = json!({ "target": target, "action": action, "command": "Archive" });
        once(
            "element.perform_action",
            params,
            json!({ "path": "semantic" }),
        )
    };
    let [command, other] = ["command", "invoke"].map(done);
    let done_or_fails = "assert_ne!(answer[\"effect\"][\"kind\"], \"declined\", \"{answer}\");";
    assert!(
        command.contains("t.command(&find::id(\"row\"), \"Archive\");"),
        "{command}"
    );
    assert!(!other.contains("t.command("), "{other}");
    assert!(
        other.contains("let answer = call_by_name(t.connection_mut(), \"element.perform_action\"")
            && other.contains(done_or_fails),
        "{other}"
    );
    let target = json!({ "locator": { "identifier": "row" } });
    let by_its_action =
        json!({ "target": target, "via": { "prefer": "semantic", "require": true } });
    let tapped = once("element.tap", by_its_action, json!({ "via": "semantic" }));
    assert!(
        tapped.contains("let answer = call_by_name(t.connection_mut(), \"element.tap\"")
            && tapped.contains(done_or_fails),
        "{tapped}"
    );
}

#[test]
fn a_generated_tests_name_is_one_a_function_can_have() {
    let trace = written("counter", "keep_text", &[]);
    for name in [
        "not a name",
        "",
        "1st",
        "_",
        "fn",
        "try",
        "gen",
        "naïve",
        "call_by_name",
        "each",
        "t",
    ] {
        let refused = trace::codegen(&trace, &CodegenOptions::new(name, "x"));
        assert!(
            matches!(refused, Err(Error::InvalidArgument { .. })),
            "`{name}`: {refused:?}"
        );
    }
    let named_app = [
        (CodegenOptions::mounted("app", "app"), false),
        (CodegenOptions::mounted("app", "self::app"), false),
        (CodegenOptions::new("app", "Launch::headless(app)"), false),
        (
            CodegenOptions::new("app", "Launch::headless(|| app())"),
            false,
        ),
        (CodegenOptions::mounted("app", "shop::app"), true),
        (CodegenOptions::mounted("app", "my_app"), true),
        (
            CodegenOptions::new("app", "Launch::cargo_example(\"app\")"),
            true,
        ),
        (
            CodegenOptions::new("app", "Launch::headless(shop::app)"),
            true,
        ),
    ];
    for (options, may) in named_app {
        let test = trace::codegen(&trace, &options);
        assert_eq!(test.is_ok(), may, "{options:?}: {test:?}");
    }
    for name in ["_1", "tap_1", "union", "Fn", "app", "expect"] {
        let test = trace::codegen(&trace, &CodegenOptions::new(name, "x")).expect(name);
        assert!(
            test.contains(&format!("fn {name}<C: Connection>(")),
            "{test}"
        );
        assert!(
            test.contains("use flui_driver::Driver;\n"),
            "it launches with no `Launch`: {test}"
        );
    }
}

#[test]
fn codegen_writes_the_checked_in_test_from_a_trace() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "generated");
    let (lane, _) = ScriptedLane::new(Isolation::InProcess);
    let mut driver = Driver::launch(
        Launch::headless(|| Counter {
            probe: Probe::default(),
        })
        .name("counter")
        .window_size(640, 480),
    )
    .expect("the headless app starts")
    .with_lane(lane.screen(flat_screen))
    .expect("the lane");
    let trace = record(
        &mut driver,
        &dir,
        TraceOptions::new(&dir).keep_text(true),
        |driver| {
            tap_once(driver)?;
            let button = Locator::role(Role::Button).name("Increment");
            let mut enabled = StateFilter::default();
            enabled.disabled = Some(false);
            holds(driver, meets(button.clone(), Expectation::State(enabled)))?;
            driver
                .main_window()?
                .act::<method::ElementTap>(TapParams::new(button.within(Locator::root())))?;
            // A wait no assertion sends, whose end the test asserts.
            let appears = Condition::Appears(
                Locator::default().name_matching(TextMatch::prefix("count: 2").ignoring_case()),
            );
            driver
                .main_window()?
                .wait_until(appears, Duration::from_secs(1))?;
            // A wait that is not met, which the test does not assert.
            holds_within(
                driver,
                is_named(count(), "Count: 9"),
                Duration::from_millis(100),
            )
            .expect_err("the count is 2");
            // A pixel command, which codegen marks rather than drops.
            driver.main_window()?.capture(CaptureSource::Os)?;
            // A recording the run starts and stops, whose number is the run's own.
            let window = driver.main_window()?.id();
            let recorded = driver.call_value(
                "recording.start",
                json!({ "window": window, "layers": ["input"] }),
            )?;
            // A path longer than `json!` takes in one list.
            let moves: Vec<Value> = (0..20)
                .map(|x| json!({ "type": "move", "to": { "x": x, "y": 1.5 } }))
                .collect();
            driver.call_value(
                "input.perform_actions",
                json!({ "window": window, "actions": { "sources": [
                    { "type": "pointer", "id": "mouse", "actions": moves },
                ] } }),
            )?;
            driver.call_value(
                "recording.stop",
                json!({ "window": window, "recording": recorded["recording"] }),
            )?;
            driver.call_value("wait.settled", json!({ "window": window }))?;
            // A handle, as an agent that read the tree acts by: the test finds the element.
            let button = Locator::identifier("increment").within(Locator::root());
            let button = element_of(driver, button)?;
            driver
                .main_window()?
                .act::<method::ElementTap>(TapParams::new(button))?;
            // Text with a control character, sent as recorded: the generated literal compiles.
            driver
                .main_window()?
                .perform(ActionSequence::new(vec![InputSource::Text {
                    text: "\u{1}".into(),
                }]))
                .map(drop)
        },
    );
    // The same scenario, in the app the driver launches and in the test's own process.
    let name = "a_generated_test_taps_the_counter";
    // Each in a window that is not the usual one, whose size and scale it has to say.
    let phone = seen_in(&dir, &json!([390, 844, 3]));
    let launch = "Launch::headless(crate::fixtures::counter).window_size(640, 480)";
    for (trace, options, file) in [
        (
            &trace,
            CodegenOptions::new(name, launch),
            "tests/trace_generated.rs",
        ),
        (
            &phone,
            CodegenOptions::mounted(name, "crate::fixtures::counter"),
            "tests/trace_generated_mounted.rs",
        ),
    ] {
        let written = trace::codegen(trace, &options.kit("flui_testing")).expect("a test");
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        if std::env::var_os("FLUI_OVERWRITE").is_some() {
            std::fs::write(&golden, &written).expect("the generated test");
        }
        let expected = std::fs::read_to_string(&golden).expect("the generated test");
        assert_eq!(
            written, expected,
            "{file} is this trace's codegen, compiled and run as a test of this suite; \
             FLUI_OVERWRITE=1 rewrites it"
        );
    }
}
