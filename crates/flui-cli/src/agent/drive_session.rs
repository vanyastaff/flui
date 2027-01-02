//! A drive session (ADR-0421 §7): one process that keeps a driver's connection to the app, so what
//! a `flui drive` command leaves in a window (a clock's rate, a span, a key held down) is there for
//! the next command.
//!
//! The session serves an endpoint of its own ([`super::serving`]) and names it in a file beside the
//! app's session file: `flui-agent.drive.json` for `flui-agent.json`. A command that finds a session
//! over its app makes its call through that endpoint, and the session makes it over its
//! connection, one call at a time, in the order they came.
//!
//! A session holds the lock on `flui-agent.drive.lock` from before it connects until its file is
//! gone, and the operating system lets it go with the process. So whoever finds the lock held knows
//! that a session lives, or starts, or ends ([`find`]), and a file beside a free lock is one that a
//! killed session left: nobody reads it, and the next session removes it.

use std::collections::VecDeque;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use flui_driver::trace::{TraceOptions, TraceSummary};
use flui_driver::{Driver, Error, call_repeats};
use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method::{self, Hold, Method as _, MethodRow, SessionClose};
use flui_protocol::report::Report;
use flui_protocol::session::{ClientRole, CloseReply, Epoch, HelloReply};
use serde_json::Value;

use super::serving::{
    Answer, Answering, Answers, Call, CallDisposition, FLUSH_WAIT, GREETING_WAIT, PendingReply,
    ServedEndpoint, busy, handed_on, refused,
};
use super::{Credentials, Endpoint, launch_token, write_private};
use crate::error::{CliError, CliResult, ResultExt as _};

/// How long a session waits for the lock: one that is ending holds it while it answers its clients,
/// and so, for a moment, does a command that looks whether a session lives.
const LOCK_WAIT: Duration = Duration::from_secs(2);
const _: () = assert!(LOCK_WAIT.as_millis() > FLUSH_WAIT.as_millis());

/// How long a session that was interrupted waits for its last call, which is withdrawn then, to end its
/// trace after it.
const TRACE_WAIT: Duration = Duration::from_secs(2);
const _: () = assert!(TRACE_WAIT.as_millis() > FLUSH_WAIT.as_millis());

/// How long a command waits for a session that starts to name itself, or for one that ends to be
/// gone.
const NAMED_WAIT: Duration = Duration::from_secs(2);

/// How long a command waits for a session to accept it. One that lives accepts at its next turn.
const ACCEPT_WAIT: Duration = Duration::from_secs(2);

/// How long a command waits for the answer to its call past what the call itself holds: for the
/// calls before it. The session bounds each by the app's own answer, and one that goes ends the
/// wait.
const TURN_WAIT: Duration = Duration::from_hours(24);

/// How often what waits looks again: a session with no call to make, whether its app went or it is to
/// stop; a command, whether the session that starts named itself.
const LOOK: Duration = Duration::from_millis(50);

/// Where a session over the app `session`, or discovery, names keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    file: PathBuf,
    /// Left behind: a lock file that is removed would be locked by one and made anew by another.
    lock: PathBuf,
}

impl Place {
    /// `None` when no file names the app: the environment does, or nothing.
    fn of(session: Option<&Path>) -> Option<Self> {
        let beside = Credentials::file(session)?;
        let name = if beside
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            beside.file_stem()
        } else {
            beside.file_name()
        }?;
        let named = |extension: &str| {
            let mut name = name.to_owned();
            name.push(extension);
            beside.with_file_name(name)
        };
        Some(Self {
            file: named(".drive.json"),
            lock: named(".drive.lock"),
        })
    }

    /// The lock, held until the file this answers is dropped; `None` while another holds it.
    fn try_lock(&self) -> io::Result<Option<File>> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.lock)?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(lock)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Whether a session holds the lock. Commands share it among themselves, so none is taken for a
    /// session by another.
    fn is_held(&self) -> io::Result<bool> {
        let lock = match File::open(&self.lock) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            lock => lock?,
        };
        match lock.try_lock_shared() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// What the session that holds the lock wrote; `None` before it did, and once it is ending.
    fn read(&self) -> io::Result<Option<SessionRecord>> {
        match fs::read(&self.file) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// What a session's file says.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct SessionRecord {
    /// Where its app is reached. A newer `flui run` in the project writes its own app into the
    /// session file beside this one, and the session goes on with the app it began with.
    app: Endpoint,
    /// Where it is reached itself.
    session: Credentials,
}

/// A session that lives, as a command reaches it.
#[derive(Debug)]
pub(crate) struct Live {
    credentials: Credentials,
    drives_the_app: bool,
}

/// The session that keeps its file beside the session file `session`, or discovery, names, when one
/// lives.
///
/// # Errors
///
/// `busy` when one is starting or ending and is still at it after [`NAMED_WAIT`], and `platform`
/// when its files could not be read.
pub(crate) fn find(session: Option<&Path>) -> Result<Option<Live>, ErrorObject> {
    let Some(place) = Place::of(session) else {
        return Ok(None);
    };
    let failed = |error: &dyn std::fmt::Display| {
        refused(
            ErrorCode::Platform,
            format!(
                "could not look whether a drive session lives, by {}: {error}",
                place.lock.display()
            ),
        )
    };
    let until = Instant::now() + NAMED_WAIT;
    while place.is_held().map_err(|error| failed(&error))? {
        if let Some(named) = place.read().map_err(|error| failed(&error))? {
            let app = Credentials::find(session);
            return Ok(Some(Live {
                credentials: named.session,
                drives_the_app: app.is_ok_and(|app| app.endpoint == named.app),
            }));
        }
        if Instant::now() >= until {
            return Err(busy("the drive session is starting or ending"));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: another process writes the file and tells nobody"
        )]
        thread::sleep(LOOK);
    }
    Ok(None)
}

impl Live {
    /// Whether it drives the app the session file names now, and not one a run before it started.
    pub(crate) const fn drives_the_app(&self) -> bool {
        self.drives_the_app
    }

    /// A driver whose calls the session makes, in `role`.
    ///
    /// # Errors
    ///
    /// `busy` when the session does not accept it: it is ending, or full. What it refuses, such as
    /// a protocol it does not speak, is answered as it refused it.
    pub(crate) fn connect(&self, role: ClientRole) -> Result<Driver, ErrorObject> {
        let mut driver =
            self.credentials
                .connect(role, ACCEPT_WAIT)
                .map_err(|error| match error {
                    Error::Io(_) | Error::Protocol { .. } => {
                        busy(&format!("the drive session is ending, or full: {error}"))
                    }
                    refused => refused.to_wire(),
                })?;
        driver.set_reply_budget(TURN_WAIT);
        Ok(driver)
    }
}

/// Why no command calls `row`, in a session or outside one: what it leaves is a stream of events to
/// the connection that asked, and nobody would read them.
pub(crate) fn unread(row: &MethodRow) -> Option<&'static str> {
    match row.leaves.hold()? {
        Hold::Recording => Some(
            "a recording's rows go to the connection that asked for them, and nobody would read \
             them here: `flui record` writes them to a file",
        ),
        Hold::Subscription => Some(
            "an event goes to the connection that asked for it, and nobody would read it here: \
             `flui drive wait until` waits for a change, and `flui drive window log`, `window \
             announcements` and `input journal` say what happened",
        ),
        _ => None,
    }
}

/// Why a session ended.
#[derive(Debug)]
pub(crate) enum EndReason {
    /// A command closed it.
    Closed,
    /// The person interrupted it.
    Interrupted,
    /// The app went, as this says, and with it what the session held.
    AppWent(String),
    /// Its own endpoint failed, so no command reached it any more.
    Failed,
}

/// The trace a session was to keep of what its commands did (ADR-0241).
#[derive(Debug)]
pub(crate) enum SessionTrace {
    /// It runs to the session's end; its `gaps` count what the app sent and it has not.
    Whole(TraceSummary),
    /// It stops before the session did, for this reason: it still reads, up to there.
    CutShort(String),
}

/// A session, from its start to its end.
pub(crate) struct Session {
    app: Option<String>,
    ends: Receiver<End>,
    calls: thread::JoinHandle<()>,
    is_traced: bool,
    // Before the claim: until the lock goes, nobody else begins a session.
    served_endpoint: ServedEndpoint,
    claim: Claim,
}

/// The session's file and the lock that makes it the session's. Dropping it removes the file and
/// lets the lock go.
struct Claim {
    place: Place,
    _lock: File,
}

impl Claim {
    fn remove_file(&self) {
        match fs::remove_file(&self.place.file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                crate::ui::debug(format!(
                    "could not remove the drive session's file: {error}"
                ));
            }
            _ => {}
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.remove_file();
    }
}

impl Session {
    /// Serves the app `session`, or discovery, names over the driver `connect` makes, until
    /// [`Self::run`] ends, and keeps `trace` of its calls.
    ///
    /// # Errors
    ///
    /// No file names the app; another session keeps its file there; `connect` failed; the trace could
    /// not be started, as where its directory holds one already; or the
    /// session's own endpoint or file could not be made.
    pub(crate) fn start(
        session: Option<&Path>,
        trace: Option<TraceOptions>,
        connect: impl FnOnce(&Credentials) -> CliResult<Driver>,
    ) -> CliResult<Self> {
        let app = super::find(session)?;
        let Some(place) = Place::of(session) else {
            return Err(CliError::Unsupported {
                what: "a drive session of an app the environment names".into(),
                reason:
                    "it keeps its file beside the app's session file: name one with `--session`"
                        .into(),
            });
        };
        let claim = Claim {
            _lock: locked(&place)?,
            place,
        };
        // What a session that was killed left.
        claim.remove_file();
        let mut driver = connect(&app)?;
        let name = driver.app().map(|app| app.name.clone());
        let mut hello = driver.hello().clone();
        let mut capabilities = driver.capabilities();
        capabilities.methods.push(SessionClose::NAME.to_owned());
        hello.capabilities = Some(capabilities);
        let queue = Arc::new(Queue::default());
        let token = launch_token()?;
        let served_endpoint = ServedEndpoint::start(
            "drive",
            token.clone(),
            GREETING_WAIT,
            Turnstile {
                hello,
                queue: Arc::clone(&queue),
            },
        )?;
        let named = SessionRecord {
            app: app.endpoint,
            session: Credentials {
                endpoint: Endpoint::Local(served_endpoint.address().to_owned()),
                token,
                pid: std::process::id(),
                run: None,
            },
        };
        // The trace begins after the endpoint and the file, so a session that could not make one of them
        // leaves no trace. A command that finds the session before its trace began waits for its turn.
        write_private(&claim.place.file, &named)
            .context("could not write the drive session's file")?;
        let is_traced = trace.is_some();
        if let Some(trace) = trace {
            driver.start_trace(trace).map_err(|error| match error {
                Error::InvalidArgument { message, .. } => CliError::Usage(message),
                error => CliError::Refused(format!("could not start the trace: {error}")),
            })?;
        }
        let (ended, ends) = mpsc::channel();
        let calls = thread::Builder::new()
            .name("flui-drive-calls".into())
            .spawn({
                let calls = Calls { driver, is_traced };
                move || {
                    let _ = ended.send(calls.make(&queue));
                }
            })
            .context("could not start the drive session's thread")?;
        Ok(Self {
            app: name,
            ends,
            calls,
            is_traced,
            served_endpoint,
            claim,
        })
    }

    /// The app it drives, by its name.
    pub(crate) fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// Serves until a command closes the session, the app goes, or `stop` is set, and answers which,
    /// with what came of the trace when it keeps one. A call that waits for its turn then is not made,
    /// and its command is told so.
    pub(crate) fn run(self, stop: &AtomicBool) -> (EndReason, Option<SessionTrace>) {
        let Self {
            ends,
            calls,
            served_endpoint,
            claim,
            is_traced,
            ..
        } = self;
        let end_reason = loop {
            match ends.recv_timeout(LOOK) {
                Ok(end) => break end.settle(&claim),
                Err(RecvTimeoutError::Timeout) if served_endpoint.has_failed() => {
                    break (EndReason::Failed, None);
                }
                Err(RecvTimeoutError::Timeout) if stop.load(Ordering::SeqCst) => {
                    break (EndReason::Interrupted, None);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => Self::resume_panic(calls),
            }
        };
        claim.remove_file();
        let (end_reason, mut session_trace) = end_reason;
        if is_traced && session_trace.is_none() {
            // The thread that makes the calls writes the trace, and ends it once nobody asks for more.
            served_endpoint.begin_to_end();
            session_trace = Some(match ends.recv_timeout(TRACE_WAIT) {
                Ok(end) => end
                    .settle(&claim)
                    .1
                    .expect("BUG: a traced session's calls end its trace"),
                Err(RecvTimeoutError::Timeout) => {
                    SessionTrace::CutShort("the app had not answered its last call".into())
                }
                Err(RecvTimeoutError::Disconnected) => Self::resume_panic(calls),
            });
        }
        // Before the endpoint: a `session.close` that comes to its turn only now is let go, not left
        // for its client to wait on.
        drop(ends);
        drop(served_endpoint);
        (end_reason, session_trace)
    }

    /// Goes on with the panic of `calls`, which ended without a word of why.
    fn resume_panic(calls: thread::JoinHandle<()>) -> ! {
        match calls.join() {
            Ok(()) => unreachable!("BUG: the calls ended and did not say why"),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
}

/// The lock of a session at `place`, waited for as long as [`LOCK_WAIT`].
fn locked(place: &Place) -> CliResult<File> {
    let until = Instant::now() + LOCK_WAIT;
    loop {
        let lock = place
            .try_lock()
            .with_context(|| format!("could not lock {}", place.lock.display()))?;
        if let Some(lock) = lock {
            return Ok(lock);
        }
        if Instant::now() >= until {
            return Err(CliError::Refused(format!(
                "a drive session runs already, and keeps {}: `flui drive session stop` ends it",
                place.file.display()
            )));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: a file lock is waited for without a limit or not at all"
        )]
        thread::sleep(LOOK);
    }
}

/// A call a client made, waiting for its turn.
#[derive(Debug)]
struct PendingCall {
    row: &'static MethodRow,
    params: Value,
    answer: Answering,
}

/// The calls that wait for their turn, in the order they came. The endpoint adds to them, and the
/// thread that holds the driver takes them.
#[derive(Debug, Default)]
struct Queue {
    pending_calls: CrossThreadMutex<VecDeque<PendingCall>>,
    came: CrossThreadCondvar,
}

impl Queue {
    /// Adds a call, and lets go of those whose clients went: a client waits for one call at a time, so
    /// no more wait than the endpoint has clients.
    fn add(&self, call: PendingCall) {
        let mut pending_calls = self.pending_calls.lock();
        pending_calls.retain(|pending_call| pending_call.answer.is_awaited());
        pending_calls.push_back(call);
        drop(pending_calls);
        self.came.notify_all();
    }

    /// The call whose turn it is, waited for as long as [`LOOK`].
    fn next(&self) -> Option<PendingCall> {
        let mut pending_calls = self.pending_calls.lock();
        let _ = self.came.wait_while_until(
            &mut pending_calls,
            |pending_calls| pending_calls.is_empty(),
            Instant::now() + LOOK,
        );
        pending_calls.pop_front()
    }
}

/// What ended the calls, and what came of the trace of them.
#[derive(Debug)]
struct End {
    why: Why,
    session_trace: Option<SessionTrace>,
}

#[derive(Debug)]
enum Why {
    Closed {
        asked: Answering,
        close_reply: CloseReply,
    },
    AppWent(String),
    /// The endpoint that asked for them is gone.
    NobodyAsks,
}

impl End {
    /// What it is for the session of `claim`; the command that closed it is answered.
    fn settle(self, claim: &Claim) -> (EndReason, Option<SessionTrace>) {
        let end_reason = match self.why {
            Why::Closed { asked, close_reply } => {
                // A command that reads the answer to its `session.close` finds no session after it.
                claim.remove_file();
                asked.with(Answer::of(&close_reply));
                EndReason::Closed
            }
            Why::AppWent(why) => EndReason::AppWent(why),
            Why::NobodyAsks => EndReason::Failed,
        };
        (end_reason, self.session_trace)
    }
}

/// The driver of a session, which keeps a trace of its calls when `is_traced`.
struct Calls {
    driver: Driver,
    is_traced: bool,
}

impl Calls {
    /// Makes each call of `queue`, one after another, until one closes the session, the app goes, or
    /// the endpoint that asks for them does; then ends the trace. A call nobody waits for at its turn
    /// is not made, and one that is made is withdrawn from the app once nobody does.
    fn make(mut self, queue: &Arc<Queue>) -> End {
        // The endpoint holds the queue's other end.
        while Arc::strong_count(queue) > 1 {
            if let Some(PendingCall {
                row,
                params,
                answer,
            }) = queue.next()
                && answer.begin()
            {
                if row.name == SessionClose::NAME {
                    // The app still answers what ends the trace's own recording.
                    let session_trace = self.end_trace();
                    return End {
                        why: Why::Closed {
                            asked: answer,
                            close_reply: self.driver.close(),
                        },
                        session_trace,
                    };
                }
                let interrupt = answer.interrupt().clone();
                let made = self.driver.interruptible(&interrupt, |driver| {
                    driver.call_with_payload(row.name, params)
                });
                answer.with(match made {
                    Ok((result, payload)) => Answer {
                        result: Ok(result),
                        payload,
                    },
                    Err(error) => error.to_wire().into(),
                });
            }
            if let Some(why) = self.driver.ended() {
                return self.ended(Why::AppWent(why.to_string()));
            }
        }
        self.ended(Why::NobodyAsks)
    }

    fn ended(mut self, why: Why) -> End {
        End {
            why,
            session_trace: self.end_trace(),
        }
    }

    fn end_trace(&mut self) -> Option<SessionTrace> {
        self.is_traced.then(|| {
            // Kept whatever the calls came to: the verdict is of whoever made them.
            match self.driver.finish_trace(&mut Report::new()) {
                Ok(summary) => SessionTrace::Whole(summary),
                Err(error) => SessionTrace::CutShort(error.to_string()),
            }
        })
    }
}

/// What the session's endpoint answers itself, and where the calls wait for their turn.
struct Turnstile {
    /// The app's hello, with what the session's driver adds.
    hello: HelloReply,
    queue: Arc<Queue>,
}

impl Answers for Turnstile {
    /// The longest answer, and the pixels behind it.
    const MOST_UNWRITTEN: usize = (64 + 17) << 20;

    fn epoch(&self) -> Epoch {
        self.hello.epoch
    }

    fn hello(&self, role: ClientRole) -> HelloReply {
        let mut hello = self.hello.clone();
        if let Some(capabilities) = &mut hello.capabilities {
            capabilities
                .methods
                .retain(|name| method::find(name).is_some_and(|row| role.may_call(row.effect)));
        }
        hello
    }

    fn take(&mut self, call: Call, role: ClientRole, is_waiting: bool) -> CallDisposition {
        self.ask(call, role, is_waiting)
            .map_or_else(CallDisposition::from, CallDisposition::HandedOn)
    }
}

const _: () = assert!(
    Turnstile::MOST_UNWRITTEN as u64 > flui_protocol::framing::MAX_PAYLOAD + (16 << 20),
    "a screenshot reaches its client whole"
);

impl Turnstile {
    fn ask(
        &self,
        Call { method, params }: Call,
        role: ClientRole,
        is_waiting: bool,
    ) -> Result<PendingReply, ErrorObject> {
        if is_waiting {
            return Err(busy("this connection waits for an answer already"));
        }
        let row = method::find(&method).ok_or_else(|| {
            refused(
                ErrorCode::InvalidArgument,
                format!("no method is named `{method}`"),
            )
        })?;
        if !role.may_call(row.effect) {
            return Err(refused(
                ErrorCode::NotDriver,
                format!("`{method}` changes the app; connect as a driver"),
            ));
        }
        if let Some(why) = unread(row) {
            return Err(refused(ErrorCode::NotSupported, why));
        }
        let (answer, pending_reply) = handed_on(
            "the drive session ended before it answered this call",
            call_repeats(row.name, &params),
        );
        self.queue.add(PendingCall {
            row,
            params,
            answer,
        });
        Ok(pending_reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::testing::eventually;

    /// A command that is stopped while another's long wait goes on leaves nothing behind, however
    /// many do: a queue that kept them would grow for as long as the wait lasts.
    #[test]
    fn a_call_whose_client_went_leaves_the_queue() {
        let queue = Queue::default();
        let row = method::find(SessionClose::NAME).expect("a method of the table");
        let ask = || {
            let (answer, pending_reply) = handed_on("ended", false);
            queue.add(PendingCall {
                row,
                params: Value::Null,
                answer,
            });
            pending_reply
        };
        let stays = ask();
        for _ in 0..100 {
            drop(ask());
        }
        let last = ask();
        assert_eq!(queue.pending_calls.lock().len(), 2);
        drop((stays, last));
    }

    /// Answers no hello.
    struct Panics;

    impl Answers for Panics {
        const MOST_UNWRITTEN: usize = 1 << 20;

        fn epoch(&self) -> Epoch {
            unreachable!("no request comes")
        }

        fn hello(&self, _role: ClientRole) -> HelloReply {
            panic!("the endpoint fails")
        }

        fn take(&mut self, _call: Call, _role: ClientRole, _is_waiting: bool) -> CallDisposition {
            unreachable!("no request comes")
        }
    }

    /// A session whose endpoint failed reaches nobody any more: it ends, and says that, rather than
    /// holding the app for commands that cannot come.
    #[test]
    fn a_session_whose_endpoint_failed_ends_as_failed() {
        let dir = tempfile::tempdir().expect("a directory");
        let place = Place::of(Some(&dir.path().join("app.json"))).expect("a place");
        let served_endpoint =
            ServedEndpoint::start("failing", "token".into(), GREETING_WAIT, Panics)
                .expect("the endpoint is served");
        let credentials = Credentials {
            endpoint: Endpoint::Local(served_endpoint.address().to_owned()),
            token: "token".into(),
            pid: 1,
            run: None,
        };
        let (ended, ends) = mpsc::channel();
        let (_idle, waits) = mpsc::channel::<()>();
        let session = Session {
            app: None,
            ends,
            calls: thread::spawn(move || {
                let _ = waits.recv();
                drop(ended);
            }),
            is_traced: false,
            served_endpoint,
            claim: Claim {
                _lock: locked(&place).expect("the lock"),
                place,
            },
        };
        let client = credentials.connect(ClientRole::Observer, Duration::ZERO);
        assert!(client.is_err(), "nobody greets it");
        let (end_reason, session_trace) = session.run(&AtomicBool::new(false));
        assert!(
            matches!(end_reason, EndReason::Failed) && session_trace.is_none(),
            "{end_reason:?}"
        );
    }

    /// A panic of the thread that makes the calls is this program's own, and goes on as one: a trace
    /// that is waited for after an interrupt does not lay it on the app.
    #[test]
    fn a_panic_of_the_calls_is_not_said_of_the_app() {
        let dir = tempfile::tempdir().expect("a directory");
        let place = Place::of(Some(&dir.path().join("app.json"))).expect("a place");
        let file = place.file.clone();
        fs::write(&file, "the session's").expect("its file");
        let (ended, ends) = mpsc::channel();
        let session = Session {
            app: None,
            ends,
            calls: thread::spawn(move || {
                let _ended = ended;
                // The session ended and waits for its trace once its file is gone.
                eventually("the session's file goes", Duration::from_secs(60), || {
                    (!file.exists()).then_some(())
                });
                // With no hook run: it prints a backtrace, which under load takes longer than the
                // trace is waited for.
                std::panic::resume_unwind(Box::new("a bug of the calls"))
            }),
            is_traced: true,
            served_endpoint: ServedEndpoint::start("calls", "token".into(), GREETING_WAIT, Panics)
                .expect("the endpoint is served"),
            claim: Claim {
                _lock: locked(&place).expect("the lock"),
                place,
            },
        };
        let run = || session.run(&AtomicBool::new(true));
        let panic = flui_foundation::panic::catch(run).expect_err("the panic goes on");
        assert_eq!(panic.text(), Some("a bug of the calls"));
    }

    /// Each session file has a drive session of its own, whatever `--session` is given.
    #[test]
    fn session_files_beside_one_another_have_a_session_each() {
        let named = |file: &str| {
            let place = Place::of(Some(&Path::new("dir").join(file))).expect("a place");
            (place.file, place.lock)
        };
        let beside = |file: &str| Path::new("dir").join(file);
        assert_eq!(
            named("flui-agent.json"),
            (
                beside("flui-agent.drive.json"),
                beside("flui-agent.drive.lock")
            )
        );
        assert_eq!(named("app.1").0, beside("app.1.drive.json"));
        assert_eq!(named("app.2").0, beside("app.2.drive.json"));
    }
}
