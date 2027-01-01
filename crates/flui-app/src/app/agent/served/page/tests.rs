//! The page transport's conversation on the test's own thread, as on a page: the test is the
//! page's event loop, which polls a connection's task when its waker was woken and pumps the
//! window's owner, and the script's end records what reached its `onLine`. A conversation's
//! clock moves only when its test advances it, so no session deadline passes while the runner
//! stalls.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Waker};
use std::time::Duration;

use flui_foundation::testing::CountingWaker;
use flui_foundation::{ManualClock, MonotonicClock};
use flui_protocol::framing::{BlobId, Frame, MAX_PAYLOAD};
use flui_protocol::session::{AppDescription, Epoch};
use flui_protocol::version::{PROTOCOL_VERSION, ProtocolVersion};
use flui_runtime::agent::{AcceptRefusal, Limits, Service, ServiceConfig};
use flui_runtime::snapshot::{WindowSnapshotFormat, WindowSnapshotPixels};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::dev_agent::{AgentWindow, DevAgentHook};
use flui_widgets::Text;
use serde_json::{Value, json};
use web_time::Instant;

use super::{Conversation, Peer, converse};

const TOKEN: &str = "0123456789abcdef0123456789abcdef-page";

/// How long a scenario may wait for a line before it fails instead of hanging.
const CAP: Duration = Duration::from_secs(10);

/// Hands every window the host opens to the service, as the page's hook does.
struct Served(Service);

impl DevAgentHook for Served {
    fn attach(&mut self) -> bool {
        true
    }

    fn detach(&mut self) {
        self.0.stop();
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.0.window_opened(window);
    }
}

/// The script's end of a connection: what its `onLine` received, whether it still listens,
/// whether the application ended the connection, and the deadline it was asked to keep.
#[derive(Default)]
struct Script {
    lines: RefCell<Vec<Value>>,
    /// Every frame, in the order it came.
    frames: RefCell<Vec<Frame>>,
    deaf: Cell<bool>,
    ended: Cell<bool>,
    deadline: Cell<Option<Instant>>,
    no_timer: Cell<bool>,
}

impl Peer for Rc<Script> {
    fn send(&self, line: &str) -> bool {
        if self.deaf.get() {
            return false;
        }
        let message = Frame::of_page_message(line, MAX_PAYLOAD).expect("a line or a payload");
        self.frames.borrow_mut().push(message.clone());
        if let Frame::Line(line) = message {
            let line = serde_json::from_slice(&line).expect("each line is one JSON value");
            self.lines.borrow_mut().push(line);
        }
        true
    }

    fn close(&self) {
        self.ended.set(true);
    }

    fn wake_at(&self, deadline: Option<Instant>) -> bool {
        self.deadline.set(deadline);
        !self.no_timer.get()
    }
}

/// A connection: its conversation, the script's end, the task the page's executor runs, and
/// the conversation's clock.
struct Connection {
    conversation: Rc<Conversation>,
    script: Rc<Script>,
    task: Option<Pin<Box<dyn Future<Output = ()>>>>,
    wakes: Arc<CountingWaker>,
    clock: ManualClock,
}

impl Connection {
    /// A connection `service` accepts, whose task has run once, as a spawned task does.
    fn accept(service: &Service) -> Self {
        let mut connection = Self::unpolled(service, Script::default());
        connection.poll();
        connection
    }

    /// A connection `service` accepts, with `script` as the script's end, before its task runs.
    fn unpolled(service: &Service, script: Script) -> Self {
        let clock = ManualClock::new();
        let conversation = Conversation::accept(service, Rc::new(clock.clone()))
            .expect("the service takes a conversation");
        let script = Rc::new(script);
        let task = Box::pin(converse(Rc::clone(&conversation), Rc::clone(&script)));
        Self {
            conversation,
            script,
            task: Some(task),
            wakes: CountingWaker::new().shared(),
            clock,
        }
    }

    /// Poll the task as the executor does; whether it has finished.
    fn poll(&mut self) -> bool {
        let Some(task) = self.task.as_mut() else {
            return true;
        };
        let waker = Waker::from(Arc::clone(&self.wakes));
        if task
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_ready()
        {
            self.task = None;
        }
        self.task.is_none()
    }

    fn send(&mut self, line: &Value) {
        let line = serde_json::to_string(line).expect("a JSON value serializes");
        self.conversation.receive(&line);
    }

    /// Pump `host` and poll the task until the script holds a line `found` accepts.
    fn line_where(
        &mut self,
        host: &mut HeadlessHost,
        found: impl Fn(&Value) -> bool,
        what: &str,
    ) -> Value {
        let cap = Instant::now() + CAP;
        loop {
            self.poll();
            if let Some(line) = self.script.lines.borrow().iter().find(|line| found(line)) {
                return line.clone();
            }
            assert!(Instant::now() < cap, "{what} never reached the script");
            let _ = host.pump(Duration::from_millis(16));
        }
    }

    fn greet(&mut self, host: &mut HeadlessHost) -> Value {
        self.send(&json!({
            "hello": { "token": TOKEN, "protocol": PROTOCOL_VERSION.to_string(), "client": "page" }
        }));
        self.line_where(
            host,
            |line| line.get("hello").is_some(),
            "the hello's answer",
        )
    }
}

/// A service that counts its driver's goings, under `limits`.
fn service(limits: Limits) -> (Service, Arc<AtomicUsize>) {
    service_recording(limits, false)
}

/// [`service`], whose recordings hold the `native` layer when `records_native`.
fn service_recording(limits: Limits, records_native: bool) -> (Service, Arc<AtomicUsize>) {
    let gone = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&gone);
    let service = Service::new(ServiceConfig {
        records_native,
        config: None,
        serves_window_screenshot: false,
        read_heap: None,
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("an epoch"),
        app: AppDescription::new("page", "web"),
        limits,
        on_driver_gone: Some(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        })),
    });
    (service, gone)
}

/// The page's one window, served by `service`.
fn page(service: &Service) -> (HeadlessHost, HeadlessDevAgent) {
    let mut agent = HeadlessDevAgent::attach(Served(service.clone()));
    let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200)).with_dev_agent(&mut agent);
    host.attach(&Text::new("Hello")).expect("the page mounts");
    let _ = host.pump(Duration::from_millis(16));
    (host, agent)
}

/// A capture reaches the script as its answer and then the message its payload is, before the
/// answer to a later request. Fails if the page's transport drops a payload, writes it as a line
/// or hands it over out of its place.
#[test]
fn a_page_hands_its_script_the_payload_behind_an_answer() {
    let service = Service::new(ServiceConfig {
        records_native: false,
        config: None,
        serves_window_screenshot: true,
        read_heap: None,
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("an epoch"),
        app: AppDescription::new("page", "web"),
        limits: Limits::default(),
        on_driver_gone: None,
    });
    let mut agent = HeadlessDevAgent::attach(Served(service.clone()));
    let bgra = vec![3, 2, 1, 255, 6, 5, 4, 255];
    let window = HeadlessWindow::new(200, 200).with_snapshot(WindowSnapshotPixels::new(
        WindowSnapshotFormat::Bgra8Srgb,
        2,
        1,
        bgra,
        9,
    ));
    let mut host = HeadlessHost::new(window).with_dev_agent(&mut agent);
    host.attach(&Text::new("Hello")).expect("the page mounts");
    let _ = host.pump(Duration::from_millis(16));
    let mut connection = Connection::accept(&service);
    connection.greet(&mut host);
    connection.send(&json!({ "id": 1, "method": "window.list", "params": {} }));
    let listed = connection.line_where(&mut host, |line| line["id"] == 1, "the windows");
    let params = json!({ "window": listed["result"]["windows"][0] });
    connection.send(&json!({ "id": 2, "method": "window.screenshot", "params": params }));
    connection.send(&json!({ "id": 3, "method": "window.list", "params": {} }));
    connection.line_where(&mut host, |line| line["id"] == 3, "the windows again");
    let frames = connection.script.frames.borrow();
    let [.., Frame::Line(answer), payload, Frame::Line(_)] = frames.as_slice() else {
        panic!("an answer, its payload, the next answer: {frames:?}");
    };
    let answer = serde_json::from_slice::<Value>(answer).expect("JSON");
    assert_eq!(
        answer["result"]["blob"],
        json!({ "id": 1, "bytes": 8, "media": "image/x-rgba8" }),
        "{answer}"
    );
    assert_eq!(
        *payload,
        Frame::Payload {
            id: BlobId::new(1),
            bytes: vec![1, 2, 3, 255, 4, 5, 6, 255],
        }
    );
}

/// A conversation over the page transport greets, answers what the script sends in order as
/// the owner drains, and ends when the script closes it: the session is dropped, so the driver
/// goes.
#[test]
fn a_page_conversation_answers_its_script_and_ends_when_the_script_closes_it() {
    let (service, gone) = service(Limits::default());
    let (mut host, _agent) = page(&service);
    let mut connection = Connection::accept(&service);

    let welcome = connection.greet(&mut host);
    assert_eq!(welcome["hello"]["app"]["target"], "web", "{welcome}");
    let woken = connection.wakes.count();
    connection.send(&json!({ "id": 1, "method": "window.list", "params": {} }));
    connection.send(&json!({ "id": 2, "method": "window.list", "params": {} }));
    assert!(
        connection.wakes.count() > woken,
        "a line the script sends wakes the task"
    );
    let second = connection.line_where(&mut host, |line| line["id"] == 2, "the second answer");
    let ids: Vec<Value> = connection
        .script
        .lines
        .borrow()
        .iter()
        .map(|line| line["id"].clone())
        .collect();
    assert_eq!(
        ids,
        [Value::Null, json!(1), json!(2)],
        "answers come in order"
    );
    assert_eq!(
        second["result"]["windows"].as_array().map(Vec::len),
        Some(1),
        "the page's one window is served: {second}"
    );

    connection.conversation.peer_closed();
    assert!(connection.poll(), "the task ends with its connection");
    assert_eq!(gone.load(Ordering::SeqCst), 1, "the driver went");
    assert!(connection.conversation.session.borrow().is_none());
}

/// A script that stops listening ends its conversation at the next line it misses, as a
/// conversation whose deadline no timer can keep ends at once; neither leaves the session
/// behind.
#[test]
fn a_page_conversation_ends_when_its_script_stops_listening_or_no_timer_keeps_its_deadline() {
    let (service, gone) = service(Limits::default());
    let (mut host, _agent) = page(&service);

    let mut deaf = Connection::accept(&service);
    deaf.greet(&mut host);
    deaf.script.deaf.set(true);
    deaf.send(&json!({ "id": 1, "method": "window.list", "params": {} }));
    let cap = Instant::now() + CAP;
    while !deaf.poll() {
        assert!(Instant::now() < cap, "the conversation outlived its script");
        let _ = host.pump(Duration::from_millis(16));
    }
    assert!(
        deaf.script.ended.get(),
        "the application ends the connection"
    );
    assert_eq!(gone.load(Ordering::SeqCst), 1, "the driver went with it");

    let mut untimed = Connection::unpolled(
        &service,
        Script {
            no_timer: Cell::new(true),
            ..Script::default()
        },
    );
    assert!(untimed.poll(), "a deadline no timer keeps ends it at once");
    assert!(untimed.script.ended.get());
    assert!(
        untimed.script.lines.borrow().is_empty(),
        "closed without a word"
    );
    assert!(untimed.conversation.session.borrow().is_none());
}

/// The session's deadline is kept through the page's timer: a conversation that never says
/// hello is asked to wake at its handshake's end, stays open when woken before it, and closes
/// without a word once woken there.
#[test]
fn a_page_conversation_keeps_its_session_deadline_through_the_timer() {
    const HANDSHAKE: Duration = Duration::from_millis(20);
    const EARLY: Duration = Duration::from_millis(1);
    let (service, gone) = service(Limits {
        handshake_timeout: HANDSHAKE,
        ..Limits::default()
    });
    let mut connection = Connection::accept(&service);
    // The clock has not moved since it stamped the accept.
    let accepted = connection.clock.now();
    let deadline = connection
        .script
        .deadline
        .get()
        .expect("the handshake's deadline is kept");
    assert_eq!(
        deadline,
        accepted + HANDSHAKE,
        "the timer is asked for the handshake's end"
    );
    assert!(!connection.poll(), "it waits for the hello");

    connection.clock.advance(HANDSHAKE.saturating_sub(EARLY));
    connection.conversation.wake();
    assert!(
        !connection.poll(),
        "a wake before the deadline ends nothing"
    );
    assert_eq!(
        connection.script.deadline.get(),
        Some(deadline),
        "the timer is asked for the same end again"
    );

    connection.clock.advance(EARLY);
    // What the timer does when the deadline passes.
    let woken = connection.wakes.count();
    connection.conversation.wake();
    assert!(
        connection.wakes.count() > woken,
        "a wake reaches the task's waker"
    );
    assert!(connection.poll(), "the handshake timed out");
    assert!(connection.script.ended.get());
    assert!(
        connection.script.lines.borrow().is_empty(),
        "closed without a word"
    );
    assert_eq!(gone.load(Ordering::SeqCst), 0, "no driver was admitted");
}

/// A refused hello lingers from the time the script sent it, on the conversation's clock: the
/// timer is asked to wake after that time, and once woken there the conversation closes with the
/// refusal as its one line.
#[test]
fn a_refused_page_conversation_lingers_from_the_line_it_refused() {
    let (service, gone) = service(Limits::default());
    let mut connection = Connection::accept(&service);
    // The hello comes a second after the accept, inside the handshake.
    connection.clock.advance(Duration::from_secs(1));
    let sent = connection.clock.now();
    let newer = ProtocolVersion::new(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor + 1);
    connection.send(&json!({
        "hello": { "token": TOKEN, "protocol": newer.to_string(), "client": "page" }
    }));
    assert!(!connection.poll(), "the refusal lingers");
    {
        let lines = connection.script.lines.borrow();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["error"]["code"], "version", "{}", lines[0]);
    }
    let deadline = connection
        .script
        .deadline
        .get()
        .expect("the linger's end is kept");
    assert!(
        deadline > sent,
        "the linger counts from the time the hello came"
    );

    connection
        .clock
        .advance(deadline.saturating_duration_since(sent));
    connection.conversation.wake();
    assert!(connection.poll(), "the linger ended");
    assert!(connection.script.ended.get());
    assert_eq!(
        connection.script.lines.borrow().len(),
        1,
        "the refusal is its one line"
    );
    assert_eq!(gone.load(Ordering::SeqCst), 0, "no driver was admitted");
}

/// A connection the service refuses gets no conversation, and the refusal is handed back for
/// the transport to close the connection unread: when as many conversations live as the service
/// takes, and once it has stopped.
#[test]
fn a_page_connection_the_service_refuses_gets_its_refusal() {
    let (service, _gone) = service(Limits {
        max_connections: 1,
        ..Limits::default()
    });
    let _served = Connection::accept(&service);
    let accept = || Conversation::accept(&service, Rc::new(ManualClock::new()));
    assert!(
        matches!(accept(), Err(AcceptRefusal::Full)),
        "the service is full"
    );
    service.stop();
    assert!(
        matches!(accept(), Err(AcceptRefusal::Stopped)),
        "the service has stopped"
    );
}

/// A line that arrives while the session runs (sent by code the session ran, such as a trace's
/// subscriber) cannot be handed to it: the conversation closes as for a client that broke it,
/// rather than losing the line or panicking on the borrow.
#[test]
fn a_line_sent_while_the_session_runs_closes_the_conversation() {
    let (service, _gone) = service(Limits::default());
    let mut connection = Connection::accept(&service);
    {
        let _running = connection.conversation.session.borrow_mut();
        connection.conversation.receive(r#"{"hello":{}}"#);
    }
    assert!(connection.poll(), "the conversation closed");
    assert!(connection.script.ended.get());
    assert!(connection.script.lines.borrow().is_empty());
}

/// When the agent stops, the export's end closes every conversation: the driver's conversation
/// ends without its going running, since the app is ending.
#[test]
fn a_stopped_service_ends_its_page_conversations_without_the_driver_going() {
    let (service, gone) = service(Limits::default());
    let (mut host, _agent) = page(&service);
    let mut connection = Connection::accept(&service);
    connection.greet(&mut host);

    service.stop();
    connection.conversation.peer_closed();
    assert!(connection.poll(), "the conversation ended");
    assert_eq!(gone.load(Ordering::SeqCst), 0);
}

/// A page journals its backend as a native host does (ADR-0390): its hello lists the `native`
/// layer, and a recording of the input and native layers carries each stream's lines to the
/// script as `recording.native_line` events, the stream's header naming the `web` backend and its setup
/// first, then each row as it is journaled.
#[cfg(native_journal)]
#[test]
fn a_page_conversation_carries_the_native_layer_of_a_recording() {
    use flui_native::input::assembly::{ContactRegistry, NativeClock, NativeDevice};
    use flui_native::journal::codec::Backend;
    use flui_platform::EventTime;
    use flui_platform::input::pointer::PointerKind;

    let (service, _gone) = service_recording(Limits::default(), true);
    let (mut host, _agent) = page(&service);
    let lines = host.attach_native_journal();
    // The page's journal, installed as the web runner installs it, and a registry made under
    // it, as the page's window's is: a device it announces is setup a later recording begins
    // with.
    let capture = crate::app::runner::native_journal::capture_into(Backend::Web, &lines);
    let mut registry = ContactRegistry::new(NativeClock::epoch_only());
    let _ = registry.add_device(
        NativeDevice(1),
        PointerKind::Mouse,
        EventTime::from_nanos(1_000_000),
    );

    let mut connection = Connection::accept(&service);
    let welcome = connection.greet(&mut host);
    assert_eq!(
        welcome["hello"]["capabilities"]["record"],
        json!(["input", "native"]),
        "{welcome}"
    );
    connection.send(&json!({
        "id": 1, "method": "recording.start", "params": { "layers": ["input", "native"] }
    }));
    let started = connection.line_where(&mut host, |line| line["id"] == 1, "the start's answer");
    assert_eq!(started["result"]["recording"], 1, "{started}");
    let native_row = |kind: &'static str| {
        move |line: &Value| {
            line["event"] == "recording.native_line" && line["params"]["line"]["row"]["row"] == kind
        }
    };
    let header = connection.line_where(
        &mut host,
        |line| {
            line["event"] == "recording.native_line" && line["params"]["line"]["header"].is_object()
        },
        "the stream's header",
    );
    assert_eq!(
        header["params"]["line"]["header"]["backend"], "web",
        "{header}"
    );
    connection.line_where(&mut host, native_row("add_device"), "the stream's setup");
    let _ = registry.remove_device(NativeDevice(1), EventTime::from_nanos(2_000_000));
    let removed = connection.line_where(
        &mut host,
        native_row("remove_device"),
        "a row journaled while the recording runs",
    );
    assert_eq!(
        removed["params"]["stream"], header["params"]["stream"],
        "{removed}"
    );
    drop(capture);
}
