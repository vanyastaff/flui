//! `flui drive`, end to end against a stand-in agent.
//!
//! The stand-in binds the endpoint in the environment the command reads and answers what the
//! command asks. The real agent's half is pinned by `flui-runtime`'s tests and the driver's by
//! `flui-driver`'s; what is pinned here is the command's: the role it connects in, what it
//! sends, what it prints and how it ends.
#![cfg(unix)]

use std::io::{BufRead as _, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use flui_driver::pixels::read_png;
use flui_protocol::envelope::Greeting;
use flui_protocol::framing::{BlobId, Frame};
use flui_protocol::session::ClientRole;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::peer::{Peer, TOKEN};

/// A project directory with an app's endpoint bound in it.
fn app() -> (TempDir, UnixListener) {
    let project = TempDir::new().expect("a directory");
    let listener = UnixListener::bind(project.path().join("agent.sock")).expect("bind");
    (project, listener)
}

fn flui_drive(dir: &Path, args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_flui"))
        .current_dir(dir)
        .env("FLUI_AGENT_ENDPOINT", dir.join("agent.sock"))
        .env("FLUI_AGENT_TOKEN", TOKEN)
        .arg("drive")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flui drive")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Each line of the command's standard output, as `--json` writes it.
fn events(output: &Output) -> Vec<Value> {
    text(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("a line of JSON"))
        .collect()
}

/// The role the client asked for in its hello.
fn role(peer: &Peer<UnixStream>) -> ClientRole {
    let Greeting { hello, .. } = serde_json::from_str(&peer.hello).expect("a hello");
    hello.role
}

/// A button named `name`, as a snapshot reports it.
fn button(element: u64, name: &str) -> Value {
    json!({
        "id": format!("e{element}"),
        "role": "button",
        "native_role": "button",
        "name": name,
        "actions": ["invoke"],
    })
}
/// [`button`] as the root of a tree.
fn root(element: u64, name: &str) -> Value {
    let mut node = button(element, name);
    node["depth"] = json!(0);
    node
}

/// A read is made as an observer, so it never takes the seat of whoever drives the app, and an
/// action as the driver. Neither names the window: the command finds the app's one.
#[test]
fn a_command_reads_as_an_observer_and_acts_as_the_driver() {
    let (project, listener) = app();
    let read = flui_drive(project.path(), &["window", "snapshot", "--max-depth", "2"]);
    let mut peer = Peer::serving(&listener, &["window.list", "window.snapshot"]);
    assert_eq!(role(&peer), ClientRole::Observer);
    let (id, method, _) = peer.request();
    assert_eq!(method, "window.list");
    peer.answer(&id, &json!({ "windows": ["w3"] }));
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), params),
        (
            "window.snapshot",
            json!({ "window": "w3", "query": { "max_depth": 2 } })
        )
    );
    peer.answer(
        &id,
        &json!({ "nodes": [root(5, "Increment")], "truncated": false }),
    );
    let output = read.wait_with_output().expect("the command ends");
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "- button \"Increment\" [ref=e5@0001] [actions=invoke]\n"
    );

    let act = flui_drive(
        project.path(),
        &[
            "element",
            "perform-action",
            "--element",
            "e5@0001",
            "--action",
            "invoke",
        ],
    );
    let mut peer = Peer::serving(&listener, &["window.list", "element.perform_action"]);
    assert_eq!(role(&peer), ClientRole::Driver);
    let (id, _, _) = peer.request();
    peer.answer(&id, &json!({ "windows": ["w3"] }));
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), params),
        (
            "element.perform_action",
            json!({ "target": { "element": "w3/e5" }, "action": "invoke" })
        )
    );
    peer.answer(
        &id,
        &json!({ "via": "semantic", "effect": { "kind": "ran" } }),
    );
    let output = act.wait_with_output().expect("the command ends");
    assert!(output.status.success(), "{}", text(&output.stderr));
}

/// With `--json` a handle is written with its run as the text writes it: a script gives it back as
/// a person does.
#[test]
fn json_names_the_run_of_each_handle() {
    let (project, listener) = app();
    let table: [(&[&str], Value, Value); 3] = [
        (
            &["--json", "window", "list"],
            json!({ "windows": ["w1", "w2"] }),
            json!({ "windows": ["w1@0001", "w2@0001"] }),
        ),
        (
            &["--json", "window", "snapshot", "--window", "w1@0001"],
            json!({ "nodes": [root(5, "Save")], "truncated": false }),
            json!({ "nodes": [{ "id": "e5@0001" }] }),
        ),
        (
            &["--json", "app", "trail", "--since", "t4@0001"],
            json!({ "entries": [{ "id": "t5", "kind": "key", "taken": true }] }),
            json!({ "entries": [{ "id": "t5@0001" }] }),
        ),
    ];
    for (line, answer, written) in table {
        let read = flui_drive(project.path(), line);
        let methods = ["window.list", "window.snapshot", "app.trail"];
        let mut peer = Peer::serving(&listener, &methods);
        let (id, _, params) = peer.request();
        peer.answer(&id, &answer);
        let since = line.contains(&"--since").then_some("t4");
        assert_eq!(params["since"].as_str(), since, "{line:?}");
        let output = read.wait_with_output().expect("the command ends");
        assert!(output.status.success(), "{}", text(&output.stderr));
        let said = &events(&output)[0]["result"];
        assert_eq!(said["windows"], written["windows"], "{line:?}: {said}");
        assert_eq!(said["nodes"][0]["id"], written["nodes"][0]["id"], "{said}");
        let entry = |answer: &Value| answer["entries"][0]["id"].clone();
        assert_eq!(entry(said), entry(&written), "{line:?}: {said}");
    }
}

/// A refusal of the app exits 1, and `--json` carries the app's own error object, whose code a
/// script branches on.
#[test]
fn a_refused_call_exits_1_with_the_apps_error() {
    let (project, listener) = app();
    let call = flui_drive(
        project.path(),
        &["--json", "window", "snapshot", "--window", "w1@0001"],
    );
    let mut peer = Peer::serving(&listener, &["window.snapshot"]);
    let (id, _, _) = peer.request();
    peer.refuse(&id, "the window is closing");
    let output = call.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let events = events(&output);
    assert_eq!(events[0]["event"], "drive.error");
    assert_eq!(events[0]["method"], "window.snapshot");
    assert_eq!(events[0]["error"]["code"], "busy");
    assert_eq!(events[0]["error"]["message"], "the window is closing");
    assert_eq!(events[1]["event"], "error");
    assert_eq!(events[1]["code"], 1);
}

/// Each run of an app numbers its elements from the start, and a command keeps nothing of the one
/// before, so the handle itself says which run it is of (ADR-0502): one of an earlier run is refused
/// before anything is sent.
#[test]
fn a_handle_one_command_printed_is_refused_once_the_app_is_replaced() {
    let (project, listener) = app();
    let printed_by = |nth| {
        let read = flui_drive(project.path(), &["window", "snapshot"]);
        let mut peer = Peer::run(&listener, nth, &["window.list", "window.snapshot"]);
        let (id, _, _) = peer.request();
        peer.answer(&id, &json!({ "windows": ["w1"] }));
        let (id, _, _) = peer.request();
        let answer = json!({ "nodes": [root(5, "Save")], "truncated": false });
        peer.answer(&id, &answer);
        let output = read.wait_with_output().expect("the command ends");
        assert!(output.status.success(), "{}", text(&output.stderr));
        let line = text(&output.stdout);
        let (_, handle) = line.split_once("[ref=").expect("a handle");
        handle.split(']').next().expect("its end").to_owned()
    };
    let first = printed_by(1);
    let second = printed_by(2);
    assert_eq!((first.as_str(), second.as_str()), ("e5@0001", "e5@0002"));

    let in_window = |handle: &str| format!("w1/{handle}");
    let tap = |handle: &str| {
        flui_drive(
            project.path(),
            &["--json", "element", "tap", "--element", handle],
        )
    };
    // What the run refuses names its elements as the command takes them.
    let refusals = [
        (
            json!({ "code": "gone", "message": "it went", "retry": "never",
                    "kind": "element", "handle": "w1/e5" }),
            ("handle", "w1/e5@0002"),
        ),
        (
            json!({ "code": "not_actionable", "message": "another is over it", "retry": "soon",
                    "failed": "receives", "covered_by": "- dialog [ref=e9]" }),
            ("covered_by", "- dialog [ref=e9@0002]"),
        ),
    ];
    for (refusal, (field, named)) in refusals {
        let act = tap(&in_window(&second));
        let mut peer = Peer::run(&listener, 2, &["element.tap"]);
        let (id, method, params) = peer.request();
        assert_eq!(
            (method.as_str(), params),
            (
                "element.tap",
                json!({ "target": { "element": "w1/e5" }, "via": {} })
            )
        );
        peer.refuse_with(&id, &refusal);
        let output = act.wait_with_output().expect("the command ends");
        assert_eq!(events(&output)[0]["error"][field], named);
    }

    for (handle, now) in [(in_window(&first), 2), (in_window(&second), 3)] {
        let act = tap(&handle);
        let mut peer = Peer::run(&listener, now, &["element.tap"]);
        assert!(peer.is_gone(), "run {now} was asked to tap {handle}");
        let output = act.wait_with_output().expect("the command ends");
        assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
        let events = events(&output);
        assert_eq!(events[0]["event"], "drive.error");
        assert_eq!(events[0]["error"]["code"], "stale", "{}", events[0]);
        assert_eq!(events[0]["error"]["handle"], *handle);
    }
}

/// A handle that does not say which run it is of names nothing, and neither does a place in a
/// journal without its window: each is refused before the command connects, so here there is no app.
#[test]
fn a_call_that_does_not_say_which_run_it_is_of_is_refused_unsent() {
    let project = TempDir::new().expect("a directory");
    let table: [(&[&str], &str); 10] = [
        (
            &["element", "tap", "--target", "w1/e5"],
            "`w1/e5`: it does not say which run of the app it is of",
        ),
        (
            &["window", "snapshot", "--window", "w1"],
            "`w1`: it does not say",
        ),
        (
            &["element", "tap", "--target", "w1@0001/e5@0001"],
            "more than once",
        ),
        (&["window", "log", "--since", "4"], "name its `window` too"),
        (&["app", "trail", "--since", "t4"], "`t4`: it does not say"),
        (&["app", "trail", "--since", "4"], "names them (`t47@7f2m`)"),
        (
            &["inspect", "layer-tree", "--root", "l7.4"],
            "names them (`v3.2@7f2m`)",
        ),
        (&["element", "tap", "--at", "4,5"], "name its `window` too"),
        (
            &["inspect", "widget-tree", "--root", "v3.2"],
            "it does not say which run of the app it is of",
        ),
        (
            &[
                "window", "snapshot", "--window", "w1@0001", "--root", "e4@0002",
            ],
            "are of two runs of the app",
        ),
    ];
    for (line, says) in table {
        let output = flui_drive(project.path(), line)
            .wait_with_output()
            .expect("the command ends");
        let said = text(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{line:?}: {said}");
        // A long line is wrapped for a terminal.
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(said.contains(says), "{line:?}: {said}");
    }
}

/// A wait that ran out is an answer, and the command still fails: a script goes on only when
/// what it waited for happened.
#[test]
fn a_wait_that_ran_out_is_printed_and_exits_1() {
    let (project, listener) = app();
    let wait = flui_drive(
        project.path(),
        &[
            "--json",
            "wait",
            "until",
            "--window",
            "w1@0001",
            "--appears",
            "name=Saved",
        ],
    );
    let mut peer = Peer::serving(&listener, &["wait.until"]);
    let (id, method, params) = peer.request();
    assert_eq!(method, "wait.until");
    assert_eq!(
        params["condition"],
        json!({ "appears": { "name": { "match": "exact", "text": "Saved" } } })
    );
    let answer = json!({
        "end": "unsatisfied",
        "frames": 12,
        "observation": { "revision": 4, "count": 0 },
    });
    peer.answer(&id, &answer);
    let output = wait.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let events = events(&output);
    assert_eq!(
        events[0],
        json!({ "event": "drive.answer", "method": "wait.until", "result": answer })
    );
    assert_eq!(
        events[1]["message"],
        "the wait ended unsatisfied after 12 frames"
    );
}

/// A hold ends with the command that made it, so the command is refused before it connects:
/// here there is no app to connect to.
#[test]
fn a_hold_is_refused_with_the_capability_that_would_keep_it() {
    let project = TempDir::new().expect("a directory");
    let output = flui_drive(
        project.path(),
        &[
            "--json",
            "call",
            "perf.start",
            "--params",
            r#"{"window":"w1@0001"}"#,
        ],
    )
    .wait_with_output()
    .expect("the command ends");
    assert_eq!(output.status.code(), Some(2), "{}", text(&output.stderr));
    let events = events(&output);
    assert_eq!(events[0]["event"], "drive.error");
    assert_eq!(events[0]["error"]["code"], "not_supported");
    assert_eq!(events[0]["error"]["capability"], "drive_session");
}

/// With no app running the command says how to start one.
#[test]
fn without_an_app_the_command_says_how_to_start_one() {
    let project = TempDir::new().expect("a directory");
    let output = Command::new(env!("CARGO_BIN_EXE_flui"))
        .current_dir(project.path())
        .env_remove("FLUI_AGENT_ENDPOINT")
        .env_remove("FLUI_AGENT_TOKEN")
        .args(["drive", "window", "list"])
        .output()
        .expect("run flui drive");
    assert_eq!(output.status.code(), Some(1));
    let said = text(&output.stderr);
    assert!(said.contains("flui run --agent"), "{said}");
}

/// What the run serves is asked of the run, at the endpoint its session file names, and never of
/// the app. A build that failed is an answer and still exits 1; a refusal carries the run's error.
#[test]
fn a_reload_is_asked_of_the_run_that_builds_the_app() {
    let project = TempDir::new().expect("a directory");
    let socket = |name: &str| project.path().join(name);
    let app = UnixListener::bind(socket("agent.sock")).expect("bind");
    let run = UnixListener::bind(socket("run.sock")).expect("bind");
    let session = json!({
        "endpoint": { "local": socket("agent.sock") },
        "token": TOKEN,
        "pid": std::process::id(),
        "run": socket("run.sock"),
    });
    std::fs::write(socket("session.json"), session.to_string()).expect("the session file");
    let reload = || {
        let session = socket("session.json");
        let session = session.to_str().expect("a UTF-8 path");
        flui_drive(
            project.path(),
            &["--json", "app", "reload", "--session", session],
        )
    };

    let failed = reload();
    let mut peer = Peer::serving(&run, &["app.reload"]);
    let (id, method, params) = peer.request();
    assert_eq!((method.as_str(), params), ("app.reload", json!({})));
    peer.answer(
        &id,
        &json!({ "outcome": { "failed": { "diagnostics": [], "omitted": 0 } }, "elapsed_ms": 4 }),
    );
    let output = failed.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let said = events(&output);
    assert_eq!(said[0]["event"], "drive.answer");
    assert_eq!(said[1]["message"], "the build failed; the errors are above");

    let refused = reload();
    let mut peer = Peer::serving(&run, &["app.reload"]);
    let (id, _, _) = peer.request();
    peer.refuse(&id, "a build is under way");
    let output = refused.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let said = events(&output);
    assert_eq!(said[0]["event"], "drive.error");
    assert_eq!(said[0]["method"], "app.reload");
    assert_eq!(said[0]["error"]["message"], "a build is under way");
    assert_eq!(said[1]["message"], "a build is under way");

    // One the run took and never answered may have built: no script starts it again unread.
    let lost = reload();
    let mut peer = Peer::serving(&run, &["app.reload"]);
    peer.request();
    drop(peer);
    let output = lost.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let said = events(&output);
    assert_eq!(said[0]["event"], "drive.error");
    assert_eq!(said[0]["error"]["code"], "gone");
    assert_eq!(said[0]["error"]["effect"]["kind"], "may_have_run");
    assert!(
        said[1]["message"]
            .as_str()
            .is_some_and(|it| it.contains("may have run")),
        "{}",
        said[1]
    );

    app.set_nonblocking(true).expect("a listener asked once");
    assert!(app.accept().is_err(), "the app is not asked");
}

/// A reader that has what it wanted (`flui drive … | head`) is no failure; an output that cannot
/// take the answer is one.
#[test]
fn an_answer_nobody_reads_to_its_end_is_no_failure() {
    let answered = |stdout: Stdio, is_read: bool| {
        let (project, listener) = app();
        let mut call = Command::new(env!("CARGO_BIN_EXE_flui"))
            .current_dir(project.path())
            .env("FLUI_AGENT_ENDPOINT", project.path().join("agent.sock"))
            .env("FLUI_AGENT_TOKEN", TOKEN)
            .args(["drive", "window", "list"])
            .stdout(stdout)
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn flui drive");
        let mut peer = Peer::serving(&listener, &["window.list"]);
        let (id, _, _) = peer.request();
        if !is_read {
            drop(call.stdout.take());
        }
        peer.answer(&id, &json!({ "windows": ["w1"] }));
        call.wait_with_output().expect("the command ends").status
    };
    assert_eq!(answered(Stdio::piped(), false).code(), Some(0));
    #[cfg(target_os = "linux")]
    {
        let full = std::fs::File::options().write(true).open("/dev/full");
        let full = full.expect("a device that is always full");
        assert_eq!(answered(Stdio::from(full), true).code(), Some(1));
    }
}

/// What an app answers a capture of two pixels with, and the rows that follow.
fn two_pixels() -> (Value, Vec<u8>) {
    let rows = vec![98, 0, 238, 255, 250, 250, 252, 255];
    let result = json!({
        "source": "presented", "width": 2, "height": 1, "scale": 2.0, "frame": 7,
        "blob": { "id": 1, "bytes": rows.len(), "media": "image/x-rgba8" },
    });
    (result, rows)
}

/// `flui drive` with `args`, a capture written to a file of the project, against an app of one
/// window that answers it with [`two_pixels`].
fn capture_with(args: &[&str]) -> (TempDir, Output) {
    let (project, listener) = app();
    let command = flui_drive(project.path(), args);
    let mut peer = Peer::serving(&listener, &["window.list", "window.screenshot"]);
    assert_eq!(role(&peer), ClientRole::Observer);
    let (id, _, _) = peer.request();
    peer.answer(&id, &json!({ "windows": ["w1"] }));
    let (id, method, params) = peer.request();
    assert_eq!(method, "window.screenshot");
    assert_eq!(params, json!({ "window": "w1" }));
    let (result, rows) = two_pixels();
    peer.answer(&id, &result);
    peer.send_frame(Frame::Payload {
        id: BlobId::new(1),
        bytes: rows,
    });
    let output = command.wait_with_output().expect("the command ends");
    (project, output)
}

/// A capture's answer names a payload, the rows of its pixels: they are written to the file `-o`
/// names as a PNG, and what is printed is what the file holds.
#[test]
fn a_screenshot_goes_to_the_file_the_command_names() {
    let (result, rows) = two_pixels();
    for json_output in [false, true] {
        let mut args = vec!["window", "screenshot", "-o", "shot.png"];
        if json_output {
            args.push("--json");
        }
        let (project, output) = capture_with(&args);
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        let written = read_png(&project.path().join("shot.png")).expect("a PNG");
        assert_eq!((written.width(), written.height()), (2, 1));
        assert_eq!(written.rgba(), rows);
        if json_output {
            assert_eq!(
                events(&output)[0]["file"],
                "shot.png",
                "{}",
                text(&output.stdout)
            );
            assert_eq!(events(&output)[0]["result"], result);
        } else {
            assert_eq!(
                text(&output.stdout),
                "shot.png: 2 x 1 pixels of what the window presents\n"
            );
        }
    }
}

/// A capture that cannot be written fails by the file's name, and with `--json` as the event every
/// refusal of the command is. Fails if a script reading events learns of it from the exit code
/// alone.
#[test]
fn a_screenshot_that_cannot_be_written_is_a_refusal() {
    let file = "no-such-directory/shot.png";
    let (_project, output) = capture_with(&["window", "screenshot", "-o", file, "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let events = events(&output);
    assert_eq!(events[0]["event"], "drive.error", "{events:?}");
    assert_eq!(events[0]["method"], "window.screenshot");
    let message = events[0]["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains(file), "{events:?}");
}

/// An image with nowhere to go, and a file for an answer that is no image, are each refused
/// before anything is asked: here there is no app to ask.
#[test]
fn a_file_is_named_for_an_image_and_for_nothing_else() {
    let project = TempDir::new().expect("a directory");
    let table: [(&[&str], &str); 3] = [
        (
            &["window", "screenshot"],
            "name the PNG it goes to with `-o`",
        ),
        (
            &[
                "call",
                "window.screenshot",
                "--params",
                r#"{"window":"w1"}"#,
            ],
            "name the PNG it goes to with `-o`",
        ),
        (
            &["call", "window.list", "-o", "list.png"],
            "`window.list` answers with no image to write with `-o`",
        ),
    ];
    for (args, says) in table {
        let output = flui_drive(project.path(), args)
            .wait_with_output()
            .expect("the command ends");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let said = text(&output.stderr);
        assert!(said.contains(says), "{args:?}: {said}");
    }
}

/// A call that names no window goes to the app's only one. With several, none is guessed at, and
/// where the app shows none there is none: each is refused as the app's own refusals are.
#[test]
fn a_call_that_names_no_window_is_refused_unless_there_is_one() {
    let table = [
        (
            json!(["w1", "w4"]),
            2,
            "invalid_argument",
            "2 windows (w1@0001, w4@0001): name one with --window, or in the element (`w1/e12@0001`)",
        ),
        (json!([]), 1, "not_found", "the app shows no window"),
    ];
    for (windows, code, error, says) in table {
        let (project, listener) = app();
        let call = flui_drive(project.path(), &["--json", "wait", "settled"]);
        let mut peer = Peer::serving(&listener, &["window.list", "wait.settled"]);
        let (id, _, _) = peer.request();
        peer.answer(&id, &json!({ "windows": windows }));
        let output = call.wait_with_output().expect("the command ends");
        assert_eq!(output.status.code(), Some(code), "{windows}");
        let events = events(&output);
        assert_eq!(events[0]["event"], "drive.error");
        assert_eq!(events[0]["method"], "wait.settled");
        assert_eq!(events[0]["error"]["code"], error);
        let said = events[1]["message"].as_str().expect("a message");
        assert!(said.contains(says), "{said}");
    }
}

/// An app that starts answers before it has a window, and the command meant the one that comes.
#[test]
fn a_command_right_after_the_start_waits_for_the_apps_window() {
    let (project, listener) = app();
    let call = flui_drive(project.path(), &["wait", "settled"]);
    let mut peer = Peer::serving(&listener, &["window.list", "wait.settled"]);
    let starts = json!({ "windows": [], "starting": true });
    for listed in [starts.clone(), starts, json!({ "windows": ["w1"] })] {
        let (id, method, _) = peer.request();
        assert_eq!(method, "window.list");
        peer.answer(&id, &listed);
    }
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), &params["window"]),
        ("wait.settled", &json!("w1"))
    );
    peer.answer(&id, &json!({ "frames": 1 }));
    drop(call.wait_with_output().expect("the command ends"));
}

/// Ctrl-C withdraws what the command asked: the app hears the request's own id, and what it says came
/// of the call is said to the person before the command exits 130. An app that says nothing keeps
/// nobody, and the command then says that the act may have run.
#[test]
fn ctrl_c_withdraws_the_commands_request_and_exits_130() {
    let answers = json!({ "code": "timeout", "message": "it never runs", "retry": "soon" });
    for answers in [Some(answers), None] {
        let (project, listener) = app();
        let tap = ["--json", "element", "tap", "--element", "w1/e4@0001"];
        let command = flui_drive(project.path(), &tap);
        let mut peer = Peer::serving(&listener, &["element.tap"]);
        let (id, ..) = peer.request();
        let asked = Instant::now();
        let pid = rustix::process::Pid::from_child(&command);
        rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
        assert_eq!(peer.withdrawn(), id);
        if let Some(error) = &answers {
            peer.refuse_with(&id, error);
        }
        let output = command.wait_with_output().expect("the command ends");
        assert!(asked.elapsed() < Duration::from_secs(10), "it is prompt");
        assert_eq!(output.status.code(), Some(130), "{}", text(&output.stderr));
        let events = events(&output);
        let [refused, ended] = &events[..] else {
            panic!("what came of the call, and the end: {events:?}");
        };
        assert_eq!(refused["event"], "drive.error", "{refused}");
        let error = &refused["error"];
        assert_eq!(error["code"], "timeout", "{refused}");
        let ran = answers.is_none().then_some("may_have_run");
        assert_eq!(error["effect"]["kind"].as_str(), ran, "{refused}");
        assert_eq!(ended["code"], 130, "{ended}");
        assert!(peer.is_gone(), "the command asked nothing more");
    }
}

/// An answer that crossed the withdrawal is printed as any other: the call was made. The command is
/// an interrupted one all the same, so a script does not go on.
#[test]
fn an_answer_that_crosses_ctrl_c_is_printed_and_exits_130() {
    let (project, listener) = app();
    let command = flui_drive(project.path(), &["--json", "window", "list"]);
    let mut peer = Peer::serving(&listener, &["window.list"]);
    let (id, ..) = peer.request();
    let pid = rustix::process::Pid::from_child(&command);
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
    peer.withdrawn();
    peer.answer(&id, &json!({ "windows": ["w1"] }));
    let output = command.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(130), "{}", text(&output.stderr));
    let events = events(&output);
    assert_eq!(
        events[0]["result"]["windows"],
        json!(["w1@0001"]),
        "{events:?}"
    );
}

/// So is one whose answer cannot be written where the command was to write it.
#[test]
fn an_interrupted_command_that_cannot_write_its_answer_exits_130() {
    let (project, listener) = app();
    let nowhere = project.path().join("no such directory").join("shot.png");
    let nowhere = nowhere.to_str().expect("a path in Unicode");
    let shot = [
        "--json",
        "window",
        "screenshot",
        "--window",
        "w1@0001",
        "--output",
        nowhere,
    ];
    let command = flui_drive(project.path(), &shot);
    let mut peer = Peer::serving(&listener, &["window.screenshot"]);
    let (id, ..) = peer.request();
    let pid = rustix::process::Pid::from_child(&command);
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
    peer.withdrawn();
    peer.answer(&id, &json!({}));
    let output = command.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(130), "{}", text(&output.stderr));
    let events = events(&output);
    assert_eq!(events[0]["event"], "drive.error", "{events:?}");
}

/// Waits for `command` to end, and gives its exit code.
fn exits_soon(command: &mut Child) -> Option<i32> {
    let since = Instant::now();
    loop {
        if let Some(status) = command.try_wait().expect("its state") {
            return status.code();
        }
        assert!(since.elapsed() < Duration::from_secs(10), "it goes on");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An answer larger than a pipe holds, which nobody reads, does not keep a command that is told to
/// stop.
#[test]
fn a_command_told_to_stop_does_not_wait_for_its_reader() {
    let (project, listener) = app();
    let mut command = flui_drive(project.path(), &["--json", "window", "list"]);
    let mut peer = Peer::serving(&listener, &["window.list"]);
    let (id, ..) = peer.request();
    let windows: Vec<String> = (1..=40_000).map(|window| format!("w{window}")).collect();
    peer.answer(&id, &json!({ "windows": windows }));
    let mut answer = BufReader::new(command.stdout.take().expect("its output"));
    let begins = answer.fill_buf().expect("the answer begins");
    assert_ne!(begins, b"");
    let pid = rustix::process::Pid::from_child(&command);
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).expect("signalled");
    assert_eq!(exits_soon(&mut command), Some(130));
    drop(answer);
}
