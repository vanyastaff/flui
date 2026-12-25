//! The trace a drive session keeps, end to end against a stand-in app: what was done by handles from
//! the command line, written as a test that finds the elements again, and done again in another run.

use std::io::Write as _;
#[cfg(unix)]
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::thread::{self, JoinHandle};
#[cfg(unix)]
use std::time::{Duration, Instant};

use flui_protocol::method::{ElementLocator, ElementTap, Method as _, WaitUntil, WindowList};
use flui_protocol::method::{RecordingStart, RecordingStop, WindowPlacement, WindowScreenshot};
use serde_json::{Value, json};

#[cfg(unix)]
use super::cli_drive_session::command;
use super::cli_drive_session::{Project, Session, satisfied, succeeded};
use super::peer::Peer;

/// The app's window and its one button, which another run names by other handles, and what a tap on
/// it does.
#[derive(Clone, Copy)]
struct Shop {
    window: &'static str,
    button: &'static str,
    /// The element a tap says it pressed, where it was aimed at one by its handle.
    pressed: &'static str,
    effect: &'static str,
}

const SHOP: Shop = Shop {
    window: "w1",
    button: "w1/e4",
    pressed: "w1/e4",
    effect: "ran",
};

/// A [`Shop`] that answers whatever it is asked until its client leaves, and then what it was asked.
struct Open(JoinHandle<Vec<(String, Value)>>);

impl Shop {
    const METHODS: [&str; 6] = [
        ElementLocator::NAME,
        ElementTap::NAME,
        WaitUntil::NAME,
        WindowList::NAME,
        WindowPlacement::NAME,
        WindowScreenshot::NAME,
    ];

    /// Accepts the client that connects to `project`'s app, and serves it.
    fn open(self, project: &Project) -> Open {
        let peer = Peer::serving(&project.app, &Self::METHODS);
        Open(thread::spawn(move || self.serve(peer)))
    }

    fn serve(self, mut peer: Peer) -> Vec<(String, Value)> {
        let mut asked = Vec::new();
        while let Some(line) = peer.next_line() {
            let withdrawn = &line["cancel"];
            if !withdrawn.is_null() {
                let over = json!({ "code": "timeout", "message": "withdrawn", "retry": "soon" });
                peer.refuse_with(withdrawn, &over);
                continue;
            }
            let method = line["method"].as_str().expect("a method").to_owned();
            let params = line["params"].clone();
            // It has no such thing for as long as anyone waits.
            if params["condition"]["appears"]["name"]["text"] != "Never" {
                peer.answer(&line["id"], &self.answer(&method, &params));
            }
            asked.push((method, params));
        }
        asked
    }

    fn answer(self, method: &str, params: &Value) -> Value {
        match method {
            WindowList::NAME => json!({ "windows": [self.window] }),
            WindowPlacement::NAME => json!({
                "window": self.window, "size": { "width": 320.0, "height": 200.0 }, "scale": 2.0,
                "visible": true, "focused": true,
            }),
            ElementLocator::NAME => {
                assert_eq!(params["element"], self.button);
                let name = json!({ "match": "exact", "text": "Buy" });
                json!({ "locator": { "role": "button", "name": name }, "revision": 1 })
            }
            ElementTap::NAME => {
                let by_handle = params["target"]["element"].is_string();
                let element = if by_handle { self.pressed } else { self.button };
                json!({
                    "effect": { "kind": self.effect }, "element": element, "via": "synthetic",
                    "observed": { "from": 1, "to": 2 },
                })
            }
            WaitUntil::NAME => satisfied(),
            other => panic!("nobody asks this of the shop: {other}"),
        }
    }
}

impl Open {
    /// What it was asked, once its client left.
    fn asked(self) -> Vec<(String, Value)> {
        self.0.join().expect("the shop answers each request")
    }

    /// What each tap it was asked for was aimed at, once its client left.
    fn taps(self) -> Vec<Value> {
        let asked = self.asked().into_iter();
        asked
            .filter_map(|(method, params)| {
                (method == ElementTap::NAME).then(|| params["target"].clone())
            })
            .collect()
    }
}

/// A session over [`SHOP`] that keeps a trace of itself in `buy-now.flui-trace`.
fn traced(project: &Project, options: &[&str]) -> (Session, Open) {
    let start = ["--json", "session", "start", "--trace", TRACE];
    let process = project.drive(&[&start, options].concat());
    let shop = SHOP.open(project);
    (project.started(process), shop)
}

const TRACE: &str = "buy-now.flui-trace";
const TAP: [&str; 4] = ["element", "tap", "--element", "e4@0001"];
const WAIT_FOR_SAVED: [&str; 4] = ["wait", "until", "--appears", "name=Saved"];

fn said(output: &[u8]) -> String {
    String::from_utf8_lossy(output).into_owned()
}

/// What `drive` said it did not do, with the exit code `code`.
fn refused(output: &Output, code: i32) -> String {
    let why = said(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{why}");
    why
}

/// The button is tapped by the handle a person read, in a session; the test finds it by what it is.
/// It is named after the trace and starts this package's binary, unless told otherwise, and is never
/// written over a file that is there.
#[test]
fn a_session_becomes_a_test_that_finds_what_was_named_by_handle() {
    let project = Project::new();
    let (session, shop) = traced(&project, &["--keep-text"]);
    succeeded(project.drive(&TAP));
    succeeded(project.drive(&WAIT_FOR_SAVED));
    succeeded(project.drive(&["session", "stop"]));
    let (ended, code) = session.ended();
    assert_eq!((&ended["why"], code), (&json!("closed"), Some(0)));
    let trace = json!({ "dir": TRACE, "commands": 4, "complete": true, "gaps": 0 });
    assert_eq!(
        ended["trace"], trace,
        "a call, and the window it names, each"
    );
    assert_eq!(shop.taps(), [json!({ "element": "w1/e4" })]);

    let codegen = ["trace", "codegen", TRACE];
    let headless = ["--name", "it_buys", "--launch", "Launch::headless(|| Shop)"];
    let written = project.ended(&[&codegen[..], &headless].concat());
    let test = said(&written.stdout);
    assert!(written.status.success(), "{}", said(&written.stderr));
    let scenario = "fn it_buys<C: Connection>(t: &mut Tester<C>) {
    t.tap(&find::button(\"Buy\"));
";
    assert!(test.contains(scenario), "{test}");
    assert!(
        test.contains("Driver::launch(Launch::headless(|| Shop))"),
        "{test}"
    );

    let in_memory = ["--name", "it_buys", "--root", "shop::app"];
    let written = succeeded(project.drive(&[&codegen[..], &in_memory].concat()));
    let test = said(&written.stdout);
    assert!(test.contains(scenario), "{test}");
    assert!(
        test.contains("flui::testing::scenarios! {\n    root: shop::app,"),
        "{test}"
    );
    assert!(!test.contains("Driver"), "nothing is started: {test}");
    let both = [&codegen[..], &in_memory, &headless[2..]].concat();
    refused(&project.ended(&both), 2);

    let nowhere = refused(&project.ended(&codegen), 2);
    assert!(
        nowhere.contains("--launch"),
        "no package is here: {nowhere}"
    );
    let manifest = "[package]\nname = \"shop\"\nedition = \"2024\"\n[workspace]\n";
    std::fs::write(project.dir.path().join("Cargo.toml"), manifest).expect("a manifest");
    std::fs::create_dir(project.dir.path().join("src")).expect("a directory");
    std::fs::write(project.dir.path().join("src/main.rs"), "fn main() {}").expect("a binary");
    let to_file = [&codegen[..], &["-o", "buy.rs"]].concat();
    let written = succeeded(project.drive(&[&["--json"], &to_file[..]].concat()));
    let event: Value = serde_json::from_slice(&written.stdout).expect("an event");
    assert_eq!(event["file"], "buy.rs", "{event}");
    let file = project.dir.path().join("buy.rs");
    let test = std::fs::read_to_string(&file).expect("the test");
    let starts = "fn buy_now_in_the_app() {
    let mut t = Tester::attach(
        Driver::launch(Launch::executable(env!(\"CARGO_BIN_EXE_shop\")))";
    assert!(test.contains(starts), "{test}");

    std::fs::write(&file, "edited").expect("an edit");
    let there = refused(&project.ended(&to_file), 2);
    assert!(there.contains("buy.rs is there already"), "{there}");
    assert_eq!(std::fs::read_to_string(&file).expect("the test"), "edited");
}

/// In another run the button has another handle. It is found by the locator the trace holds, and the
/// replay says where the app answers otherwise, which is not while a session holds the app.
#[test]
fn a_session_is_done_again_in_another_run_of_its_app() {
    let project = Project::new();
    let (session, shop) = traced(&project, &["--keep-text"]);
    succeeded(project.drive(&TAP));
    // The answer to the first names the button, so a replay has a handle of its own for the second.
    succeeded(project.drive(&TAP));
    let replay = ["trace", "replay", TRACE];
    let busy = refused(&project.ended(&replay), 1);
    assert!(busy.contains("session stop"), "{busy}");
    succeeded(project.drive(&["session", "stop"]));
    assert_eq!(session.ended().1, Some(0));
    drop(shop);

    let later = Shop {
        window: "w7",
        button: "w7/e9",
        pressed: "w7/e9",
        ..SHOP
    };
    let replayed = project.drive(&replay);
    let shop = later.open(&project);
    let output = succeeded(replayed);
    let replayed = said(&output.stderr);
    assert!(replayed.contains("Replayed 4 commands"), "{replayed}");
    let named = json!({ "match": "exact", "text": "Buy" });
    let buy = json!({ "role": "button", "name": named, "window": "w7" });
    let taps = [json!({ "locator": buy }), json!({ "element": "w7/e9" })];
    assert_eq!(shop.taps(), taps);

    let broken = Shop {
        effect: "may_have_run",
        ..later
    };
    let replayed = project.drive(&[&["--json"], &replay[..]].concat());
    let _shop = broken.open(&project);
    let output = replayed.wait_with_output().expect("it ends");
    let why = refused(&output, 1);
    assert!(
        why.contains("`element.tap`") && why.contains("/effect/kind"),
        "{why}"
    );
    let events = said(&output.stdout);
    let event = events.lines().next().expect("an event, before the error");
    let event: Value = serde_json::from_str(event).expect("an event");
    let divergence = &event["divergence"];
    assert_eq!(event["matched"], false, "{event}");
    assert_eq!(divergence["expected"], "ran", "{event}");
    assert_eq!(divergence["actual"], "may_have_run", "{event}");

    // The trace does not say which run its handles are of; the app that answers now does.
    let elsewhere = Shop {
        pressed: "w7/e8",
        ..later
    };
    let replayed = project.drive(&replay);
    let _shop = elsewhere.open(&project);
    let why = refused(&replayed.wait_with_output().expect("it ends"), 1);
    assert!(why.contains(r#"has "w1/e4", the app"#), "{why}");
    assert!(why.contains(r#"answers "w7/e8@0001""#), "{why}");
}

/// A trace may come from elsewhere: what it says of itself reaches no terminal as an instruction.
#[test]
fn a_replay_shows_what_a_trace_holds_as_text() {
    let project = Project::new();
    let (session, shop) = traced(&project, &["--keep-text"]);
    succeeded(project.drive(&TAP));
    succeeded(project.drive(&["session", "stop"]));
    assert_eq!(session.ended().1, Some(0));
    drop(shop);
    let rows = project.dir.path().join(TRACE).join("trace.jsonl");
    let written = std::fs::read_to_string(&rows).expect("the trace");
    let title = written.replace(ElementTap::NAME, r"\u001b]0;yours\u0007\u009b2J\u202eไม่");
    assert_ne!(written, title);
    std::fs::write(&rows, title).expect("a trace that was tampered with");

    let replayed = project.drive(&["trace", "replay", TRACE]);
    let _shop = SHOP.open(&project);
    let why = refused(&replayed.wait_with_output().expect("it ends"), 1);
    assert!(
        why.contains(r"`\u{1b}]0;yours\u{7}\u{9b}2J\u{202e}ไม่`"),
        "{why:?}"
    );
    let raw = |c: char| c.is_control() && c != '\n';
    assert!(!why.contains(raw), "{why:?}");
}

#[cfg(unix)]
fn interrupt(session: &Session) {
    let pid = rustix::process::Pid::from_child(&session.process);
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
}

/// Interrupts `session` in a wait the app never answers, whose command fails; what the session said as
/// it ended, and its exit code.
#[cfg(unix)]
fn interrupted_in_a_wait(project: &Project, session: Session) -> (Value, Option<i32>) {
    let never = [
        "wait",
        "until",
        "--window",
        "w1@0001",
        "--appears",
        "name=Never",
    ];
    let wait = project.drive(&never);
    let rows = project.dir.path().join(TRACE).join("trace.jsonl");
    let until = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&rows).is_ok_and(|rows| rows.contains(WaitUntil::NAME)) {
        assert!(Instant::now() < until, "the wait reaches the app");
        thread::sleep(Duration::from_millis(5));
    }
    interrupt(&session);
    let ended = session.ended();
    refused(&wait.wait_with_output().expect("the command ends"), 1);
    ended
}

/// A trace ends with its session, however that ends. An interrupt withdraws the call under way, which
/// is then the last in the trace.
#[cfg(unix)]
#[test]
fn an_interrupted_session_ends_its_trace() {
    let project = Project::new();
    let (session, _shop) = traced(&project, &[]);
    succeeded(project.drive(&TAP));
    interrupt(&session);
    let (ended, code) = session.ended();
    assert_eq!((&ended["why"], code), (&json!("interrupted"), Some(0)));
    assert_eq!(ended["trace"]["complete"], true, "{ended}");
    assert_eq!(ended["trace"]["commands"], 2, "{ended}");
    assert_eq!(ended["trace"]["gaps"], 0, "{ended}");

    let project = Project::new();
    let (session, _shop) = traced(&project, &[]);
    succeeded(project.drive(&TAP));
    let (ended, code) = interrupted_in_a_wait(&project, session);
    assert_eq!((&ended["why"], code), (&json!("interrupted"), Some(0)));
    assert_eq!(ended["trace"]["complete"], true, "{ended}");
    assert_eq!(ended["trace"]["commands"], 3, "{ended}");
}

/// An app that answers nothing more does not keep an interrupted session: the trace stops where the
/// app did, and says so.
#[cfg(unix)]
#[test]
fn an_interrupted_session_does_not_wait_for_an_app_that_hangs() {
    let project = Project::new();
    let process = project.drive(&["--json", "session", "start", "--trace", TRACE]);
    let recording = [RecordingStart::NAME, RecordingStop::NAME];
    let methods = [&Shop::METHODS[..], &recording].concat();
    let mut peer = Peer::serving(&project.app, &methods);
    let _shop = thread::spawn(move || {
        while let Some((id, method, params)) = peer.next_request() {
            let answer = match &*method {
                RecordingStart::NAME => json!({
                    "window": "w1", "recording": 1,
                    "header": { "flui_recording": 1, "clock": "monotonic" },
                }),
                WaitUntil::NAME => break,
                _ => SHOP.answer(&method, &params),
            };
            peer.answer(&id, &answer);
        }
        while peer.next_line().is_some() {}
    });
    let session = project.started(process);
    let (ended, code) = interrupted_in_a_wait(&project, session);
    assert_eq!((&ended["why"], code), (&json!("interrupted"), Some(1)));
    assert_eq!(ended["trace"]["complete"], false, "{ended}");
}

/// `flui mcp` with `args`, over `project`'s app.
fn serve(project: &Project, args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_flui"))
        .current_dir(project.dir.path())
        .env_remove("FLUI_AGENT_ENDPOINT")
        .env_remove("FLUI_AGENT_TOKEN")
        .env_remove("CARGO_TARGET_DIR")
        .arg("mcp")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flui mcp")
}

/// What a model does through `flui mcp` becomes a test the same way. The server says where the trace is
/// where a person reads it, since its output is the protocol's.
#[test]
fn what_a_model_did_through_the_server_becomes_a_test() {
    let project = Project::new();
    let mut server = serve(&project, &["--traces", "kept", "--keep-text"]);
    let tap = json!({ "target": { "element": "w1/e4@0001" } });
    let saved = json!({ "name": { "match": "exact", "text": "Saved" } });
    let wait = json!({ "condition": { "appears": saved } });
    let mut client = server.stdin.take().expect("its input");
    for (id, (tool, arguments)) in [("element_tap", tap), ("wait_until", wait)]
        .into_iter()
        .enumerate()
    {
        let call = json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        writeln!(client, "{call}").expect("the server reads");
    }
    let shop = SHOP.open(&project);
    drop(client);
    let ended = server.wait_with_output().expect("it ends with its input");
    assert!(ended.status.success(), "{}", said(&ended.stdout));
    assert_eq!(shop.taps(), [json!({ "element": "w1/e4" })]);

    let trace = Path::new("kept").join("mcp-1.flui-trace");
    let trace = trace.to_str().expect("a path in Unicode");
    let told = said(&ended.stderr);
    assert!(
        told.contains(trace) && told.contains("flui drive trace codegen"),
        "{told}"
    );
    assert!(!told.contains("--keep-text"), "{told}");
    let launch = ["--launch", "Launch::headless(|| Shop)"];
    let written = project.ended(&[&["trace", "codegen", trace], &launch[..]].concat());
    let test = said(&written.stdout);
    let body = "    t.tap(&find::button(\"Buy\"));
    t.expect(&find::text(\"Saved\"), matcher::exists());
";
    assert!(test.contains(body), "{test}{}", said(&written.stderr));

    // A trace without the text makes most of a test comments, which its person hears first.
    let mut server = serve(&project, &["--traces", "kept"]);
    drop(server.stdin.take());
    let ended = server.wait_with_output().expect("it ends with its input");
    let told = said(&ended.stderr);
    assert!(told.contains("--keep-text"), "{told}");
}

/// A client that has the server's process told to end, as one does whose server did not exit at the end
/// of its input, leaves a whole trace too: the call under way is withdrawn, and is the last in it.
#[cfg(unix)]
#[test]
fn a_server_told_to_end_ends_its_trace() {
    use rustix::process::{Pid, Signal, kill_process};

    let project = Project::new();
    let mut server = serve(&project, &["--traces", "kept"]);
    let mut client = server.stdin.take().expect("its input");
    let never = json!({ "name": { "match": "exact", "text": "Never" } });
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "wait_until", "arguments": { "condition": { "appears": never } } },
    });
    writeln!(client, "{call}").expect("the server reads");
    let (asked, waits) = std::sync::mpsc::channel();
    let mut peer = Peer::serving(&project.app, &Shop::METHODS);
    let shop = thread::spawn(move || {
        while let Some((id, method, params)) = peer.next_request() {
            if method == WaitUntil::NAME {
                asked.send(()).expect("the test waits");
                assert_eq!(peer.withdrawn(), id);
                let over = json!({ "code": "timeout", "message": "over", "retry": "soon" });
                peer.refuse_with(&id, &over);
            } else {
                peer.answer(&id, &SHOP.answer(&method, &params));
            }
        }
    });
    waits
        .recv_timeout(Duration::from_secs(20))
        .expect("the call is made");
    kill_process(Pid::from_child(&server), Signal::TERM).expect("signalled");
    let ended = server.wait_with_output().expect("it ends");
    // Open until now: the server did not end with its input.
    drop(client);
    shop.join().expect("the call was withdrawn");
    assert!(ended.status.success(), "{}", said(&ended.stderr));
    let trace = project.dir.path().join("kept/mcp-1.flui-trace/trace.jsonl");
    let rows = std::fs::read_to_string(trace).expect("the trace");
    let last = rows.lines().last().expect("its rows");
    assert!(last.contains("end"), "{rows}");
    let answered = rows.lines().rev().nth(1).expect("a result");
    assert!(answered.contains("timeout"), "{rows}");
}

/// A trace outlives its app, whose end is what the person most wants to see.
#[test]
fn a_trace_of_an_app_that_went_ends_there() {
    let project = Project::new();
    let process = project.drive(&["--json", "session", "start", "--trace", TRACE]);
    let mut peer = Peer::serving(&project.app, &Shop::METHODS);
    for _ in 0..2 {
        let (id, method, params) = peer.request();
        peer.answer(&id, &SHOP.answer(&method, &params));
    }
    let session = project.started(process);
    drop(peer);
    let (ended, code) = session.ended();
    assert_eq!((&ended["why"], code), (&json!("gone"), Some(1)));
    assert_eq!(ended["trace"]["complete"], true, "{ended}");
}

/// A session that cannot keep the trace it was asked for does not start: a person who finds out at its
/// end has nothing of what they did.
#[test]
fn a_session_that_cannot_keep_its_trace_does_not_start() {
    let project = Project::new();
    std::fs::create_dir(project.dir.path().join(TRACE)).expect("a directory");
    let rows = project.dir.path().join(TRACE).join("trace.jsonl");
    std::fs::write(&rows, "another's").expect("a trace");
    let start = project.drive(&["session", "start", "--trace", TRACE]);
    let _shop = SHOP.open(&project);
    let why = refused(&start.wait_with_output().expect("it ends"), 2);
    assert!(why.contains(TRACE), "{why}");
    assert_eq!(
        std::fs::read_to_string(&rows).expect("the trace"),
        "another's"
    );
    assert!(
        !project
            .dir
            .path()
            .join("target/flui-agent.drive.json")
            .exists()
    );
}

/// What the app's own recording lost on its way is said where the trace is, since the rows of its
/// commands do not show it.
#[test]
fn a_session_says_what_the_recording_in_its_trace_lost() {
    let project = Project::new();
    let start = ["--json", "session", "start", "--trace", TRACE];
    let process = project.drive(&start);
    let recording = [RecordingStart::NAME, RecordingStop::NAME];
    let methods = [&Shop::METHODS[..], &recording].concat();
    let mut peer = Peer::serving(&project.app, &methods);
    let _shop = thread::spawn(move || {
        while let Some((id, method, params)) = peer.next_request() {
            let answer = match &*method {
                RecordingStart::NAME => json!({
                    "window": "w1", "recording": 1,
                    "header": { "flui_recording": 1, "clock": "monotonic" },
                }),
                RecordingStop::NAME => json!({
                    "rows": 9, "lost_rows": 3, "native_lost_rows": 2, "complete": true,
                }),
                _ => SHOP.answer(&method, &params),
            };
            peer.answer(&id, &answer);
        }
    });
    let session = project.started(process);
    succeeded(project.drive(&["session", "stop"]));
    let (ended, code) = session.ended();
    assert_eq!(code, Some(0));
    let lost = &ended["trace"]["recording"];
    assert_eq!(
        (&lost["lost_rows"], &lost["native_lost_rows"]),
        (&json!(3), &json!(2)),
        "{ended}"
    );
}

/// A session that fails for another reason leaves the directory as it was, for the next one to take.
#[cfg(unix)]
#[test]
fn a_session_that_does_not_start_leaves_no_trace() {
    let project = Project::new();
    // Too long for the socket the session serves.
    let directory = project.dir.path().join("d".repeat(200));
    std::fs::create_dir(&directory).expect("a directory");
    let start = ["session", "start", "--trace", TRACE];
    let start = command(project.dir.path(), &start)
        .env("TMPDIR", &directory)
        .spawn()
        .expect("spawn flui drive");
    let _shop = SHOP.open(&project);
    let output = start.wait_with_output().expect("it ends");
    assert!(!output.status.success());
    let why = said(&output.stderr);
    assert!(why.contains("TMPDIR"), "{why}");
    assert!(!project.dir.path().join(TRACE).exists(), "{why}");
}

/// The same when its own file cannot be written: another try with the trace's name is not refused.
#[test]
fn a_session_that_cannot_write_its_file_leaves_no_trace() {
    let project = Project::new();
    let file = project.dir.path().join("target/flui-agent.drive.json");
    std::fs::create_dir(&file).expect("something else in its place");
    let start = project.drive(&["session", "start", "--trace", TRACE]);
    let _shop = SHOP.open(&project);
    let why = refused(&start.wait_with_output().expect("it ends"), 1);
    assert!(why.contains("the drive session's file"), "{why}");
    assert!(!project.dir.path().join(TRACE).exists(), "{why}");
}

/// So does a client that has the process told to end and reads nothing it asked for: the full pipe
/// holds up neither the trace nor the exit.
#[cfg(unix)]
#[test]
fn a_server_whose_client_reads_nothing_ends_as_it_is_told() {
    use rustix::process::{Pid, Signal, kill_process};

    let project = Project::new();
    let mut server = serve(&project, &["--traces", "kept"]);
    let mut client = server.stdin.take().expect("its input");
    let tap = json!({ "target": { "element": "w1/e4@0001" } });
    let call = json!({
        "jsonrpc": "2.0", "id": 0, "method": "tools/call",
        "params": { "name": "element_tap", "arguments": tap },
    });
    writeln!(client, "{call}").expect("the server reads");
    let shop = SHOP.open(&project);
    let mut answers = BufReader::new(server.stdout.take().expect("its output"));
    let mut answered = String::new();
    answers.read_line(&mut answered).expect("the tap's answer");
    // More than a pipe holds.
    for id in 1..=32 {
        let list = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list" });
        writeln!(client, "{list}").expect("the server reads");
    }
    let begins = answers.fill_buf().expect("the first of the lists");
    assert_ne!(begins, b"");
    kill_process(Pid::from_child(&server), Signal::TERM).expect("signalled");
    let since = Instant::now();
    let ended = loop {
        if let Some(status) = server.try_wait().expect("its state") {
            break status;
        }
        assert!(since.elapsed() < Duration::from_secs(10), "it goes on");
        thread::sleep(Duration::from_millis(10));
    };
    assert!(ended.success(), "{ended:?}");
    assert_eq!(shop.taps().len(), 1);
    let trace = project.dir.path().join("kept/mcp-1.flui-trace/trace.jsonl");
    let rows = std::fs::read_to_string(trace).expect("the trace");
    let last = rows.lines().last().expect("its rows");
    assert!(last.contains("end"), "{rows}");
    drop((client, answers));
}
