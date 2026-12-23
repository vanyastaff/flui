//! The run endpoint: `flui run --agent` serving the methods the protocol's table marks
//! `ServedBy::Supervisor` (`app.reload`, ADR-0401, and `app.process`) at an endpoint of its own,
//! beside the app's.
//!
//! The app cannot rebuild itself, and a reload may replace its process, which ends every
//! connection to it; so a client asks the run, at the endpoint the session file names as `run`.
//! The conversation is the app's (ADR-0238 §2): a [`Greeting`] with the session's token, the
//! hello answered with no app named, then requests. A call that changes the app is refused to an
//! observer, as the app refuses it ([`ClientRole::may_call`]).
//!
//! One thread serves every client, polling, and hands each reload to the run's loop as a
//! [`ReloadRequest`] ([`RunEndpoint::next_request`]). A request is answered with the report the
//! loop writes for it, or `shutting_down` when the loop dropped it unanswered: the run ended, or
//! the step that took it failed. A client that goes while its reload runs leaves the reload to
//! run; only the answer is lost.
//!
//! `app.process` is answered at once, to any client, from the [`AppProcesses`] the run's loop,
//! the thread that watches the app exit and the app's forwarders keep; an endpoint started without
//! them refuses it `not_supported`.

use std::collections::BTreeMap;
use std::io::{self, Read as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flui_protocol::endpoint::PolledStream;
use flui_protocol::envelope::{Greeting, Request, RequestId, ServerLine, Unread};
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::framing::{LineReader, MAX_LINE};
use flui_protocol::launch::same_token;
use flui_protocol::method::{AppProcess, AppReload, Method as _};
use flui_protocol::process::ProcessState;
use flui_protocol::reload::{ReloadParams, ReloadReport, ReloadTier};
use flui_protocol::session::{Capabilities, ClientRole, Empty, Epoch, HelloReply, RunTag};
use flui_protocol::version::PROTOCOL_VERSION;
use interprocess::local_socket::traits::Listener as _;
use interprocess::local_socket::{Listener, Stream};
use serde::Serialize;
use serde_json::Value;

use super::app_process::AppProcesses;
use super::listener::{bind, polled};
use super::unwritten::Unwritten;
use crate::error::{CliResult, ResultExt as _};

/// The longest pause between two turns of the endpoint.
const TICK: Duration = Duration::from_millis(10);

/// The most clients the endpoint holds at once; one past them is closed as it connects. Each
/// has at most one reload waiting, and the loop holds at most this many untaken: a reload whose
/// client went still runs and counts until the loop takes it, and one past them is refused
/// `busy`.
const MAX_CLIENTS: usize = 8;

/// Maximum `accept` attempts per turn so a reconnect storm cannot starve active turns.
const MAX_ACCEPTS_PER_TURN: usize = MAX_CLIENTS * 2;

/// How long a client may take to send its hello before it is closed.
const GREETING_WAIT: Duration = Duration::from_secs(10);

/// How long the endpoint, once dropped, keeps writing the answers it owes.
const FLUSH_WAIT: Duration = Duration::from_secs(1);

/// The most bytes kept for a client that does not read its answers.
const MAX_UNWRITTEN: usize = 1 << 20;

/// A reload a client asked for, which the run's loop applies and answers.
#[derive(Debug)]
pub(crate) struct ReloadRequest {
    at_least: Option<ReloadTier>,
    answer: Sender<ReloadReport>,
}

impl ReloadRequest {
    /// The cheapest tier the reload may apply; `None` when the run places it itself.
    pub(crate) const fn at_least(&self) -> Option<ReloadTier> {
        self.at_least
    }

    /// Answers the client with `report`. A request dropped without one is answered
    /// `shutting_down`.
    pub(crate) fn answer(self, report: &ReloadReport) {
        // A client that went while the reload ran left nobody to tell.
        let _ = self.answer.send(report.clone());
    }
}

/// The run endpoint's thread and the reloads its clients asked for. Dropping it answers every
/// request it still owes `shutting_down` and stops the thread.
pub(crate) struct RunEndpoint {
    requests: Option<Receiver<ReloadRequest>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    address: String,
    /// The private directory that keeps the endpoint; removed with it.
    _dir: tempfile::TempDir,
}

impl RunEndpoint {
    /// Serves a fresh private endpoint ([`super::private_endpoint`]), admitting the clients that
    /// present `token`, and answering `app.process` from `processes`, or refusing it without them.
    ///
    /// # Errors
    ///
    /// The endpoint could not be made or bound, or the thread not started.
    pub(crate) fn start(token: String, processes: Option<AppProcesses>) -> CliResult<Self> {
        Self::serve(token, processes, GREETING_WAIT)
    }

    /// [`Self::start`], closing a client that sends no hello within `greeting_wait`.
    fn serve(
        token: String,
        processes: Option<AppProcesses>,
        greeting_wait: Duration,
    ) -> CliResult<Self> {
        let (dir, address) = super::private_endpoint("run")?;
        let listener = bind(&address).context("could not bind the run endpoint")?;
        let epoch = Epoch::try_new(getrandom::u32).context("could not name this run")?;
        let (handed, requests) = mpsc::sync_channel(MAX_CLIENTS);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("flui-run-endpoint".into())
            .spawn(move || {
                let mut turns = Turns {
                    admission: Admission {
                        token,
                        epoch,
                        greeting_wait,
                        handed,
                        processes,
                    },
                    clients: BTreeMap::new(),
                    next_id: 0,
                };
                turns.run(&listener, &stopped);
            })
            .context("could not start the run endpoint's thread")?;
        Ok(Self {
            requests: Some(requests),
            stop,
            thread: Some(thread),
            address,
            _dir: dir,
        })
    }

    /// Where the endpoint is served.
    pub(crate) fn address(&self) -> &str {
        &self.address
    }

    /// The next reload a client asked for, without waiting.
    pub(crate) fn next_request(&self) -> Option<ReloadRequest> {
        self.requests.as_ref()?.try_recv().ok()
    }
}

impl Drop for RunEndpoint {
    fn drop(&mut self) {
        // The requests not taken go first, so the thread's last turns answer them.
        drop(self.requests.take());
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The endpoint's state, owned by its thread.
struct Turns {
    admission: Admission,
    clients: BTreeMap<u64, Client>,
    next_id: u64,
}

/// What a client is admitted by, and where its reloads go.
struct Admission {
    token: String,
    /// This `flui run`'s own run, not the app's: the endpoint outlives the processes it starts.
    epoch: Epoch,
    greeting_wait: Duration,
    handed: SyncSender<ReloadRequest>,
    /// The app's processes `app.process` reads; none when the run keeps none.
    processes: Option<AppProcesses>,
}

impl Admission {
    /// The methods `role` may call here, by wire name, as the table lists them.
    fn methods(&self, role: ClientRole) -> Vec<&'static str> {
        let mut methods = Vec::new();
        if self.processes.is_some() {
            methods.push(AppProcess::NAME);
        }
        if role.may_call(AppReload::EFFECT) {
            methods.push(AppReload::NAME);
        }
        methods
    }
}

struct Client {
    stream: PolledStream<Stream>,
    reader: LineReader,
    unwritten: Unwritten,
    phase: Phase,
    /// The reload the client waits for, and the id that answers it.
    waiting: Option<(RequestId, Receiver<ReloadReport>)>,
    service: Service,
}

/// Whether the endpoint still serves a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    /// Read, answered and written.
    Open,
    /// Read no more, and closed once what it was sent is written.
    Ending,
    /// Closed at its turn with nothing more written: it fell further behind than
    /// [`MAX_UNWRITTEN`], what it was owed is dropped, and a line written after that gap would
    /// read as one that follows what it read last, or as the rest of a line cut short.
    GivenUp,
}

enum Phase {
    Greeting { since: Instant },
    Open { role: ClientRole },
}

impl Turns {
    fn run(&mut self, listener: &Listener, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            self.accept(listener);
            self.turn_all();
            thread::sleep(TICK);
        }
        // What is owed is answered: every request the loop did not take was dropped with the
        // endpoint's receiver, so each waiting client now reads `shutting_down`, and so does a
        // request a client sent behind its hello before the run ended that no turn has read yet,
        // its connection still waiting to be accepted included.
        self.accept(listener);
        let until = Instant::now() + FLUSH_WAIT;
        while !self.clients.is_empty() && Instant::now() < until {
            self.turn_all();
            self.clients
                .retain(|_, client| client.waiting.is_some() || !client.unwritten.is_empty());
            thread::sleep(TICK);
        }
    }

    fn accept(&mut self, listener: &Listener) {
        for _ in 0..MAX_ACCEPTS_PER_TURN {
            let stream = match listener.accept() {
                Ok(stream) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    crate::ui::debug(format!("the run endpoint accepted no client: {error}"));
                    return;
                }
            };
            if self.clients.len() >= MAX_CLIENTS {
                // Dropped: the client reads the end of its connection.
                continue;
            }
            let stream = match polled(stream) {
                Ok(stream) => stream,
                Err(error) => {
                    // Dropped, as one past the most clients is.
                    crate::ui::debug(format!("the run endpoint could not poll a client: {error}"));
                    continue;
                }
            };
            let Some(next) = self.next_id.checked_add(1) else {
                // Refused: an id is never used twice.
                continue;
            };
            let id = self.next_id;
            self.next_id = next;
            self.clients.insert(
                id,
                Client {
                    stream,
                    reader: LineReader::new(MAX_LINE),
                    unwritten: Unwritten::default(),
                    phase: Phase::Greeting {
                        since: Instant::now(),
                    },
                    waiting: None,
                    service: Service::Open,
                },
            );
        }
    }

    fn turn_all(&mut self) {
        let admission = &self.admission;
        self.clients.retain(|_, client| client.turn(admission));
    }
}

impl Client {
    /// Reads, answers and writes; `false` once the client is to be dropped.
    fn turn(&mut self, admission: &Admission) -> bool {
        if self.service == Service::Open {
            if !self.read(admission) {
                return false;
            }
            if let Phase::Greeting { since } = self.phase
                && since.elapsed() >= admission.greeting_wait
            {
                return false;
            }
        }
        if let Some((request, answer)) = &self.waiting {
            let outcome = match answer.try_recv() {
                Ok(report) => Some(Ok(report)),
                Err(TryRecvError::Disconnected) => Some(Err(ErrorObject::new(
                    ErrorCode::ShuttingDown,
                    "the run ended before the reload did",
                ))),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(outcome) = outcome {
                let request = request.clone();
                self.waiting = None;
                self.send(&ServerLine::answer(request, outcome));
            }
        }
        if self.service == Service::GivenUp {
            return false;
        }
        match self.write() {
            Ok(true) => self.service == Service::Open,
            Ok(false) => true,
            Err(_) => false,
        }
    }

    /// Takes the lines the client sent; `false` once it went or broke the protocol.
    fn read(&mut self, admission: &Admission) -> bool {
        let mut chunk = [0_u8; 4 << 10];
        loop {
            match (&self.stream).read(&mut chunk) {
                // A reload already handed on still runs; only its answer has nobody to read it.
                Ok(0) => return false,
                Ok(read) => self.reader.push(&chunk[..read]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return true,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
            loop {
                match self.reader.next_line() {
                    Ok(Some(line)) => {
                        match self.phase {
                            Phase::Greeting { .. } => self.greet(&line, admission),
                            Phase::Open { role } => self.request(&line, role, admission),
                        }
                        if self.service != Service::Open {
                            return true;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => return false,
                }
            }
        }
    }

    fn greet(&mut self, line: &[u8], admission: &Admission) {
        let Ok(Greeting { hello, .. }) = serde_json::from_slice::<Greeting>(line) else {
            self.service = Service::Ending;
            return;
        };
        if !same_token(hello.token.as_bytes(), admission.token.as_bytes()) {
            self.service = Service::Ending;
            return;
        }
        if !PROTOCOL_VERSION.serves(hello.protocol) {
            self.send(&ServerLine::<Empty>::refusal(ErrorObject::version(
                PROTOCOL_VERSION,
                hello.protocol,
            )));
            self.service = Service::Ending;
            return;
        }
        let mut capabilities = Capabilities::default();
        capabilities.methods = admission
            .methods(hello.role)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<String>>();
        self.send(&ServerLine::<Empty>::hello(
            HelloReply::new(PROTOCOL_VERSION, admission.epoch, RunTag::FIRST)
                .capabilities(capabilities),
        ));
        self.phase = Phase::Open { role: hello.role };
    }

    fn request(&mut self, line: &[u8], role: ClientRole, admission: &Admission) {
        let Ok(request) = serde_json::from_slice::<Request<Value>>(line) else {
            let unread = serde_json::from_slice::<Unread>(line).unwrap_or_default();
            self.send(&ServerLine::<Empty>::malformed(unread.id));
            return;
        };
        if let Err(stale) = request.check_run(admission.epoch) {
            self.send(&ServerLine::<Empty>::answer(request.id, Err(*stale)));
            return;
        }
        if request.method == AppProcess::NAME {
            let answer = process_state(request, admission.processes.as_ref());
            self.send(&answer);
            return;
        }
        if let Some(refusal) = self.hand_on(&request, role, admission) {
            self.send(&ServerLine::<ReloadReport>::answer(
                request.id,
                Err(refusal),
            ));
        }
    }

    /// Hands `request` to the loop; the refusal when it may not go.
    fn hand_on(
        &mut self,
        request: &Request<Value>,
        role: ClientRole,
        admission: &Admission,
    ) -> Option<ErrorObject> {
        if request.method != AppReload::NAME {
            let serves = admission
                .methods(role)
                .iter()
                .map(|method| format!("`{method}`"))
                .collect::<Vec<String>>()
                .join(" and ");
            let serves = if serves.is_empty() {
                "nothing this connection may call".to_owned()
            } else {
                format!("{serves} alone")
            };
            return Some(ErrorObject::new(
                ErrorCode::NotSupported,
                format!(
                    "the run endpoint serves {serves}; any other method, `{}` included, goes to the app's endpoint",
                    request.method
                ),
            ));
        }
        if !role.may_call(AppReload::EFFECT) {
            return Some(ErrorObject::new(
                ErrorCode::NotDriver,
                "a reload replaces the app; connect as a driver",
            ));
        }
        if self.waiting.is_some() {
            return Some(
                ErrorObject::new(
                    ErrorCode::Busy,
                    "this connection waits for a reload already; one runs at a time",
                )
                .retry(Retry::Soon),
            );
        }
        let params = if request.params.is_null() {
            ReloadParams::default()
        } else {
            match serde_json::from_value::<ReloadParams>(request.params.clone()) {
                Ok(params) => params,
                Err(error) => {
                    return Some(ErrorObject::new(
                        ErrorCode::InvalidArgument,
                        format!("{}: {error}", AppReload::NAME),
                    ));
                }
            }
        };
        let (answer, answered) = mpsc::channel::<ReloadReport>();
        let handing = ReloadRequest {
            at_least: params.at_least,
            answer,
        };
        match admission.handed.try_send(handing) {
            Ok(()) => {
                self.waiting = Some((request.id.clone(), answered));
                None
            }
            Err(TrySendError::Full(_)) => Some(
                ErrorObject::new(
                    ErrorCode::Busy,
                    "the run has as many reloads waiting as it takes",
                )
                .retry(Retry::Soon),
            ),
            Err(TrySendError::Disconnected(_)) => Some(ErrorObject::new(
                ErrorCode::ShuttingDown,
                "the run is ending",
            )),
        }
    }

    /// Queues `line` for the client; one that does not read is given up on.
    fn send<R: Serialize>(&mut self, line: &ServerLine<R>) {
        let Ok(mut bytes) = serde_json::to_vec(line) else {
            self.service = Service::Ending;
            return;
        };
        bytes.push(b'\n');
        if self.unwritten.len() + bytes.len() > MAX_UNWRITTEN {
            self.unwritten.clear();
            self.service = Service::GivenUp;
            return;
        }
        self.unwritten.extend_from_slice(&bytes);
    }

    /// Writes what the client takes in its turn; `true` once all of it is written.
    fn write(&mut self) -> io::Result<bool> {
        self.unwritten.write_for(&self.stream, TICK)
    }
}

/// `app.process`'s answer to `request`: the current process's state, or why there is none.
fn process_state(
    request: Request<Value>,
    processes: Option<&AppProcesses>,
) -> ServerLine<ProcessState> {
    let refused = |code: ErrorCode, message: String| {
        ServerLine::answer(request.id.clone(), Err(ErrorObject::new(code, message)))
    };
    if !request.params.is_null()
        && let Err(error) = serde_json::from_value::<Empty>(request.params.clone())
    {
        return refused(
            ErrorCode::InvalidArgument,
            format!("{}: {error}", AppProcess::NAME),
        );
    }
    let Some(processes) = processes else {
        return refused(
            ErrorCode::NotSupported,
            "this run starts no process of its own to watch: the app runs on a device, in a \
             simulator or in a page"
                .to_owned(),
        );
    };
    match processes.current() {
        Some(state) => ServerLine::answer(request.id, Ok(state)),
        None => ServerLine::answer(
            request.id,
            Err(ErrorObject::new(
                ErrorCode::NotFound,
                "the run has not started the app yet: its first build runs or failed",
            )
            .retry(Retry::WhenAppears)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::time::Duration;

    use flui_driver::{Error, local_name};
    use flui_protocol::endpoint::PolledStream;
    use flui_protocol::overlay::Diagnostics;
    use flui_protocol::reload::{ReloadReport, ReloadTier, Reloaded};
    use flui_protocol::session::ClientRole;
    use interprocess::local_socket::Stream;
    use interprocess::local_socket::traits::Stream as _;
    use serde_json::{Value, json};

    use super::RunEndpoint;
    use crate::agent::app_process::{AppProcesses, exited_with};

    use crate::agent::listener::polled;
    use crate::agent::{Credentials, Endpoint};
    use crate::testing::ready_within;

    const TOKEN: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
    const WAIT: Duration = Duration::from_secs(10);

    fn serving() -> (RunEndpoint, Credentials) {
        let endpoint = RunEndpoint::start(TOKEN.to_owned(), None).expect("the endpoint starts");
        let credentials = Credentials {
            endpoint: Endpoint::Local(endpoint.address().to_owned()),
            token: TOKEN.to_owned(),
            pid: 0,
            run: None,
        };
        (endpoint, credentials)
    }

    /// The request the loop takes next, waiting for it.
    fn taken(endpoint: &RunEndpoint) -> super::ReloadRequest {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            if let Some(request) = endpoint.next_request() {
                return request;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no request reached the loop"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A client that sends whatever line it is given: a driver keeps back a call the endpoint's
    /// hello does not name.
    struct Client(Stream);

    impl Client {
        fn greeting(endpoint: &RunEndpoint, role: &str) -> Self {
            let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
            let client = Self(stream);
            let protocol = flui_protocol::version::PROTOCOL_VERSION;
            let hello = client.ask(&json!({
                "hello": { "token": TOKEN, "protocol": protocol, "role": role }
            }));
            assert!(hello["hello"].is_object(), "{hello}");
            client
        }

        /// The error `method` is answered with.
        fn refused(&self, method: &str, params: &Value) -> Value {
            let mut answer = self.ask(&json!({ "id": 1, "method": method, "params": params }));
            answer["error"].take()
        }

        /// The line that answers `line`.
        fn ask(&self, line: &Value) -> Value {
            writeln!(&self.0, "{line}").expect("the line is sent");
            let mut answer = String::new();
            BufReader::new(&self.0)
                .read_line(&mut answer)
                .expect("an answer");
            serde_json::from_str(&answer).expect("a line of JSON")
        }
    }

    /// A reload reaches the loop with the tier it asked for, and its client reads the report
    /// the loop answers with.
    #[test]
    fn a_reload_reaches_the_loop_and_its_client_reads_the_report() {
        let (endpoint, credentials) = serving();
        let client = std::thread::spawn(move || {
            let mut run = credentials
                .connect(ClientRole::Driver, WAIT)
                .expect("the hello is answered");
            run.call_value("app.reload", json!({ "at_least": "restart" }))
        });
        let request = taken(&endpoint);
        assert_eq!(request.at_least(), Some(ReloadTier::Restart));
        let report = ReloadReport::new(Reloaded::applied(ReloadTier::ProcessRestart), 12);
        request.answer(&report);
        let answered = client.join().expect("the client").expect("answered");
        assert_eq!(answered, serde_json::to_value(&report).unwrap());
    }

    /// Every way a reload ends without its report answers `shutting_down`: the loop dropped the
    /// request it took, or the endpoint went with the request waiting.
    #[test]
    fn a_reload_the_run_drops_is_answered_shutting_down() {
        let (endpoint, asked) = serving();
        let client = std::thread::spawn(move || {
            let mut run = asked.connect(ClientRole::Driver, WAIT).expect("hello");
            run.call_value("app.reload", json!({}))
        });
        drop(taken(&endpoint));
        let outcome = client.join().expect("the client");
        assert!(
            matches!(outcome, Err(Error::ShuttingDown { .. })),
            "{outcome:?}"
        );

        // The run ends with a request the loop never took: the endpoint's last turns read it
        // and answer it `shutting_down`. The client has sent it before the run ends.
        let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
        let mut writer = &stream;
        let protocol = flui_protocol::version::PROTOCOL_VERSION;
        writeln!(
            writer,
            r#"{{"hello":{{"token":"{TOKEN}","protocol":"{protocol}"}}}}"#
        )
        .unwrap();
        writeln!(writer, r#"{{"id":1,"method":"app.reload"}}"#).unwrap();
        drop(endpoint);
        let mut lines = BufReader::new(&stream).lines();
        let hello: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert!(hello["hello"].is_object(), "{hello}");
        let answered: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(answered["id"], 1, "{answered}");
        assert_eq!(answered["error"]["code"], "shutting_down", "{answered}");
    }

    /// What the endpoint refuses, and how: an observer's reload (`not_driver`), a method it does
    /// not serve (`not_supported`), parameters that do not read (`invalid_argument`), a hello
    /// with another token (closed unanswered). None reaches the loop.
    #[test]
    fn the_endpoint_refuses_what_it_may_not_run_before_the_loop_sees_it() {
        let (endpoint, credentials) = serving();
        let observer = Client::greeting(&endpoint, "observer");
        let error = observer.refused("app.reload", &json!({}));
        assert_eq!(error["code"], "not_driver", "{error}");

        let driver = Client::greeting(&endpoint, "driver");
        for (client, says) in [
            (&driver, "serves `app.reload` alone"),
            (&observer, "serves nothing this connection may call"),
        ] {
            let error = client.refused("window.list", &json!({}));
            assert_eq!(error["code"], "not_supported", "{error}");
            let message = error["message"].as_str().unwrap_or_default();
            assert!(message.contains(says), "{error}");
        }
        let error = driver.refused("app.reload", &json!({ "at_least": "hot" }));
        assert_eq!(error["code"], "invalid_argument", "{error}");

        let mut stranger = credentials;
        stranger.token = "a5".repeat(32);
        assert!(
            stranger
                .connect(ClientRole::Driver, Duration::ZERO)
                .is_err()
        );
        assert!(
            endpoint.next_request().is_none(),
            "nothing reached the loop"
        );
    }

    /// Whether the endpoint ends `stream` (it reads the end of the stream) within `within`. A
    /// named pipe takes no read timeout, so the stream is polled.
    fn closed_within(stream: &PolledStream<Stream>, within: Duration) -> bool {
        use std::io::Read as _;

        let mut byte = [0_u8; 1];
        matches!(
            ready_within(within, || (&*stream).read(&mut byte)),
            Some(Ok(0))
        )
    }

    /// What bounds a client: a hello in a schema the run does not serve is refused `version`;
    /// a client that sends no hello in time is closed; and one past the most clients the
    /// endpoint holds is closed as it connects.
    #[test]
    fn the_endpoint_bounds_its_clients() {
        // The refusal is read under the run's own greeting wait: under the short one below a
        // test thread descheduled between its connect and its hello is closed as silent.
        let endpoint = RunEndpoint::start(TOKEN.to_owned(), None).expect("the endpoint starts");
        let newer = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
        let mut writer = &newer;
        writeln!(
            writer,
            r#"{{"hello":{{"token":"{TOKEN}","protocol":"999.0"}}}}"#
        )
        .unwrap();
        let refused: Value =
            serde_json::from_str(&BufReader::new(&newer).lines().next().unwrap().unwrap()).unwrap();
        assert_eq!(refused["error"]["code"], "version", "{refused}");

        let endpoint = RunEndpoint::serve(TOKEN.to_owned(), None, Duration::from_millis(200))
            .expect("the endpoint starts");
        let silent =
            polled(Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect"))
                .expect("non-blocking");
        assert!(
            closed_within(&silent, Duration::from_secs(5)),
            "a client that sends no hello is closed"
        );

        let endpoint = RunEndpoint::start(TOKEN.to_owned(), None).expect("the endpoint starts");
        let connect = || {
            polled(Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect"))
                .expect("non-blocking")
        };
        let held = (0..super::MAX_CLIENTS)
            .map(|_| connect())
            .collect::<Vec<PolledStream<Stream>>>();
        let past = connect();
        assert!(
            closed_within(&past, Duration::from_secs(5)),
            "one past the most clients is closed"
        );
        assert!(
            !closed_within(&held[0], Duration::from_millis(100)),
            "the clients it holds stay open"
        );
    }

    /// A connection waits for one reload at a time: a second request while the first runs is
    /// refused `busy`, and the first is still answered.
    #[test]
    fn a_second_reload_on_one_connection_is_busy_until_the_first_is_answered() {
        let (endpoint, _) = serving();
        let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
        let mut writer = &stream;
        let mut lines = BufReader::new(&stream).lines();
        let protocol = flui_protocol::version::PROTOCOL_VERSION;
        writeln!(
            writer,
            r#"{{"hello":{{"token":"{TOKEN}","protocol":"{protocol}"}}}}"#
        )
        .unwrap();
        let hello: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        writeln!(writer, r#"{{"id":1,"method":"app.reload"}}"#).unwrap();
        let first = taken(&endpoint);
        writeln!(writer, r#"{{"id":2,"method":"app.reload"}}"#).unwrap();
        let busy: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(busy["id"], 2);
        assert_eq!(busy["error"]["code"], "busy", "{busy}");
        assert_eq!(busy["error"]["retry"], "soon", "{busy}");
        assert!(
            endpoint.next_request().is_none(),
            "the second never reached the loop"
        );

        first.answer(&ReloadReport::new(Reloaded::Failed(Diagnostics::new()), 3));
        let answered: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(answered["id"], 1);
        assert!(
            answered["result"]["outcome"]["failed"].is_object(),
            "{answered}"
        );
    }

    /// A raw connection whose hello `role` was answered with a hello, and that answer; a hello
    /// refused is sent again until `WAIT` has passed.
    fn greeted(endpoint: &RunEndpoint, role: &str) -> (Stream, Value) {
        let protocol = flui_protocol::version::PROTOCOL_VERSION;
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
            let mut writer = &stream;
            writeln!(
                writer,
                r#"{{"hello":{{"token":"{TOKEN}","protocol":"{protocol}","role":"{role}"}}}}"#
            )
            .unwrap();
            let mut answer = String::new();
            BufReader::new(&stream).read_line(&mut answer).unwrap();
            let answer: Value = serde_json::from_str(&answer).unwrap();
            if answer["hello"].is_object() {
                return (stream, answer);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "never greeted: {answer}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The next line the endpoint sent on `stream`.
    fn read_line(stream: &Stream) -> Value {
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("a line: {line:?}"))
    }

    /// A driver's hello lists the reload; an observer's lists no method. Every client that
    /// presents the token is admitted: who drives is the app's seat (ADR-0288 §8), and the run
    /// holds no second one.
    #[test]
    fn the_hello_lists_the_reload_to_a_driver_alone() {
        let (endpoint, _) = serving();
        let (_driver, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        let (_second, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        let (_observer, hello) = greeted(&endpoint, "observer");
        assert!(
            hello["hello"]["capabilities"]["methods"]
                .as_array()
                .is_none_or(Vec::is_empty),
            "an observer may call nothing here: {hello}"
        );
    }

    /// `app.process` is answered at once to any client: `not_found` until the run starts a
    /// process, then the current one's state, its exit and its lines; an endpoint that keeps no
    /// processes refuses it.
    #[test]
    fn the_process_state_is_answered_to_any_client() {
        let processes = AppProcesses::default();
        let endpoint = RunEndpoint::start(TOKEN.to_owned(), Some(processes.clone()))
            .expect("the endpoint starts");
        let (stream, hello) = greeted(&endpoint, "observer");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.process"])
        );
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":1,"method":"app.process"}}"#).unwrap();
        let unstarted = read_line(&stream);
        assert_eq!(unstarted["error"]["code"], "not_found", "{unstarted}");
        assert_eq!(unstarted["error"]["retry"], "when_appears", "{unstarted}");
        assert!(
            unstarted["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("has not started the app")),
            "the refusal says why: {unstarted}"
        );
        writeln!(writer, r#"{{"id":9,"method":"app.process","params":5}}"#).unwrap();
        let malformed = read_line(&stream);
        assert_eq!(
            malformed["error"]["code"], "invalid_argument",
            "{malformed}"
        );

        let record = processes.started();
        record.line(
            "thread 'main' panicked at src/main.rs:4:5:",
            std::time::Instant::now(),
        );
        record.line("count overflowed", std::time::Instant::now());
        writeln!(writer, r#"{{"id":2,"method":"app.process","params":{{}}}}"#).unwrap();
        let running = read_line(&stream);
        assert_eq!(running["result"]["running"], true, "{running}");

        record.exited(exited_with(101), std::time::Instant::now());
        record.output_closed();
        writeln!(writer, r#"{{"id":3,"method":"app.process"}}"#).unwrap();
        let ended = read_line(&stream);
        assert_eq!(
            ended["result"],
            json!({
                "running": false,
                "code": 101,
                "stderr": ["thread 'main' panicked at src/main.rs:4:5:", "count overflowed"],
            }),
            "{ended}"
        );

        let (stream, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.process", "app.reload"])
        );
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":5,"method":"window.list"}}"#).unwrap();
        let elsewhere = read_line(&stream);
        assert!(
            elsewhere["error"]["message"].as_str().is_some_and(
                |message| message.contains("serves `app.process` and `app.reload` alone")
            ),
            "{elsewhere}"
        );

        let (endpoint, _) = serving();
        let (stream, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":4,"method":"app.process"}}"#).unwrap();
        let refused = read_line(&stream);
        assert_eq!(refused["error"]["code"], "not_supported", "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("starts no process of its own")),
            "the refusal says why: {refused}"
        );
    }

    /// Each `flui run` is a run of its own: a request that names another, as one a client kept
    /// from before does, is refused before its method is looked at and reloads nothing.
    #[test]
    fn a_request_meant_for_another_flui_run_reaches_nothing() {
        let (before, _) = serving();
        let (_, earlier) = greeted(&before, "driver");
        let (endpoint, _) = serving();
        let (stream, hello) = greeted(&endpoint, "driver");
        let run = |hello: &Value| {
            assert_eq!(hello["hello"]["run_tag"], "1", "{hello}");
            hello["hello"]["epoch"]
                .as_str()
                .expect("the hello names the run")
                .to_owned()
        };
        let (gone, live) = (run(&earlier), run(&hello));
        assert_ne!(gone, live, "two runs share no epoch");

        let mut writer = &stream;
        for method in ["app.reload", "no.such.method"] {
            writeln!(
                writer,
                r#"{{"id":1,"epoch":"{gone}","method":"{method}","params":{{"unknown":1}}}}"#
            )
            .expect("a line");
            let refused = read_line(&stream);
            assert_eq!(refused["id"], 1, "{refused}");
            assert_eq!(refused["error"]["code"], "stale", "{refused}");
            assert_eq!(refused["error"]["retry"], "never", "{refused}");
            assert_eq!(refused["error"]["handle"], gone.as_str(), "{refused}");
        }
        assert!(
            endpoint.next_request().is_none(),
            "nothing reached the loop"
        );
        writeln!(
            writer,
            r#"{{"id":2,"epoch":"{live}","method":"app.reload"}}"#
        )
        .expect("a line");
        drop(taken(&endpoint));
    }

    /// A line that is not a request is answered by the id it carries, so its client is not left
    /// waiting, and refused with no id when it carries none.
    #[test]
    fn a_broken_request_is_answered_by_its_id() {
        let (endpoint, _) = serving();
        let (stream, _) = greeted(&endpoint, "driver");
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":7,"method":42}}"#).unwrap();
        let answered = read_line(&stream);
        assert_eq!(answered["id"], 7, "{answered}");
        assert_eq!(answered["error"]["code"], "invalid_argument", "{answered}");
        writeln!(writer, r#"{{"method":"app.reload"}}"#).unwrap();
        let refused = read_line(&stream);
        assert!(refused["id"].is_null(), "{refused}");
        assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
        assert!(
            endpoint.next_request().is_none(),
            "nothing reached the loop"
        );
    }

    /// A client that falls further behind than the endpoint keeps for it is dropped with nothing
    /// more written, the answer to its reload included. Fails if that answer is written after
    /// the lines that were dropped: the client would read it as following what it read last, or
    /// as the rest of a line cut short.
    #[test]
    fn a_client_too_far_behind_is_closed_with_nothing_more_written() {
        use std::io::Read as _;
        use std::sync::mpsc;

        use flui_protocol::envelope::{RequestId, ServerLine};
        use flui_protocol::error::{ErrorCode, ErrorObject};
        use flui_protocol::framing::{LineReader, MAX_LINE};
        use interprocess::local_socket::traits::Listener as _;

        use super::{Admission, Client, Phase, Service, bind};
        use crate::agent::unwritten::Unwritten;
        use crate::testing::until_ready;

        let (_dir, address) = crate::agent::private_endpoint("behind").expect("an endpoint");
        let listener = bind(&address).expect("bind");
        let peer = Stream::connect(local_name(&address).expect("a name")).expect("connect");
        let served = until_ready(WAIT, "accepted client", || listener.accept()).expect("accept");
        let (answer, answered) = mpsc::channel::<ReloadReport>();
        let mut client = Client {
            stream: polled(served).expect("non-blocking"),
            reader: LineReader::new(MAX_LINE),
            unwritten: Unwritten::default(),
            phase: Phase::Open {
                role: ClientRole::Driver,
            },
            waiting: Some((RequestId::from(1), answered)),
            service: Service::Open,
        };
        // Refusals the client never reads, until one is past what the endpoint keeps.
        let refusal = ServerLine::<ReloadReport>::answer(
            RequestId::from(2),
            Err(ErrorObject::new(ErrorCode::Busy, "one reload at a time")),
        );
        while client.service == Service::Open {
            client.send(&refusal);
        }
        assert_eq!(client.service, Service::GivenUp);
        answer
            .send(ReloadReport::new(
                Reloaded::applied(ReloadTier::ProcessRestart),
                1,
            ))
            .expect("the client waits for the answer");
        let (handed, _requests) = mpsc::sync_channel(1);
        let admission = Admission {
            token: TOKEN.to_owned(),
            epoch: "0000001".parse().expect("an epoch"),
            greeting_wait: WAIT,
            handed,
            processes: None,
        };
        assert!(!client.turn(&admission), "the client is dropped");
        drop(client);
        let peer = polled(peer).expect("non-blocking");
        let mut rest = Vec::new();
        let mut chunk = [0_u8; 4 << 10];
        loop {
            match until_ready(WAIT, "the end", || (&peer).read(&mut chunk)) {
                Ok(0) => break,
                Ok(read) => rest.extend_from_slice(&chunk[..read]),
                Err(error) => panic!("the peer could not read: {error}"),
            }
        }
        assert!(
            rest.is_empty(),
            "written after the gap: {}",
            String::from_utf8_lossy(&rest)
        );
    }

    /// A reload whose client went still waits for the loop and counts: once the loop holds as
    /// many as it takes, the next is refused `busy` without reaching it.
    #[test]
    fn the_loop_holds_a_bounded_number_of_reloads() {
        let (endpoint, _) = serving();
        for id in 0..super::MAX_CLIENTS {
            let (stream, _) = greeted(&endpoint, "driver");
            let mut writer = &stream;
            writeln!(writer, r#"{{"id":{id},"method":"app.reload"}}"#).unwrap();
        }
        let (stream, _) = greeted(&endpoint, "driver");
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":"past","method":"app.reload"}}"#).unwrap();
        let busy = read_line(&stream);
        assert_eq!(busy["id"], "past", "{busy}");
        assert_eq!(busy["error"]["code"], "busy", "{busy}");
        assert_eq!(busy["error"]["retry"], "soon", "{busy}");
        for _ in 0..super::MAX_CLIENTS {
            drop(taken(&endpoint));
        }
        assert!(
            endpoint.next_request().is_none(),
            "the refused one never reached the loop"
        );
    }
}
