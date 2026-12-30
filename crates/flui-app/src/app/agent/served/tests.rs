//! The driver agent end to end: a headless UI runtime hosts the counter, the
//! agent serves it over a real named pipe or Unix socket, and a client thread
//! speaks raw protocol lines while the test thread, the UI runtime's owner,
//! pumps frames.

use std::io::{self, Read as _, Write as _};
use std::panic::resume_unwind;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use flui_foundation::trail::Trail;
use flui_protocol::endpoint::PolledStream;
use flui_protocol::framing::{Frame, FrameReader, MAX_LINE};
use flui_protocol::version::{BREAKING, PROTOCOL_VERSION, ProtocolVersion};
use flui_protocol::{
    act::ActParams, locator::Locator, locator::Target, session::AppDescription, tree::Node,
    tree::Tree, wait::Condition, wire::ActionName,
};
use flui_runtime::snapshot::{WindowSnapshotFormat, WindowSnapshotPixels};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::dev_agent::DevAgentHook as _;
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::{Column, RawButton, Text};
use interprocess::local_socket::Stream;
use interprocess::local_socket::traits::Stream as _;
use serde_json::{Value, json};

use super::super::Disconnect;
use super::account::Composed;
use super::{AppAccount, DriverAgent, Launch, Limits};

const TOKEN: &str = "0123456789abcdef0123456789abcdef-test";
/// How long a whole scenario may take before the test fails instead of hanging.
const SCENARIO_CAP: Duration = Duration::from_secs(60);
/// How long a client waits for one reply.
const RECV: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// The counter
// ---------------------------------------------------------------------------

#[derive(Clone, StatefulView)]
struct Counter {
    presses: Arc<AtomicU32>,
}

struct CounterState {
    count: Signal<u32>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, view: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        let presses = Arc::clone(&view.presses);
        Column::new((
            Text::new(format!("Count: {}", count.get(ctx))),
            RawButton::new(Text::new("Increment")).on_pressed(move |ctx| {
                presses.fetch_add(1, Ordering::SeqCst);
                count.update(ctx, |n| *n += 1)
            }),
        ))
    }
}

// ---------------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------------

/// A fresh endpoint address; the directory (Unix) lives as long as the value.
struct Address {
    address: String,
    #[cfg(unix)]
    _dir: tempfile::TempDir,
}

impl Address {
    fn new() -> Self {
        #[cfg(unix)]
        {
            // The agent refuses a socket whose directory others can enter,
            // and `tempfile` creates directories with the umask's mode
            // (usually 0755), so the mode is asked for explicitly.
            use std::os::unix::fs::PermissionsExt as _;
            let dir = tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .expect("a temporary directory");
            let address = dir
                .path()
                .join("agent.sock")
                .to_str()
                .expect("a UTF-8 path")
                .to_owned();
            Self { address, _dir: dir }
        }
        #[cfg(windows)]
        {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock is after the epoch")
                .as_nanos();
            Self {
                address: format!("flui-agent-test-{}-{nanos}", std::process::id()),
            }
        }
    }

    fn launch(&self) -> Launch {
        Launch::try_new(self.address.clone(), TOKEN.to_owned(), false).expect("a long token")
    }
}

/// An agent for `launch` that counts the quits a driver's disconnect asks.
fn driver_agent(launch: Launch) -> (DriverAgent, Arc<Disconnect>, Arc<AtomicUsize>) {
    driver_agent_journaling(launch, false)
}

/// An agent for `launch` that counts quits, listing the `native` layer when `records_native`.
fn driver_agent_journaling(
    launch: Launch,
    records_native: bool,
) -> (DriverAgent, Arc<Disconnect>, Arc<AtomicUsize>) {
    let quits = Arc::new(AtomicUsize::new(0));
    let disconnect = Arc::new(Disconnect::default());
    let counted = Arc::clone(&quits);
    disconnect.arm(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let agent = DriverAgent::new(
        launch,
        AppAccount::new(Composed {
            app: AppDescription::new("counter", "headless").with_pid(7),
            config: None,
        }),
        Arc::clone(&disconnect),
        records_native,
    );
    (agent, disconnect, quits)
}

fn connect(address: &str) -> io::Result<Stream> {
    #[cfg(windows)]
    let name = {
        use interprocess::local_socket::{GenericNamespaced, ToNsName as _};
        address.to_ns_name::<GenericNamespaced>()?
    };
    #[cfg(target_os = "linux")]
    if let Some(name) = address.strip_prefix('@') {
        use interprocess::local_socket::ToNsName as _;
        use interprocess::os::unix::local_socket::AbstractNsUdSocket;
        return Stream::connect(name.to_ns_name::<AbstractNsUdSocket>()?);
    }
    #[cfg(unix)]
    let name = {
        use interprocess::local_socket::{GenericFilePath, ToFsName as _};
        address.to_fs_name::<GenericFilePath>()?
    };
    Stream::connect(name)
}

// ---------------------------------------------------------------------------
// A raw protocol client
// ---------------------------------------------------------------------------

enum Recv {
    Line(Value),
    Closed,
    TimedOut,
}

struct Client {
    /// Polled by the rule the agent reads and writes its end by.
    stream: PolledStream<Stream>,
    buffer: Vec<u8>,
    next_id: u64,
    /// Event lines read while waiting for a reply.
    events: Vec<Value>,
}

impl Client {
    fn connect(address: &str) -> Self {
        let stream = connect(address).expect("the endpoint accepts a connection");
        stream.set_nonblocking(true).expect("non-blocking");
        Self {
            stream: PolledStream::new(stream),
            buffer: Vec::new(),
            next_id: 1,
            events: Vec::new(),
        }
    }

    fn hello_line(token: &str) -> Value {
        json!({ "hello": { "token": token, "protocol": PROTOCOL_VERSION.to_string(), "client": "test" } })
    }

    /// Connected and past a hello asking for `role`, `None` for the driver's; the hello's
    /// answer.
    fn greeted_as(address: &str, role: Option<&str>) -> (Self, Value) {
        let mut client = Self::connect(address);
        let mut hello = Self::hello_line(TOKEN);
        if let Some(role) = role {
            hello["hello"]["role"] = json!(role);
        }
        client.send(&hello);
        match client.recv(RECV) {
            Recv::Line(welcome) => (client, welcome),
            Recv::Closed => panic!("the agent closed the connection at the hello"),
            Recv::TimedOut => panic!("the agent did not greet"),
        }
    }

    /// Connected and past the hello, as the driver; the hello's answer.
    fn greeted(address: &str) -> (Self, Value) {
        Self::greeted_as(address, None)
    }

    fn hello(address: &str) -> Self {
        Self::hello_as(address, None)
    }

    fn hello_as(address: &str, role: Option<&str>) -> Self {
        let (client, welcome) = Self::greeted_as(address, role);
        assert_eq!(
            welcome["hello"]["protocol"],
            json!(PROTOCOL_VERSION.to_string()),
            "the agent greets in the client's protocol: {welcome}"
        );
        client
    }

    fn send_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + RECV;
        let mut written = 0;
        while written < bytes.len() {
            match (&self.stream).write(&bytes[written..]) {
                Ok(count) => written += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_micros(200));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
            if Instant::now() > deadline {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
        }
        Ok(())
    }

    /// Writes `bytes`, a line the agent may refuse before its end, until all of it is written
    /// or the agent answers or closes: while a write makes no progress, what the agent sent is
    /// read into the buffer. Bounded by [`RECV`] without progress, not by the line's length,
    /// which a Windows pipe takes a buffer (512 bytes) at a time, as fast as the agent polls.
    fn send_until_answered(&mut self, bytes: &[u8]) {
        let mut progress = Instant::now();
        let mut written = 0;
        let mut chunk = [0_u8; 8192];
        while written < bytes.len() {
            match (&self.stream).write(&bytes[written..]) {
                Ok(count) => {
                    written += count;
                    progress = Instant::now();
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                // The agent closed while the line was being written.
                Err(_) => return,
            }
            match (&self.stream).read(&mut chunk) {
                Ok(0) => return,
                Ok(read) => {
                    self.buffer.extend_from_slice(&chunk[..read]);
                    if self.reply_buffered() {
                        return;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return,
            }
            assert!(
                progress.elapsed() < RECV,
                "the agent neither read nor answered for {RECV:?}, {written} of {} bytes written",
                bytes.len()
            );
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Whether a reply is buffered: the complete event lines in front of it move to `events`,
    /// as [`Self::reply`] keeps them, and the reply stays in the buffer for it.
    fn reply_buffered(&mut self) -> bool {
        while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let line: Value =
                serde_json::from_slice(&self.buffer[..=end]).expect("the reply is JSON");
            if line.get("event").is_none() && line.get("parked").is_none() {
                return true;
            }
            self.buffer.drain(..=end);
            if line.get("parked").is_none() {
                self.events.push(line);
            }
        }
        false
    }

    fn send(&mut self, value: &Value) {
        let mut bytes = serde_json::to_vec(value).expect("serializes");
        bytes.push(b'\n');
        self.send_bytes(&bytes).expect("the request is written");
    }

    fn recv(&mut self, timeout: Duration) -> Recv {
        let deadline = Instant::now() + timeout;
        let mut chunk = [0_u8; 8192];
        loop {
            if let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                return Recv::Line(serde_json::from_slice(&line).expect("the reply is JSON"));
            }
            if Instant::now() > deadline {
                return Recv::TimedOut;
            }
            match (&self.stream).read(&mut chunk) {
                Ok(0) => return Recv::Closed,
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Recv::Closed,
            }
        }
    }

    /// The next answer, keeping the event lines read before it.
    fn reply(&mut self, what: &str) -> Value {
        loop {
            match self.recv(RECV) {
                Recv::Line(line) if line.get("event").is_some() => self.events.push(line),
                // The window holds the wait: its answer comes later.
                Recv::Line(line) if line.get("parked").is_some() => {}
                Recv::Line(reply) => return reply,
                Recv::Closed => panic!("the agent closed the connection during `{what}`"),
                Recv::TimedOut => panic!("no reply to `{what}`"),
            }
        }
    }

    /// The frame behind the last reply, a payload of at most `longest` bytes.
    fn payload(&mut self, longest: usize) -> Frame {
        let deadline = Instant::now() + RECV;
        let mut reader = FrameReader::new(MAX_LINE, longest as u64);
        reader.push(&std::mem::take(&mut self.buffer));
        let mut chunk = vec![0_u8; 64 << 10];
        loop {
            if let Some(frame) = reader.next_frame().expect("the agent keeps to its framing") {
                return frame;
            }
            assert!(
                Instant::now() < deadline,
                "{} bytes came in time",
                reader.buffered()
            );
            match (&self.stream).read(&mut chunk) {
                Ok(0) => panic!("the agent closed the connection in a payload"),
                Ok(read) => reader.push(&chunk[..read]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => std::thread::yield_now(),
                Err(error) => panic!("the read failed: {error}"),
            }
        }
    }

    /// Sends `{"id":…,"method":method,"params":params}` and returns the reply.
    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "id": id, "method": method, "params": params }));
        let reply = self.reply(method);
        assert_eq!(reply["id"], json!(id), "replies come in order: {reply}");
        reply
    }

    /// Whether the agent closed the connection without writing anything.
    fn closed_unread(&mut self) -> bool {
        matches!(self.recv(RECV), Recv::Closed) && self.buffer.is_empty()
    }

    fn windows(&mut self) -> Vec<String> {
        let reply = self.call("window.list", json!({}));
        serde_json::from_value(reply["result"]["windows"].clone()).expect("a window list")
    }

    fn only_window(&mut self) -> String {
        let windows = self.windows();
        assert_eq!(windows.len(), 1, "one window is served: {windows:?}");
        windows[0].clone()
    }

    /// Reads `window` until `found` finds something in the tree, retrying
    /// while the window is busy.
    fn read_until<T>(&mut self, window: &str, found: impl Fn(&Tree) -> Option<T>) -> T {
        let deadline = Instant::now() + RECV;
        loop {
            let reply = self.call("window.snapshot", json!({ "window": window }));
            if reply.get("error").is_some() {
                assert_eq!(
                    reply["error"]["retry"], "soon",
                    "only a retryable failure is retried: {reply}"
                );
            } else {
                let tree: Tree =
                    serde_json::from_value(reply["result"].clone()).expect("a wire tree");
                if let Some(value) = found(&tree) {
                    return value;
                }
            }
            assert!(Instant::now() < deadline, "the tree never showed it");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The button's element reference, `w<n>/e<m>`.
    fn button(&mut self, window: &str) -> String {
        let element = self.read_until(window, |tree| node(tree, "Increment").map(|n| n.id));
        format!("{window}/{element}")
    }

    fn wait_for_count(&mut self, window: &str, count: u32) {
        let label = format!("Count: {count}");
        self.read_until(window, |tree| node(tree, &label).map(|_| ()));
    }

    /// Reads until an event `found` accepts has arrived.
    fn next_event(&mut self, found: impl Fn(&Value) -> bool, what: &str) {
        let deadline = Instant::now() + RECV;
        while !self.events.iter().any(&found) {
            assert!(Instant::now() < deadline, "{what} never arrived");
            if let Recv::Line(line) = self.recv(Duration::from_millis(50)) {
                self.events.push(line);
            }
        }
    }

    fn tap(&mut self, element: &str) -> Value {
        self.call(
            "element.perform_action",
            json!({ "target": { "element": element }, "action": "invoke" }),
        )
    }
}

fn node(tree: &Tree, name: &str) -> Option<Node> {
    let named = tree
        .nodes
        .iter()
        .find(|node| node.name.as_deref() == Some(name))?;
    Some(named.node().clone())
}

// ---------------------------------------------------------------------------
// The owner: the test thread pumps while a client thread talks
// ---------------------------------------------------------------------------

/// What the client asks the owner to do; each is acknowledged once done.
enum Command {
    /// Stop pumping. Acknowledged once no pump is in flight.
    Pause,
    Resume,
    /// Drop the UI runtime: its window closes.
    CloseWindow,
    /// Open a second window with its own counter.
    OpenWindow,
    /// Drop the agent: the hook detaches.
    Detach,
}

#[derive(Clone)]
struct OwnerHandle(mpsc::Sender<(Command, mpsc::Sender<()>)>);

impl OwnerHandle {
    fn ask(&self, command: Command) {
        let (done, acknowledged) = mpsc::channel();
        self.0.send((command, done)).expect("the owner is running");
        acknowledged.recv().expect("the owner acknowledges");
    }
}

struct Owner {
    agent: Option<HeadlessDevAgent>,
    ui_runtime: Option<HeadlessHost>,
    /// A window opened while a client talks.
    second: Option<HeadlessHost>,
    presses: Arc<AtomicU32>,
}

impl Owner {
    fn new(agent: DriverAgent) -> Self {
        let mut agent = HeadlessDevAgent::attach(agent);
        let presses = Arc::new(AtomicU32::new(0));
        let ui_runtime =
            HeadlessHost::new(HeadlessWindow::new(400, 300)).with_dev_agent(&mut agent);
        ui_runtime
            .attach(&Counter {
                presses: Arc::clone(&presses),
            })
            .expect("the counter attaches");
        Self {
            agent: Some(agent),
            ui_runtime: Some(ui_runtime),
            second: None,
            presses,
        }
    }

    fn open_second(&mut self) {
        let agent = self.agent.as_mut().expect("the agent is attached");
        let second = HeadlessHost::new(HeadlessWindow::new(400, 300)).with_dev_agent(agent);
        second
            .attach(&Counter {
                presses: Arc::clone(&self.presses),
            })
            .expect("the second counter attaches");
        self.second = Some(second);
    }

    fn presses(&self) -> u32 {
        self.presses.load(Ordering::SeqCst)
    }

    fn is_attached(&self) -> bool {
        self.agent
            .as_ref()
            .is_some_and(HeadlessDevAgent::is_attached)
    }

    /// Runs `client` on its own thread and pumps until it returns.
    fn drive<R: Send>(&mut self, client: impl FnOnce(OwnerHandle) -> R + Send) -> R {
        let (commands, inbox) = mpsc::channel();
        let handle = OwnerHandle(commands);
        std::thread::scope(|scope| {
            let running = scope.spawn(move || client(handle));
            let cap = Instant::now() + SCENARIO_CAP;
            let mut pumping = true;
            while !running.is_finished() {
                assert!(Instant::now() < cap, "the scenario did not finish");
                while let Ok((command, done)) = inbox.try_recv() {
                    match command {
                        Command::Pause => pumping = false,
                        Command::Resume => pumping = true,
                        Command::CloseWindow => drop(self.ui_runtime.take()),
                        Command::Detach => drop(self.agent.take()),
                        Command::OpenWindow => self.open_second(),
                    }
                    let _ = done.send(());
                }
                if pumping {
                    for ui_runtime in self.ui_runtime.iter_mut().chain(self.second.iter_mut()) {
                        let _ = ui_runtime.pump(Duration::from_millis(16));
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            running
                .join()
                .unwrap_or_else(|payload| resume_unwind(payload))
        })
    }
}

// ---------------------------------------------------------------------------
// The scenario
// ---------------------------------------------------------------------------

/// The hello lists the `native` recording layer exactly when the loop journals its backend.
#[test]
fn the_hello_lists_the_native_layer_only_when_the_loop_journals() {
    for (records_native, layers) in [
        (false, json!(["input"])),
        (true, json!(["input", "native"])),
    ] {
        let address = Address::new();
        let (agent, _, _) = driver_agent_journaling(address.launch(), records_native);
        let mut owner = Owner::new(agent);
        let at = address.address;
        owner.drive(move |_| {
            let (_client, welcome) = Client::greeted(&at);
            assert_eq!(
                welcome["hello"]["capabilities"]["record"], layers,
                "{welcome}"
            );
        });
    }
}

/// Each serving is a run of its own, so a handle of the one before can be told from its own. Fails
/// if the host names one epoch for every run.
#[test]
fn each_run_names_an_epoch_of_its_own() {
    let mut epochs = std::collections::BTreeSet::new();
    for _ in 0..2 {
        let address = Address::new();
        let (agent, _, _) = driver_agent(address.launch());
        let mut owner = Owner::new(agent);
        let at = address.address;
        let (named, epoch) = std::sync::mpsc::channel();
        owner.drive(move |_| {
            let (_client, welcome) = Client::greeted(&at);
            let epoch = welcome["hello"]["epoch"]
                .as_str()
                .expect("the hello names the run")
                .to_owned();
            named.send(epoch).expect("the test waits for it");
        });
        let epoch = epoch.recv().expect("the hello was read");
        assert!(epochs.insert(epoch), "two runs share an epoch: {epochs:?}");
    }
}

/// Handles do not outlive the serving they came from: a host that attaches its agent again serves a
/// new run. Fails if the epoch is drawn as the agent is made.
#[test]
fn an_agent_attached_again_is_another_run() {
    let address = Address::new();
    let (mut agent, _, _) = driver_agent(address.launch());
    let mut epochs = std::collections::BTreeSet::new();
    for serving in 1..=2 {
        assert!(agent.attach(), "serving {serving}");
        let (_client, welcome) = Client::greeted(&address.address);
        epochs.insert(welcome["hello"]["epoch"].to_string());
    }
    assert_eq!(epochs.len(), 2, "{epochs:?}");
}

/// An app whose random source fails cannot tell its run from another, so it serves no agent: a
/// handle kept from an earlier run would name something of this one.
#[test]
fn an_app_with_no_source_of_random_numbers_serves_no_agent() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut agent = agent.drawing_from(|| Err(getrandom::Error::UNSUPPORTED));
    assert!(!agent.attach(), "nothing is served");
    assert!(connect(&address.address).is_err(), "nothing is bound");
}

/// A development restart composes another application on the loop the agent serves: the agent
/// answers for the earlier one until the later takes over, and for the later one from then on, to
/// a client that was already talking to it. Fails if the service keeps what it was made with.
#[test]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn an_application_composed_after_a_restart_is_the_one_the_agent_answers_for() {
    let address = Address::new();
    let earlier = crate::AppConfig::new().title("Ledger");
    let account = AppAccount::new(Composed::of(&earlier));
    let agent = DriverAgent::new(address.launch(), account.clone(), Arc::default(), false);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let mut client = Client::hello(&at);
        let mut answered = || {
            let build = client.call("app.build", json!({}));
            let config = client.call("app.config", json!({}));
            assert_eq!(
                build["result"]["name"], config["result"]["window"]["title"],
                "{build} {config}"
            );
            (
                build["result"]["name"].as_str().map(str::to_owned),
                config["result"]["exit_policy"].as_str().map(str::to_owned),
            )
        };
        let ledger = (
            Some("Ledger".to_owned()),
            Some("on_last_window_closed".to_owned()),
        );
        assert_eq!(answered(), ledger);

        let later = crate::AppConfig::new()
            .title("Journal")
            .exit_policy(crate::ExitPolicy::ExplicitQuit);
        let later = account.later(&later);
        assert_eq!(
            answered(),
            ledger,
            "the later application has not started yet"
        );
        later.take_over();
        assert_eq!(
            answered(),
            (Some("Journal".to_owned()), Some("explicit_quit".to_owned()))
        );
    });
}

#[test]
fn reads_the_counter_and_taps_it_by_element_and_by_locator() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let (mut client, welcome) = Client::greeted(&at);
        assert_eq!(welcome["hello"]["app"]["name"], "counter", "{welcome}");
        assert_eq!(welcome["hello"]["app"]["pid"], 7, "{welcome}");
        let methods = welcome["hello"]["capabilities"]["methods"].clone();
        for method in [
            "window.list",
            "window.snapshot",
            "element.perform_action",
            "wait.until",
        ] {
            assert!(
                methods
                    .as_array()
                    .is_some_and(|all| all.contains(&json!(method))),
                "the hello lists {method}: {welcome}"
            );
        }

        let window = client.only_window();
        let button = client.button(&window);
        let reply = client.tap(&button);
        assert_eq!(
            reply["result"]["via"], "semantic",
            "the tap is delivered: {reply}"
        );
        client.wait_for_count(&window, 1);

        let by_locator = ActParams::new(
            Target::Locator(Locator::named("Increment")),
            ActionName::Invoke,
        );
        let reply = client.call(
            "element.perform_action",
            serde_json::to_value(by_locator).expect("serializes"),
        );
        assert_eq!(
            reply["result"]["via"], "semantic",
            "the locator resolves: {reply}"
        );
        client.wait_for_count(&window, 2);

        let missing = ActParams::new(
            Target::Locator(Locator::named("Decrement")),
            ActionName::Invoke,
        )
        .timeout_ms(50);
        let reply = client.call(
            "element.perform_action",
            serde_json::to_value(missing).expect("serializes"),
        );
        assert_eq!(reply["error"]["code"], "not_found", "{reply}");
        assert_eq!(reply["error"]["retry"], "when_appears", "{reply}");
    });
    assert_eq!(owner.presses(), 2, "the button's handler ran once per tap");
}

// ---------------------------------------------------------------------------
// The failure table
// ---------------------------------------------------------------------------

fn motion_round_trips() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        let paused = client.call(
            "clock.set",
            json!({ "window": window, "request": { "rate": 0.0 } }),
        );
        assert_eq!(paused["result"]["rate"], 0.0, "{paused}");
        let start = paused["result"]["time_ms"]
            .as_f64()
            .expect("animation time");
        let stepped = client.call(
            "clock.set",
            json!({ "window": window, "request": { "step_ms": 100 } }),
        );
        assert_eq!(stepped["result"]["rate"], 0.0, "{stepped}");
        assert!(
            (stepped["result"]["time_ms"].as_f64().expect("time") - start - 100.0).abs() < 1e-9
        );
        let refused = client.call(
            "clock.set",
            json!({ "window": window, "request": { "rate": -1.0, "step_ms": 500 } }),
        );
        assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
        let observed = client.call("clock.set", json!({ "window": window, "request": {} }));
        assert_eq!(
            observed["result"], stepped["result"],
            "a refused combined request changes neither field"
        );
        owner.ask(Command::CloseWindow);
        let closed = client.call("clock.set", json!({ "window": window, "request": {} }));
        assert_eq!(closed["error"]["code"], "gone", "{closed}");
    });
}

fn a_connection_without_the_right_hello_is_refused() {
    let address = Address::new();
    let launch = address.launch().with_limits(Limits {
        handshake_timeout: Duration::from_millis(300),
        ..Limits::default()
    });
    let (agent, _, quits) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let mut no_hello = Client::connect(&at);
        no_hello.send(&json!({ "id": 1, "method": "window.list" }));
        assert!(no_hello.closed_unread(), "a request before the hello");

        let mut wrong = Client::connect(&at);
        wrong.send(&Client::hello_line(&"f".repeat(TOKEN.len())));
        assert!(wrong.closed_unread(), "a wrong token");

        let mut prefix = Client::connect(&at);
        prefix.send(&Client::hello_line(&TOKEN[..TOKEN.len() - 1]));
        assert!(prefix.closed_unread(), "the token's prefix");

        let mut silent = Client::connect(&at);
        assert!(silent.closed_unread(), "no hello before the timeout");

        let mut old = Client::connect(&at);
        old.send(&json!({ "hello": { "token": TOKEN, "protocol": "0.4" } }));
        let Recv::Line(refusal) = old.recv(RECV) else {
            panic!("a hello in another protocol is answered");
        };
        assert_eq!(refusal["error"]["code"], "version", "{refusal}");
        assert_eq!(refusal["error"]["client"], "0.4", "{refusal}");
        assert!(matches!(old.recv(RECV), Recv::Closed), "then it closes");

        // A client older than the last break is refused; one the break does not separate from
        // the app (the version that broke, or a later one) is served, in the app's version.
        let broke = BREAKING
            .iter()
            .map(|broke| broke.version)
            .max()
            .expect("a break is listed");
        let before = ProtocolVersion::new(broke.major, broke.minor - 1);
        let mut across = Client::connect(&at);
        across.send(&json!({ "hello": { "token": TOKEN, "protocol": before.to_string() } }));
        let Recv::Line(refusal) = across.recv(RECV) else {
            panic!("a client across the break is answered");
        };
        assert_eq!(refusal["error"]["code"], "version", "{refusal}");
        assert_eq!(
            refusal["error"]["client"],
            json!(before.to_string()),
            "{refusal}"
        );
        assert!(matches!(across.recv(RECV), Recv::Closed), "then it closes");

        // An observer, so the driver hello below is admitted however soon the agent sees
        // this one go.
        let mut earlier = Client::connect(&at);
        earlier.send(
            &json!({ "hello": { "token": TOKEN, "protocol": broke.to_string(), "role": "observer" } }),
        );
        let Recv::Line(welcome) = earlier.recv(RECV) else {
            panic!("a client the break does not separate is greeted");
        };
        assert_eq!(
            welcome["hello"]["protocol"],
            json!(PROTOCOL_VERSION.to_string()),
            "{welcome}"
        );
        assert_eq!(earlier.windows().len(), 1, "and served");
        drop(earlier);

        // A newer one is told the app's version, to say hello again in it.
        let newer = ProtocolVersion::new(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor + 1);
        let mut later = Client::connect(&at);
        later.send(&json!({ "hello": { "token": TOKEN, "protocol": newer.to_string() } }));
        let Recv::Line(refusal) = later.recv(RECV) else {
            panic!("a newer client is answered");
        };
        assert_eq!(refusal["error"]["code"], "version", "{refusal}");
        assert_eq!(
            refusal["error"]["app"],
            json!(PROTOCOL_VERSION.to_string()),
            "{refusal}"
        );
        assert!(
            refusal.get("id").is_none(),
            "it answers no request: {refusal}"
        );

        let mut client = Client::hello(&at);
        assert_eq!(client.windows().len(), 1, "a right client is served next");
    });
    assert_eq!(owner.presses(), 0);
    assert_eq!(quits.load(Ordering::SeqCst), 0, "no exit was asked for");
}

fn a_client_leaving_mid_request_does_not_stall_the_next() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        // An observer, so the next client is admitted as the driver however soon the agent
        // sees this one go.
        let mut leaving = Client::hello_as(&at, Some("observer"));
        let window = leaving.only_window();
        owner.ask(Command::Pause);
        leaving
            .send(&json!({ "id": 7, "method": "window.snapshot", "params": { "window": window } }));
        drop(leaving);
        owner.ask(Command::Resume);

        let mut client = Client::hello(&at);
        client.button(&window);
    });
}

fn an_unanswered_request_times_out_and_never_runs() {
    let address = Address::new();
    let launch = address.launch().with_limits(Limits {
        reply_timeout: Duration::from_millis(200),
        ..Limits::default()
    });
    let (agent, _, _) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        let button = client.button(&window);

        owner.ask(Command::Pause);
        let act = client.tap(&button);
        let read = client.call("window.snapshot", json!({ "window": window }));
        for answer in [act, read] {
            assert_eq!(answer["error"]["code"], "timeout", "{answer}");
            assert_eq!(answer["error"]["effect"], Value::Null, "{answer}");
            assert_eq!(answer["error"]["retry"], "soon", "{answer}");
        }

        owner.ask(Command::Resume);
        // Answered at a turn that came past the tap.
        client.button(&window);
    });
    assert_eq!(owner.presses(), 0, "the act nobody waited for never ran");
}

fn a_full_queue_answers_busy_and_keeps_what_it_took() {
    let address = Address::new();
    let launch = address.launch().with_limits(Limits {
        queue: 2,
        ..Limits::default()
    });
    let (agent, _, _) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        client.button(&window);
        owner.ask(Command::Pause);
        // The worker holds the first while the owner is paused, the queue
        // the second; the third has no room.
        for id in 1..=3 {
            client.send(
                &json!({ "id": id, "method": "window.snapshot", "params": { "window": window } }),
            );
        }
        let busy = client.reply("a third request");
        assert_eq!(busy["id"], 3, "the refusal comes first: {busy}");
        assert_eq!(busy["error"]["code"], "busy", "{busy}");
        assert_eq!(busy["error"]["retry"], "soon", "{busy}");
        owner.ask(Command::Resume);
        for id in 1..=2 {
            let reply = client.reply("a queued request");
            assert_eq!(
                reply["id"], id,
                "the accepted ones are answered in order: {reply}"
            );
            assert!(reply.get("result").is_some(), "{reply}");
        }
    });
}

fn malformed_unknown_and_unserved_requests() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let (mut client, welcome) = Client::greeted(&at);
        // The hello lists exactly what the app serves: an agent method it leaves out is
        // refused `not_supported`, and one it lists reaches its parameters' check.
        let listed: Vec<String> =
            serde_json::from_value(welcome["hello"]["capabilities"]["methods"].clone())
                .expect("the hello lists methods");
        for method in flui_protocol::method::METHODS
            .iter()
            .filter(|method| method.served_by == flui_protocol::method::ServedBy::Agent)
        {
            let reply = client.call(method.name, json!({}));
            let refused = reply["error"]["code"] == "not_supported";
            assert_eq!(
                refused,
                !listed.iter().any(|name| name == method.name),
                "{}: {reply}",
                method.name
            );
            if refused {
                assert_eq!(reply["error"]["capability"], method.name, "{reply}");
            }
        }

        client
            .send_bytes(b"this is not json\n")
            .expect("the line is written");
        let reply = client.reply("a malformed line");
        assert_eq!(reply["error"]["code"], "invalid_argument", "{reply}");
        assert_eq!(client.windows().len(), 1, "the session continues");

        let unknown = client.call("no.such", json!({}));
        assert_eq!(unknown["error"]["code"], "invalid_argument", "{unknown}");
        let driver_side = client.call("app.launch", json!({}));
        assert_eq!(
            driver_side["error"]["code"], "not_supported",
            "{driver_side}"
        );
        assert_eq!(
            driver_side["error"]["capability"], "app.launch",
            "{driver_side}"
        );
        // A capture is a renderer host's to take; this app's windows do not answer it.
        let not_yet = client.call("window.rendered_screenshot", json!({}));
        assert_eq!(not_yet["error"]["code"], "not_supported", "{not_yet}");
        let malformed = client.call("window.snapshot", json!({ "window": 3 }));
        assert_eq!(
            malformed["error"]["code"], "invalid_argument",
            "{malformed}"
        );

        let mut oversized = vec![b'a'; MAX_LINE + 16];
        oversized.push(b'\n');
        // The agent refuses the line once it is longer than the limit, before its end.
        client.send_until_answered(&oversized);
        let reply = client.reply("an oversized line");
        assert_eq!(reply["error"]["code"], "invalid_argument", "{reply}");
        assert!(
            matches!(client.recv(RECV), Recv::Closed),
            "then the connection closes"
        );
    });
}

/// A window's capture crosses the endpoint whole behind its answer, within the time a client gives
/// a call, and the conversation goes on after it. The window is 2560 by 1440 device pixels: about
/// 29 000 writes of what a Windows pipe takes at once. Fails if the transport drops, cuts or
/// reorders a payload, or waits a millisecond for each part of it.
#[test]
fn a_capture_crosses_the_endpoint_whole() {
    let (width, height) = (2560_u32, 1440_u32);
    let bytes = (0..width * height)
        .flat_map(|pixel| [pixel.to_le_bytes()[0], pixel.to_le_bytes()[1], 7, 255])
        .collect::<Vec<u8>>();
    let expected = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[b, g, r, a]| [r, g, b, a])
        .collect::<Vec<u8>>();
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut agent = HeadlessDevAgent::attach(agent);
    let format = WindowSnapshotFormat::Bgra8Srgb;
    let window = HeadlessWindow::new(400, 300)
        .with_snapshot(WindowSnapshotPixels::new(format, width, height, bytes, 3));
    let ui_runtime = HeadlessHost::new(window).with_dev_agent(&mut agent);
    let presses = Arc::new(AtomicU32::new(0));
    ui_runtime
        .attach(&Counter {
            presses: Arc::clone(&presses),
        })
        .expect("the counter attaches");
    let mut owner = Owner {
        agent: Some(agent),
        ui_runtime: Some(ui_runtime),
        second: None,
        presses,
    };
    let at = address.address;
    owner.drive(move |_| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        let reply = client.call("window.screenshot", json!({ "window": window }));
        let blob = &reply["result"]["blob"];
        assert_eq!(blob["bytes"], json!(expected.len()), "{reply}");
        match client.payload(expected.len()) {
            Frame::Payload { id, bytes } => {
                assert_eq!(json!(id), blob["id"]);
                assert!(bytes == expected, "the pixels arrive as they were");
            }
            Frame::Line(line) => panic!("a line of {} bytes in its place", line.len()),
        }
        assert_eq!(client.windows(), [window], "the conversation goes on");
    });
}

fn a_closed_window_answers_gone_and_leaves_the_list() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        client.button(&window);

        owner.ask(Command::CloseWindow);
        let reply = client.call("window.snapshot", json!({ "window": window }));
        assert_eq!(reply["error"]["code"], "gone", "{reply}");
        assert_eq!(reply["error"]["kind"], "window", "{reply}");
        assert_eq!(reply["error"]["handle"], json!(window), "{reply}");
        assert!(
            client.windows().is_empty(),
            "the list drops a closed window"
        );
        let again = client.call("window.snapshot", json!({ "window": window }));
        assert_eq!(
            again["error"]["code"], "gone",
            "and still knows it: {again}"
        );
        let never = client.call("window.snapshot", json!({ "window": "w999" }));
        assert_eq!(never["error"]["code"], "unknown_handle", "{never}");
    });
}

/// A subscription streams its window's events until it ends; a client follows a window opened
/// later by subscribing there through that window's lease, and one subscription selects one
/// window's events, not two windows'.
fn events_stream_after_a_subscription_until_it_ends() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        let button = client.button(&window);
        // A filter that names no window is resolved to the app's only window.
        let subscribed = client.call(
            "events.subscribe",
            json!({ "events": [{ "event": "window.snapshot_changed" }] }),
        );
        let subscription = subscribed["result"].clone();
        assert!(subscription["subscription"].is_u64(), "{subscribed}");
        assert_eq!(subscription["window"], json!(window), "{subscribed}");
        client.tap(&button);
        client.next_event(
            |event| event["event"] == "window.snapshot_changed",
            "a window.snapshot_changed event",
        );

        // A window opened after the subscription is followed by a subscription of its own.
        owner.ask(Command::OpenWindow);
        let deadline = Instant::now() + RECV;
        let second = loop {
            if let Some(second) = client.windows().into_iter().find(|id| *id != window) {
                break second;
            }
            assert!(Instant::now() < deadline, "the second window never listed");
            std::thread::sleep(Duration::from_millis(5));
        };
        let both = client.call(
            "events.subscribe",
            json!({ "events": [
                { "event": "window.snapshot_changed", "window": window },
                { "event": "window.snapshot_changed", "window": second },
            ] }),
        );
        assert_eq!(both["error"]["code"], "invalid_argument", "{both}");
        let followed = client.call(
            "events.subscribe",
            json!({ "events": [{ "event": "window.snapshot_changed", "window": second }] }),
        );
        let later = followed["result"].clone();
        assert!(later["subscription"].is_u64(), "{followed}");
        assert_eq!(later["window"], json!(second), "{followed}");
        let button = client.button(&second);
        client.events.clear();
        client.tap(&button);
        client.next_event(
            |event| {
                event["event"] == "window.snapshot_changed"
                    && event["params"]["window"] == second.as_str()
            },
            "a semantics event of the window opened later",
        );

        // A window's subscription is ended through its window: its number alone names none of
        // the connection's subscriptions to the app's events.
        let unnamed = client.call(
            "events.unsubscribe",
            json!({ "subscription": subscription["subscription"] }),
        );
        assert_eq!(unnamed["error"]["code"], "unknown_handle", "{unnamed}");
        for subscription in [subscription, later] {
            let ended = client.call("events.unsubscribe", subscription.clone());
            assert_eq!(ended["result"], json!({}), "{ended}");
            let again = client.call("events.unsubscribe", subscription);
            assert_eq!(again["error"]["code"], "unknown_handle", "{again}");
        }
    });
}

/// What the loop did with a version of the code reaches, over the endpoint, a client subscribed
/// to `app.reloaded` alone, which holds nothing in a window; a subscription that mixes it with a
/// window's events, or names a window for it, is refused, and its client receives none.
fn a_reload_reaches_its_subscriber_and_no_other() {
    use flui_runtime::dev_agent::{AgentWindowSource, DevAgentHost};
    use flui_view::dev_agent::DevAgentHook;
    use flui_view::dev_reload::{CodeVersion, LayoutEpoch, ReloadOutcome, Revision};

    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let agent: Box<dyn DevAgentHook> = Box::new(agent);
    let mut host = DevAgentHost::attach(AgentWindowSource::dev_agent(), Trail::new(), [agent]);
    assert!(host.is_serving(), "the agent listens");
    let at = address.address;
    let (subscribed, ready) = mpsc::channel();
    let (reported, told) = mpsc::channel();
    std::thread::scope(|scope| {
        let client = scope.spawn(move || {
            let mut observer = Client::hello_as(&at, Some("observer"));
            let mut other = Client::hello(&at);
            let answer = observer.call(
                "events.subscribe",
                json!({ "events": [{ "event": "app.reloaded" }] }),
            );
            assert!(answer["result"]["subscription"].is_u64(), "{answer}");
            assert!(
                answer["result"].get("window").is_none(),
                "a subscription to the app's events names no window: {answer}"
            );
            for mixed in [
                json!({ "events": [{ "event": "window.closed" }, { "event": "app.reloaded" }] }),
                json!({ "events": [{ "event": "app.reloaded", "window": "w1" }] }),
            ] {
                let answer = other.call("events.subscribe", mixed);
                assert_eq!(answer["error"]["code"], "invalid_argument", "{answer}");
                assert_eq!(
                    answer["error"]["message"],
                    "a subscription selects the app's events or one window's, not both",
                    "{answer}"
                );
            }
            subscribed.send(()).expect("the owner waits");
            told.recv().expect("the owner reports");
            observer.next_event(
                |event| event["event"] == "app.reloaded",
                "an app.reloaded event",
            );
            assert_eq!(
                observer.events,
                [json!({
                    "event": "app.reloaded",
                    "params": {
                        "version": { "layout": 1, "revision": 2 },
                        "outcome": { "kind": "reassembled" }
                    }
                })]
            );
            // Each call is answered at a poll that drained what the reload queued first.
            for _ in 0..2 {
                let listed = other.call("window.list", json!({}));
                assert!(listed.get("result").is_some(), "{listed}");
            }
            assert_eq!(
                other.events,
                Vec::<Value>::new(),
                "no reload for a client whose subscriptions were refused"
            );
        });
        ready.recv().expect("the client subscribes");
        let version = CodeVersion::new(
            LayoutEpoch::try_new(1).expect("1 is not zero"),
            Revision::try_new(2).expect("2 is not zero"),
        );
        host.code_reloaded(&ReloadOutcome::reassembled(version, &[]));
        reported.send(()).expect("the client waits");
        client
            .join()
            .unwrap_or_else(|payload| resume_unwind(payload));
    });
    drop(host);
}

/// A window keeps `MAX_SUBSCRIPTIONS` (64) subscriptions over its leases and a lease
/// `MAX_LEASE_SUBSCRIPTIONS` (16). Past either the caller is refused `busy`, retry `soon`, and
/// nothing asks again in the background: the caller's retry, once a subscription ends, takes the
/// place.
fn a_window_at_its_subscription_bound_admits_the_retry_after_one_ends() {
    let address = Address::new();
    // Four leases of 16 fill the window, and a fifth connection asks past them.
    let launch = address.launch().with_limits(Limits {
        max_connections: 5,
        ..Limits::default()
    });
    let (agent, _, _) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let mut driver = Client::hello(&at);
        let window = driver.only_window();
        let button = driver.button(&window);
        let mut observers: Vec<Client> = (0..3)
            .map(|_| Client::hello_as(&at, Some("observer")))
            .collect();
        let semantics = json!({ "events": [{ "event": "window.snapshot_changed" }] });
        let mut first = None;
        for client in std::iter::once(&mut driver).chain(observers.iter_mut()) {
            for _ in 0..16 {
                let subscribed = client.call("events.subscribe", semantics.clone());
                assert!(
                    subscribed["result"]["subscription"].is_u64(),
                    "{subscribed}"
                );
                first.get_or_insert_with(|| subscribed["result"].clone());
            }
        }
        let busy = |reply: &Value| {
            assert_eq!(reply["error"]["code"], "busy", "{reply}");
            assert_eq!(reply["error"]["retry"], "soon", "{reply}");
        };
        // The lease's own bound, then the window's.
        busy(&driver.call("events.subscribe", semantics));
        let mut late = Client::hello_as(&at, Some("observer"));
        let frames = json!({ "events": [{ "event": "window.frame" }] });
        busy(&late.call("events.subscribe", frames.clone()));

        // Ending one frees a place, which the refused subscription does not take by itself.
        let first = first.expect("the driver subscribed");
        let ended = driver.call("events.unsubscribe", first);
        assert_eq!(ended["result"], json!({}), "{ended}");
        driver.events.clear();
        driver.tap(&button);
        driver.next_event(
            |event| event["event"] == "window.snapshot_changed",
            "the tap's semantics event",
        );
        // Each call is answered at a poll that drained what the tap's frame queued first.
        for _ in 0..2 {
            let listed = late.call("window.list", json!({}));
            assert!(listed.get("result").is_some(), "{listed}");
        }
        assert_eq!(
            late.events,
            Vec::<Value>::new(),
            "a refused subscription is not asked again"
        );

        // The caller's retry takes the place.
        let taken = late.call("events.subscribe", frames);
        assert!(taken["result"]["subscription"].is_u64(), "{taken}");
        driver.tap(&button);
        late.next_event(
            |event| {
                event["event"] == "window.frame" && event["params"]["window"] == window.as_str()
            },
            "a frame event of the window that was busy",
        );
    });
}

fn a_wait_without_a_timeout_is_answered_by_the_window() {
    let address = Address::new();
    let launch = address.launch().with_limits(Limits {
        reply_timeout: Duration::from_millis(300),
        ..Limits::default()
    });
    let (agent, _, _) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        // A frame count it never reaches keeps the window drawing, so the headless host, which
        // ends a false wait idle once nothing but the test can change the app, holds it out.
        let condition =
            serde_json::to_value(Condition::Frames(u32::MAX)).expect("a condition serializes");
        // No `timeout_ms`: the window's default, longer than the transport's own wait.
        let reply = client.call(
            "wait.until",
            json!({ "window": window, "condition": condition }),
        );
        assert_eq!(
            reply["result"]["end"], "unsatisfied",
            "the window answers its own timeout: {reply}"
        );
    });
}

fn detach_closes_the_endpoint_and_asks_no_exit() {
    let address = Address::new();
    let launch =
        Launch::try_new(address.address.clone(), TOKEN.to_owned(), true).expect("a long token");
    let (agent, disconnect, quits) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        let mut client = Client::hello(&at);
        client.only_window();
        owner.ask(Command::Detach);
        assert!(
            matches!(client.recv(RECV), Recv::Closed),
            "an open connection closes"
        );
        assert!(connect(&at).is_err(), "no new connection is accepted");
        #[cfg(unix)]
        assert!(
            !std::path::Path::new(&at).exists(),
            "the socket file is removed"
        );
    });
    assert!(
        !disconnect.happened(),
        "the agent stopping is no disconnect"
    );
    assert_eq!(quits.load(Ordering::SeqCst), 0);
    let ui_runtime = owner.ui_runtime.as_mut().expect("the ui_runtime is open");
    let _ = ui_runtime.pump(Duration::from_millis(16));
    assert!(
        !ui_runtime.collects_semantics(),
        "the detached agent let go of the window's semantics work"
    );
}

fn the_driver_going_asks_one_exit_when_launched_to() {
    let address = Address::new();
    let launch =
        Launch::try_new(address.address.clone(), TOKEN.to_owned(), true).expect("a long token");
    let (agent, disconnect, quits) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    let counted = Arc::clone(&quits);
    owner.drive(move |_| {
        // A connection refused at its hello is not the driver.
        let mut stranger = Client::connect(&at);
        stranger.send(&Client::hello_line("wrong"));
        assert!(stranger.closed_unread());
        assert_eq!(
            counted.load(Ordering::SeqCst),
            0,
            "a stranger's going asks nothing"
        );

        let mut driver = Client::hello(&at);
        driver.only_window();
        // An inspector observing beside the driver comes and goes: the app stays.
        let mut inspector = Client::hello_as(&at, Some("observer"));
        inspector.only_window();
        drop(inspector);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            counted.load(Ordering::SeqCst),
            0,
            "only the driver's going ends the app"
        );
        driver.only_window();
        drop(driver);
        let deadline = Instant::now() + RECV;
        while counted.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < deadline,
                "the driver's going asked no exit"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // The app is ending: another driver is refused, an observer still reads.
        let (refused, answer) = Client::greeted(&at);
        assert_eq!(answer["error"]["code"], "shutting_down", "{answer}");
        drop(refused);
        let mut second = Client::hello_as(&at, Some("observer"));
        second.only_window();
        drop(second);
        std::thread::sleep(Duration::from_millis(100));
    });
    assert!(disconnect.happened());
    assert_eq!(quits.load(Ordering::SeqCst), 1, "the exit is asked once");

    // Launched without the flag, the driver's going asks nothing.
    let address = Address::new();
    let (agent, disconnect, quits) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let mut driver = Client::hello(&at);
        driver.only_window();
        drop(driver);
        std::thread::sleep(Duration::from_millis(100));
    });
    assert!(!disconnect.happened());
    assert_eq!(quits.load(Ordering::SeqCst), 0);
}

fn a_client_that_stops_reading_does_not_hold_up_detach() {
    let address = Address::new();
    let (agent, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |owner| {
        let mut client = Client::hello(&at);
        client.only_window();
        // Ask and never read, until the agent has stopped reading too: its
        // replies fill the connection and it is stuck writing one.
        let cap = Instant::now() + Duration::from_secs(20);
        let mut refused_since: Option<Instant> = None;
        let mut id = 1_000_u64;
        let mut pending = Vec::new();
        while refused_since.is_none_or(|since| since.elapsed() < Duration::from_millis(300)) {
            assert!(Instant::now() < cap, "the agent never stopped reading");
            if pending.is_empty() {
                pending = format!("{{\"id\":{id},\"method\":\"window.list\"}}\n").into_bytes();
                id += 1;
            }
            match (&client.stream).write(&pending) {
                Ok(count) => {
                    pending.drain(..count);
                    refused_since = None;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    refused_since.get_or_insert_with(Instant::now);
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("the connection failed: {error}"),
            }
        }
        let started = Instant::now();
        owner.ask(Command::Detach);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "detach waited {:?} on a session stuck writing",
            started.elapsed()
        );
        // Not reconnected here: on Windows the pipe keeps the unread replies
        // until this client reads or leaves, and a connect to the name waits.
        drop(client);
    });
}

fn a_bind_failure_leaves_the_ui_runtime_running() {
    // The endpoint is taken by another agent, serving no window.
    let address = Address::new();
    let (first, _, _) = driver_agent(address.launch());
    let first = HeadlessDevAgent::attach(first);
    let (second, _, _) = driver_agent(address.launch());
    let mut owner = Owner::new(second);
    assert!(first.is_attached());
    let at = address.address;
    owner.drive(move |_| {
        let mut client = Client::hello(&at);
        assert!(
            client.windows().is_empty(),
            "the endpoint is the first agent's; the second serves nothing"
        );
    });
    assert!(
        !owner.is_attached(),
        "an agent that could not bind is not attached"
    );
    let ui_runtime = owner.ui_runtime.as_mut().expect("the ui_runtime is open");
    let _ = ui_runtime.pump(Duration::from_millis(16));
    assert!(
        !ui_runtime.collects_semantics(),
        "an agent that serves nothing costs the ui_runtime no semantics work"
    );
    drop(first);

    // A token too short makes no launch, so nothing is created.
    assert!(Launch::try_new(Address::new().address, "short".to_owned(), false).is_none());

    // A socket in a directory others can enter, or reached through a symlink, is refused before
    // binding: neither attaches an agent when the path is free, and calling `endpoint::bind`
    // directly with a planted sentinel returns `PermissionDenied` (rather than `AddrInUse` from
    // `create_sync()`) while leaving the sentinel untouched.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("the mode is set");
        let path = dir.path().join("agent.sock");
        let at = path.to_str().expect("a UTF-8 path").to_owned();
        let launch = Launch::try_new(at.clone(), TOKEN.to_owned(), false).expect("a long token");
        let (agent, _, _) = driver_agent(launch);
        let mut owner = Owner::new(agent);
        assert!(!owner.is_attached());
        assert!(!path.exists(), "no socket is created in a shared directory");
        assert!(connect(&at).is_err());
        let ui_runtime = owner.ui_runtime.as_mut().expect("the ui_runtime is open");
        let _ = ui_runtime.pump(Duration::from_millis(16));

        std::fs::write(&path, b"sentinel").expect("sentinel planted");
        let err = super::endpoint::bind(&at).expect_err("shared directory refused before bind");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            std::fs::read(&path).expect("sentinel untouched"),
            b"sentinel",
            "bind refused before touching the shared directory"
        );

        let private = tempfile::tempdir().expect("a private target directory");
        std::fs::set_permissions(private.path(), std::fs::Permissions::from_mode(0o700))
            .expect("the mode is set");
        let outer = tempfile::tempdir().expect("an outer directory");
        let link = outer.path().join("linked");
        std::os::unix::fs::symlink(private.path(), &link).expect("symlink created");
        let via_link = link.join("agent.sock");
        let at = via_link.to_str().expect("a UTF-8 path").to_owned();
        let launch = Launch::try_new(at.clone(), TOKEN.to_owned(), false).expect("a long token");
        let (agent, _, _) = driver_agent(launch);
        let owner = Owner::new(agent);
        assert!(!owner.is_attached(), "a symlinked directory is refused");
        assert!(
            !private.path().join("agent.sock").exists(),
            "no socket is created behind a symlinked parent"
        );

        let target_sentinel = private.path().join("agent.sock");
        std::fs::write(&target_sentinel, b"sentinel").expect("sentinel planted");
        let err = super::endpoint::bind(&at).expect_err("symlinked parent refused before bind");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            std::fs::read(&target_sentinel).expect("sentinel untouched"),
            b"sentinel",
            "bind refused before touching the symlinked parent"
        );
    }
}

fn unbounded_timeouts_wait_without_a_deadline() {
    let address = Address::new();
    let launch = address.launch().with_limits(Limits {
        handshake_timeout: Duration::MAX,
        reply_timeout: Duration::MAX,
        ..Limits::default()
    });
    let (agent, _, _) = driver_agent(launch);
    let mut owner = Owner::new(agent);
    let at = address.address;
    owner.drive(move |_| {
        let mut client = Client::hello(&at);
        let window = client.only_window();
        let button = client.button(&window);
        let reply = client.tap(&button);
        assert_eq!(
            reply["result"]["via"], "semantic",
            "the tap is answered: {reply}"
        );
        client.wait_for_count(&window, 1);
    });
    assert_eq!(owner.presses(), 1, "the button's handler ran once");
}

/// An abstract socket (`@name`), Android's endpoint, serves a peer of the app's user, and closes
/// unread a connection whose peer its rule does not admit.
#[cfg(target_os = "linux")]
fn an_abstract_socket_serves_its_user_and_closes_others_unread() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_nanos();
    let at = format!("@flui-agent-test-{}-{nanos}", std::process::id());
    let launch = || Launch::try_new(at.clone(), TOKEN.to_owned(), false).expect("a long token");

    let (agent, _, _) = driver_agent(launch());
    let mut owner = Owner::new(agent);
    assert!(owner.is_attached(), "the abstract socket is bound");
    let served = at.clone();
    owner.drive(move |_| {
        let mut client = Client::hello(&served);
        let _ = client.only_window();
    });
    drop(owner);

    let (agent, _, _) = driver_agent(launch().with_peer_rule(|_| false));
    let mut owner = Owner::new(agent);
    let refused = at.clone();
    owner.drive(move |_| {
        let mut stranger = Client::connect(&refused);
        let mut hello = serde_json::to_vec(&Client::hello_line(TOKEN)).expect("serializes");
        hello.push(b'\n');
        // The agent closes a refused peer without reading, so the hello can find the connection
        // already closed; that write failing is the same outcome as the hello left unread.
        if let Err(error) = stranger.send_bytes(&hello) {
            assert!(
                matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                ),
                "the hello finds the connection open or closed: {error}"
            );
        }
        assert!(
            stranger.closed_unread(),
            "a peer the rule refuses is closed before its hello is read"
        );
    });
}

/// Runs every row, then fails naming each row that failed.
fn run_cases(cases: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for (name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|text| (*text).to_owned())
                })
                .unwrap_or_else(|| "non-string panic payload".to_owned());
            failures.push(format!("case `{name}` failed: {message}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_driver_agent_contains_every_failure() {
    run_cases(&[
        ("motion_round_trips", motion_round_trips),
        (
            "a_connection_without_the_right_hello_is_refused",
            a_connection_without_the_right_hello_is_refused,
        ),
        (
            "a_client_leaving_mid_request_does_not_stall_the_next",
            a_client_leaving_mid_request_does_not_stall_the_next,
        ),
        (
            "an_unanswered_request_times_out_and_never_runs",
            an_unanswered_request_times_out_and_never_runs,
        ),
        (
            "a_full_queue_answers_busy_and_keeps_what_it_took",
            a_full_queue_answers_busy_and_keeps_what_it_took,
        ),
        (
            "malformed_unknown_and_unserved_requests",
            malformed_unknown_and_unserved_requests,
        ),
        (
            "a_closed_window_answers_gone_and_leaves_the_list",
            a_closed_window_answers_gone_and_leaves_the_list,
        ),
        (
            "events_stream_after_a_subscription_until_it_ends",
            events_stream_after_a_subscription_until_it_ends,
        ),
        (
            "a_reload_reaches_its_subscriber_and_no_other",
            a_reload_reaches_its_subscriber_and_no_other,
        ),
        (
            "a_window_at_its_subscription_bound_admits_the_retry_after_one_ends",
            a_window_at_its_subscription_bound_admits_the_retry_after_one_ends,
        ),
        (
            "a_wait_without_a_timeout_is_answered_by_the_window",
            a_wait_without_a_timeout_is_answered_by_the_window,
        ),
        (
            "detach_closes_the_endpoint_and_asks_no_exit",
            detach_closes_the_endpoint_and_asks_no_exit,
        ),
        (
            "the_driver_going_asks_one_exit_when_launched_to",
            the_driver_going_asks_one_exit_when_launched_to,
        ),
        (
            "a_client_that_stops_reading_does_not_hold_up_detach",
            a_client_that_stops_reading_does_not_hold_up_detach,
        ),
        (
            "a_bind_failure_leaves_the_ui_runtime_running",
            a_bind_failure_leaves_the_ui_runtime_running,
        ),
        (
            "unbounded_timeouts_wait_without_a_deadline",
            unbounded_timeouts_wait_without_a_deadline,
        ),
        #[cfg(target_os = "linux")]
        (
            "an_abstract_socket_serves_its_user_and_closes_others_unread",
            an_abstract_socket_serves_its_user_and_closes_others_unread,
        ),
    ]);
}

#[test]
fn the_launch_is_read_through_its_keys() {
    use flui_protocol::launch::{ENDPOINT_ENV, EXIT_ON_DISCONNECT_ENV, TOKEN_ENV};

    use super::launch::{ENDPOINT, EXIT_ON_DISCONNECT, TOKEN as TOKEN_KEY};

    // A desktop reads the variables a driver sets, under the keys an Android
    // launch names its extras with.
    for (key, variable) in [
        (ENDPOINT, ENDPOINT_ENV),
        (TOKEN_KEY, TOKEN_ENV),
        (EXIT_ON_DISCONNECT, EXIT_ON_DISCONNECT_ENV),
    ] {
        assert_eq!(key.environment_variable(), variable, "{key}");
    }
    // A page reads the object a driver installs under the name the protocol tells it.
    assert_eq!(
        flui_platform::PAGE_LAUNCH_GLOBAL,
        flui_protocol::launch::PAGE_LAUNCH_GLOBAL
    );

    let read = |endpoint: Option<&str>, token: &str, exit: Option<&str>| {
        Launch::read(|key| {
            let value = if key == ENDPOINT {
                endpoint
            } else if key == TOKEN_KEY {
                Some(token)
            } else if key == EXIT_ON_DISCONNECT {
                exit
            } else {
                panic!("the launch reads no other key: {key}")
            };
            value.map(str::to_owned)
        })
    };
    let at = "/run/user/agent.sock";
    assert!(read(None, TOKEN, None).is_none(), "no endpoint, no agent");
    assert!(read(Some(at), "short", None).is_none(), "a short token");
    let plain = read(Some(at), TOKEN, None).expect("a launch");
    assert_eq!(plain.address, at);
    assert!(!plain.exit_on_disconnect());
    assert!(
        read(Some(at), TOKEN, Some("1"))
            .expect("a launch")
            .exit_on_disconnect()
    );
    assert!(
        !read(Some(at), TOKEN, Some("true"))
            .expect("a launch")
            .exit_on_disconnect(),
        "only `1` turns the exit on"
    );
    assert!(plain.peers.is_none(), "a socket file needs no peer rule");
    let abstract_launch = read(Some("@flui-agent-1"), TOKEN, None).expect("a launch");
    assert_eq!(
        abstract_launch.peers.is_some(),
        cfg!(any(target_os = "linux", target_os = "android")),
        "an abstract socket admits only the peers its rule does"
    );
}

/// A process is its driver's own where it has an endpoint to serve and ends when the driver goes: not one a person
/// starts with an agent beside it, and not one that only carries the exit.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn a_process_is_its_drivers_own_when_it_ends_with_it() {
    let agent = Some("/run/user/agent.sock");
    let token = Some("0123456789abcdef0123456789abcdef");
    let rows = [
        (agent, token, Some("1"), true),
        (agent, token, Some("0"), false),
        (agent, token, None, false),
        (None, token, Some("1"), false),
        (None, None, None, false),
        // No agent is served without a token it takes, so the driver has nothing to end.
        (agent, None, Some("1"), false),
        (agent, Some("short"), Some("1"), false),
    ];
    for (endpoint, token, exit, expected) in rows {
        let read = |key| {
            let value = if key == super::launch::ENDPOINT {
                endpoint
            } else if key == super::launch::TOKEN {
                token
            } else {
                exit
            };
            value.map(str::to_owned)
        };
        let is_own = Launch::ends_with_its_driver(read);
        assert_eq!(is_own, expected, "{endpoint:?}, {token:?}, {exit:?}");
    }
}

#[test]
fn an_abstract_socket_admits_its_user_root_and_on_android_the_shell() {
    use super::launch::peer_admitted;

    const OWN: u32 = 10_123;
    for (peer, android, admitted) in [
        (OWN, false, true),
        (OWN, true, true),
        (0, false, true),
        (0, true, true),
        (2000, true, true),
        (2000, false, false),
        (10_124, true, false),
        (1000, false, false),
    ] {
        assert_eq!(
            peer_admitted(peer, OWN, android),
            admitted,
            "peer {peer}, android {android}"
        );
    }
}
