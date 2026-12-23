//! An endpoint this command answers itself: `flui run`'s run endpoint ([`super::supervisor`]) and
//! `flui drive`'s session ([`super::drive_session`]).
//!
//! The conversation is the app's (ADR-0238 §2): a [`Greeting`] with the endpoint's token, a hello,
//! then requests, each checked to name this run. One thread serves every client, polling. What the
//! endpoint answers is its [`Answers`]: at once, or later, by whoever it handed the call to. A
//! client that goes leaves a call already taken to run; only the answer is lost.

use std::collections::BTreeMap;
use std::io::{self, Read as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use flui_protocol::act::{Effect, EffectKind};
use flui_protocol::endpoint::PolledStream;
use flui_protocol::envelope::{Greeting, Request, RequestId, ServerLine, Unread};
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::framing::{Frame, LineReader, MAX_LINE};
use flui_protocol::launch::same_token;
use flui_protocol::session::{ClientRole, Empty, Epoch, HelloReply};
use flui_protocol::version::PROTOCOL_VERSION;
use flui_protocol::window::BlobRef;
use interprocess::local_socket::traits::Listener as _;
use interprocess::local_socket::{Listener, Stream};
use serde::{Deserialize as _, Serialize};
use serde_json::Value;

use super::listener::{bind, polled};
use super::unwritten::Unwritten;
use crate::error::{CliResult, ResultExt as _};

/// The pause between two turns of an endpoint nobody talks to.
const TICK: Duration = Duration::from_millis(10);

/// The pause while a conversation goes on: a client writes its next line as soon as it read the
/// last one's answer.
const BRISK: Duration = Duration::from_micros(500);

/// How long after a client moved its conversation is taken to go on.
const CONVERSING: Duration = Duration::from_millis(20);

/// The most clients an endpoint holds at once; one past them is closed as it connects.
pub(super) const MAX_CLIENTS: usize = 8;

/// Maximum `accept` attempts per turn so a reconnect storm cannot starve active turns.
const MAX_ACCEPTS_PER_TURN: usize = MAX_CLIENTS * 2;

/// How long a client may take to send its hello before it is closed.
pub(super) const GREETING_WAIT: Duration = Duration::from_secs(10);

/// How long an endpoint, once dropped, keeps writing the answers it owes.
pub(super) const FLUSH_WAIT: Duration = Duration::from_secs(1);

/// What an endpoint answers its clients with, on the endpoint's thread.
pub(super) trait Answers: Send + 'static {
    /// The most bytes kept for a client that does not read its answers.
    const MOST_UNWRITTEN: usize;

    /// The run its clients reach: a request that names another is refused.
    fn epoch(&self) -> Epoch;

    /// The answer to the hello of a client in `role`.
    fn hello(&self, role: ClientRole) -> HelloReply;

    /// Takes `request`, which a client in `role` made. `is_waiting` says that an earlier call of
    /// the same client is still to be answered.
    fn take(&mut self, request: Call, role: ClientRole, is_waiting: bool) -> Taken;
}

/// A request's method and what it was called with.
#[derive(Debug)]
pub(super) struct Call {
    pub(super) method: String,
    pub(super) params: Value,
}

/// What became of a call.
#[derive(Debug)]
pub(super) enum Taken {
    /// It is answered.
    Answered(Answer),
    /// It was handed on, and is answered here.
    HandedOn(Awaited),
}

impl From<Answer> for Taken {
    fn from(answer: Answer) -> Self {
        Self::Answered(answer)
    }
}

impl From<Box<ErrorObject>> for Taken {
    fn from(refusal: Box<ErrorObject>) -> Self {
        Self::Answered(Answer::from(refusal))
    }
}

/// The answer to a call.
#[derive(Debug)]
pub(super) struct Answer {
    pub(super) result: Result<Value, Box<ErrorObject>>,
    /// The bytes `result` announces as its `blob`.
    pub(super) payload: Option<Vec<u8>>,
}

impl From<Box<ErrorObject>> for Answer {
    fn from(refusal: Box<ErrorObject>) -> Self {
        Self {
            result: Err(refusal),
            payload: None,
        }
    }
}

impl From<ErrorObject> for Answer {
    fn from(refusal: ErrorObject) -> Self {
        Box::new(refusal).into()
    }
}

impl Answer {
    /// `result` as the answer, a value that does not serialize being the endpoint's own failure.
    pub(super) fn of(result: &impl Serialize) -> Self {
        match serde_json::to_value(result) {
            Ok(value) => Self {
                result: Ok(value),
                payload: None,
            },
            Err(error) => ErrorObject::new(ErrorCode::Platform, error.to_string()).into(),
        }
    }
}

/// The refusal of a call, by its `code`.
pub(super) fn refused(code: ErrorCode, why: impl Into<String>) -> Box<ErrorObject> {
    Box::new(ErrorObject::new(code, why))
}

/// The refusal of a call that may be asked again soon.
pub(super) fn busy(why: &str) -> Box<ErrorObject> {
    Box::new(ErrorObject::new(ErrorCode::Busy, why).retry(Retry::Soon))
}

/// Whose a call that was handed on is: settled once, so the call is either made or answered as one
/// that was not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// Whoever it was handed to makes it.
    Begun,
    /// Nobody waits for it: its client went, or the endpoint ended before its turn.
    LetGo,
}

/// A call that is answered later. Dropped, its client is one that went.
#[derive(Debug)]
pub(super) struct Awaited {
    answer: Receiver<Answer>,
    /// What the client is told when the call is let go unanswered.
    unanswered: &'static str,
    turn: Arc<OnceLock<Turn>>,
}

impl Awaited {
    /// The answer, once there is one. A call that is let go unanswered has one, and so has a call
    /// whose turn has not come when the endpoint `is_ending`.
    fn answer(&self, is_ending: bool) -> Option<Answer> {
        match self.answer.try_recv() {
            Ok(answer) => return Some(answer),
            Err(TryRecvError::Empty) if !(is_ending && self.let_go()) => return None,
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
        }
        let mut error = ErrorObject::new(ErrorCode::ShuttingDown, self.unanswered);
        if self.turn.get() == Some(&Turn::Begun) {
            error = error.effect(Effect::new(EffectKind::MayHaveRun));
        }
        Some(error.into())
    }

    /// Whether the call is one that will not be made, now or before.
    fn let_go(&self) -> bool {
        *self.turn.get_or_init(|| Turn::LetGo) == Turn::LetGo
    }
}

impl Drop for Awaited {
    fn drop(&mut self) {
        self.let_go();
    }
}

/// Answers one call that was handed on. Let go without one, the call is answered
/// `shutting_down`.
#[derive(Debug)]
pub(super) struct Answering {
    answer: Sender<Answer>,
    turn: Arc<OnceLock<Turn>>,
    /// The endpoint's, which waits for the answer among its clients.
    endpoint: Thread,
}

/// A call to hand on, answered `shutting_down` with `unanswered` when it is let go. Called on the
/// endpoint's thread.
pub(super) fn handed_on(unanswered: &'static str) -> (Answering, Awaited) {
    let (answer, answered) = mpsc::channel();
    let turn = Arc::new(OnceLock::new());
    (
        Answering {
            answer,
            turn: Arc::clone(&turn),
            endpoint: thread::current(),
        },
        Awaited {
            answer: answered,
            unanswered,
            turn,
        },
    )
}

impl Answering {
    /// Whether the call is still to be made: false once its client went.
    pub(super) fn is_awaited(&self) -> bool {
        self.turn.get() != Some(&Turn::LetGo)
    }

    /// Takes the call to be made. `false` when nobody waits for it any more: its client went, or
    /// was told that it was not made.
    #[must_use]
    pub(super) fn begin(&self) -> bool {
        *self.turn.get_or_init(|| Turn::Begun) == Turn::Begun
    }

    /// Answers the call. A client that went meanwhile left nobody to tell.
    pub(super) fn with(self, answer: Answer) {
        let _ = self.answer.send(answer);
        self.endpoint.unpark();
    }
}

/// A served endpoint and its thread. Dropping it answers every call it still owes and stops the
/// thread.
pub(super) struct Served {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    address: String,
    /// The private directory that keeps the endpoint; removed with it.
    _dir: tempfile::TempDir,
}

impl Served {
    /// Serves a fresh private endpoint named for `name` ([`super::private_endpoint`]), admitting
    /// the clients that present `token` within `greeting_wait` of connecting.
    ///
    /// # Errors
    ///
    /// The endpoint could not be made or bound, or the thread not started.
    pub(super) fn start(
        name: &str,
        token: String,
        greeting_wait: Duration,
        answers: impl Answers,
    ) -> CliResult<Self> {
        let (dir, address) = super::private_endpoint(name)?;
        let listener =
            bind(&address).with_context(|| format!("could not bind the {name} endpoint"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name(format!("flui-{name}-endpoint"))
            .spawn(move || {
                Turns {
                    admission: Admission {
                        token,
                        greeting_wait,
                        is_ending: false,
                        answers,
                    },
                    clients: BTreeMap::new(),
                    next_id: 0,
                    moved: Instant::now(),
                }
                .run(&listener, &stopped);
            })
            .with_context(|| format!("could not start the {name} endpoint's thread"))?;
        Ok(Self {
            stop,
            thread: Some(thread),
            address,
            _dir: dir,
        })
    }

    /// Where the endpoint is served.
    pub(super) fn address(&self) -> &str {
        &self.address
    }

    /// Takes no more calls and lets go of those whose turn has not come, without waiting for the
    /// answers that are still owed; dropping it does wait.
    pub(super) fn begin_to_end(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }

    /// Whether the endpoint's thread ended though nobody ended the endpoint: it panicked.
    pub(super) fn has_failed(&self) -> bool {
        self.thread.as_ref().is_some_and(JoinHandle::is_finished)
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.begin_to_end();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The endpoint's state, owned by its thread.
struct Turns<A> {
    admission: Admission<A>,
    clients: BTreeMap<u64, Client>,
    next_id: u64,
    /// When a client last connected, or was read or answered.
    moved: Instant,
}

/// What a client is admitted by, and who answers it.
struct Admission<A> {
    token: String,
    greeting_wait: Duration,
    /// Whether the endpoint is ending: a call whose turn has not come is let go.
    is_ending: bool,
    answers: A,
}

struct Client {
    stream: PolledStream<Stream>,
    reader: LineReader,
    unwritten: Unwritten,
    /// The most bytes kept for it ([`Answers::MOST_UNWRITTEN`]).
    most_unwritten: usize,
    phase: Phase,
    /// The call it waits for, and the id that answers it.
    waiting: Option<(RequestId, Awaited)>,
    service: Service,
    /// Whether it was read or answered since the endpoint last looked.
    has_moved: bool,
}

/// Whether the endpoint still serves a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    /// Read, answered and written.
    Open,
    /// Read no more, and closed once what it was sent is written.
    Ending,
    /// Closed at its turn with nothing more written: it fell further behind than
    /// [`Answers::MOST_UNWRITTEN`], what it was owed is dropped, and a line written after that gap
    /// would read as one that follows what it read last, or as the rest of a line cut short.
    GivenUp,
}

enum Phase {
    Greeting { since: Instant },
    Open { role: ClientRole },
}

impl<A: Answers> Turns<A> {
    fn run(&mut self, listener: &Listener, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            self.accept(listener);
            self.turn_all();
            self.pause();
        }
        // What is owed is answered. A call whose turn has not come is let go, so its client reads
        // `shutting_down` now and it is never made; one that was begun has until the end of the wait
        // to be answered. A request a client sent before the end that no turn has read yet reads the
        // same, its connection still waiting to be accepted included.
        self.admission.is_ending = true;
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
                    crate::ui::debug(format!("an endpoint accepted no client: {error}"));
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
                    crate::ui::debug(format!("an endpoint could not poll a client: {error}"));
                    continue;
                }
            };
            let Some(next) = self.next_id.checked_add(1) else {
                // Refused: an id is never used twice.
                continue;
            };
            let id = self.next_id;
            self.next_id = next;
            self.moved = Instant::now();
            self.clients
                .insert(id, Client::greeting(stream, A::MOST_UNWRITTEN));
        }
    }

    /// Waits for the next turn, less while a client is talking to the endpoint, and not at all once
    /// a call that was handed on is answered.
    fn pause(&self) {
        thread::park_timeout(if self.moved.elapsed() < CONVERSING {
            BRISK
        } else {
            TICK
        });
    }

    fn turn_all(&mut self) {
        let admission = &mut self.admission;
        let mut has_moved = false;
        self.clients.retain(|_, client| {
            let is_kept = client.turn(admission);
            has_moved |= std::mem::take(&mut client.has_moved);
            is_kept
        });
        if has_moved {
            self.moved = Instant::now();
        }
    }
}

impl Client {
    /// One that has yet to say hello.
    fn greeting(stream: PolledStream<Stream>, most_unwritten: usize) -> Self {
        Self {
            stream,
            reader: LineReader::new(MAX_LINE),
            unwritten: Unwritten::default(),
            most_unwritten,
            phase: Phase::Greeting {
                since: Instant::now(),
            },
            waiting: None,
            service: Service::Open,
            has_moved: false,
        }
    }

    /// Reads, answers and writes; `false` once the client is to be dropped.
    fn turn<A: Answers>(&mut self, admission: &mut Admission<A>) -> bool {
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
        if let Some((request, awaited)) = &self.waiting
            && let Some(answer) = awaited.answer(admission.is_ending)
        {
            let request = request.clone();
            self.has_moved = true;
            self.waiting = None;
            self.answer(request, answer);
        }
        if self.service == Service::GivenUp {
            return false;
        }
        match self.unwritten.write_for(&self.stream, TICK) {
            Ok(true) => self.service == Service::Open,
            Ok(false) => true,
            Err(_) => false,
        }
    }

    /// Takes the lines the client sent; `false` once it went or broke the protocol.
    fn read<A: Answers>(&mut self, admission: &mut Admission<A>) -> bool {
        let mut chunk = [0_u8; 4 << 10];
        loop {
            match (&self.stream).read(&mut chunk) {
                // A call already handed on still runs; only its answer has nobody to read it.
                Ok(0) => return false,
                Ok(read) => {
                    self.has_moved = true;
                    self.reader.push(&chunk[..read]);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return true,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
            loop {
                match self.reader.next_line() {
                    Ok(Some(line)) => {
                        match self.phase {
                            Phase::Greeting { .. } => self.greet(&line, admission),
                            Phase::Open { role } => self.hear(&line, role, &mut admission.answers),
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

    fn greet<A: Answers>(&mut self, line: &[u8], admission: &Admission<A>) {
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
        let reply = admission.answers.hello(hello.role);
        self.send(&ServerLine::<Empty>::hello(reply));
        self.phase = Phase::Open { role: hello.role };
    }

    fn hear(&mut self, line: &[u8], role: ClientRole, answers: &mut impl Answers) {
        let Ok(request) = serde_json::from_slice::<Request<Value>>(line) else {
            let unread = serde_json::from_slice::<Unread>(line).unwrap_or_default();
            self.send(&ServerLine::<Empty>::malformed(unread.id));
            return;
        };
        if let Err(stale) = request.check_run(answers.epoch()) {
            self.answer(request.id, stale.into());
            return;
        }
        let call = Call {
            method: request.method,
            params: request.params,
        };
        match answers.take(call, role, self.waiting.is_some()) {
            Taken::Answered(answer) => self.answer(request.id, answer),
            Taken::HandedOn(awaited) => {
                debug_assert!(self.waiting.is_none(), "BUG: a client waits for one call");
                self.waiting = Some((request.id, awaited));
            }
        }
    }

    /// Queues the answer to `request`, and the bytes it announces behind it.
    fn answer(&mut self, request: RequestId, answer: Answer) {
        let Answer { result, payload } = answer;
        let blob = result
            .as_ref()
            .ok()
            .and_then(|result| BlobRef::deserialize(result.get("blob")?).ok());
        let line = ServerLine::answer(request, result.map_err(|error| *error));
        self.send(&line);
        if self.service == Service::Open
            && let (Some(blob), Some(bytes)) = (blob, payload)
        {
            let id = blob.id;
            for run in (Frame::Payload { id, bytes }).into_runs() {
                self.owe(&run);
            }
        }
    }

    /// Queues `line` for the client.
    fn send<R: Serialize>(&mut self, line: &ServerLine<R>) {
        let Ok(mut bytes) = serde_json::to_vec(line) else {
            self.service = Service::Ending;
            return;
        };
        bytes.push(b'\n');
        self.owe(&bytes);
    }

    /// Owes the client `bytes`; one that does not read is given up on.
    fn owe(&mut self, bytes: &[u8]) {
        if self.service == Service::GivenUp {
            return;
        }
        if self.unwritten.len() + bytes.len() > self.most_unwritten {
            self.unwritten.clear();
            self.service = Service::GivenUp;
            return;
        }
        self.unwritten.extend_from_slice(bytes);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::time::Duration;

    use flui_driver::local_name;
    use flui_protocol::act::EffectKind;
    use flui_protocol::envelope::{RequestId, ServerLine};
    use flui_protocol::error::{ErrorCode, ErrorObject};
    use flui_protocol::session::{ClientRole, Empty, Epoch, HelloReply};
    use interprocess::local_socket::Stream;
    use interprocess::local_socket::traits::{Listener as _, Stream as _};

    use super::{
        Admission, Answer, Answers, Awaited, Call, Client, Phase, Service, Taken, bind, handed_on,
        polled,
    };
    use crate::testing::until_ready;

    const WAIT: Duration = Duration::from_secs(10);

    /// Asked nothing.
    struct Silent;

    impl Answers for Silent {
        const MOST_UNWRITTEN: usize = 1 << 20;

        fn epoch(&self) -> Epoch {
            unreachable!("no request comes")
        }

        fn hello(&self, _role: ClientRole) -> HelloReply {
            unreachable!("no hello comes")
        }

        fn take(&mut self, _call: Call, _role: ClientRole, _is_waiting: bool) -> Taken {
            unreachable!("no request comes")
        }
    }

    /// A client that falls further behind than the endpoint keeps for it is dropped with nothing
    /// more written, the answer it waits for included. Fails if that answer is written after
    /// the lines that were dropped: the client would read it as following what it read last, or
    /// as the rest of a line cut short.
    #[test]
    fn a_client_too_far_behind_is_closed_with_nothing_more_written() {
        let (_dir, address) = crate::agent::private_endpoint("behind").expect("an endpoint");
        let listener = bind(&address).expect("bind");
        let peer = Stream::connect(local_name(&address).expect("a name")).expect("connect");
        let served = until_ready(WAIT, "accepted client", || listener.accept()).expect("accept");
        let (answering, awaited) = handed_on("nobody answered");
        let mut client = Client::greeting(
            polled(served).expect("non-blocking"),
            Silent::MOST_UNWRITTEN,
        );
        client.phase = Phase::Open {
            role: ClientRole::Driver,
        };
        client.waiting = Some((RequestId::from(1), awaited));
        // Refusals the client never reads, until one is past what the endpoint keeps.
        let refusal = ServerLine::<Empty>::answer(
            RequestId::from(2),
            Err(ErrorObject::new(ErrorCode::Busy, "one call at a time")),
        );
        while client.service == Service::Open {
            client.send(&refusal);
        }
        assert_eq!(client.service, Service::GivenUp);
        answering.with(Answer::of(&"done"));
        let mut admission = Admission {
            token: String::new(),
            greeting_wait: WAIT,
            is_ending: false,
            answers: Silent,
        };
        assert!(!client.turn(&mut admission), "the client is dropped");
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

    /// What the endpoint answers for a call that nobody answered.
    fn told(awaited: &Awaited, is_ending: bool) -> Option<Box<ErrorObject>> {
        awaited
            .answer(is_ending)
            .map(|answer| answer.result.expect_err("nobody answered it"))
    }

    /// A call is made, or answered as one that was not, and never both, whichever comes first: its
    /// turn, the endpoint's end or its client's going.
    #[test]
    fn a_call_that_is_let_go_is_not_made_and_one_that_is_made_is_not_let_go() {
        let (answering, awaited) = handed_on("ended");
        assert!(told(&awaited, false).is_none(), "its turn may still come");
        let error = told(&awaited, true).expect("the endpoint ends");
        assert_eq!((error.code, error.effect), (ErrorCode::ShuttingDown, None));
        assert!(
            !answering.begin(),
            "its client was told that it did not run"
        );

        let (answering, awaited) = handed_on("ended");
        assert!(answering.begin());
        assert!(told(&awaited, true).is_none(), "its answer may still come");
        drop(answering);
        let error = told(&awaited, true).expect("whoever made it went");
        let effect = error.effect.expect("it may have run");
        assert_eq!(effect.kind, EffectKind::MayHaveRun);

        let (answering, awaited) = handed_on("ended");
        drop(awaited);
        assert!(!answering.begin(), "its client went");
    }
}
