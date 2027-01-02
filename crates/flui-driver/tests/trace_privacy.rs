//! What a redacted trace holds of a person's text: nothing, wherever a call or an answer carries
//! it.

use std::time::Duration;

use flui_driver::pixels::CaptureSource;
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::input::{ActionSequence, ImeAction, InputSource, KeyAction};
use flui_driver::protocol::input_recording::REDACTED;
use flui_driver::protocol::report::Report;
use flui_driver::testing::{Reply, ScriptedAgent, ScriptedLane};
use flui_driver::trace::{self, Trace, TraceOptions};
use flui_driver::{Driver, Isolation, Locator, PressKeysParams, method};
use serde_json::json;

use crate::trace::{counter, flat_screen, record, trace_dir};

/// The rows of the trace in `dir` but the first, which says when it began: a
/// time that has any four digits once in a while.
fn rows_after_the_first(dir: &std::path::Path) -> String {
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    let (_, rows) = rows.split_once('\n').expect("a row after the first");
    rows.to_owned()
}

/// A capture shows the text a trace redacts, so a trace that keeps neither text nor captures
/// holds none, and the result of the command that took one says how many it left out.
#[test]
fn a_redacted_trace_keeps_no_capture_unless_asked() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let traced = |name: &str, options: fn(TraceOptions) -> TraceOptions| {
        let dir = trace_dir(&root, name);
        let (lane, _) = ScriptedLane::new(Isolation::InProcess);
        let mut driver = counter()
            .with_lane(lane.screen(flat_screen))
            .expect("the lane");
        driver
            .start_trace(options(TraceOptions::new(&dir)))
            .expect("the trace starts");
        let mut window = driver.main_window().expect("a window");
        window.capture(CaptureSource::Os).expect("a capture");
        window.read().expect("a read, which takes no capture");
        let summary = driver
            .finish_trace(&mut Report::new())
            .expect("the trace finishes");
        let trace = Trace::open(&dir).expect("it reads");
        let results: Vec<(usize, u64)> = trace
            .steps()
            .into_iter()
            .map(|step| step.result.expect("an answer"))
            .map(|result| (result.evidence.len(), result.withheld))
            .collect();
        let read = std::fs::read_to_string(dir.join("trace.jsonl"))
            .expect("the rows")
            .contains("Count: ");
        (
            results,
            summary.withheld,
            dir.join("evidence").exists(),
            read,
        )
    };
    assert_eq!(
        traced("redacted", |options| options),
        (vec![(0, 0), (0, 1), (0, 0)], 1, false, false),
        "the capture is counted where it was taken and written nowhere"
    );
    assert_eq!(
        traced("captures", |options| options.keep_captures(true)),
        (vec![(0, 0), (1, 0), (0, 0)], 0, true, false),
        "the captures are kept and the rows' text is not"
    );
    assert_eq!(
        traced("text", |options| options.keep_text(true)),
        (vec![(0, 0), (1, 0), (0, 0)], 0, true, true),
        "a trace that keeps text keeps the captures that show it"
    );
}

/// A key that types a character is named by it, so a password pressed key by key is redacted as
/// one typed whole is; a key that types nothing and a shortcut are kept.
#[test]
fn a_key_that_types_a_character_is_redacted_and_a_named_key_is_kept() {
    // Each chord, and whether a trace keeps it.
    const CHORDS: [(&str, bool); 16] = [
        ("h", false),
        ("é", false),
        (" ", false),
        ("Shift+u", false),
        ("Alt+l", false),
        ("Control+Alt+e", false),
        ("AltGraph+Control+q", false),
        // A name the app refuses, and what does not read as a chord: text put where a key goes.
        ("Hunter2", false),
        ("Control+Hunter2", false),
        ("hunter2", false),
        ("", false),
        ("Enter", true),
        ("Shift+Tab", true),
        ("Control+a", true),
        ("Meta+Shift+z", true),
        ("Control++", true),
    ];
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "keys");
    let trace = record(&mut counter(), &dir, TraceOptions::new(&dir), |driver| {
        for (chord, _) in CHORDS {
            // A chord the app refuses is a command of the trace all the same.
            let _ = driver
                .main_window()?
                .act::<method::ElementPressKeys>(PressKeysParams::on(
                    Locator::identifier("increment"),
                    [chord, "Escape"],
                ));
        }
        let down = |key: &str| KeyAction::Down { key: key.into() };
        driver
            .main_window()?
            .perform(ActionSequence::new(vec![InputSource::Keys {
                id: "keys".into(),
                actions: vec![down("Shift"), down("p")],
            }]))?;
        driver.call_value("session.holds", json!({}))?;
        driver.main_window()?.release_input().map(drop)
    });
    let steps = trace.steps();
    let pressed: Vec<&serde_json::Value> = steps
        .iter()
        .filter(|step| step.command.method == "element.press_keys")
        .map(|step| &step.command.params["keys"])
        .collect();
    let expected: Vec<serde_json::Value> = CHORDS
        .iter()
        .map(|&(chord, kept)| json!([if kept { chord } else { REDACTED }, "Escape"]))
        .collect();
    assert_eq!(pressed, expected.iter().collect::<Vec<_>>());

    let sent = |method: &str| {
        let step = steps.iter().find(|step| step.command.method == method);
        *step.unwrap_or_else(|| panic!("`{method}` was sent"))
    };
    assert_eq!(
        sent("input.perform_actions").command.params["actions"]["sources"][0]["actions"],
        json!([
            { "type": "down", "key": "Shift" },
            { "type": "down", "key": REDACTED },
        ])
    );
    let held = sent("session.holds").result.expect("an answer");
    let held = held.ok.as_ref().expect("it succeeded").to_string();
    assert!(
        held.contains(&format!("[\"Shift\",\"{REDACTED}\"]"))
            || held.contains(&format!("[\"{REDACTED}\",\"Shift\"]")),
        "the app says which keys are held, by the same names: {held}"
    );

    for name in trace::NAMED_KEYS {
        assert!(
            *name == "Dead" || flui_platform::input::keyboard::NamedKey::from_w3c(name).is_some(),
            "`{name}` is a key the app knows"
        );
    }
}

/// An audit quotes the texts it judged, and those it could not, in sentences of its own.
#[test]
fn what_an_audit_says_of_a_text_is_redacted_with_it() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let audits = |name: &str, options: fn(TraceOptions) -> TraceOptions| {
        let dir = trace_dir(&root, name);
        let options = options(TraceOptions::new(&dir));
        let trace = record(&mut counter(), &dir, options, |driver| {
            let window = driver.main_window()?.id();
            driver
                .call_value("audit.screen", json!({ "window": window }))
                .map(drop)
        });
        let answer = trace.steps().last().and_then(|step| step.result.cloned());
        answer.and_then(|result| result.ok).expect("the audit")
    };
    let kept = audits("kept", |options| options.keep_text(true));
    assert!(
        kept.to_string().contains("Count: 0"),
        "the audit quotes the app's text: {kept}"
    );
    let redacted = audits("redacted", |options| options);
    assert!(!redacted.to_string().contains("Count"), "{redacted}");
    assert_eq!(
        redacted["verdict"], kept["verdict"],
        "a word of the protocol's stays"
    );
}

/// The app reads a call by its fields, and a mistaken one is refused: what it carried is nowhere
/// the protocol has text, so all of it is redacted, and so is a field the call does not have.
#[test]
fn text_put_where_the_protocol_has_none_is_redacted() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "mistaken");
    let target = json!({ "locator": { "identifier": "increment" } });
    let calls = [
        json!({ "target": target, "text": "hunter2" }),
        json!({ "target": target, "string": "hunter2" }),
        json!({ "target": target, "text": { "match": "exact", "text": "hunter2" } }),
        json!({ "target": target, "text": 4711 }),
        json!({ "target": target, "text": "x", "note": "hunter2" }),
        json!({ "target": target, "text": "x", "was": { "match": "exact", "text": "hunter2" } }),
        // A text match spread over the call, which the app reads by its `text` alone.
        json!({ "target": target, "match": "exact", "text": "hunter2" }),
        json!({ "target": target, "text": "x", "pin": 4711 }),
        // A word where the call has a number.
        json!({ "target": target, "text": "x", "timeout_ms": "hunter2" }),
        // The name of a field can be the text as well as what it holds.
        json!({ "target": target, "text": { "hunter2": true } }),
        json!({ "target": target, "text": ["hunter2", 4711, true] }),
        json!({ "target": { "hunter2": true }, "text": "x" }),
        json!({ "target": target, "text": "x", "hunter2": true }),
    ];
    let trace = record(&mut counter(), &dir, TraceOptions::new(&dir), |driver| {
        for call in calls.clone() {
            // Refused or not, it is a command of the trace.
            let _ = driver.call_value("element.type_text", call);
        }
        Ok(())
    });
    let rows = rows_after_the_first(&dir);
    for text in ["hunter2", "4711"] {
        assert!(!rows.contains(text), "{rows}");
    }
    let typed: Vec<&serde_json::Value> = trace
        .steps()
        .iter()
        .filter(|step| step.command.method == "element.type_text")
        .map(|step| &step.command.params)
        .collect();
    assert_eq!(typed.len(), calls.len());
    assert_eq!(
        typed[0]["target"], target,
        "a call the app reads keeps the caller's locator"
    );
}

/// The caret of a password field says how long the password is, and a view's number is what the app
/// shows, so an inspected node's numbers go with its text; where and how large it is stays.
#[test]
fn a_number_an_inspected_node_reports_is_redacted() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "inspected");
    let agent = ScriptedAgent::start(
        &["window.list", "inspect.render_tree"],
        Box::new(|name, _| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => Reply::Result(json!({
                "nodes": [{
                    "id": "r7",
                    "depth": 0,
                    "kind": "RenderEditable",
                    "rect": { "x": 1.0, "y": 2.0, "width": 120.0, "height": 16.0 },
                    "fields": [
                        { "name": "caret_byte_offset",
                          "value": { "type": "uint", "value": 4711 },
                          "default": { "type": "int", "value": 4711 } },
                        { "name": "lines",
                          "value": { "type": "seq", "value": [{ "type": "float", "value": 4711.5 }] } },
                        { "name": "size",
                          "value": { "type": "size", "value": { "width": 4711.0, "height": 16.0 } } },
                        { "name": "remaining",
                          "value": { "type": "duration", "value": { "nanos": 4711 } } },
                        { "name": "transform",
                          "value": { "type": "matrix", "value": [4711.0, 0.0] } },
                        { "name": "obscured", "value": { "type": "bool", "value": true } },
                    ],
                }, {
                    "id": "r8",
                    "depth": 1,
                    "kind": "RenderBox",
                    // The protocol has no list here.
                    "rect": [4711, { "hunter2": 4711 }],
                    // Nor this field, whose name can be the text itself.
                    "hunter2": true,
                }],
                "truncated": false,
            })),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
        let window = driver.main_window()?.id();
        driver
            .call_value("inspect.render_tree", json!({ "window": window }))
            .map(drop)
    });
    let steps = trace.steps();
    let read = steps
        .last()
        .and_then(|step| step.result)
        .expect("an answer");
    let node = &read.ok.as_ref().expect("the tree")["nodes"][0];
    let values: Vec<&serde_json::Value> = node["fields"]
        .as_array()
        .expect("the fields")
        .iter()
        .map(|field| &field["value"])
        .collect();
    assert_eq!(
        values,
        [
            &json!({ "type": "uint", "value": REDACTED }),
            &json!({ "type": "seq", "value": [{ "type": "float", "value": REDACTED }] }),
            &json!({ "type": "size", "value": { "width": REDACTED, "height": REDACTED } }),
            &json!({ "type": "duration", "value": { "nanos": REDACTED } }),
            &json!({ "type": "matrix", "value": [REDACTED, REDACTED] }),
            &json!({ "type": "bool", "value": true }),
        ]
    );
    assert_eq!(
        node["rect"],
        json!({ "x": 1.0, "y": 2.0, "width": 120.0, "height": 16.0 }),
        "where the node is stays"
    );
    assert_eq!(
        read.ok.as_ref().expect("the tree")["nodes"][1][REDACTED],
        json!(REDACTED),
        "the trace says a field was left out"
    );
    let rows = rows_after_the_first(&dir);
    for text in ["4711", "hunter2"] {
        assert!(!rows.contains(text), "{rows}");
    }
}

/// A composition's caret counts the characters before it, and an input method's text is redacted.
#[test]
fn a_compositions_caret_goes_with_its_text() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "composed");
    let composing = |cursor| {
        ActionSequence::new(vec![InputSource::Ime {
            actions: vec![ImeAction::SetComposition {
                text: "пароль".into(),
                cursor: Some(cursor),
                caret_hidden: false,
            }],
        }])
    };
    let trace = record(&mut counter(), &dir, TraceOptions::new(&dir), |driver| {
        // The counter has no field to compose in; the command is traced all the same.
        let _ = driver.main_window()?.perform(composing(6));
        Ok(())
    });
    let steps = trace.steps();
    let performed = steps
        .iter()
        .find(|step| step.command.method == "input.perform_actions")
        .expect("the composition");
    assert_eq!(
        performed.command.params["actions"]["sources"][0]["actions"],
        json!([{ "type": "set_composition", "text": REDACTED }])
    );
}

/// What the app says on its own is its text as much as what it answers: an announcement, and the
/// message of a refusal, which can quote the element.
#[test]
fn what_an_announcement_or_a_refusal_says_is_redacted() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let rows = |name: &str, options: fn(TraceOptions) -> TraceOptions| {
        let agent = ScriptedAgent::start(
            &["window.list", "window.snapshot"],
            Box::new(|name, _| match name {
                "window.list" => Reply::LinesThenResult {
                    lines: vec![json!({
                        "event": "window.announcement_added",
                        "params": {
                            "window": "w1",
                            "announcement": {
                                "seq": 1, "urgency": "polite", "revision": 1,
                                "message": "sent to hunter2",
                            },
                        },
                    })],
                    result: json!({ "windows": ["w1"] }),
                },
                _ => Reply::Error(ErrorObject::new(ErrorCode::Busy, "hunter3 is still sent")),
            }),
        )
        .expect("the stand-in binds its endpoint");
        let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        let dir = trace_dir(&root, name);
        record(
            &mut driver,
            &dir,
            options(TraceOptions::new(&dir)),
            |driver| {
                let window = driver.main_window()?.id();
                let refused = driver.call_value("window.snapshot", json!({ "window": window }));
                assert!(refused.is_err(), "{refused:?}");
                Ok(())
            },
        );
        std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows")
    };
    let kept = rows("kept", |options| options.keep_text(true));
    let redacted = rows("redacted", |options| options);
    for text in ["hunter2", "hunter3"] {
        assert!(
            kept.contains(text),
            "a trace that keeps text has it: {kept}"
        );
        assert!(!redacted.contains(text), "{redacted}");
    }
    assert!(
        redacted.contains("window.announcement_added") && redacted.contains("busy"),
        "what was announced is left out, that something was is not: {redacted}"
    );
}

/// A locator says what the caller looks for, whichever way its text is written, so it is kept and the
/// replay finds the element again; what is typed there is not.
#[test]
fn a_text_the_caller_locates_by_is_kept_in_full_and_as_a_bare_string() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "located");
    let locators = [
        json!({ "name": "Increment" }),
        json!({ "name": { "match": "prefix", "text": "Incr" } }),
    ];
    let trace = record(&mut counter(), &dir, TraceOptions::new(&dir), |driver| {
        for locator in &locators {
            let call = json!({ "target": { "locator": locator }, "text": "hunter2" });
            // A button takes no text: refused, it is a command of the trace as any other.
            let _ = driver.call_value("element.type_text", call);
        }
        Ok(())
    });
    let kept: Vec<_> = trace
        .steps()
        .iter()
        .filter(|step| step.command.method == "element.type_text")
        .map(|step| step.command.params["target"]["locator"].clone())
        .collect();
    assert_eq!(kept, locators);
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    assert!(!rows.contains("hunter2"), "{rows}");
}

/// A file given to an application is written down by its length and its digest, by a trace that keeps
/// text as by one that does not, and its name only where text is kept.
#[test]
fn a_file_a_dialog_was_given_is_kept_by_its_digest() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let rows = |name: &str, options: fn(TraceOptions) -> TraceOptions| {
        let agent = ScriptedAgent::start(
            &["window.list", "dialog.answer"],
            Box::new(|name, params| match name {
                "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
                _ if params.pointer("/answer/folder/name").is_some() => Reply::Result(json!({})),
                // As serde does, in the words of what it could not read.
                _ => Reply::Error(ErrorObject::new(
                    ErrorCode::InvalidArgument,
                    format!("dialog.answer's parameters are malformed: {params}"),
                )),
            }),
        )
        .expect("the stand-in binds its endpoint");
        let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        let dir = trace_dir(&root, name);
        record(
            &mut driver,
            &dir,
            options(TraceOptions::new(&dir)),
            |driver| {
                let window = driver.main_window()?.id();
                let file = json!({ "name": "hunter2.txt", "contents": "aGVsbG8=" });
                let answer = json!({ "folder": { "name": "f", "files": [file] } });
                let params = json!({ "window": window, "dialog": "d1", "answer": answer });
                driver.call_value("dialog.answer", params)?;
                // Written otherwise, or not an answer at all: no form of it keeps the bytes.
                let listed = json!({ "files": [["hunter2.txt", "aGVsbG8="]] });
                let both = json!({ "files": [], "folder": { "files": ["aGVsbG8="] } });
                for odd in [
                    json!({ "window": window, "dialog": "d1", "answer": listed }),
                    json!({ "window": window, "dialog": "d1", "answer": both }),
                    json!({ "window": window, "file": "aGVsbG8=" }),
                    json!(["aGVsbG8="]),
                ] {
                    let _ = driver.call_value("dialog.answer", odd);
                }
                Ok(())
            },
        );
        std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows")
    };
    let hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    let kept = rows("kept", |options| options.keep_text(true));
    let redacted = rows("redacted", |options| options);
    for trace in [&kept, &redacted] {
        assert!(!trace.contains("aGVsbG8="), "{trace}");
        assert!(
            trace.contains(hello) && trace.contains(r#""bytes":5"#),
            "{trace}"
        );
    }
    assert!(kept.contains("hunter2.txt"), "{kept}");
    assert!(!redacted.contains("hunter2"), "{redacted}");
}
