//! What `flui drive trace show` prints of a trace, which needs no app: here one written by hand.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The names of the evidence files, by what they hold.
const BEFORE: &str =
    "evidence/1111111111111111111111111111111111111111111111111111111111111111.json";
const AFTER: &str =
    "evidence/2222222222222222222222222222222222222222222222222222222222222222.json";
const PICTURE: &str =
    "evidence/3333333333333333333333333333333333333333333333333333333333333333.png";

const TRACE: &str = "buy.flui-trace";

fn node(depth: usize, id: &str, role: &str, more: Value) -> Value {
    let mut node = json!({ "depth": depth, "id": id, "role": role, "native_role": role });
    let more = more.as_object().expect("fields").clone();
    node.as_object_mut().expect("a node").extend(more);
    node
}

/// A window with a button, a count and a banner; the tap on the button counts, closes the banner and
/// opens a dialog.
fn write_trace(dir: &Path, rows: &[Value]) {
    let trace = dir.join(TRACE);
    std::fs::create_dir_all(trace.join("evidence")).expect("a directory");
    let tree = |nodes: Vec<Value>| json!({ "truncated": false, "nodes": nodes }).to_string();
    let window = || node(0, "e1", "window", json!({ "window": "w1" }));
    let buy = |actions: Value, x: i32| {
        let rect = json!({ "x": x, "y": 0, "width": 9, "height": 9 });
        let more = json!({ "name": "Buy", "actions": actions, "rect": rect });
        node(1, "e4", "button", more)
    };
    let before = tree(vec![
        window(),
        buy(json!(["invoke", "focus"]), 0),
        node(1, "e5", "label", json!({ "name": "Count: 0" })),
        node(1, "e6", "label", json!({ "name": "Sale\u{202e}" })),
        node(
            1,
            "e7",
            "label",
            json!({ "name": "Same", "focusable": false }),
        ),
    ]);
    let after = tree(vec![
        window(),
        buy(json!(["invoke"]), 1),
        node(1, "e5", "label", json!({ "name": "Count: 1" })),
        node(
            1,
            "e7",
            "label",
            json!({ "name": "Same", "focusable": true }),
        ),
        node(1, "e8", "dialog", json!({ "name": "Thanks" })),
    ]);
    std::fs::write(trace.join(BEFORE), before).expect("the first tree");
    std::fs::write(trace.join(AFTER), after).expect("the second tree");
    std::fs::write(trace.join(PICTURE), "a picture").expect("the picture");
    let header = json!({
        "flui_trace": 2, "protocol": "0.1", "isolation": "in_process", "started_unix_ms": 0,
        "target": { "kind": "headless", "os": "any", "app": "shop" }, "privacy": "keep_text",
        "window": { "id": "w1", "width": 80.0, "height": 60.0, "scale": 1.0 },
        "fidelity": { "positions": "exact" },
    });
    let rows = std::iter::once(&header).chain(rows);
    let text = rows.fold(String::new(), |text, row| format!("{text}{row}\n"));
    std::fs::write(trace.join("trace.jsonl"), text).expect("the rows");
}

fn command(seq: u64, t_ms: u64, method: &str, params: Value) -> Value {
    json!({ "command": { "seq": seq, "t_ms": t_ms, "method": method, "params": params } })
}

fn ok(seq: u64, t_ms: u64, ok: Value) -> Value {
    json!({ "result": { "seq": seq, "t_ms": t_ms, "ok": ok } })
}

fn named(name: &str) -> Value {
    json!({ "window": "w1", "name": { "match": "exact", "text": name } })
}

/// A tap that counts, a reading, a wait that ends unmet, a tap that finds nothing, and one the trace
/// ends before.
fn shopping() -> Vec<Value> {
    let mut tap = command(
        1,
        0,
        "element.tap",
        json!({ "target": { "locator": named("Buy") } }),
    );
    tap["command"]["shown"] = json!({ "window": "w1", "tree": BEFORE });
    let mut tapped = ok(1, 48, json!({ "via": "synthetic" }));
    tapped["result"]["shown"] = json!({ "window": "w1", "tree": AFTER, "picture": PICTURE });
    let condition = json!({ "appears": named("Never") });
    let missing = json!({ "target": { "locator": named("Sell\u{1b}[2J") } });
    let why = "not found: nothing matches\nThe window shows:\n\u{1b}[2J";
    let failed = json!({ "code": "not_found", "message": why });
    vec![
        tap,
        tapped,
        command(2, 50, "window.list", json!({})),
        ok(2, 51, json!({ "windows": ["w1"] })),
        command(3, 60, "wait.until", json!({ "condition": condition })),
        ok(
            3,
            1_360,
            json!({ "end": "unsatisfied", "frames": 2, "observation": { "revision": 2, "count": 0 } }),
        ),
        command(4, 1_400, "element.tap", missing),
        json!({ "result": { "seq": 4, "t_ms": 1_401, "error": failed } }),
        json!({ "gap": { "rows": 3, "reason": "events_dropped" } }),
        command(
            5,
            1_500,
            "element.tap",
            json!({ "target": { "element": "w1/e4" } }),
        ),
    ]
}

fn show(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flui"))
        .current_dir(dir)
        .args(["drive", "trace", "show", TRACE])
        .args(args)
        .output()
        .expect("flui runs")
}

fn said(output: &[u8]) -> String {
    String::from_utf8(output.to_vec()).expect("Unicode")
}

/// What `show` printed, and what it said beside it.
fn shown(dir: &Path, args: &[&str]) -> (String, String) {
    let output = show(dir, args);
    let beside = said(&output.stderr);
    assert!(output.status.success(), "{beside}");
    (said(&output.stdout), beside)
}

fn project() -> TempDir {
    let project = tempfile::tempdir().expect("a directory");
    write_trace(project.path(), &shopping());
    project
}

/// Each command that acted or checked is a line, and what failed says why; what only read is counted.
#[test]
fn a_trace_is_listed_step_by_step() {
    let project = project();
    let (list, beside) = shown(project.path(), &[]);
    let expected = r#" step        at      took
    1    0.000s    0.048s  element.tap element "Buy"
    3    0.060s    1.300s  wait.until element "Never" appears
                           ! the wait ended unsatisfied after 2 frames
    4    1.400s    0.001s  element.tap element "Sell\u{1b}[2J"
                           ! not found: nothing matches
    5    1.500s         -  element.tap e4
                           ! the trace ends before it was answered
"#;
    assert_eq!(list, expected);
    for told in [
        "Not listed: 1 that only read the app",
        "--step 3",
        "ends before its session",
        "3 events",
    ] {
        assert!(beside.contains(told), "{told}: {beside}");
    }

    let (all, beside) = shown(project.path(), &["--all"]);
    assert!(
        all.contains("    2    0.050s    0.001s  window.list\n"),
        "{all}"
    );
    assert!(!beside.contains("only read"), "{beside}");
}

/// One step says what the window was and, line by line, what it changed: first what went, then what is
/// otherwise and what came, and last what only offers other actions. An element whose line says the
/// same is none of them.
#[test]
fn a_step_is_shown_with_what_it_changed() {
    let project = project();
    let (step, _) = shown(project.path(), &["--step", "1"]);
    let picture = Path::new(TRACE).join(PICTURE);
    let expected = format!(
        r#"step 1 at 0.000s, took 0.048s: element.tap element "Buy"
answer: {{"via":"synthetic"}}

w1 before the step:
- window [ref=e1] [window=w1]
  - button "Buy" [ref=e4] [actions=invoke,focus]
  - label "Count: 0" [ref=e5]
  - label "Sale\u{{202e}}" [ref=e6]
  - label "Same" [ref=e7]

what the step changed (- before, + after, ~ its actions alone):
- label "Sale\u{{202e}}" [ref=e6]
- label "Count: 0" [ref=e5]
+ label "Count: 1" [ref=e5]
+ dialog "Thanks" [ref=e8]
~ button "Buy" [ref=e4] [actions=invoke]
picture: {}
"#,
        picture.display()
    );
    assert_eq!(step, expected);

    // A later one begins where the last look left the window, and a failure is told whole.
    let (step, _) = shown(project.path(), &["--step", "4"]);
    let why = "! not found: nothing matches\n  The window shows:\n  \\u{1b}[2J\n";
    assert!(step.contains(why), "{step}");
    assert!(step.contains("  - dialog \"Thanks\" [ref=e8]\n"), "{step}");
    assert!(!step.contains("what the step changed"), "{step}");

    let none = show(project.path(), &["--step", "9"]);
    assert_eq!(none.status.code(), Some(2));
    let why = said(&none.stderr);
    assert!(why.contains("no step 9: its last is 5"), "{why}");
}

/// A script reads the same as an event: each step in the list, and the elements of one step's window.
#[test]
fn a_trace_is_shown_as_events() {
    let project = project();
    let event = |args: &[&str]| -> Value {
        let (event, _) = shown(project.path(), &[&["--json"], args].concat());
        serde_json::from_str(&event).expect("one event")
    };
    let list = event(&[]);
    assert_eq!(list["event"], "drive.trace", "{list}");
    assert_eq!(
        (&list["complete"], &list["missing"]),
        (&json!(false), &json!(3))
    );
    let steps = list["steps"].as_array().expect("steps");
    let told: Vec<_> = steps
        .iter()
        .map(|step| {
            (
                step["seq"].as_u64(),
                step["only_read"].as_bool(),
                step["failure"].is_null(),
            )
        })
        .collect();
    let step = |seq, only_read, passed| (Some(seq), Some(only_read), passed);
    let expected = [
        step(1, false, true),
        step(2, true, true),
        step(3, false, false),
        step(4, false, false),
        step(5, false, false),
    ];
    assert_eq!(told, expected, "{list}");
    assert_eq!(steps[0]["took_ms"], 48);
    assert_eq!(steps[0]["words"], r#"element.tap element "Buy""#);

    let one = event(&["--step", "1"]);
    assert_eq!(one["event"], "drive.trace_step", "{one}");
    assert_eq!(one["answer"], json!({ "via": "synthetic" }));
    assert_eq!(one["changes"]["gone"], json!(["w1/e6"]), "{one}");
    let after = one["after"]["outline"].as_str().expect("an outline");
    assert!(after.contains("dialog \"Thanks\""), "{after}");
}

/// A trace copied without a file of it still shows the rest of the step, and says what is not there.
#[test]
fn a_step_whose_evidence_is_gone_is_still_shown() {
    let project = project();
    let trace = project.path().join(TRACE);
    std::fs::remove_file(trace.join(AFTER)).expect("the file was there");
    let (step, _) = shown(project.path(), &["--step", "1"]);
    assert!(step.contains("  - label \"Count: 0\" [ref=e5]\n"), "{step}");
    let after = step
        .split("w1 after the step:\n")
        .nth(1)
        .expect("what came after");
    assert!(
        after.starts_with("(the trace holds none of its elements)\npicture: "),
        "{after}"
    );
    assert!(after.contains("\n! "), "{after}");
}

/// A step that changed nothing says so, and one whose text the trace left out that it may have.
#[test]
fn a_step_that_changed_nothing_says_so() {
    let project = tempfile::tempdir().expect("a directory");
    let looked = |mut row: Value, kind: &str| {
        row[kind]["shown"] = json!({ "window": "w1", "tree": BEFORE });
        row
    };
    let target = json!({ "target": { "element": "w1/e4" } });
    let rows = [
        looked(command(1, 0, "element.tap", target), "command"),
        looked(ok(1, 48, json!({ "via": "synthetic" })), "result"),
        json!({ "end": {} }),
    ];
    write_trace(project.path(), &rows);
    let nothing = "its actions alone):\n(nothing of its elements)\n";
    let (step, _) = shown(project.path(), &["--step", "1"]);
    assert!(step.ends_with(nothing), "{step}");

    let path = project.path().join(TRACE).join("trace.jsonl");
    let rows = std::fs::read_to_string(&path).expect("the rows");
    std::fs::write(&path, rows.replace("keep_text", "redact")).expect("the rows again");
    let (step, _) = shown(project.path(), &["--step", "1"]);
    assert!(
        step.ends_with(
            "(nothing of its elements; a text may have changed, which this trace leaves out)\n"
        ),
        "{step}"
    );
    let (_, beside) = shown(project.path(), &[]);
    assert!(
        !beside.contains("missing") && !beside.contains("ends before"),
        "{beside}"
    );
}

/// Pixels are compared where the trace has them: an image that came changes no element.
#[test]
fn a_step_that_changed_pixels_alone_says_so() {
    const REDRAWN: &str = "evidence/redrawn.png";
    for (picture, said, redrawn) in [
        (PICTURE, "(nothing)\n", false),
        (REDRAWN, "(its pixels, and nothing of its elements)\n", true),
    ] {
        let project = tempfile::tempdir().expect("a directory");
        let looked = |mut row: Value, kind: &str, picture: &str| {
            row[kind]["shown"] = json!({ "window": "w1", "tree": BEFORE, "picture": picture });
            row
        };
        let tap = command(
            1,
            0,
            "element.tap",
            json!({ "target": { "element": "w1/e4" } }),
        );
        let answer = ok(1, 48, json!({ "via": "synthetic" }));
        let rows = [
            looked(tap, "command", PICTURE),
            looked(answer, "result", picture),
            json!({ "end": {} }),
        ];
        write_trace(project.path(), &rows);
        let file = project.path().join(TRACE).join(REDRAWN);
        std::fs::write(file, "another picture").expect("the picture");
        let (step, _) = shown(project.path(), &["--step", "1"]);
        assert!(step.contains(said), "{step}");
        let output = show(project.path(), &["--step", "1", "--json"]);
        let event: Value = serde_json::from_slice(&output.stdout).expect("an event");
        assert_eq!(event["redrawn"], redrawn, "{event}");
    }
}

/// A window with more elements than a trace reads says so: an element beyond the last one read did not
/// go. One that has another role is another element, though its handle is the same.
#[test]
fn a_step_says_what_the_trace_did_not_read() {
    let project = project();
    let trace = project.path().join(TRACE);
    let tree = |role: &str| {
        let nodes = [node(0, "e1", role, json!({ "name": "Same" }))];
        json!({ "truncated": true, "nodes": nodes }).to_string()
    };
    std::fs::write(trace.join(BEFORE), tree("button")).expect("the first tree");
    std::fs::write(trace.join(AFTER), tree("label")).expect("the second tree");
    let (step, _) = shown(project.path(), &["--step", "1"]);
    let before = "- button \"Same\" [ref=e1]\n(the window held more elements";
    assert!(step.contains(before), "{step}");
    let changed = "- button \"Same\" [ref=e1]\n+ label \"Same\" [ref=e1]\n(the window held more";
    assert!(step.contains(changed), "{step}");
    let output = show(project.path(), &["--step", "1", "--json"]);
    let event: Value = serde_json::from_slice(&output.stdout).expect("an event");
    for moment in ["before", "after"] {
        assert_eq!(event[moment]["truncated"], true, "{event}");
    }
}

/// A trace may come from elsewhere, with counts nobody counted.
#[test]
fn a_trace_that_lost_more_than_can_be_counted_is_shown() {
    let project = tempfile::tempdir().expect("a directory");
    let gap = |rows: u64| json!({ "gap": { "rows": rows, "reason": "events_dropped" } });
    write_trace(
        project.path(),
        &[gap(u64::MAX), gap(2), json!({ "end": {} })],
    );
    let (_, beside) = shown(project.path(), &[]);
    assert!(beside.contains(&format!("{} events", u64::MAX)), "{beside}");
}

/// A directory's name need not be Unicode, and an event's text is.
#[cfg(target_os = "linux")]
#[test]
fn a_trace_in_a_directory_of_any_name_is_shown_as_an_event() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let project = project();
    let name = OsStr::from_bytes(b"buy-\xff.flui-trace");
    std::fs::rename(project.path().join(TRACE), project.path().join(name)).expect("another name");
    for step in [&[][..], &["--step", "1"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_flui"))
            .current_dir(project.path())
            .args(["--json", "drive", "trace", "show"])
            .arg(name)
            .args(step)
            .output()
            .expect("flui runs");
        assert!(output.status.success(), "{}", said(&output.stderr));
        assert!(said(&output.stdout).contains("buy-\u{fffd}.flui-trace"));
    }
}
