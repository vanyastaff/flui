//! `flui drive session`, end to end against a stand-in agent: one process keeps the connection
//! that every other command calls through, so what a command leaves is there for the next.
//!
//! The stand-in accepts one connection and answers what comes over it. A second would be a
//! command that went past the session. It is reached over a loopback port, so that the session's own
//! endpoint, its file and its lock are tried on every host.

use std::fs::{File, TryLockError};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::time::{Duration, Instant};

use flui_driver::local_name;
use flui_driver::pixels::read_png;
use flui_protocol::envelope::Greeting;
use flui_protocol::framing::{BlobId, Frame};
use flui_protocol::session::ClientRole;
use interprocess::local_socket::Stream;
use interprocess::local_socket::traits::Stream as _;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::peer::{Peer, TOKEN};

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

/// An app on a port of its own.
fn app() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").expect("a loopback port")
}

/// Where `app` is reached, as a session file says it.
fn endpoint(app: &TcpListener) -> Value {
    json!({ "forwarded": app.local_addr().expect("its address") })
}

/// A project whose session file names an app.
pub(super) struct Project {
    pub(super) dir: TempDir,
    pub(super) app: TcpListener,
}

impl Project {
    pub(super) fn new() -> Self {
        let dir = TempDir::new().expect("a directory");
        std::fs::create_dir(dir.path().join("target")).expect("the target directory");
        let project = Self { dir, app: app() };
        project.names(&project.app);
        project
    }

    /// Writes `app` into the session file, as the run that started it does.
    fn names(&self, app: &TcpListener) {
        let session =
            json!({ "endpoint": endpoint(app), "token": TOKEN, "pid": std::process::id() });
        std::fs::write(self.target("flui-agent.json"), session.to_string())
            .expect("the session file");
    }

    fn target(&self, name: &str) -> PathBuf {
        self.dir.path().join("target").join(name)
    }

    /// The file a drive session names itself in.
    fn file(&self) -> PathBuf {
        self.target("flui-agent.drive.json")
    }

    /// The file a drive session holds a lock on.
    fn lock(&self) -> PathBuf {
        self.target("flui-agent.drive.lock")
    }

    pub(super) fn drive(&self, args: &[&str]) -> Child {
        drive(self.dir.path(), args)
    }

    /// What `args` came to, for a command that ends with nothing asked of the app.
    pub(super) fn ended(&self, args: &[&str]) -> Output {
        self.drive(args).wait_with_output().expect("it ends")
    }

    /// A session that serves, and the app's side of its connection.
    fn session(&self) -> (Session, Peer) {
        self.begun(self.drive(&["--json", "session", "start"]))
    }

    /// The session `process` starts, once it serves.
    fn begun(&self, process: Child) -> (Session, Peer) {
        let peer = Peer::serving(&self.app, METHODS);
        let Greeting { hello, .. } = serde_json::from_str(&peer.hello).expect("a hello");
        assert_eq!(hello.role, ClientRole::Driver);
        (self.started(process), peer)
    }

    /// The session `process` starts, once it serves.
    pub(super) fn started(&self, mut process: Child) -> Session {
        let mut lines = BufReader::new(process.stdout.take().expect("its output"));
        let started = next_event(&mut lines);
        assert_eq!(started["event"], "drive.session", "{started}");
        assert_eq!(started["state"], "started", "{started}");
        assert!(self.file().exists(), "the session named itself first");
        Session { process, lines }
    }
}

fn drive(dir: &Path, args: &[&str]) -> Child {
    command(dir, args).spawn().expect("spawn flui drive")
}

/// The command `drive` starts, for a test that starts it otherwise.
pub(super) fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flui"));
    command
        .current_dir(dir)
        .env_remove("FLUI_AGENT_ENDPOINT")
        .env_remove("FLUI_AGENT_TOKEN")
        .env_remove("CARGO_TARGET_DIR")
        .arg("drive")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub(super) fn next_event(lines: &mut BufReader<ChildStdout>) -> Value {
    let mut line = String::new();
    lines.read_line(&mut line).expect("its output");
    serde_json::from_str(&line).unwrap_or_else(|_| panic!("a line of JSON: {line:?}"))
}

/// A running `flui drive session start`, killed with the test.
pub(super) struct Session {
    pub(super) process: Child,
    lines: BufReader<ChildStdout>,
}

impl Session {
    /// Waits for it to end, and answers why it said it did and its exit code.
    fn end(self) -> (Value, Option<i32>) {
        let (mut event, code) = self.ended();
        (event["why"].take(), code)
    }

    /// Waits for it to end, and answers what it said then and its exit code.
    pub(super) fn ended(mut self) -> (Value, Option<i32>) {
        let event = next_event(&mut self.lines);
        let code = self.process.wait().expect("it ends").code();
        (event, code)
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

pub(super) fn succeeded(command: Child) -> Output {
    let output = command.wait_with_output().expect("the command ends");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    output
}

const STOPPED: [&str; 7] = [
    "--json", "clock", "set", "--window", "w1@0001", "--rate", "0",
];

/// A clock one command stopped is still stopped for the next: both calls reach the app over the
/// session's connection, whose lease holds the rate until the session is closed. After that a
/// command that would hold something is refused again, and the app is let go.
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
    let shown = json!({ "windows": [{ "window": "w1@0001", "clock_rate": 0.0 }] });
    assert_eq!(said["result"], shown, "{said}");

    succeeded(project.drive(&["session", "stop"]));
    assert!(peer.is_gone(), "the app let go of what the session held");
    assert!(!project.file().exists(), "no command finds the session");
    let refused = project.ended(&STOPPED);
    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(session.end(), (json!("closed"), Some(0)));
}

/// The file belongs to whoever holds the lock. A session in a long wait keeps it, though it
/// answers nobody meanwhile, and a second one is refused. One that was killed keeps nothing: the
/// next command calls the app itself, and the next session writes the file anew.
#[test]
fn a_drive_session_keeps_its_file_for_as_long_as_it_lives() {
    let project = Project::new();
    let (mut session, mut peer) = project.session();
    let wait = project.drive(&[
        "wait",
        "until",
        "--window",
        "w1@0001",
        "--appears",
        "name=Saved",
    ]);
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
    let (_session, _peer) = project.session();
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

/// What the session's file says of the session.
fn named(project: &Project) -> Value {
    let bytes = std::fs::read(project.file()).expect("the session's file");
    let mut said: Value = serde_json::from_slice(&bytes).expect("json");
    said["session"].take()
}

/// A raw client of the session's endpoint, presenting `token`.
fn client(project: &Project, token: &str) -> Stream {
    let named = named(project);
    let address = named["endpoint"]["local"].as_str().expect("an address");
    let mut stream = Stream::connect(local_name(address).expect("a name")).expect("connect");
    let protocol = flui_protocol::version::PROTOCOL_VERSION;
    let hello = json!({ "hello": { "token": token, "protocol": protocol, "role": "driver" } });
    // One past the most clients is closed as it connects.
    let _ = writeln!(stream, "{hello}");
    stream
}

fn token(project: &Project) -> String {
    let token = named(project)["token"].take();
    assert_ne!(token, TOKEN, "the session's token is its own");
    token.as_str().expect("a token").to_owned()
}

/// A greeted client of the session's endpoint.
fn greeted(project: &Project) -> Stream {
    let client = client(project, &token(project));
    let hello = read_line(&client);
    assert!(hello["hello"].is_object(), "{hello}");
    client
}

fn read_line(stream: &Stream) -> Value {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).expect("a line");
    serde_json::from_str(&line).unwrap_or_else(|_| panic!("a line of JSON: {line:?}"))
}

fn is_closed(mut stream: Stream) -> bool {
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

    let mut clients: Vec<Stream> = (0..8).map(|_| client(&project, &token)).collect();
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
    let shot = project.drive(&[
        "window",
        "screenshot",
        "--window",
        "w1@0001",
        "-o",
        "shot.png",
    ]);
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
    let written = json!({ "window": "w1@0001", "layers": ["input"] }).to_string();
    let refused = project.ended(&["--json", "call", "recording.start", "--params", &written]);
    assert_eq!(refused.status.code(), Some(2));
    let said = String::from_utf8_lossy(&refused.stdout);
    assert!(said.contains("flui record"), "{said}");
    assert!(!said.contains("capability"), "no session would: {said}");

    let mut client = greeted(&project);
    let call = json!({ "id": 1, "method": "recording.start", "params": params });
    writeln!(client, "{call}").expect("the call is sent");
    let answered = read_line(&client);
    assert_eq!(answered["error"]["code"], "not_supported", "{answered}");
    assert!(!peer.has_more(), "nothing reached the app");
}

const WAIT_FOR_SAVED: [&str; 7] = [
    "--json",
    "wait",
    "until",
    "--window",
    "w1@0001",
    "--appears",
    "name=Saved",
];

pub(super) fn satisfied() -> Value {
    json!({
        "end": "satisfied",
        "frames": 1,
        "observation": { "revision": 1, "count": 1 },
    })
}

/// A call waits for its turn however long the one before it takes, and so does the one that closes the
/// session: past the 15 s an app may take to answer, too, after which a command that asks the app
/// itself calls it unresponsive.
#[test]
fn a_command_waits_for_its_turn_past_the_time_an_app_may_take() {
    let project = Project::new();
    let (session, mut peer) = project.session();
    let wait = project.drive(&WAIT_FOR_SAVED);
    let (id, method, _) = peer.request();
    assert_eq!(method, "wait.until");
    let listed = project.drive(&["window", "list"]);
    std::thread::sleep(Duration::from_millis(500));
    let stopped = project.drive(&["session", "stop"]);
    std::thread::sleep(Duration::from_secs(16));

    peer.answer(&id, &satisfied());
    succeeded(wait);
    let windows = json!({ "windows": ["w1"] });
    answer(&mut peer, "window.list", &json!({}), &windows);
    succeeded(listed);
    succeeded(stopped);
    assert_eq!(session.end(), (json!("closed"), Some(0)));
}

/// A run that started later in the project names its own app in the session file. A session over the
/// app before it is not that app's: commands call the new one themselves, a second session is
/// refused while the file is taken, and closing ends the one that has it.
#[test]
fn a_session_over_the_app_of_an_earlier_run_takes_no_call_for_a_later_one() {
    let project = Project::new();
    let (session, mut earlier) = project.session();
    let later = app();
    project.names(&later);

    let listed = project.drive(&["window", "list"]);
    let mut peer = Peer::serving(&later, METHODS);
    let windows = json!({ "windows": ["w1"] });
    answer(&mut peer, "window.list", &json!({}), &windows);
    succeeded(listed);
    assert!(!earlier.has_more(), "nothing reached the earlier app");
    let held = project.ended(&STOPPED);
    assert_eq!(held.status.code(), Some(2), "no session would keep it");
    let second = project.ended(&["session", "start"]);
    let said = String::from_utf8_lossy(&second.stderr);
    assert!(said.contains("runs already"), "{said}");

    succeeded(project.drive(&["session", "stop"]));
    assert!(earlier.is_gone());
    assert_eq!(session.end(), (json!("closed"), Some(0)));
}

/// A command that comes while a session starts goes through it, not past it to the app.
#[test]
fn a_command_waits_for_the_session_that_is_starting() {
    let project = Project::new();
    let starting = project.drive(&["--json", "session", "start"]);
    let began = Instant::now();
    while !File::open(project.lock())
        .is_ok_and(|lock| matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock)))
    {
        assert!(began.elapsed() < WAIT, "the session never took the lock");
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopped = project.drive(&STOPPED);
    // The app is greeted only now.
    std::thread::sleep(Duration::from_millis(300));
    let (_session, mut peer) = project.begun(starting);
    let rate = json!({ "window": "w1", "request": { "rate": 0.0 } });
    let clock = json!({ "now_ms": 5, "rate": 0.0 });
    answer(&mut peer, "clock.set", &rate, &clock);
    succeeded(stopped);
}

/// What the run serves is asked of the run, not of a session: it says why an app that a session
/// waits for does not come.
#[test]
fn a_call_the_run_serves_does_not_wait_for_a_session_that_is_starting() {
    let project = Project::new();
    let starting = File::create(project.lock()).expect("the lock");
    starting.lock().expect("locked");
    let asked = project.ended(&["--json", "app", "process"]);
    let said = String::from_utf8_lossy(&asked.stdout);
    assert!(!said.contains(r#""code":"busy""#), "{said}");
    let listed = project.ended(&["--json", "window", "list"]);
    let said = String::from_utf8_lossy(&listed.stdout);
    assert!(said.contains(r#""code":"busy""#), "{said}");
}

/// Commands that look for a session at once do not take one another for it: a file that a killed
/// session left is read by none of them.
#[test]
fn a_command_that_looks_for_a_session_is_not_taken_for_one() {
    let project = Project::new();
    let looking = File::create(project.lock()).expect("the lock");
    looking.lock_shared().expect("locked as a command does");
    std::fs::write(project.file(), "a killed session's").expect("the file");
    let listed = project.drive(&["window", "list"]);
    let mut peer = Peer::serving(&project.app, METHODS);
    let windows = json!({ "windows": ["w1"] });
    answer(&mut peer, "window.list", &json!({}), &windows);
    succeeded(listed);
}

/// An app hears that a driver left a moment after it did, and refuses the next one until then.
#[test]
fn a_session_asks_again_for_a_seat_the_last_driver_is_leaving() {
    let project = Project::new();
    let starting = project.drive(&["--json", "session", "start"]);
    Peer::refusing(&project.app, "not_driver");
    let (_session, _peer) = project.begun(starting);
}

/// What a session refuses at its hello is told as it says it: a session of another version of the
/// command, which no second try would reach.
#[test]
fn a_session_of_another_version_is_named_as_that() {
    let project = Project::new();
    let lock = File::create(project.lock()).expect("the lock");
    lock.lock().expect("locked");
    let other = app();
    let named = json!({
        "app": endpoint(&project.app),
        "session": { "endpoint": endpoint(&other), "token": TOKEN, "pid": std::process::id() },
    });
    std::fs::write(project.file(), named.to_string()).expect("the session's file");
    let listed = project.drive(&["--json", "window", "list"]);
    Peer::refusing(&other, "version");
    let output = listed.wait_with_output().expect("it ends");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains(r#""code":"version""#), "{said}");
}

/// Ctrl-C ends a session at once, in the middle of a call too, and removes its file. A call that
/// waited for its turn is answered as one that was not made, and is not made when the turn would
/// have come.
#[cfg(unix)]
#[test]
fn an_interrupted_drive_session_makes_no_call_that_waited() {
    let project = Project::new();
    let (session, mut peer) = project.session();
    let wait = project.drive(&WAIT_FOR_SAVED);
    let (id, _, _) = peer.request();
    let mut waiting = greeted(&project);
    let call = json!({ "id": 1, "method": "clock.set", "params": {
        "window": "w1", "request": { "rate": 0.0 },
    } });
    writeln!(waiting, "{call}").expect("the call is sent");
    std::thread::sleep(Duration::from_millis(100));

    let pid = rustix::process::Pid::from_child(&session.process);
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
    let told = read_line(&waiting);
    assert_eq!(told["error"]["code"], "shutting_down", "{told}");
    assert!(told["error"]["effect"].is_null(), "it did not run: {told}");
    // The call under way is withdrawn, and an answer that crossed that is still its command's.
    assert_eq!(peer.withdrawn(), id);
    peer.answer(&id, &satisfied());
    succeeded(wait);
    assert_eq!(session.end(), (json!("interrupted"), Some(0)));
    assert!(peer.is_gone(), "the call that waited never reached the app");
    assert!(!project.file().exists());
}

/// A session interrupted in a call that goes on does not wait for it, and its command is told.
#[cfg(unix)]
#[test]
fn an_interrupted_drive_session_does_not_wait_for_a_call_that_goes_on() {
    let project = Project::new();
    let (session, mut peer) = project.session();
    let wait = project.drive(&WAIT_FOR_SAVED);
    peer.request();
    let pid = rustix::process::Pid::from_child(&session.process);
    let asked = Instant::now();
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
    assert_eq!(session.end(), (json!("interrupted"), Some(0)));
    assert!(asked.elapsed() < WAIT / 2, "it did not wait for the call");
    let output = wait.wait_with_output().expect("the command ends");
    assert_eq!(output.status.code(), Some(1));
}

/// Sends `line` over `client`.
#[cfg(unix)]
fn write(mut client: &Stream, line: &Value) {
    writeln!(client, "{line}").expect("the line is sent");
}

/// A client withdraws its own request and no other's, though every client counts from one. The app is
/// told by the id the session gave the request, and its answer comes back unchanged. A request that
/// waited for its turn never reaches the app.
#[cfg(unix)]
#[test]
fn a_drive_session_forwards_a_cancel_only_for_its_clients_own_request() {
    let project = Project::new();
    let (_session, mut peer) = project.session();
    let (first, second) = (greeted(&project), greeted(&project));
    let forever = json!({ "window": "w1", "condition": { "appears": { "role": "dialog" } } });
    write(
        &first,
        &json!({ "id": 7, "method": "wait.until", "params": forever }),
    );
    let (id, method, _) = peer.request();
    assert_eq!(method, "wait.until");
    assert_ne!(id, 7, "the session counts by itself");

    write(&second, &json!({ "cancel": 7 }));
    write(&second, &json!({ "cancel": id }));
    write(&second, &json!({ "id": 7, "method": "window.list" }));
    write(&second, &json!({ "cancel": 7 }));
    let told = read_line(&second);
    assert_eq!(
        (&told["id"], &told["error"]["code"], &told["error"]["retry"]),
        (&json!(7), &json!("timeout"), &json!("soon")),
        "{told}"
    );
    assert!(told["error"]["effect"].is_null(), "it did not run: {told}");
    assert!(!peer.has_more(), "the wait of the first goes on");

    write(&first, &json!({ "cancel": 7 }));
    assert_eq!(peer.withdrawn(), id);
    let error = json!({ "code": "timeout", "message": "the app's word", "retry": "soon" });
    peer.refuse_with(&id, &error);
    let told = read_line(&first);
    assert_eq!((&told["id"], &told["error"]), (&json!(7), &error), "{told}");

    write(&second, &json!({ "id": 8, "method": "session.holds" }));
    let (_, method, _) = peer.request();
    assert_eq!(method, "session.holds", "the request withdrawn is not made");
}

/// A command that is killed withdraws its call as Ctrl-C does: the session is there for the next one,
/// not for a wait of an hour nobody waits for.
#[cfg(unix)]
#[test]
fn a_drive_session_withdraws_the_call_of_a_client_that_went() {
    let project = Project::new();
    let (_session, mut peer) = project.session();
    let mut wait = project.drive(&WAIT_FOR_SAVED);
    let (id, ..) = peer.request();
    wait.kill().expect("the command is killed");
    wait.wait().expect("it ends");
    assert_eq!(peer.withdrawn(), id);
    let next = project.drive(&["window", "list"]);
    let error = json!({ "code": "timeout", "message": "it is over", "retry": "soon" });
    peer.refuse_with(&id, &error);
    let none = json!({ "windows": [] });
    answer(&mut peer, "window.list", &json!({}), &none);
    succeeded(next);
}

/// A session that is interrupted while the app has not greeted it is not started, and says so as any
/// interrupted command does.
#[cfg(unix)]
#[test]
fn a_session_interrupted_before_it_starts_exits_130() {
    let project = Project::new();
    let mut session = project.drive(&["--json", "session", "start"]);
    let silent = project.app.accept().expect("the session connects");
    let pid = rustix::process::Pid::from_child(&session);
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
    let since = Instant::now();
    let status = session.wait().expect("it ends");
    assert_eq!(status.code(), Some(130));
    let took = since.elapsed();
    assert!(took < Duration::from_secs(5), "ended after {took:?}");
    assert!(!project.file().exists());
    drop(silent);
}
