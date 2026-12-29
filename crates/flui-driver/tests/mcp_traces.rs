//! The traces an MCP server keeps: what a model did in an app, from its first call on, written as a
//! test.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use flui_driver::mcp::Grant;
use flui_driver::pixels::read_png;
use flui_driver::protocol::act::{Effect, EffectKind};
use flui_driver::protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_driver::protocol::method::{METHODS, Tier};
use flui_driver::protocol::session::ClientRole;
use flui_driver::protocol::window::{CaptureSource, Pixels, Screenshot};
use flui_driver::testing::{AfterLines, Reply, ScriptedAgent};
use flui_driver::trace::{CodegenOptions, Trace, TraceOptions, TraceSummary, codegen};
use serde_json::{Value, json};

use crate::mcp::{Client, LIMIT, app, cancelled, is_another_run, process_by, run, tap_by_name};

/// An app of one window with a button, which records its input for whoever asks.
fn shop() -> ScriptedAgent {
    app(answer)
}

fn answer(name: &str, _: &Value) -> Reply {
    if name == "window.screenshot" {
        let covered = "the window is covered";
        return Reply::Error(ErrorObject::new(ErrorCode::Gone, covered));
    }
    Reply::Result(match name {
        "window.placement" => json!({
            "window": "w1", "size": { "width": 320.0, "height": 200.0 }, "scale": 2.0,
            "visible": true, "focused": true,
        }),
        "recording.start" => json!({
            "window": "w1", "recording": 1,
            "header": { "flui_recording": 1, "clock": "monotonic" },
        }),
        "recording.stop" => json!({ "rows": 0, "lost_rows": 0, "complete": true }),
        "element.locator" => json!({
            "locator": { "role": "button", "name": { "match": "exact", "text": "Buy" } },
            "revision": 1,
        }),
        "element.tap" => json!({ "via": "synthetic", "effect": { "kind": "ran" } }),
        "wait.until" => json!({
            "end": "satisfied", "revision": 2, "frames": 1, "elapsed_ms": 1, "matched": 1,
        }),
        "window.log" => json!({ "entries": [] }),
        // What the trace itself keeps of the window around a command.
        "window.snapshot" => json!({
            "revision": 1, "truncated": false,
            "nodes": [{ "depth": 0, "id": "e1", "role": "window", "native_role": "Window" }],
        }),
        "session.holds" => json!({
            "windows": [holds_a_recording("w1"), holds_a_recording("w2")], "app_subscriptions": [],
        }),
        other => panic!("nobody asks this of the shop: {other}"),
    })
}

/// What a session holds in `window`: its first recording, and nothing else.
fn holds_a_recording(window: &str) -> Value {
    json!({
        "window": window, "recordings": [1], "subscriptions": [], "pointers": [], "keys": [],
        "gesture": false, "input_queued": false, "span": false, "build_status": false, "dialogs": false,
    })
}

fn traces_in(dir: &Path) -> Grant {
    Grant {
        traces: Some(TraceOptions::new(dir).keep_text(true)),
        ..Grant::default()
    }
}

fn tap() -> Value {
    json!({ "target": { "element": "w1/e4@0001" } })
}

/// Lets the client leave, and answers what came of the traces of its server.
fn leave(client: Client) -> Vec<TraceSummary> {
    kept_after(client, drop)
}

/// What came of the traces of a server whose client `leaves`.
fn kept_after(client: Client, leaves: impl FnOnce(Client)) -> Vec<TraceSummary> {
    let kept = Arc::clone(&client.kept);
    leaves(client);
    let kept = std::mem::take(&mut *kept.lock());
    let whole = kept.into_iter().map(|kept| kept.expect("it is whole"));
    whole.collect()
}

/// The trace that is the only one a server kept.
fn only_trace(client: Client) -> Trace {
    only_trace_after(client, drop)
}

/// The trace that is the only one a server kept whose client `leaves`.
fn only_trace_after(client: Client, leaves: impl FnOnce(Client)) -> Trace {
    let kept = kept_after(client, leaves);
    let [TraceSummary { dir: Some(dir), .. }] = &kept[..] else {
        panic!("a trace: {kept:?}");
    };
    Trace::open(dir).expect("it reads")
}

/// What `result` opens with.
fn opening(result: &Value) -> &str {
    result["content"][0]["text"].as_str().expect("a text")
}

/// The names of the directories in `dir`.
fn listed(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).expect("the directory of the traces");
    let name = |entry: std::io::Result<std::fs::DirEntry>| {
        entry.expect("an entry").file_name().into_string()
    };
    let mut names: Vec<String> = entries.map(|entry| name(entry).expect("a name")).collect();
    names.sort();
    names
}

/// What a model did by the handles it read is a test that finds the elements by what they are. The
/// reads are in the trace in their place, and what was read back after an act is no part of the test.
#[test]
fn what_a_model_does_is_written_as_a_test() {
    let dir = tempfile::tempdir().expect("a directory");
    let mut client = Client::start(traces_in(dir.path()), vec![shop()]);
    let kept_in = dir.path().join("mcp-1.flui-trace").display().to_string();
    let first = client.call("window_log", json!({}));
    assert!(opening(&first).ends_with(&kept_in), "{first}");
    let second = client.call("element_tap", tap());
    assert!(!opening(&second).contains(&kept_in), "once: {second}");
    let saved = json!({ "name": { "match": "exact", "text": "Saved" } });
    client.call("wait_until", json!({ "condition": { "appears": saved } }));
    assert_eq!(
        client.role(0),
        Some(ClientRole::Driver),
        "one makes them all"
    );

    let trace = only_trace(client);
    assert!(trace.is_complete());
    let asked = ["window.log", "element.tap", "wait.until"];
    let steps = trace.steps();
    let commands = steps.iter().map(|step| &*step.command.method);
    let calls: Vec<&str> = commands.filter(|name| asked.contains(name)).collect();
    assert_eq!(calls, asked);

    let options = CodegenOptions::new("it_buys", "Launch::headless(|| Shop)");
    let test = codegen(&trace, &options).expect("a test");
    let body = "    t.tap(&find::button(\"Buy\"));
    t.expect(&find::text(\"Saved\").all(), matcher::exists());
}
";
    assert!(test.contains(body), "{test}");
    assert!(!test.contains("not generated"), "{test}");
}

/// A trace is of one application from its first call on, so the connection after a broken one has
/// another, numbered past every one that is there.
#[test]
fn a_connection_has_a_trace_of_its_own() {
    let dir = tempfile::tempdir().expect("a directory");
    std::fs::create_dir(dir.path().join("mcp-7.flui-trace")).expect("another server's");
    std::fs::create_dir(dir.path().join("mcp-x.flui-trace")).expect("no server's");
    let goes = app(|name, params| match name {
        "element.tap" => Reply::Close,
        _ => answer(name, params),
    });
    let mut client = Client::start(traces_in(dir.path()), vec![goes, shop()]);
    client.call("window_log", json!({}));
    client.refused("element_tap", tap());
    client.call("element_tap", tap());
    let kept: Vec<_> = leave(client).into_iter().map(|kept| kept.dir).collect();
    let numbered = |number: u32| Some(dir.path().join(format!("mcp-{number}.flui-trace")));
    assert_eq!(kept, [numbered(8), numbered(9)]);
}

/// An app started again has a trace of its own from the call that found it, and one meant for the run
/// before is in neither: it was not sent.
#[test]
fn a_trace_holds_no_call_meant_for_another_run() {
    let dir = tempfile::tempdir().expect("a directory");
    let goes = process_by(1, run(1), |name, params| match name {
        "element.tap" => Reply::Close,
        _ => answer(name, params),
    });
    let started_again = process_by(1, run(2), answer);
    let mut client = Client::start(traces_in(dir.path()), vec![goes, started_again]);
    client.refused("element_tap", tap());
    let result = client.call("element_tap", tap());
    assert_eq!(result["structuredContent"]["code"], "stale", "{result}");
    let said = |block: usize| result["content"][block]["text"].as_str().unwrap_or("");
    assert!(
        said(0).contains("was replaced since") && said(1).ends_with("mcp-2.flui-trace"),
        "the model hears both: {result}"
    );
    let target = json!({ "element": "w1/e4@0002" });
    client.call("element_tap", json!({ "target": target }));
    assert_eq!(calls_kept(client), [["element.tap"], ["element.tap"]]);
}

/// A call that the run behind a relay refused unlooked at is no step of the trace it was first
/// written to, which a replay would find answered: it is in the trace of the run that made it.
#[test]
fn a_call_another_run_refused_is_a_step_of_the_run_that_made_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let relayed = process_by(1, run(1), |name, params| match name {
        "element.tap" => is_another_run(),
        _ => answer(name, params),
    });
    let stands_behind = process_by(1, run(2), answer);
    let mut client = Client::start(traces_in(dir.path()), vec![relayed, stands_behind]);
    client.call("window_log", json!({}));
    let tapped = client.call("element_tap", tap_by_name());
    assert_eq!(tapped["isError"], false, "{tapped}");
    assert_eq!(calls_kept(client), [["window.log"], ["element.tap"]]);
}

/// The calls each trace has as its steps, what it asked for itself aside.
fn calls_kept(client: Client) -> Vec<Vec<String>> {
    let kept = leave(client).into_iter().map(|kept| {
        let trace = Trace::open(kept.dir.expect("a directory")).expect("it reads");
        let steps = trace.steps();
        assert_eq!(kept.commands, steps.len() as u64, "what the person is told");
        let methods = steps.iter().map(|step| step.command.method.clone());
        methods
            .filter(|name| ["window.log", "element.tap"].contains(&&**name))
            .collect()
    });
    kept.collect()
}

/// A connection with a trace stays however long the model is silent: another would be another trace,
/// which begins in the middle of what it does.
#[test]
fn a_silence_does_not_end_a_trace() {
    let dir = tempfile::tempdir().expect("a directory");
    let grant = Grant {
        idle_timeout: Some(Duration::from_millis(1)),
        ..traces_in(dir.path())
    };
    // The app holds nothing for the model, which closes a connection without a trace.
    let quiet = app(|name, params| match name {
        "session.holds" => {
            Reply::Result(json!({ "windows": [holds_a_recording("w1")], "app_subscriptions": [] }))
        }
        _ => answer(name, params),
    });
    let mut client = Client::start(grant, vec![quiet]);
    client.call("element_tap", tap());
    std::thread::sleep(Duration::from_millis(100));
    let again = client.call("element_tap", tap());
    assert_eq!(again["isError"], false, "the connection is there: {again}");
    assert_eq!(leave(client).len(), 1);
}

/// The recording a trace holds is not the model's: it neither started it nor can stop it.
#[test]
fn the_recording_of_a_trace_is_no_hold_of_the_model() {
    let dir = tempfile::tempdir().expect("a directory");
    let grant = Grant {
        tiers: Tier::ALL.to_vec(),
        ..traces_in(dir.path())
    };
    let mut client = Client::start(grant, vec![shop()]);
    client.call("element_tap", tap());
    let held = client.call("session_holds", json!({}));
    let windows = json!([holds_a_recording("w2@0001")]);
    assert_eq!(held["structuredContent"]["windows"], windows, "{held}");
}

/// A server that only reads takes no driver's seat for its trace either.
#[test]
fn a_read_only_server_traces_as_an_observer() {
    let dir = tempfile::tempdir().expect("a directory");
    let grant = Grant {
        read_only: true,
        ..traces_in(dir.path())
    };
    let mut client = Client::start(grant, vec![shop()]);
    client.call("window_log", json!({}));
    assert_eq!(client.role(0), Some(ClientRole::Observer));
    assert_eq!(leave(client).len(), 1);
}

/// A call that no trace could hold is not made: the person asked for all of them.
#[test]
fn a_call_is_refused_where_its_trace_cannot_start() {
    let dir = tempfile::tempdir().expect("a directory");
    let taken = dir.path().join("taken");
    std::fs::write(&taken, "a file").expect("something else in its place");
    let app = app(|name, params| {
        assert_ne!(name, "element.tap", "it is not made");
        answer(name, params)
    });
    let mut client = Client::start(traces_in(&taken), vec![app]);
    client.refused("element_tap", tap());
    assert_eq!(leave(client), []);

    // What an app says of the recording it refused is said of the trace and not of the call, which
    // was not sent. No directory is left of it.
    let refuses = app_that_refuses_a_recording();
    let mut client = Client::start(traces_in(dir.path()), vec![refuses]);
    let error = client.refused("element_tap", tap());
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.contains("not sent") && message.contains("it hangs"),
        "{message}"
    );
    assert_eq!(
        (&error["retry"], &error["effect"]),
        (&json!("soon"), &Value::Null)
    );
    assert_eq!(listed(dir.path()), ["taken"]);
}

fn app_that_refuses_a_recording() -> ScriptedAgent {
    app(|name, params| match name {
        "recording.start" => {
            let mut error = ErrorObject::new(ErrorCode::Timeout, "it hangs");
            error.effect = Some(Effect::new(EffectKind::MayHaveRun));
            error.retry = Retry::Never;
            Reply::Error(error)
        }
        _ => answer(name, params),
    })
}

/// The model is told where its trace is and what writes it as a test, and by a server that keeps none
/// nothing of it.
#[test]
fn a_model_is_told_of_its_trace() {
    let said = |grant: Grant| -> String {
        let mut client = Client::start(grant, Vec::new());
        let answer = client.request("initialize", &json!({ "protocolVersion": "2025-11-25" }));
        let said = answer["result"]["instructions"].as_str();
        said.expect("instructions").to_owned()
    };
    let dir = tempfile::tempdir().expect("a directory");
    let traced = said(traces_in(dir.path()));
    assert!(
        traced.contains("`flui drive trace codegen <directory>`"),
        "{traced}"
    );
    let without_text = "leaves out the text";
    assert!(!traced.contains(without_text), "{traced}");
    let redacted = said(Grant {
        traces: Some(TraceOptions::new(dir.path())),
        ..Grant::default()
    });
    assert!(redacted.contains(without_text), "{redacted}");
    assert!(!said(Grant::default()).contains("trace codegen"));
}

/// An app whose windows are `windows`, which records the first alone.
fn app_of(windows: Value) -> ScriptedAgent {
    let methods: Vec<&str> = METHODS.iter().map(|row| row.name).collect();
    ScriptedAgent::start(
        &methods,
        Box::new(move |name, params| match name {
            "window.list" => Reply::Result(json!({ "windows": windows })),
            "recording.start" => {
                assert_eq!(
                    params["window"], windows[0],
                    "the window its header describes"
                );
                answer(name, params)
            }
            _ => answer(name, params),
        }),
    )
    .expect("the stand-in binds its endpoint")
}

/// An app of several windows, or of none yet, is driven and traced all the same: the recording is started
/// on the first.
#[test]
fn an_app_of_several_windows_or_none_is_traced() {
    for (windows, shown) in [
        (json!(["w1", "w2"]), json!(["w1@0001", "w2@0001"])),
        (json!([]), json!([])),
    ] {
        let dir = tempfile::tempdir().expect("a directory");
        let mut client = Client::start(traces_in(dir.path()), vec![app_of(windows.clone())]);
        let listed = client.call("window_list", json!({}));
        assert_eq!(listed["structuredContent"]["windows"], shown, "{listed}");
        let tapped = client.call("element_tap", tap());
        assert_eq!(tapped["isError"], false, "{tapped}");
        let kept = leave(client);
        assert_eq!(kept.len(), 1);
        let is_shown = windows != json!([]);
        assert_eq!(kept[0].recording.is_some(), is_shown, "{windows}");
    }
}

/// A capture a model looked at is evidence of its call where the person asked for captures, and is
/// counted where not.
#[test]
fn a_screenshot_a_model_took_is_evidence() {
    let pixels = [[10, 20, 30, 255], [0, 0, 0, 0]].concat();
    for (keeps, evidence, withheld) in [(true, 1, 0), (false, 0, 1)] {
        let dir = tempfile::tempdir().expect("a directory");
        let grant = Grant {
            traces: Some(TraceOptions::new(dir.path()).keep_captures(keeps)),
            ..Grant::default()
        };
        let rows = Pixels::rgba8(pixels.clone());
        let shot = Screenshot::new(CaptureSource::Presented, 2, 1, 1.0, rows);
        let app = app(move |name, params| match name {
            "window.screenshot" => Reply::Screenshot(shot.clone()),
            _ => answer(name, params),
        });
        let mut client = Client::start(grant, vec![app]);
        client.call("window_screenshot", json!({}));
        let trace = only_trace(client);
        let steps = trace.steps();
        let taken = steps
            .iter()
            .find(|step| step.command.method == "window.screenshot");
        let result = taken.and_then(|step| step.result).expect("its answer");
        assert_eq!(
            (result.evidence.len(), result.withheld),
            (evidence, withheld)
        );
        for name in &result.evidence {
            let file = trace.evidence(name).expect("an evidence name");
            let kept = read_png(&file).expect("the evidence reads back");
            assert_eq!(kept.pixel(0, 0), Some([10, 20, 30, 255]));
        }
    }
}

/// What a person does in the app while the model thinks is in the trace's recording as it happens: a
/// connection that nobody looks at keeps a bounded number of rows.
#[test]
fn a_trace_takes_what_the_app_sends_while_the_model_is_silent() {
    const ROWS: usize = 60;
    let dir = tempfile::tempdir().expect("a directory");
    let used = app(|name, params| {
        let result = match answer(name, params) {
            Reply::Result(result) if name == "element.tap" => result,
            other => return other,
        };
        let row = json!({
            "event": "recording.row",
            "params": { "recording": 1, "window": "w1", "row": { "gap": { "rows": 1 } } },
        });
        Reply::ResultThenLines {
            result,
            lines: vec![row; ROWS],
            then: AfterLines::Serve,
        }
    });
    let mut client = Client::start(traces_in(dir.path()), vec![used]);
    client.call("element_tap", tap());
    let input = dir.path().join("mcp-1.flui-trace").join("input.jsonl");
    let since = Instant::now();
    loop {
        let rows = std::fs::read_to_string(&input).expect("the recording's file");
        let taken = rows.lines().filter(|row| row.contains("gap")).count();
        if taken == ROWS {
            break;
        }
        assert!(
            since.elapsed() < Duration::from_secs(20),
            "{taken} of {ROWS}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(client);
}

/// An app that goes while the trace of its connection starts is an app that is not there yet: the call
/// waits for the next, and was not made of the first.
#[test]
fn an_app_that_goes_as_its_trace_starts_is_dialed_again() {
    let dir = tempfile::tempdir().expect("a directory");
    let goes = app(|name, params| match name {
        "recording.start" => Reply::Close,
        _ => answer(name, params),
    });
    let mut client = Client::start(traces_in(dir.path()), vec![goes, shop()]);
    let tapped = client.call("element_tap", tap());
    assert_eq!(tapped["isError"], false, "{tapped}");
    assert_eq!(leave(client).len(), 1);
    assert_eq!(listed(dir.path()), ["mcp-1.flui-trace"]);
}

/// The host hears of a trace that can no longer be written at once, and the model goes on without it.
#[test]
fn a_trace_that_fails_is_told_at_once_and_ends_no_call() {
    let dir = tempfile::tempdir().expect("a directory");
    let grant = Grant {
        traces: Some(TraceOptions::new(dir.path()).keep_captures(true)),
        ..Grant::default()
    };
    let mut shade = 0;
    let app = app(move |name, params| match name {
        "window.screenshot" => {
            // The trace writes no picture that it holds already.
            shade += 1;
            let pixels = Pixels::rgba8(vec![shade; 4]);
            Reply::Screenshot(Screenshot::new(CaptureSource::Presented, 1, 1, 1.0, pixels))
        }
        _ => answer(name, params),
    });
    let mut client = Client::start(grant, vec![app]);
    client.call("element_tap", tap());
    let trace = dir.path().join("mcp-1.flui-trace");
    let evidence = trace.join("evidence");
    std::fs::remove_dir_all(&evidence).expect("what the tap showed");
    std::fs::write(&evidence, "a file").expect("something in the captures' place");
    let shot = client.request(
        "tools/call",
        &json!({ "name": "window_screenshot", "arguments": {} }),
    );
    assert_eq!(shot["result"]["isError"], false, "{shot}");
    let told = client.kept.lock().clone();
    let [Err(why)] = &told[..] else {
        panic!("one trace, which failed: {told:?}");
    };
    assert!(why.contains("mcp-1.flui-trace"), "{why}");
    assert!(opening(&shot["result"]).contains(why.as_str()), "{shot}");

    let tapped = client.call("element_tap", tap());
    assert_eq!(tapped["isError"], false, "{tapped}");
    let kept = Arc::clone(&client.kept);
    drop(client);
    assert_eq!(kept.lock().len(), 1, "it is told once");
}

/// An app that starts answers before it has a window, whose input the trace then records from the start.
#[test]
fn a_trace_holds_out_for_the_window_of_an_app_that_starts() {
    let dir = tempfile::tempdir().expect("a directory");
    let methods: Vec<&str> = METHODS.iter().map(|row| row.name).collect();
    // Longer than an app is tried once, which holds out for a window too.
    let mut started = None;
    let starts = ScriptedAgent::start(
        &methods,
        Box::new(move |name, params| match name {
            "window.list"
                if started.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(1) =>
            {
                Reply::Result(json!({ "windows": [], "starting": true }))
            }
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => answer(name, params),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut client = Client::start(traces_in(dir.path()), vec![starts]);
    client.call("element_tap", tap());
    let kept = leave(client);
    assert!(kept[0].recording.is_some(), "{kept:?}");
}

/// The call that ends the app is the one a person most wants a test of, so its answer names the trace it
/// is the last call of, though the connection went with it.
#[test]
fn a_call_that_ends_the_app_names_its_trace() {
    let dir = tempfile::tempdir().expect("a directory");
    let crashes = app(|name, params| match name {
        "element.tap" => Reply::Close,
        _ => answer(name, params),
    });
    let mut client = Client::start(traces_in(dir.path()), vec![crashes]);
    let tapped = client.call("element_tap", tap());
    assert_eq!(tapped["isError"], true, "{tapped}");
    assert!(opening(&tapped).ends_with("mcp-1.flui-trace"), "{tapped}");
    assert_eq!(leave(client).len(), 1);
}

/// The trace of a connection whose first call was cancelled is named by the next answer there is.
#[test]
fn a_cancelled_call_does_not_swallow_the_name_of_its_trace() {
    let dir = tempfile::tempdir().expect("a directory");
    let (asked, calls) = mpsc::channel();
    let (let_go, waits) = mpsc::channel();
    let mut waits = Some(waits);
    let slow = app(move |name, params| {
        if name == "window.log"
            && let Some(waits) = waits.take()
        {
            asked.send(()).expect("the test waits");
            waits.recv().expect("the test lets it go");
        }
        answer(name, params)
    });
    let mut client = Client::start(traces_in(dir.path()), vec![slow]);
    let log = json!({ "name": "window_log", "arguments": {} });
    let id = client.send("tools/call", &log);
    calls
        .recv_timeout(Duration::from_secs(20))
        .expect("the call is made");
    client.write(cancelled(id));
    // Answered after the cancellation was read.
    client.request("ping", &json!({}));
    let_go.send(()).expect("the app waits");
    let next = client.call("window_log", json!({}));
    assert!(opening(&next).ends_with("mcp-1.flui-trace"), "{next}");
}

/// A client that leaves in the middle of a long call takes the call with it, and not the trace: that
/// ends whole, with the call that was withdrawn as its last. So it does where the client closes the
/// input, where it has the server's process told to end, and where it is gone itself.
#[test]
fn a_client_that_leaves_during_a_long_call_leaves_a_whole_trace() {
    let leaves: [fn(Client); 3] = [drop, Client::stops_the_server, |client| {
        assert_eq!(client.goes().kind(), ErrorKind::BrokenPipe);
    }];
    for leaves in leaves {
        let dir = tempfile::tempdir().expect("a directory");
        let (asked, calls) = mpsc::channel();
        let waits = app(move |name, params| {
            if name == "wait.until" {
                asked.send(()).expect("the test waits");
                let withdrawn = ErrorObject::new(ErrorCode::Timeout, "it was withdrawn");
                return Reply::ErrorOnceWithdrawn(withdrawn);
            }
            answer(name, params)
        });
        let mut client = Client::start(traces_in(dir.path()), vec![waits]);
        let wait = json!({ "condition": { "gone": { "role": "progressbar" } } });
        client.send(
            "tools/call",
            &json!({ "name": "wait_until", "arguments": wait }),
        );
        calls
            .recv_timeout(Duration::from_secs(20))
            .expect("the call is made");
        let trace = only_trace_after(client, leaves);
        assert!(trace.is_complete(), "{:?}", trace.rows().last());
        let steps = trace.steps();
        let last = steps.last().expect("the call is in it");
        assert_eq!(last.command.method, "wait.until");
        let answered = last.result.expect("the app answered it");
        assert_eq!(
            answered.error.as_ref().and_then(|error| error.code),
            Some(ErrorCode::Timeout)
        );
    }
}

/// A call cancelled while the trace of its connection starts leaves no connection behind: the next one
/// has a trace that knows its window.
#[test]
fn a_trace_whose_start_was_cancelled_is_started_again() {
    let dir = tempfile::tempdir().expect("a directory");
    let (asked, starts) = mpsc::channel();
    let held = app(move |name, params| {
        if name == "window.placement" {
            asked.send(()).expect("the test waits");
            let withdrawn = ErrorObject::new(ErrorCode::Timeout, "it was withdrawn");
            return Reply::ErrorOnceWithdrawn(withdrawn);
        }
        answer(name, params)
    });
    let mut client = Client::start(traces_in(dir.path()), vec![held, app(answer)]);
    let call = json!({ "name": "element_tap", "arguments": tap() });
    let cancels = client.send("tools/call", &call);
    starts
        .recv_timeout(Duration::from_secs(20))
        .expect("the trace starts");
    client.write(cancelled(cancels));
    let tapped = client.call("element_tap", tap());
    assert_eq!(tapped["isError"], false, "{tapped}");
    let trace = only_trace_after(client, drop);
    assert!(trace.header().window.is_some(), "{:?}", trace.header());
}

/// A client that keeps its end of the streams open and reads no more holds up neither the server that
/// is told to end nor the end of its trace.
#[test]
fn a_client_that_reads_no_more_leaves_a_whole_trace() {
    let dir = tempfile::tempdir().expect("a directory");
    let mut client = Client::start_on_a_full_pipe(traces_in(dir.path()), vec![app(answer)]);
    client.call("element_tap", tap());
    client.send("ping", &json!({}));
    let trace = only_trace_after(client, Client::stops_the_server);
    assert!(trace.is_complete(), "{:?}", trace.rows().last());
}

/// An app that goes while the model is silent ends its trace there and then, with no call to find out.
#[test]
fn a_trace_ends_with_its_app_while_the_model_is_silent() {
    let dir = tempfile::tempdir().expect("a directory");
    let goes = app(|name, params| {
        let Reply::Result(result) = answer(name, params) else {
            unreachable!("the shop answers all it is asked");
        };
        if name == "element.tap" {
            Reply::ResultThenClose(result)
        } else {
            Reply::Result(result)
        }
    });
    let mut client = Client::start(traces_in(dir.path()), vec![goes]);
    client.call("element_tap", tap());
    let since = Instant::now();
    while client.kept.lock().is_empty() {
        assert!(since.elapsed() < Duration::from_secs(20), "nobody looked");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(leave(client).len(), 1);
}

/// A trace is one line of steps, and the test written from it does them one after another: a server
/// that keeps one makes a wait as every other call, and none after it before it ended.
#[test]
fn a_trace_holds_a_wait_where_it_was_made() {
    let dir = tempfile::tempdir().expect("a directory");
    let (asks, asked) = mpsc::channel();
    let (lets_go, waits) = mpsc::channel::<()>();
    let agent = app(move |name, params| {
        if name == "wait.until" {
            let _ = asks.send(name.to_owned());
            let _ = waits.recv_timeout(LIMIT);
        } else if name == "element.tap" {
            let _ = asks.send(name.to_owned());
        }
        answer(name, params)
    });
    let mut client = Client::start(traces_in(dir.path()), vec![agent]);
    let appears = json!({ "condition": { "appears": { "role": "button" } } });
    let call = |tool: &str, arguments| json!({ "name": tool, "arguments": arguments });
    let wait = client.send("tools/call", &call("wait_until", appears));
    let tap = client.send("tools/call", &call("element_tap", tap()));
    assert_eq!(asked.recv_timeout(LIMIT).as_deref(), Ok("wait.until"));
    client.request("ping", &json!({}));
    // What the server had made of the second would have come by now.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(asked.try_recv(), Err(mpsc::TryRecvError::Empty));
    lets_go.send(()).expect("the app waits");
    assert_eq!(
        [client.answer()["id"].take(), client.answer()["id"].take()],
        [wait, tap]
    );
}

/// A model that lets the app go ends its trace, and one that stops waiting for that is let go too,
/// though the app does not answer the stop of the trace's recording: the calls behind it are made.
#[test]
fn a_close_nobody_waits_for_does_not_hold_up_the_calls_after_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let (stopping, stops) = mpsc::channel();
    let hangs = app(move |name, params| match name {
        "recording.stop" => {
            let _ = stopping.send(());
            Reply::ErrorOnceWithdrawn(ErrorObject::new(ErrorCode::Timeout, "let go"))
        }
        _ => answer(name, params),
    });
    let mut client = Client::start(traces_in(dir.path()), vec![hangs, shop()]);
    client.call("element_tap", tap());
    let close = json!({ "name": "session_close", "arguments": {} });
    let close = client.send("tools/call", &close);
    stops.recv_timeout(LIMIT).expect("the trace is ended");
    let cancelled_at = Instant::now();
    client.write(cancelled(close));
    let tapped = client.call("element_tap", tap());
    assert_eq!(tapped["isError"], false, "{tapped}");
    // The app has fifteen seconds to answer a call somebody waits for.
    assert!(cancelled_at.elapsed() < Duration::from_secs(10));
    assert_eq!(
        listed(dir.path()),
        ["mcp-1.flui-trace", "mcp-2.flui-trace"],
        "the next call has a trace of its own"
    );
    let kept = leave(client);
    assert_eq!(kept.len(), 2, "each trace ended");
}
