//! `flui drive session`, end to end against a stand-in agent: one process keeps the connection
//! that every other command calls through, so what a command leaves is there for the next.
//!
//! The stand-in accepts one connection and answers what comes over it. A second would be a
//! command that went past the session.
#![cfg(unix)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::time::{Duration, Instant};

use flui_driver::pixels::read_png;
use flui_protocol::envelope::Greeting;
use flui_protocol::framing::{BlobId, Frame};
use flui_protocol::session::ClientRole;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::cli_record::{Peer, TOKEN};

/// How long a test waits for another process.
const WAIT: Duration = Duration::from_secs(20);

const METHODS: &[&str] = &[
    "clock.set",
    "recording.start",
    "session.holds",
    "wait.until",
    "window.list",
    "window.screenshot",
];

/// A project whose session file names an app's endpoint, bound in it.
struct Project {
    dir: TempDir,
    app: UnixListener,
}

impl Project {
    fn new() -> Self {
        let dir = TempDir::new().expect("a directory");
        let endpoint = dir.path().join("agent.sock");
        let app = UnixListener::bind(&endpoint).expect("bind");
        std::fs::create_dir(dir.path().join("target")).expect("the target directory");
        let session = json!({ "endpoint": { "local": endpoint }, "token": TOKEN, "pid": 1 });
        std::fs::write(
            dir.path().join("target/flui-agent.json"),
            session.to_string(),
        )
        .expect("the session file");
        Self { dir, app }
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join("target/flui-drive.json")
    }

    fn drive(&self, args: &[&str]) -> Child {
        drive(self.dir.path(), args)
    }

    /// What `args` came to, for a command that ends with nothing asked of the app.
    fn ended(&self, args: &[&str]) -> Output {
        self.drive(args).wait_with_output().expect("it ends")
    }

    /// A session that serves, and the app's side of its connection.
    fn session(&self) -> (Session, Peer) {
        let mut process = self.drive(&["--json", "session", "start"]);
        let peer = Peer::serving(&self.app, METHODS);
        let Greeting { hello, .. } = serde_json::from_str(&peer.hello).expect("a hello");
        assert_eq!(hello.role, ClientRole::Driver);
        let mut lines = BufReader::new(process.stdout.take().expect("its output"));
        let started = next_event(&mut lines);
        assert_eq!(started["event"], "drive.session", "{started}");
        assert_eq!(started["state"], "started", "{started}");
        assert!(self.file().exists(), "the session named itself first");
        (Session { process, lines }, peer)
    }
}

fn drive(dir: &Path, args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_flui"))
        .current_dir(dir)
        .env_remove("FLUI_AGENT_ENDPOINT")
        .env_remove("FLUI_AGENT_TOKEN")
        .env_remove("CARGO_TARGET_DIR")
        .arg("drive")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flui drive")
}

fn next_event(lines: &mut BufReader<ChildStdout>) -> Value {
    let mut line = String::new();
    lines.read_line(&mut line).expect("its output");
    serde_json::from_str(&line).unwrap_or_else(|_| panic!("a line of JSON: {line:?}"))
}

/// A running `flui drive session start`, killed with the test.
struct Session {
    process: Child,
    lines: BufReader<ChildStdout>,
}

impl Session {
    /// Waits for it to end, and answers why it said it did and its exit code.
    fn end(mut self) -> (Value, Option<i32>) {
        let mut event = next_event(&mut self.lines);
        let code = self.process.wait().expect("it ends").code();
        (event["why"].take(), code)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The next request, its method and parameters checked, answered with `result`.
fn answer(peer: &mut Peer, method: &str, params: &Value, result: &Value) {
    let (id, asked, given) = peer.request();
    assert_eq!((asked.as_str(), &given), (method, params));
    peer.answer(&id, result);
}

fn succeeded(command: Child) -> Output {
    let output = command.wait_with_output().expect("the command ends");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    output
}

const STOPPED: [&str; 7] = ["--json", "clock", "set", "--window", "w1", "--rate", "0"];

/// A clock one command stopped is still stopped for the next: both calls reach the app over the
/// session's connection, whose lease holds the rate until the session is closed. After that a
/// command that would hold something is refused again, and the app was let go before the command
/// that closed the session ended.
#[test]
fn a_drive_session_keeps_a_hold_between_two_commands() {
    let project = Project::new();
    let (session, mut peer) = project.session();

    let stopped = project.drive(&STOPPED);
    let clock = json!({ "now_ms": 5, "rate": 0.0 });
    let rate = json!({ "window": "w1", "request": { "rate": 0.0 } });
    answer(&mut peer, "clock.set", &rate, &clock);
    succeeded(stopped);

    let held = project.drive(&["--json", "session", "holds"]);
    let holds = json!({ "windows": [{ "window": "w1", "clock_rate": 0.0 }] });
    answer(&mut peer, "session.holds", &json!({}), &holds);
    let output = succeeded(held);
    let said: Value = serde_json::from_slice(&output.stdout).expect("a line of JSON");
    assert_eq!(said["result"], holds, "{said}");

    succeeded(project.drive(&["session", "stop"]));
    assert!(peer.is_gone(), "the app let go of what the session held");
    assert!(!project.file().exists(), "no command finds the session");
    let refused = project.ended(&STOPPED);
    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(session.end(), (json!("closed"), Some(0)));
}

/// The file belongs to whoever holds the lock. A session in a long wait keeps it, though it
/// answers nobody meanwhile, and a second one is refused. One that was killed keeps nothing: the
/// next command removes its file and calls the app itself.
#[test]
fn a_drive_session_file_is_removed_only_under_its_lock() {
    let project = Project::new();
    let (mut session, mut peer) = project.session();
    let wait = project.drive(&["wait", "until", "--window", "w1", "--appears", "name=Saved"]);
    let (id, method, _) = peer.request();
    assert_eq!(method, "wait.until");

    let listed = project.drive(&["window", "list"]);
    let second = project.ended(&["session", "start"]);
    assert_eq!(second.status.code(), Some(1));
    let said = String::from_utf8_lossy(&second.stderr);
    assert!(said.contains("runs already"), "{said}");
    assert!(project.file().exists(), "the session that lives keeps it");

    let satisfied = json!({
        "end": "satisfied",
        "frames": 1,
        "observation": { "revision": 1, "count": 1 },
    });
    peer.answer(&id, &satisfied);
    succeeded(wait);
    answer(
        &mut peer,
        "window.list",
        &json!({}),
        &json!({ "windows": [] }),
    );
    succeeded(listed);

    session.process.kill().expect("the session is killed");
    session.process.wait().expect("it ends");
    assert!(project.file().exists(), "it had no time to remove it");
    let alone = project.drive(&["window", "list"]);
    let mut peer = Peer::serving(&project.app, METHODS);
    answer(
        &mut peer,
        "window.list",
        &json!({}),
        &json!({ "windows": [] }),
    );
    succeeded(alone);
    assert!(!project.file().exists(), "the command removed it");
}

/// What a session holds went with the app, so it ends with it, and says why.
#[test]
fn a_drive_session_ends_with_its_app() {
    let project = Project::new();
    let (session, peer) = project.session();
    drop(peer);
    assert_eq!(session.end(), (json!("gone"), Some(1)));
    assert!(!project.file().exists());
}

/// A raw client of the session's endpoint, presenting `token`.
fn client(project: &Project, token: &str) -> UnixStream {
    let bytes = std::fs::read(project.file()).expect("the session's file");
    let named: Value = serde_json::from_slice(&bytes).expect("json");
    let stream = UnixStream::connect(named["endpoint"]["local"].as_str().expect("a path"));
    let mut stream = stream.expect("connect");
    stream.set_read_timeout(Some(WAIT)).expect("a timeout");
    let protocol = flui_protocol::version::PROTOCOL_VERSION;
    let hello = json!({ "hello": { "token": token, "protocol": protocol, "role": "driver" } });
    // One past the most clients is closed as it connects.
    let _ = writeln!(stream, "{hello}");
    stream
}

fn token(project: &Project) -> String {
    let bytes = std::fs::read(project.file()).expect("the session's file");
    let named: Value = serde_json::from_slice(&bytes).expect("json");
    assert_ne!(named["token"], TOKEN, "the session's token is its own");
    named["token"].as_str().expect("a token").to_owned()
}

fn read_line(stream: &UnixStream) -> Value {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).expect("a line");
    serde_json::from_str(&line).unwrap_or_else(|_| panic!("a line of JSON: {line:?}"))
}

fn is_closed(mut stream: UnixStream) -> bool {
    matches!(stream.read(&mut [0; 1]), Ok(0) | Err(_))
}

/// Eight clients are served, each call after the last one's answer and in the order they came. A
/// ninth client and one with another token are closed, and a call whose client went before its turn
/// is not made.
#[test]
fn a_drive_session_serves_eight_clients_with_its_token_one_request_at_a_time() {
    let project = Project::new();
    let (_session, mut peer) = project.session();
    let token = token(&project);
    assert!(is_closed(client(&project, TOKEN)), "the app's token is not");

    let mut clients: Vec<UnixStream> = (0..8).map(|_| client(&project, &token)).collect();
    for client in &clients {
        let hello = read_line(client);
        assert!(hello["hello"].is_object(), "{hello}");
    }
    assert!(is_closed(client(&project, &token)), "a ninth is closed");

    for (n, client) in clients.iter_mut().enumerate() {
        let params = json!({ "window": "w1", "request": { "step_ms": n + 1 } });
        writeln!(
            client,
            "{}",
            json!({ "id": n, "method": "clock.set", "params": params })
        )
        .expect("the call is sent");
        // Its turn is taken in the order of the calls, not of the connections.
        std::thread::sleep(Duration::from_millis(30));
    }
    // The first is being made. The second goes before its turn.
    drop(clients.remove(1));
    std::thread::sleep(Duration::from_millis(100));
    for n in [0, 2, 3, 4, 5, 6, 7] {
        let (id, method, params) = peer.request();
        assert_eq!(method, "clock.set");
        assert_eq!(params["request"]["step_ms"], n + 1, "{params}");
        assert!(!peer.has_more(), "a call before the last one's answer");
        peer.answer(&id, &json!({ "now_ms": n, "rate": 1.0 }));
        let client = &clients[usize::from(n > 0) * (n - usize::from(n > 0))];
        let answered = read_line(client);
        assert_eq!(
            (&answered["id"], &answered["result"]["now_ms"]),
            (&json!(n), &json!(n))
        );
    }
}

/// The pixels a capture announces reach the command through the session, and a refusal of the app
/// is the command's as if it had asked the app itself.
#[test]
fn an_answer_goes_through_a_drive_session_whole() {
    let project = Project::new();
    let (_session, mut peer) = project.session();
    let shot = project.drive(&["window", "screenshot", "--window", "w1", "-o", "shot.png"]);
    let rows = vec![98, 0, 238, 255, 250, 250, 252, 255];
    let result = json!({
        "source": "presented", "width": 2, "height": 1, "scale": 2.0, "frame": 7,
        "blob": { "id": 4, "bytes": rows.len(), "media": "image/x-rgba8" },
    });
    answer(
        &mut peer,
        "window.screenshot",
        &json!({ "window": "w1" }),
        &result,
    );
    peer.send_frame(Frame::Payload {
        id: BlobId::new(4),
        bytes: rows.clone(),
    });
    succeeded(shot);
    let written = read_png(&project.dir.path().join("shot.png")).expect("a PNG");
    assert_eq!(written.rgba(), rows);

    let refused = project.drive(&["--json", "window", "list"]);
    let (id, _, _) = peer.request();
    peer.refuse(&id, "the app is starting");
    let output = refused.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains(r#""code":"busy""#), "{said}");
    assert!(said.contains("the app is starting"), "{said}");
}

/// A recording's rows go to the connection that asked, which is the session's: nobody would read
/// them, so it is refused, by the command and by the session itself, with what records instead.
#[test]
fn a_drive_session_starts_no_recording_nobody_reads() {
    let project = Project::new();
    let (_session, mut peer) = project.session();
    let params = json!({ "window": "w1", "layers": ["input"] });
    let written = params.to_string();
    let refused = project.ended(&["--json", "call", "recording.start", "--params", &written]);
    assert_eq!(refused.status.code(), Some(2));
    let said = String::from_utf8_lossy(&refused.stdout);
    assert!(said.contains("flui record"), "{said}");
    assert!(!said.contains("capability"), "no session would: {said}");

    let mut client = client(&project, &token(&project));
    read_line(&client);
    let call = json!({ "id": 1, "method": "recording.start", "params": params });
    writeln!(client, "{call}").expect("the call is sent");
    let answered = read_line(&client);
    assert_eq!(answered["error"]["code"], "not_supported", "{answered}");
    assert!(!peer.has_more(), "nothing reached the app");
}

/// Ctrl-C ends a session at once, in the middle of a call too, and removes its file. The command
/// whose call was under way is told that the session ended.
#[test]
fn a_drive_session_that_is_interrupted_leaves_no_file() {
    let project = Project::new();
    let (session, mut peer) = project.session();
    let wait = project.drive(&["wait", "until", "--window", "w1", "--appears", "name=Saved"]);
    peer.request();
    let pid = rustix::process::Pid::from_child(&session.process);
    let asked = Instant::now();
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
    assert_eq!(session.end(), (json!("interrupted"), Some(0)));
    assert!(asked.elapsed() < WAIT / 2, "it did not wait for the call");
    assert!(!project.file().exists());
    let output = wait.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1));
}
