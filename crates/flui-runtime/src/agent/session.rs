//! One conversation: the hello, then requests answered in order and the events of its
//! subscriptions, as lines for the transport to write.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::task::Waker;
use std::time::Duration;

use flui_protocol::events::EventName;
use flui_protocol::framing::{Frame, LineReader, MAX_LINE};
use flui_protocol::launch::same_token;
use flui_protocol::method::{EventsSubscribe, InputInject, Method as _, RecordingStart};
use flui_protocol::version::PROTOCOL_VERSION;
use flui_protocol::{
    envelope::ClientLine, envelope::Greeting, envelope::Request, envelope::RequestId,
    envelope::ServerLine, envelope::Unread, error::ErrorCode, error::ErrorObject, input::InputPath,
    session::Capabilities, session::ClientRole, session::Hello, session::HelloReply,
};
use flui_view::__runtime::WakeSlot;
use serde::Serialize;
use serde_json::Value;
use web_time::Instant;

use super::dispatch::{self, AdmittedRequest, AppSubscriptions, Leases, Running, Withdrawn};
use super::payload::{Payloads, RequestAnswer};
use super::service::{SeatConflict, Shared};

/// What the service writes: a result is the method's output as a JSON value.
type Line = ServerLine<Value>;

/// How long a closing conversation may stay quiet before it closes.
const LINGER_IDLE: Duration = Duration::from_millis(250);

/// The longest a closing conversation lingers, however much its client still sends.
const LINGER_MAX: Duration = Duration::from_secs(5);

/// The most event lines waiting to be transmitted: past it, the streams keep their events, and
/// count the ones they have no room for.
const EVENT_ROOM: usize = 64;

/// The most lines waiting to be transmitted. Past it the client is not reading what it asked
/// for, and the conversation closes.
const MAX_UNSENT: usize = 1024;

/// Where a conversation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    /// Read, poll and transmit.
    Open,
    /// Transmit what [`Session::transmit`] gives, and keep handing over what the client sends
    /// (the session discards it) until the status is [`Status::Closed`]: closing at once could
    /// lose the reply with the client's unread input.
    Closing,
    /// Transmit what [`Session::transmit`] still gives, then close the connection.
    Closed,
}

enum Phase {
    /// Waiting for the hello, until the deadline.
    Greeting {
        deadline: Option<Instant>,
    },
    Open,
    /// A refusal is queued; what the client still sends is discarded until it is quiet for
    /// [`LINGER_IDLE`], or [`LINGER_MAX`] passes.
    Lingering {
        quiet_at: Option<Instant>,
        until: Option<Instant>,
    },
    Closed,
}

/// A frame waiting to be transmitted.
struct Outgoing {
    frame: Frame,
    /// An answer to a request: it counts towards the requests the conversation holds.
    answer: bool,
}

/// One conversation of a [`Service`](super::Service), driven by a transport. See the
/// [module docs](super) for the protocol and the driving contract:
///
/// 1. hand over what the connection read with [`Self::receive`], and its end with
///    [`Self::peer_closed`];
/// 2. call [`Self::poll`] after receiving, when the waker it was given is woken, and once
///    [`Self::next_deadline`] passes;
/// 3. write every frame [`Self::transmit`] gives, in order;
/// 4. close the connection once [`Self::status`] is [`Status::Closed`] and nothing is left to
///    transmit, and drop the session.
///
/// Dropping the session ends the conversation: the requests it holds are let go, and when it was
/// the app's driver, the driver's going runs.
pub struct Session {
    shared: Arc<Shared>,
    conversation: u64,
    lines: LineReader,
    phase: Phase,
    /// Woken by the service when a window opens or the service stops.
    wake: Arc<WakeSlot>,
    waiting: VecDeque<AdmittedRequest>,
    running: Option<Running>,
    /// The requests withdrawn before their window took them, while their calls wait in its inbox.
    withdrawn: Vec<Withdrawn>,
    /// The answer of the running request, held until every line its window's lease stream held
    /// when it came has gone out.
    request_answer: Option<Result<RequestAnswer, ErrorObject>>,
    /// The payloads its answers carried.
    payloads: Payloads,
    /// Its subscriptions to the app's events, each a cursor on the service's log.
    app_subscriptions: AppSubscriptions,
    /// Its leases, one per window it called: what a call leaves stays held until the
    /// conversation lets it go or goes, and each lease's stream carries the window's events and
    /// recording rows to this conversation only.
    leases: Leases,
    outgoing: VecDeque<Outgoing>,
    /// Answers in `outgoing`.
    unsent_answers: usize,
    /// The role its hello was admitted with; `None` before.
    role: Option<ClientRole>,
}

impl Session {
    pub(super) fn new(shared: Arc<Shared>, conversation: u64, now: Instant) -> Self {
        let wake = Arc::new(WakeSlot::default());
        shared.registry.watch(conversation, Arc::clone(&wake));
        let deadline = now.checked_add(shared.limits.handshake_timeout);
        Self {
            shared,
            conversation,
            lines: LineReader::new(MAX_LINE),
            phase: Phase::Greeting { deadline },
            wake,
            waiting: VecDeque::new(),
            running: None,
            withdrawn: Vec::new(),
            request_answer: None,
            payloads: Payloads::default(),
            app_subscriptions: AppSubscriptions::default(),
            leases: Leases::default(),
            outgoing: VecDeque::new(),
            unsent_answers: 0,
            role: None,
        }
    }

    /// Hand over what the connection read at `now`. Call [`Self::poll`] after.
    pub fn receive(&mut self, bytes: &[u8], now: Instant) {
        match &mut self.phase {
            Phase::Closed => return,
            Phase::Lingering { quiet_at, .. } => {
                *quiet_at = now.checked_add(LINGER_IDLE);
                return;
            }
            Phase::Greeting { .. } | Phase::Open => {}
        }
        self.lines.push(bytes);
        while matches!(self.phase, Phase::Greeting { .. } | Phase::Open) {
            match self.lines.next_line() {
                Ok(Some(line)) => self.line(&line, now),
                Ok(None) => return,
                Err(_) => {
                    self.too_long(now);
                    break;
                }
            }
        }
        // What the client sent past a refusal is discarded unread.
        self.lines = LineReader::new(MAX_LINE);
    }

    /// The connection's input ended: the client closed it, or it broke. The conversation
    /// closes, and nothing more is transmitted.
    pub fn peer_closed(&mut self) {
        self.close();
    }

    /// Run what the conversation holds: start the next request when the last answered, take
    /// the owners' answers and the subscriptions' events, and close once a deadline passed.
    /// `waker` is woken when there is more to do; poll again then.
    pub fn poll(&mut self, now: Instant, waker: &Waker) {
        if self.shared.is_stopped() {
            self.close();
            return;
        }
        match self.phase {
            Phase::Closed => return,
            Phase::Greeting { deadline } => {
                if deadline.is_some_and(|deadline| now >= deadline) {
                    super::trace(|| tracing::debug!("agent connection refused: no hello in time"));
                    self.close();
                    return;
                }
            }
            Phase::Lingering { quiet_at, until } => {
                if quiet_at.is_none_or(|quiet_at| now >= quiet_at)
                    || until.is_none_or(|until| now >= until)
                {
                    // The refusal stays queued: it is transmitted before the connection closes.
                    self.phase = Phase::Closed;
                }
                return;
            }
            Phase::Open => {}
        }
        // Registered before anything is looked at, so a window opening, or the service
        // stopping, in between still wakes.
        self.wake.register(waker);
        if matches!(self.phase, Phase::Greeting { .. }) {
            return;
        }
        self.run_requests(now, waker);
        let room = EVENT_ROOM.saturating_sub(self.outgoing.len());
        let lines = self.leases.drain(room, waker);
        self.push_events(lines.events);
        let room = EVENT_ROOM.saturating_sub(self.outgoing.len());
        let app = self
            .app_subscriptions
            .drain(&self.shared.process_events, room);
        self.push_events(app.events);
        if lines.held || app.held {
            // More events are queued than there was room for: poll again once the transport
            // has transmitted what is here.
            waker.wake_by_ref();
        }
    }

    /// Queue `events` as event lines.
    fn push_events(&mut self, events: Vec<flui_protocol::events::Event>) {
        for event in events {
            // An event that cannot be written is skipped, not the conversation.
            if let Some(bytes) = encode(&Line::Event(event)) {
                self.push(Frame::Line(bytes), false);
            }
        }
    }

    /// Answer requests in order while their answers are at hand.
    fn run_requests(&mut self, now: Instant, waker: &Waker) {
        loop {
            if !matches!(self.phase, Phase::Open) {
                return;
            }
            if self.running.is_none() {
                let Some(admitted_request) = self.waiting.pop_front() else {
                    return;
                };
                let role = self
                    .role
                    .expect("BUG: a request is admitted only after the hello set the role");
                self.running = Some(dispatch::start(
                    &self.shared,
                    role,
                    &mut self.app_subscriptions,
                    &mut self.leases,
                    admitted_request,
                    now,
                ));
            }
            let running = self
                .running
                .as_mut()
                .expect("BUG: a request runs once one was started");
            if self.request_answer.is_none() {
                let Some(outcome) = running.poll(&mut self.leases, &mut self.payloads, now, waker)
                else {
                    if running.tells_queued() {
                        let queued = running.id.clone();
                        if let Some(bytes) = encode(&Line::Queued { queued }) {
                            self.push(Frame::Line(bytes), false);
                        }
                    }
                    return;
                };
                self.request_answer = Some(outcome);
            }
            // What the window wrote before it answered goes out first: a recording's `end` row
            // precedes the answer to the `recording.stop` that wrote it.
            if let Some(window) = running.window {
                let room = EVENT_ROOM.saturating_sub(self.outgoing.len());
                let lines = self.leases.drain_window(window, room);
                let held = lines.held;
                self.push_events(lines.events);
                if held {
                    waker.wake_by_ref();
                    return;
                }
            }
            let running = self
                .running
                .take()
                .expect("BUG: the request just answered is the one running");
            let outcome = self
                .request_answer
                .take()
                .expect("BUG: the request answered before its lines went out");
            let elapsed_ms =
                u64::try_from(now.saturating_duration_since(running.started).as_millis())
                    .unwrap_or(u64::MAX);
            let failed = outcome.as_ref().err().map(|error| error.code);
            let method = running.method.name;
            if running.left.is_queued() {
                self.withdrawn.push(running.left);
            }
            self.answer(running.id, outcome);
            // Traced once the answer is queued.
            super::trace(|| match failed {
                None => tracing::debug!(method, elapsed_ms, "agent request served"),
                Some(code) => tracing::debug!(
                    method,
                    code = code.name(),
                    elapsed_ms,
                    "agent request failed"
                ),
            });
        }
    }

    /// The next frame to write; `None` while there is none.
    pub fn transmit(&mut self) -> Option<Frame> {
        let next = self.outgoing.pop_front()?;
        if next.answer {
            self.unsent_answers -= 1;
        }
        Some(next.frame)
    }

    /// When [`Self::poll`] is due even if nothing wakes: the handshake's or the running
    /// request's deadline, or the end of lingering. `None` when only a wake makes more to do.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Greeting { deadline } => *deadline,
            Phase::Lingering { quiet_at, until } => match (quiet_at, until) {
                (Some(quiet_at), Some(until)) => Some(*quiet_at.min(until)),
                (deadline, None) | (None, deadline) => *deadline,
            },
            Phase::Open => self.running.as_ref().and_then(dispatch::Running::deadline),
            Phase::Closed => None,
        }
    }

    /// Where the conversation is.
    #[must_use]
    pub fn status(&self) -> Status {
        match self.phase {
            Phase::Greeting { .. } | Phase::Open => Status::Open,
            Phase::Lingering { .. } => Status::Closing,
            Phase::Closed => Status::Closed,
        }
    }

    /// How many windows the conversation holds a lease on, asked for or delivered.
    #[cfg(test)]
    pub(crate) fn leases_held(&self) -> usize {
        self.leases.len()
    }

    fn line(&mut self, line: &[u8], now: Instant) {
        match self.phase {
            Phase::Greeting { .. } => self.greet(line, now),
            Phase::Open => self.hear(line),
            Phase::Lingering { .. } | Phase::Closed => {}
        }
    }

    /// Read the hello and answer it.
    fn greet(&mut self, line: &[u8], now: Instant) {
        let Some(hello) = parse_hello(line) else {
            super::trace(|| tracing::debug!("agent connection refused: no hello"));
            self.close();
            return;
        };
        if !same_token(hello.token.as_bytes(), self.shared.token.as_bytes()) {
            super::trace(|| tracing::debug!("agent connection refused: wrong token"));
            self.close();
            return;
        }
        // An app serves every older client its schema still reads (ADR-0238 §2), and answers
        // with its own version: the capabilities say what it answers.
        if !PROTOCOL_VERSION.serves(hello.protocol) {
            let error = ErrorObject::version(PROTOCOL_VERSION, hello.protocol);
            self.refuse_and_close(&Line::refusal(error), now);
            return;
        }
        let mut capabilities = Capabilities::default();
        capabilities.paths = vec![InputPath::Semantic];
        capabilities.methods = dispatch::served(&self.shared, hello.role);
        if capabilities
            .methods
            .iter()
            .any(|method| method == InputInject::NAME)
        {
            capabilities.pointers = crate::ui_runtime::injected_pointers();
        }
        if capabilities
            .methods
            .iter()
            .any(|method| method == RecordingStart::NAME)
        {
            capabilities.record = vec![flui_protocol::record::RecordLayer::Input];
            if self.shared.records_native {
                capabilities
                    .record
                    .push(flui_protocol::record::RecordLayer::Native);
            }
        }
        if capabilities
            .methods
            .iter()
            .any(|method| method == EventsSubscribe::NAME)
        {
            capabilities.events = crate::ui_runtime::WINDOW_EVENTS
                .iter()
                .chain(&[EventName::AppReloaded])
                .map(|event| event.name().to_owned())
                .collect();
        }
        let welcome = HelloReply::new(PROTOCOL_VERSION, self.shared.epoch)
            .app(self.shared.description.app())
            .capabilities(capabilities);
        let Some(bytes) = encode(&Line::hello(welcome)) else {
            self.close();
            return;
        };
        // One driver at a time (ADR-0288 §8): a second driver's hello is refused before it is
        // answered, so the client never holds a conversation it may not act on. The seat is the
        // last thing taken, so a conversation that holds it is always answered.
        if hello.role.is_driver()
            && let Err(seat_conflict) = self.shared.claim_driver()
        {
            let error = match seat_conflict {
                SeatConflict::Ended => ErrorObject::new(
                    ErrorCode::ShuttingDown,
                    "the app's driver went and the app is ending",
                ),
                SeatConflict::Held => ErrorObject::new(
                    ErrorCode::NotDriver,
                    "the app has a driver; connect as an observer, or once it goes",
                )
                .retry(flui_protocol::error::Retry::Soon),
            };
            self.refuse_and_close(&Line::refusal(error), now);
            return;
        }
        self.role = Some(hello.role);
        self.push(Frame::Line(bytes), false);
        self.phase = Phase::Open;
    }

    /// Read a line of an open conversation: a request, which waits for its turn, or the withdrawal
    /// of one, which does not.
    fn hear(&mut self, line: &[u8]) {
        match serde_json::from_slice(line) {
            Ok(ClientLine::Request(request)) => self.admit(request),
            Ok(ClientLine::Cancel(withdrawn)) => self.withdraw(&withdrawn.cancel),
            _ => {
                let unread = serde_json::from_slice::<Unread>(line).unwrap_or_default();
                self.refuse(&Line::malformed(unread.id));
            }
        }
    }

    /// Withdraw request `id` (ADR-0421 §4): one whose turn has not come is answered now, and the
    /// one that runs at the next poll. An id that names neither was answered, or never asked. A client
    /// that gave several requests one id withdraws them in their order, one a line.
    fn withdraw(&mut self, id: &RequestId) {
        if let Some(running) = &mut self.running
            && running.id == *id
            && !running.is_cancelled()
            && self.request_answer.is_none()
        {
            running.cancel();
        } else if let Some(turn) = self.waiting.iter().position(|waiting| waiting.id == *id)
            && let Some(waiting) = self.waiting.remove(turn)
        {
            self.answer(waiting.id, Err(dispatch::never_started()));
        }
    }

    /// Queue `request`, or the line refusing it.
    fn admit(&mut self, request: Request<Value>) {
        if let Err(error) = request.check_run(self.shared.epoch) {
            self.refuse(&Line::answer(request.id, Err(error)));
            return;
        }
        let Request {
            id,
            method: name,
            tells_queued,
            params,
            ..
        } = request;
        let Some(method) = flui_protocol::method::find(&name) else {
            // Only a known method's name is echoed or traced: an unknown one is the client's
            // text, which may carry anything.
            let error = ErrorObject::new(ErrorCode::InvalidArgument, "no such method");
            self.refuse(&Line::answer(id, Err(error)));
            return;
        };
        if !dispatch::serves(&self.shared, method) {
            self.refuse(&Line::answer(id, Err(dispatch::not_supported(method))));
            return;
        }
        // An observer reads, subscribes and annotates; changing the app is the driver's
        // (ADR-0288 §8).
        if !self
            .role
            .is_some_and(|role| dispatch::may_call(role, method))
        {
            self.refuse(&Line::answer(id, Err(dispatch::not_driver(method))));
            return;
        }
        self.withdrawn.retain(Withdrawn::is_queued);
        let held = self.waiting.len()
            + usize::from(self.running.is_some())
            + self.withdrawn.len()
            + self.unsent_answers;
        if held >= self.shared.limits.queue.max(1) {
            let error = ErrorObject::new(
                ErrorCode::Busy,
                "the connection holds as many requests as it takes",
            )
            .retry(flui_protocol::error::Retry::Soon);
            self.refuse(&Line::answer(id, Err(error)));
            return;
        }
        let params = if params.is_null() {
            Value::Object(serde_json::Map::new())
        } else {
            params
        };
        self.waiting.push_back(AdmittedRequest {
            id,
            method,
            tells_queued,
            params,
        });
    }

    /// A line longer than the protocol takes: before the hello, the conversation closes without
    /// a word; after it, the client is told why.
    fn too_long(&mut self, now: Instant) {
        if matches!(self.phase, Phase::Greeting { .. }) {
            self.close();
            return;
        }
        let error = ErrorObject::new(
            ErrorCode::InvalidArgument,
            format!("a request line is longer than {MAX_LINE} bytes"),
        );
        self.refuse_and_close(&Line::refusal(error), now);
    }

    /// Queue `line`, a refusal, and close once the client has stopped sending.
    fn refuse_and_close(&mut self, line: &Line, now: Instant) {
        self.drop_requests();
        match encode(line) {
            Some(bytes) => {
                self.push(Frame::Line(bytes), false);
                if matches!(self.phase, Phase::Closed) {
                    return;
                }
                self.phase = Phase::Lingering {
                    quiet_at: now.checked_add(LINGER_IDLE),
                    until: now.checked_add(LINGER_MAX),
                };
            }
            None => self.close(),
        }
    }

    /// Queue `line`, refusing a request.
    fn refuse(&mut self, line: &Line) {
        if let Some(bytes) = encode(line) {
            self.push(Frame::Line(bytes), false);
        }
    }

    /// Queue `id`'s answer, and right behind it the payload it announces.
    fn answer(&mut self, id: RequestId, outcome: Result<RequestAnswer, ErrorObject>) {
        let (outcome, payload) = match outcome {
            Ok(RequestAnswer { value, payload }) => (Ok(value), payload),
            Err(error) => (Err(error), None),
        };
        // An output that does not serialize is answered as such, not dropped.
        let bytes = encode(&Line::answer(id.clone(), outcome)).or_else(|| {
            let error = ErrorObject::new(ErrorCode::Platform, "the answer did not serialize");
            encode(&Line::answer(id, Err(error)))
        });
        if let Some(bytes) = bytes {
            self.push(Frame::Line(bytes), true);
            // A client that does not read was closed instead: nothing follows.
            if let Some(payload) = payload
                && matches!(self.phase, Phase::Open)
            {
                self.push(payload, false);
            }
        }
    }

    fn push(&mut self, frame: Frame, answer: bool) {
        if self.outgoing.len() >= MAX_UNSENT {
            super::trace(|| tracing::debug!("agent connection closed: its client is not reading"));
            self.close();
            return;
        }
        self.unsent_answers += usize::from(answer);
        self.outgoing.push_back(Outgoing { frame, answer });
    }

    /// Lets go of every request, app subscription and lease. A call its window had not taken never
    /// runs: nobody waits for it any more. Each lease's end releases what it held in its window, the
    /// input the connection holds included.
    fn drop_requests(&mut self) {
        self.waiting.clear();
        if let Some(mut running) = self.running.take() {
            running.withdraw(&mut self.leases);
        }
        self.withdrawn.clear();
        self.request_answer = None;
        self.app_subscriptions = AppSubscriptions::default();
        self.leases.end_all();
    }
    /// Ends the conversation with nothing more to transmit.
    fn close(&mut self) {
        self.drop_requests();
        self.outgoing.clear();
        self.unsent_answers = 0;
        self.phase = Phase::Closed;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The leases end before the seat is free: each end is queued on its window's inbox, so a
        // next driver's lease is admitted after what this one held is released.
        self.drop_requests();
        self.shared.release(self.conversation);
        if self.role.is_some_and(|role| role.is_driver()) {
            self.shared.driver_gone();
        }
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("conversation", &self.conversation)
            .field("status", &self.status())
            .field("waiting", &self.waiting.len())
            .field("running", &self.running.is_some())
            .field("unsent", &self.outgoing.len())
            .field("role", &self.role)
            .finish_non_exhaustive()
    }
}

fn parse_hello(line: &[u8]) -> Option<Hello> {
    serde_json::from_slice::<Greeting>(line)
        .ok()
        .map(|greeting| greeting.hello)
}

/// `line` as the bytes of one line, without its newline; `None` when it does not serialize.
fn encode(line: &impl Serialize) -> Option<Vec<u8>> {
    serde_json::to_vec(line).ok()
}
