//! The conversation with the app's agent (ADR-0238 §2, ADR-0288): a hello, then one request at a
//! time, each answered by the line that carries its id, with the events the app sends between
//! answers kept aside.
//!
//! A [`Transport`] carries that conversation: a local socket to a launched or attached
//! app ([`socket`]), a web app's page export reached through the Chrome lane's session
//! (`page`, feature `chrome`), or the headless target's agent served in process (`in_process`,
//! feature `headless`). It is private: front ends see the `Driver`.

#[cfg(feature = "headless")]
pub(crate) mod in_process;
#[cfg(feature = "chrome")]
pub(crate) mod page;
#[cfg(any(unix, windows))]
pub(crate) mod socket;
#[cfg(any(unix, windows))]
pub(crate) mod waiting;

use std::collections::VecDeque;
use std::time::Duration;

use flui_protocol::act::{Effect, EffectKind};
use flui_protocol::envelope::{Cancel, Greeting, Request, RequestId, ServerLine};
use flui_protocol::error::{ErrorCode, HandleKind, Retry};
use flui_protocol::events::Event;
use flui_protocol::framing::{Frame, MAX_LINE};
use flui_protocol::method::Method;
use flui_protocol::session::{ClientRole, Epoch, Hello, HelloReply};
use flui_protocol::version::PROTOCOL_VERSION;
use flui_protocol::window::BlobRef;
use serde::Deserialize as _;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::interrupt::Interrupt;

/// How the driver names itself in its hello.
pub(crate) const CLIENT: &str = concat!("flui-driver/", env!("CARGO_PKG_VERSION"));

/// The longest line read from an app. The agent bounds its reads with budgets; a line past this
/// is not one of its answers.
pub(crate) const MAX_REPLY: usize = 16 << 20;

/// The longest a call waits for its answer: a wait's longest timeout (a day) and a margin, so a
/// budget that saturated (an input sequence of endless pauses) still names an instant.
pub(crate) const MAX_BUDGET: Duration = Duration::from_mins(24 * 60 + 1);

/// How many events wait for the caller before the oldest are dropped and counted. A trace being
/// recorded has [`TRACE_EVENT_ROOM`].
pub(crate) const EVENT_ROOM: usize = 1024;

/// How many events wait for the trace being recorded. A trace takes them after each command, and an
/// animating app records a row per frame: one wait of four minutes at 60 frames a second fits.
pub(crate) const TRACE_EVENT_ROOM: usize = 1 << 14;

/// One request as a transport sends it.
#[derive(Debug)]
pub(crate) struct Call {
    /// The wire name.
    pub(crate) method: &'static str,
    /// Whether it may be sent again when its answer does not arrive ([`Method::repeats`]): one
    /// that does not is reported `may_have_run`, never resent.
    pub(crate) repeats: bool,
    /// Its parameters.
    pub(crate) params: Value,
    /// How long the answer may take: the agent's reply bound, and as long again as the app may
    /// hold the request (a wait's timeout). The in-process target counts it on its virtual clock.
    pub(crate) budget: Duration,
    /// Any raised is a caller that stopped waiting for it.
    pub(crate) interrupts: Vec<Interrupt>,
    /// Whether one that is raised does not withdraw it, and only leaves it a moment to be answered in.
    pub(crate) outlasts_interrupts: bool,
    /// Whom to tell once the app queued it for its window.
    pub(crate) queued: Option<OnceQueued>,
}

/// What is told that the app queued a call for its window: whatever is asked of the window from here on,
/// over whichever connection, is taken after it.
pub(crate) struct OnceQueued(Box<dyn FnOnce() + Send>);

impl OnceQueued {
    #[cfg_attr(
        not(feature = "mcp"),
        expect(
            dead_code,
            reason = "only the MCP server has calls beside a wait to hold back"
        )
    )]
    pub(crate) fn new(tell: impl FnOnce() + Send + 'static) -> Self {
        Self(Box::new(tell))
    }

    pub(crate) fn tell(self) {
        (self.0)();
    }
}

impl std::fmt::Debug for OnceQueued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnceQueued")
    }
}

impl Call {
    /// How long to wait for its answer: the agent holds a request at most a day (a wait's longest
    /// timeout) past its reply bound.
    pub(crate) fn longest(&self) -> Duration {
        self.budget.min(MAX_BUDGET)
    }

    /// Whether whoever asked for it stopped waiting.
    pub(crate) fn is_interrupted(&self) -> bool {
        self.interrupts.iter().any(Interrupt::is_raised)
    }
}

/// A transport of the conversation, beneath the `Driver`'s typed calls.
pub(crate) trait Transport: Send {
    /// Send `call` and wait for its answer within its budget. A call whose caller stops waiting,
    /// or whose budget ends, is withdrawn from the app: it does not run if it had not begun.
    ///
    /// # Errors
    ///
    /// The app's error, read into its variant; [`Error::Timeout`] when no answer came within the
    /// budget, `may_have_run` for an acting call; [`Error::Gone`] of the process once the app went,
    /// for this call and every later one.
    fn call(&mut self, call: Call) -> Result<Reply>;

    /// The events the app sent since the last take, oldest first, and how many were dropped
    /// because nobody took them.
    fn take_events(&mut self) -> (Vec<Event>, u64);

    /// Keep the newest `room` events until they are taken: [`EVENT_ROOM`] before this says another.
    fn keep_events_at_most(&mut self, room: usize);

    /// Why the conversation ended, once it did, as far as is known without sending: every call
    /// after it fails with this before anything is sent.
    fn ended(&mut self) -> Option<String>;

    /// The code the app exited with, where the conversation tells: a process the driver started tells
    /// it itself.
    fn exit_code(&self) -> Option<i32> {
        None
    }

    /// How long the connection has been open on the clock its budgets are counted in: the wall
    /// clock over a socket, the app's virtual clock on the headless target.
    fn clock(&self) -> Duration;
}

/// The hello line presenting `token` in `role`.
pub(crate) fn hello_line(token: &str, role: ClientRole) -> Result<Vec<u8>> {
    let hello = Hello::new(token, PROTOCOL_VERSION)
        .client(CLIENT)
        .with_role(role);
    line(&Greeting::new(hello))
}

/// `value` as one line, its newline included.
pub(crate) fn line(value: &impl serde::Serialize) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(value).map_err(|error| Error::Protocol {
        message: format!("a request did not serialize: {error}"),
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// The requests of a conversation, numbered from one and each meant for the run its hello named: a
/// conversation is with one run of the app, and the app is what checks it (ADR-0421 §5).
#[derive(Debug, Default)]
pub(crate) struct Requests {
    sent: u64,
    /// `None` until the hello.
    run: Option<Epoch>,
}

impl Requests {
    /// Takes note of the run that `hello` names.
    pub(crate) fn greeted(&mut self, hello: &HelloReply) {
        self.run = Some(hello.epoch);
    }

    /// The line that asks for `call`, and the number its answer names.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] before the hello, when no run is known to ask.
    /// [`Error::InvalidArgument`] for a call longer than an app reads, which is not sent.
    pub(crate) fn line(&mut self, call: &Call) -> Result<(u64, Vec<u8>)> {
        let run = self.run.ok_or_else(|| Error::Protocol {
            message: "nothing is asked of an app before its hello".into(),
        })?;
        self.sent += 1;
        let id = RequestId::Number(self.sent);
        let mut request = Request::new(id, call.method, &call.params);
        request.epoch = Some(run);
        request.tells_queued = call.queued.is_some();
        let line = line(&request)?;
        // The app ends the conversation at a longer one, and with it all the session left there.
        if line.len() > MAX_LINE + 1 {
            return Err(Error::invalid_argument(format!(
                "a call of {} is {} bytes, and an app reads {MAX_LINE} at most",
                call.method,
                line.len() - 1
            )));
        }
        Ok((self.sent, line))
    }
}

/// The line that withdraws request `id`.
pub(crate) fn cancel_line(id: u64) -> Result<Vec<u8>> {
    line(&Cancel::new(RequestId::Number(id)))
}

/// The JSON result of an answered request: kept as an unparsed [`serde_json::value::RawValue`]
/// off the wire so typed calls deserialize straight into `M::Output` without building an
/// intermediate `serde_json::Value` DOM, or already a `Value` when composed inside the driver.
#[derive(Debug)]
pub(crate) enum ReplyResult {
    Raw(Box<serde_json::value::RawValue>),
    Parsed(Value),
}

impl serde::Serialize for ReplyResult {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Raw(raw) => raw.serialize(serializer),
            Self::Parsed(value) => value.serialize(serializer),
        }
    }
}

impl ReplyResult {
    /// Materializes `self` as a `serde_json::Value` for untyped JSON callers.
    pub(crate) fn into_value(self, method: &str) -> Result<Value> {
        match self {
            Self::Raw(raw) => serde_json::from_str(raw.get()).map_err(|error| Error::Protocol {
                message: format!("the answer to `{method}` is not valid JSON: {error}"),
            }),
            Self::Parsed(value) => Ok(value),
        }
    }
}

/// An answer, and the payload it announced.
#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) result: ReplyResult,
    pub(crate) payload: Option<Vec<u8>>,
}

impl From<Value> for Reply {
    fn from(result: Value) -> Self {
        Self {
            result: ReplyResult::Parsed(result),
            payload: None,
        }
    }
}

impl From<Box<serde_json::value::RawValue>> for Reply {
    fn from(result: Box<serde_json::value::RawValue>) -> Self {
        Self {
            result: ReplyResult::Raw(result),
            payload: None,
        }
    }
}

/// What a caller waits for: the answer to a request, then the payload that answer announces.
#[derive(Debug, Default)]
pub(crate) struct PendingReply {
    request: Option<u64>,
    /// The answer that came, and what it announced: the payload is the next frame.
    announced: Option<(Box<serde_json::value::RawValue>, BlobRef)>,
}

impl PendingReply {
    /// The answer to request `id`.
    pub(crate) const fn answer_to(id: u64) -> Self {
        Self {
            request: Some(id),
            announced: None,
        }
    }

    /// What `frame` means to the caller.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] for a line that is not one of the protocol's, and for a payload that
    /// is not the one the answer announced.
    pub(crate) fn hear(&mut self, frame: Frame) -> Result<AppFrame> {
        let bytes = match (frame, self.announced.take()) {
            (Frame::Line(bytes), None) => bytes,
            (Frame::Payload { id, bytes }, Some((result, blob)))
                if blob.id == id && blob.bytes == bytes.len() as u64 =>
            {
                return Ok(AppFrame::Answer(Ok(Reply {
                    result: ReplyResult::Raw(result),
                    payload: Some(bytes),
                })));
            }
            // A late answer's payload: nobody waits for either.
            (Frame::Payload { .. }, None) => return Ok(AppFrame::Other),
            (_, Some((_, blob))) => {
                return Err(Error::Protocol {
                    message: format!(
                        "the app announced payload {} of {} bytes and sent something else",
                        blob.id, blob.bytes
                    ),
                });
            }
        };
        let line = serde_json::from_slice::<ServerLine<Box<serde_json::value::RawValue>>>(&bytes)
            .map_err(|error| Error::Protocol {
            message: format!("the app sent a line that is not one of the protocol's: {error}"),
        })?;
        let waited = |id: &RequestId| {
            self.request
                .is_some_and(|waiting| *id == RequestId::Number(waiting))
        };
        Ok(match line {
            ServerLine::Hello { hello } => AppFrame::Hello(hello),
            ServerLine::Queued { queued } if waited(&queued) => AppFrame::Queued,
            ServerLine::Event(event) => AppFrame::Event(event),
            ServerLine::Answered { id, result } if waited(&id) => {
                // A result's `blob` announces a payload whatever the method (ADR-0238 §2).
                #[derive(serde::Deserialize)]
                struct AnnouncedBlob {
                    blob: BlobRef,
                }
                let raw_text = result.get();
                let blob = (raw_text.as_bytes().first() == Some(&b'{')
                    && raw_text.contains("\"blob\""))
                .then(|| serde_json::from_str::<AnnouncedBlob>(raw_text).ok())
                .flatten()
                .map(|announced| announced.blob);
                if let Some(blob) = blob {
                    self.announced = Some((result, blob));
                    return Ok(AppFrame::Other);
                }
                AppFrame::Answer(Ok(Reply::from(result)))
            }
            ServerLine::Failed {
                id: Some(id),
                error,
            } if waited(&id) => AppFrame::Answer(Err(Error::from_wire(error))),
            // A refusal that answers no request: of the hello, or of a line that was not a
            // request, which while a request is out is that request.
            ServerLine::Failed { id: None, error } => {
                AppFrame::Answer(Err(Error::from_wire(error)))
            }
            _ => AppFrame::Other,
        })
    }
}

/// What one frame from the app means to a caller.
pub(crate) enum AppFrame {
    /// The answer to the hello.
    Hello(Box<HelloReply>),
    /// The request waited for is queued for its window.
    Queued,
    /// The answer to the request waited for, with the payload it announced.
    Answer(Result<Reply>),
    /// An event.
    Event(Event),
    /// A late answer to an earlier request or its payload, an answer whose payload is still to
    /// come, or a line of a newer app's this driver does not know.
    Other,
}

/// What a call of `method` fails with whose caller had stopped waiting before it was sent.
pub(crate) fn not_sent(method: &str) -> Error {
    Error::Timeout {
        awaited: crate::error::AwaitedCondition::Agent,
        effect: None,
        message: format!("`{method}` was not sent: its caller had stopped waiting"),
        retry: Retry::Soon,
    }
}

/// What a call that got no answer within its budget fails with (ADR-0421 §4): one that does not
/// [repeat](Method::repeats) may have run and is never resent; one that repeats (a read, a build
/// status) is asked again.
pub(crate) fn unanswered(call: &Call) -> Error {
    let effect = (!call.repeats).then(|| {
        Effect::new(EffectKind::MayHaveRun)
            .detail("the app did not say whether it had begun; read the tree for its effect")
    });
    let retry = if call.repeats {
        Retry::Soon
    } else {
        Retry::Never
    };
    Error::Timeout {
        awaited: crate::error::AwaitedCondition::Agent,
        effect,
        message: if call.is_interrupted() {
            format!(
                "`{}` was withdrawn, and the app did not say what came of it",
                call.method
            )
        } else {
            format!(
                "`{}` had no answer within {} ms",
                call.method,
                call.budget.as_millis()
            )
        },
        retry,
    }
}

/// What a call fails with when the conversation broke, for `why`, after it was sent and before its
/// answer came (ADR-0421 §4): the app may have run one that does not [repeat](Method::repeats).
pub(crate) fn broken_off(call: &Call, why: impl std::fmt::Display) -> Error {
    Error::Gone {
        kind: Some(HandleKind::Process),
        handle: None,
        exit: None,
        effect: (!call.repeats).then(|| {
            Effect::new(EffectKind::MayHaveRun)
                .detail("the conversation broke before the answer came")
        }),
        message: format!(
            "{why} before it answered `{}`{}",
            call.method,
            if call.repeats {
                ""
            } else {
                ", which may have run"
            },
        ),
        retry: ErrorCode::Gone.default_retry(),
    }
}

/// Whether a call of the table's `method` with `params` may be sent again when its answer did not
/// arrive: [`Method::repeats`] of its row, read from the parameters as the wire spells them
/// (ADR-0421 §4). A method the table does not hold, and parameters its row does not read, do not
/// repeat.
#[must_use]
pub fn call_repeats(method: &str, params: &Value) -> bool {
    parsed_call_repeats(method, params).unwrap_or(false)
}

/// [`Method::repeats`] of `method`'s row for `params`, or `None` when the table does not hold
/// `method` or its row's parameters do not read `params` (a trace of an older protocol).
pub(crate) fn parsed_call_repeats(method: &str, params: &Value) -> Option<bool> {
    fn repeats<M: Method>(params: &Value) -> Option<bool>
    where
        M::Params: serde::de::DeserializeOwned,
    {
        M::Params::deserialize(params)
            .ok()
            .map(|params| M::repeats(&params))
    }
    macro_rules! rows {
        ($(
            $(#[$meta:meta])*
            $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident,
                $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;
        )+) => {
            match method {
                $($name => repeats::<flui_protocol::method::$ty>(params),)+
                _ => None,
            }
        };
    }
    flui_protocol::for_each_method!(rows)
}

/// Who takes a connection's events as they come, on the thread that reads them.
pub(crate) type EventSink = Box<dyn FnMut(Event) + Send>;

/// Events waiting for the caller, the oldest dropped past the room for them: [`EVENT_ROOM`], until
/// [`Self::keep_at_most`] says another.
#[derive(Debug)]
pub(crate) struct Events {
    queue: VecDeque<Event>,
    dropped: u64,
    room: usize,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            dropped: 0,
            room: EVENT_ROOM,
        }
    }
}

impl Events {
    /// Keep the newest `room` events from here on, dropping and counting the older ones.
    pub(crate) fn keep_at_most(&mut self, room: usize) {
        self.room = room;
        let past = self.queue.len().saturating_sub(room);
        self.queue.drain(..past);
        self.count_dropped(u64::try_from(past).unwrap_or(u64::MAX));
    }

    pub(crate) fn push(&mut self, event: Event) {
        if self.queue.len() >= self.room {
            self.queue.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.queue.push_back(event);
    }

    /// Count `dropped` events lost before they reached this queue.
    pub(crate) fn count_dropped(&mut self, dropped: u64) {
        self.dropped = self.dropped.saturating_add(dropped);
    }

    pub(crate) fn take(&mut self) -> (Vec<Event>, u64) {
        (
            self.queue.drain(..).collect(),
            std::mem::take(&mut self.dropped),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A call that timed out may be asked again exactly when it repeats (ADR-0421 §4): a read and
    /// a build status, which sets, go again; a start, a stop and an act are reported
    /// `may_have_run`.
    #[test]
    fn a_timed_out_call_is_resent_only_when_it_repeats() {
        let window = json!("w1");
        let cases = [
            ("window.snapshot", json!({ "window": window }), true),
            (
                "overlay.show_build_status",
                json!({ "window": window, "state": "building" }),
                true,
            ),
            (
                "perf.read",
                json!({ "window": window, "journal": "work" }),
                true,
            ),
            ("perf.start", json!({ "window": window }), false),
            ("perf.stop", json!({ "window": window }), false),
            (
                "recording.start",
                json!({ "window": window, "layers": ["input"] }),
                false,
            ),
            (
                "recording.stop",
                json!({ "window": window, "recording": 1 }),
                false,
            ),
            (
                "events.subscribe",
                json!({ "events": [{ "event": "window.frame", "window": window }] }),
                false,
            ),
            (
                "events.unsubscribe",
                json!({ "window": window, "subscription": 1 }),
                false,
            ),
            (
                "clock.set",
                json!({ "window": window, "request": { "step_ms": 16 } }),
                false,
            ),
            ("no.such_method", json!({}), false),
        ];
        for (method, params, again) in cases {
            let call = Call {
                method,
                repeats: call_repeats(method, &params),
                params,
                budget: Duration::from_millis(5),
                interrupts: Vec::new(),
                outlasts_interrupts: false,
                queued: None,
            };
            let Error::Timeout {
                effect: ran, retry, ..
            } = unanswered(&call)
            else {
                panic!("a timeout answers Error::Timeout");
            };
            assert_eq!(
                (ran.is_some(), retry),
                (!again, if again { Retry::Soon } else { Retry::Never }),
                "{method}"
            );
        }
    }
}
