//! What each method the agent serves does: parse its typed parameters, ask the window's owner,
//! and write the typed output once the owner answers.
//!
//! A window method ([`WindowMethod`]) takes one route, generated from the protocol's table: its
//! parameters name the window it asks, through the seam's one call, and the owner answers with
//! the method's output or the protocol's error object. The app's own methods (`window.list`,
//! `events.*`) are answered here.
//!
//! Nothing here waits. A request [starts](start) at once and is then [polled](Running::poll)
//! until its answer comes or its deadline passes; the waker a poll registers is woken when the
//! owner answers.

// Every refusal here becomes the reply line itself, written once per request, so the error
// object is returned by value: boxing it would add an allocation to each refusal to save a copy
// of a few hundred bytes. The lint fires only where `ErrorObject` is over its size limit.
#![cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::result_large_err,
        reason = "an error object is the reply, returned once per request"
    )
)]

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::task::Waker;
use std::time::Duration;

use flui_protocol::input_recording::Row;
use flui_protocol::method::{
    Addressed, ElementDoubleTap, ElementDragTo, ElementFling, ElementLongPress, ElementPinch,
    ElementPressKeys, ElementScrollUntilVisible, ElementSwipe, ElementTap, ElementTypeText,
    EventsSubscribe, EventsUnsubscribe, InputInject, InputReleaseActions, Method, PerfStart,
    PerfStop, RecordingStart, RecordingStop, WindowList, WindowMethod,
};
use flui_protocol::{
    act::Effect, act::EffectKind, envelope::RequestId, error::ErrorCode, error::ErrorObject,
    error::HandleKind, error::Retry, events::Event, events::EventFilter, events::EventName,
    events::Subscription, method::METHODS, method::MethodRow, method::ServedBy,
    record::RecordEvent, record::RecordParams, record::RecordSummary, record::Recording,
    session::ClientRole, tree::WindowId, window::Windows,
};
use flui_protocol::{native_recording, record::RecordNativeEvent, record::RecordRow};
use flui_view::dev_agent::{AgentAnswer, AgentEvents, AgentRecording, AgentWindow, InputLease};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use web_time::Instant;

use super::process_events::{Cursor, ProcessEvents};
use super::registry::{Lookup, Registry};
use super::service::Shared;

/// The methods the app answers itself, not one of its windows.
const APPS_OWN: &[&str] = &[
    EventsSubscribe::NAME,
    EventsUnsubscribe::NAME,
    RecordingStart::NAME,
    RecordingStop::NAME,
    WindowList::NAME,
];

/// Whether the agent answers `method`: one of the app's own, or a window method this build's
/// windows answer.
pub(super) fn serves(method: &MethodRow) -> bool {
    method.served_by == ServedBy::Agent
        && (APPS_OWN.contains(&method.name) || crate::ui_runtime::window_answers(method.name))
}

/// Whether a connection admitted as `role` may call `method`: the driver anything, an observer
/// what reads and what only annotates the windows, never what changes the app (ADR-0288 §8,
/// ADR-0395).
///
/// An annotating method is served from what the development tools draw over a window and
/// nothing else (the `Annotate` path of `ui_runtime::agent_serve`), so an observer that calls one
/// reaches no state of the app.
pub(super) fn may_call(role: ClientRole, method: &MethodRow) -> bool {
    role.may_call(method.effect)
}

/// The methods the agent answers a connection admitted as `role`, by wire name, in table order.
pub(super) fn served(role: ClientRole) -> Vec<String> {
    METHODS
        .iter()
        .filter(|method| serves(method) && may_call(role, method))
        .map(|method| method.name.to_owned())
        .collect()
}

/// `method` changes the app, and the connection only observes.
pub(super) fn not_driver(method: &MethodRow) -> ErrorObject {
    ErrorObject::new(
        ErrorCode::NotDriver,
        format!(
            "{} changes the app, and this connection observes: only the app's driver acts",
            method.name
        ),
    )
}

/// `method` is in the table but not answered here: by another side, or not yet by this agent.
pub(super) fn not_supported(method: &MethodRow) -> ErrorObject {
    let mut error = ErrorObject::new(
        ErrorCode::NotSupported,
        format!("this app's agent does not answer {}", method.name),
    );
    error.capability = Some(method.name.to_owned());
    error
}

/// A request admitted to a conversation, waiting for its turn.
pub(super) struct Admitted {
    pub(super) id: RequestId,
    pub(super) method: &'static MethodRow,
    pub(super) params: Value,
}

/// The request a conversation runs: started, and answered once [`Self::poll`] says so.
pub(super) struct Running {
    pub(super) id: RequestId,
    pub(super) method: &'static MethodRow,
    pub(super) started: Instant,
    /// When it answers `timeout`; `None` waits without a deadline.
    pub(super) deadline: Option<Instant>,
    work: Work,
}

enum Work {
    /// Answered when it started.
    Done(Option<Result<Value, ErrorObject>>),
    /// A window method, waiting for the window's answer.
    Window(Box<dyn WindowAnswer>),
    /// A subscription, waiting for a stream of each window.
    Subscribe(Subscribing),
    /// A recording, waiting for the window's owner to start it.
    Record(Starting),
    /// A recording asked to stop, waiting for its `end` row to be taken.
    Stop(u64),
}

impl Running {
    /// Its answer, once the owner gave it or the deadline passed; `None` while it waits, with
    /// `waker` registered to be woken when the owner answers.
    pub(super) fn poll(
        &mut self,
        subscriptions: &mut Subscriptions,
        recordings: &mut Recordings,
        now: Instant,
        waker: &Waker,
    ) -> Option<Result<Value, ErrorObject>> {
        let answered = match &mut self.work {
            Work::Done(outcome) => outcome.take(),
            Work::Window(answer) => answer.poll(waker),
            Work::Subscribe(subscribing) => subscribing.poll(subscriptions, waker),
            Work::Record(starting) => starting.poll(recordings, waker),
            Work::Stop(recording) => recordings.stopped(*recording),
        };
        if answered.is_some() {
            return answered;
        }
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            // Dropping the work drops its answers: the owner forgets a request it holds.
            self.work = Work::Done(None);
            return Some(Err(timed_out(self.method)));
        }
        None
    }
}

/// What a timeout answers: the `may_have_run` effect for a method that changes the app, which is
/// still queued, and retry `soon` for one that only reads or only annotates.
///
/// An annotating method is answered as a read: it is still queued and runs at the owner's next
/// drain, and a resend runs it once more, which shows what it showed. The window keeps only the
/// last annotation it took (`overlay.show_build_status` replaces the report shown), and the conversation runs
/// its requests in order, so the resend cannot put an older report over a newer one the client
/// sends after it.
fn timed_out(method: &MethodRow) -> ErrorObject {
    if method.effect.changes_app() {
        ErrorObject::new(
            ErrorCode::Timeout,
            "the window did not answer in time; the request is still queued",
        )
        .retry(Retry::Never)
        .effect(Effect::new(EffectKind::MayHaveRun))
    } else {
        ErrorObject::new(ErrorCode::Timeout, "the window did not answer in time").retry(Retry::Soon)
    }
}

/// Start `admitted` at `now`.
pub(super) fn start(
    shared: &Shared,
    subscriptions: &mut Subscriptions,
    recordings: &mut Recordings,
    leases: &mut Leases,
    admitted: Admitted,
    now: Instant,
) -> Running {
    let Admitted { id, method, params } = admitted;
    let (work, holds_for) = match method.name {
        WindowList::NAME => done(serve::<WindowList>(params, |_| {
            Ok(Windows::new(shared.registry.list()))
        })),
        EventsUnsubscribe::NAME => done(serve::<EventsUnsubscribe>(params, |params| {
            subscriptions.remove(params.subscription)
        })),
        EventsSubscribe::NAME => match parse::<EventsSubscribe>(params) {
            Ok(params) => (
                subscribe(shared, subscriptions, params.events),
                Duration::ZERO,
            ),
            Err(error) => done(Err(error)),
        },
        RecordingStart::NAME => match parse::<RecordingStart>(params) {
            Ok(params) => (record(shared, recordings, params), Duration::ZERO),
            Err(error) => done(Err(error)),
        },
        RecordingStop::NAME => match parse::<RecordingStop>(params) {
            Ok(params) => match recordings.stop(params.recording) {
                Ok(()) => (Work::Stop(params.recording), Duration::ZERO),
                Err(error) => done(Err(error)),
            },
            Err(error) => done(Err(error)),
        },
        _ => window_route(shared, leases, method, params)
            .unwrap_or_else(|| done(Err(not_supported(method)))),
    };
    // A timeout too long to reach is no deadline at all.
    let deadline = now.checked_add(shared.limits.reply_timeout.saturating_add(holds_for));
    Running {
        id,
        method,
        started: now,
        deadline,
        work,
    }
}

fn done(outcome: Result<Value, ErrorObject>) -> (Work, Duration) {
    (Work::Done(Some(outcome)), Duration::ZERO)
}

/// The window methods asked through the connection's input lease on the window: the ones whose
/// effect stays the connection's (synthetic input it holds, a perf span it started), so it goes
/// with the connection (ADR-0400 §2). A perf span is the caller's whose lease it was asked
/// through, and the window refuses `perf.*` asked through none, so an observer's `perf.start`
/// takes a lease too: it holds no input, since an observer may call nothing that injects.
/// `element.scroll_into_view` is a semantics action and holds nothing.
/// `contracts/agent_gestures.rs` sends every gesture over the wire through it, and
/// `contracts/agent_perf.rs` the spans of two connections.
const LEASED: &[&str] = &[
    InputInject::NAME,
    InputReleaseActions::NAME,
    PerfStart::NAME,
    PerfStop::NAME,
    ElementDoubleTap::NAME,
    ElementDragTo::NAME,
    ElementFling::NAME,
    ElementLongPress::NAME,
    ElementPinch::NAME,
    ElementPressKeys::NAME,
    ElementScrollUntilVisible::NAME,
    ElementSwipe::NAME,
    ElementTap::NAME,
    ElementTypeText::NAME,
];

/// Whether the window method `name` is asked through the connection's lease ([`LEASED`]).
fn through_lease(name: &str) -> bool {
    LEASED.contains(&name)
}

/// Start a window method: the route generated for each one the table declares. Synthetic input
/// and the gestures that make it are asked through the connection's lease on the window
/// ([`Leases`], [`LEASED`]).
fn window_route(
    shared: &Shared,
    leases: &mut Leases,
    method: &MethodRow,
    params: Value,
) -> Option<(Work, Duration)> {
    let leased = through_lease(method.name);
    macro_rules! routes {
        ($($ty:ident = $name:literal, $effect:ident, $tier:ident, $params:ty => $output:ty;)+) => {
            match method.name {
                $($name => Some(ask::<flui_protocol::method::$ty>(shared, params, |window, params| {
                    if leased {
                        leases.call::<flui_protocol::method::$ty>(window, params)
                    } else {
                        window.call::<flui_protocol::method::$ty>(params)
                    }
                })),)+
                _ => None,
            }
        };
    }
    flui_protocol::for_each_window_method!(routes)
}

/// Ask the window `params` address `M` through `call`: the work that waits for its answer, and
/// how long the window may hold the request past the reply timeout.
fn ask<M: WindowMethod>(
    shared: &Shared,
    params: Value,
    call: impl FnOnce(&AgentWindow, M::Params) -> Result<AgentAnswer<M::Output>, ErrorObject>,
) -> (Work, Duration)
where
    M::Params: DeserializeOwned,
    M::Output: Serialize,
{
    let params = match parse::<M>(params) {
        Ok(params) => params,
        Err(error) => return done(Err(error)),
    };
    let window = match params.window() {
        Some(id) => window(&shared.registry, id),
        None => only_window(&shared.registry),
    };
    let window = match window {
        Ok(window) => window,
        Err(error) => return done(Err(error)),
    };
    let holds_for = params.holds_for();
    match call(&window, params) {
        Ok(answer) => (
            Work::Window(Box::new(Typed::<M> {
                answer,
                _method: PhantomData,
            })),
            holds_for,
        ),
        Err(error) => done(Err(error)),
    }
}

/// A window method's answer, as the JSON value the reply carries.
trait WindowAnswer: Send {
    /// The answer once the owner gave it, registering `waker` while it has not.
    fn poll(&mut self, waker: &Waker) -> Option<Result<Value, ErrorObject>>;
}

struct Typed<M: WindowMethod> {
    answer: AgentAnswer<M::Output>,
    _method: PhantomData<fn() -> M>,
}

impl<M: WindowMethod> WindowAnswer for Typed<M>
where
    M::Output: Serialize,
{
    fn poll(&mut self, waker: &Waker) -> Option<Result<Value, ErrorObject>> {
        // Registered before the answer is looked at, so one sent in between still wakes.
        self.answer.register(waker);
        let outcome = self.answer.try_take()?;
        Some(outcome.and_then(encode::<M>))
    }
}

/// `M`'s parameters, from the request's.
fn parse<M: Method>(params: Value) -> Result<M::Params, ErrorObject>
where
    M::Params: DeserializeOwned,
{
    serde_json::from_value::<M::Params>(params).map_err(|error| {
        ErrorObject::new(
            ErrorCode::InvalidArgument,
            format!("{}'s parameters are malformed: {error}", M::NAME),
        )
    })
}

/// `M`'s output, as the reply carries it.
fn encode<M: Method>(output: M::Output) -> Result<Value, ErrorObject>
where
    M::Output: Serialize,
{
    serde_json::to_value(output).map_err(|_| {
        ErrorObject::new(
            ErrorCode::Platform,
            format!("{}'s answer did not serialize", M::NAME),
        )
    })
}

/// Parse `M`'s parameters, run `body`, and write its output.
fn serve<M: Method>(
    params: Value,
    body: impl FnOnce(M::Params) -> Result<M::Output, ErrorObject>,
) -> Result<Value, ErrorObject>
where
    M::Params: DeserializeOwned,
    M::Output: Serialize,
{
    body(parse::<M>(params)?).and_then(encode::<M>)
}

/// The open window `id` names.
fn window(registry: &Registry, id: WindowId) -> Result<AgentWindow, ErrorObject> {
    match registry.lookup(id) {
        Lookup::Open(window) => Ok(window),
        Lookup::Closed => Err(ErrorObject::new(ErrorCode::Gone, "the window has closed")
            .retry(Retry::Never)
            .handle(HandleKind::Window, id.to_string())),
        Lookup::Unknown => Err(ErrorObject::new(
            ErrorCode::UnknownHandle,
            format!("window {id} was never issued"),
        )
        .handle(HandleKind::Window, id.to_string())),
    }
}

/// The app's only window, for a locator that names none.
fn only_window(registry: &Registry) -> Result<AgentWindow, ErrorObject> {
    match registry.list().as_slice() {
        [only] => window(registry, *only),
        [] => Err(
            ErrorObject::new(ErrorCode::NotFound, "the app has no window open")
                .retry(Retry::WhenAppears),
        ),
        _ => Err(ErrorObject::new(
            ErrorCode::InvalidArgument,
            "the app has several windows; the locator names none",
        )),
    }
}

/// Start `events.subscribe`: ask a stream of every open window, when a filter selects a window's
/// events, and read the application's events from now on, when one selects them.
fn subscribe(shared: &Shared, subscriptions: &Subscriptions, filters: Vec<EventFilter>) -> Work {
    // Refused here, not by the windows: a subscription that asks no window would otherwise
    // stand with nothing to stream.
    if filters.is_empty() {
        return Work::Done(Some(Err(ErrorObject::new(
            ErrorCode::InvalidArgument,
            "a subscription names at least one event",
        ))));
    }
    if subscriptions.live.len() >= shared.limits.subscriptions {
        return Work::Done(Some(Err(ErrorObject::new(
            ErrorCode::Busy,
            format!(
                "a connection holds at most {} subscriptions",
                shared.limits.subscriptions
            ),
        ))));
    }
    let process = selects_process(&filters).then(|| shared.process_events.cursor());
    let mut asked = Vec::new();
    let mut reached = BTreeSet::new();
    let windows = if selects_windows(&filters) {
        shared.registry.list()
    } else {
        Vec::new()
    };
    for id in windows {
        reached.insert(id);
        let Lookup::Open(window) = shared.registry.lookup(id) else {
            continue;
        };
        match window.subscribe(filters.clone()) {
            Ok(answer) => asked.push(answer),
            // A window that closed in between has nothing to stream.
            Err(error) if error.code == ErrorCode::Gone => {}
            Err(error) => return Work::Done(Some(Err(error))),
        }
    }
    Work::Subscribe(Subscribing {
        filters,
        asked,
        streams: Vec::new(),
        reached,
        process,
    })
}

/// Whether `filters` select an event of the application, which no window streams: an
/// `app.reloaded` filter that names no window.
fn selects_process(filters: &[EventFilter]) -> bool {
    filters
        .iter()
        .any(|filter| filter.event == EventName::AppReloaded && filter.window.is_none())
}

/// Whether `filters` select an event a window streams: any filter but an `app.reloaded` one.
fn selects_windows(filters: &[EventFilter]) -> bool {
    filters
        .iter()
        .any(|filter| filter.event != EventName::AppReloaded)
}

/// A subscription waiting for a stream of each window it asked.
struct Subscribing {
    filters: Vec<EventFilter>,
    asked: Vec<AgentAnswer<AgentEvents>>,
    streams: Vec<AgentEvents>,
    reached: BTreeSet<WindowId>,
    /// Where it reads the application's events, taken when the request started.
    process: Option<Cursor>,
}

impl Subscribing {
    /// The subscription's number, registered on `subscriptions`, once every window answered;
    /// the first refusal other than `gone`.
    fn poll(
        &mut self,
        subscriptions: &mut Subscriptions,
        waker: &Waker,
    ) -> Option<Result<Value, ErrorObject>> {
        let mut waiting = Vec::with_capacity(self.asked.len());
        for mut answer in self.asked.drain(..) {
            answer.register(waker);
            match answer.try_take() {
                Some(Ok(stream)) => self.streams.push(stream),
                // A window that closed in between has nothing to stream.
                Some(Err(error)) if error.code == ErrorCode::Gone => {}
                Some(Err(error)) => return Some(Err(error)),
                None => waiting.push(answer),
            }
        }
        self.asked = waiting;
        if !self.asked.is_empty() {
            return None;
        }
        let number = subscriptions.insert(Subscribed {
            filters: std::mem::take(&mut self.filters),
            streams: std::mem::take(&mut self.streams),
            asked: Vec::new(),
            reached: std::mem::take(&mut self.reached),
            process: self.process.take(),
        });
        Some(encode::<EventsSubscribe>(Subscription::new(number)))
    }
}

/// What one drain of a conversation's subscriptions found.
pub(super) struct Drained {
    /// The events the streams held, oldest first per stream.
    pub(super) events: Vec<Event>,
    /// The windows a subscription could not reach for good, and why: traced by the caller.
    pub(super) refused: Vec<(WindowId, ErrorCode)>,
    /// The drain stopped at its room with events still queued.
    pub(super) held: bool,
    /// A window was too busy to give a stream: it is asked again at a later drain.
    pub(super) retry: bool,
}

/// One conversation's event subscriptions.
#[derive(Default)]
pub(super) struct Subscriptions {
    next: u64,
    live: BTreeMap<u64, Subscribed>,
}

/// One subscription: its filters, a stream per window it reaches, windows opened after it was
/// made included, and its place in the application's events when it selects them.
struct Subscribed {
    filters: Vec<EventFilter>,
    streams: Vec<AgentEvents>,
    /// Streams asked of windows opened since, not answered yet.
    asked: Vec<(WindowId, AgentAnswer<AgentEvents>)>,
    /// Every window a stream was asked of, or that has none to give.
    reached: BTreeSet<WindowId>,
    /// Where it reads the application's events; `None` when it selects none.
    process: Option<Cursor>,
}

impl Subscriptions {
    fn insert(&mut self, subscribed: Subscribed) -> u64 {
        self.next += 1;
        self.live.insert(self.next, subscribed);
        self.next
    }

    fn remove(&mut self, subscription: u64) -> Result<flui_protocol::session::Empty, ErrorObject> {
        if self.live.remove(&subscription).is_some() {
            Ok(flui_protocol::session::Empty::default())
        } else {
            Err(ErrorObject::new(
                ErrorCode::UnknownHandle,
                format!("subscription {subscription} is not this connection's"),
            )
            .handle(HandleKind::Subscription, subscription.to_string()))
        }
    }

    /// Up to `room` events the streams and the application's log hold now, taken in turn from
    /// each stream and each subscription's place in the log, oldest first per stream and in the
    /// log; a stream whose window closed is let go once it is read out. Each subscription first
    /// asks a stream of every window opened since it was made, and takes the streams asked
    /// earlier that the owners answered. `waker` is registered with every stream and answer
    /// still waited on; the log wakes the conversation itself.
    pub(super) fn drain(
        &mut self,
        registry: &Registry,
        process_events: &ProcessEvents,
        room: usize,
        waker: &Waker,
    ) -> Drained {
        let mut drained = Drained {
            events: Vec::new(),
            refused: Vec::new(),
            held: false,
            retry: false,
        };
        if self.live.is_empty() {
            return drained;
        }
        let windows = registry.list();
        for subscribed in self.live.values_mut() {
            subscribed.reach(&windows, registry, &mut drained, waker);
            for stream in &mut subscribed.streams {
                // Registered before the stream is read, so an event queued in between wakes.
                stream.register(waker);
            }
        }
        let mut taken = true;
        'drain: while taken {
            taken = false;
            for subscribed in self.live.values_mut() {
                for stream in &mut subscribed.streams {
                    if drained.events.len() >= room {
                        drained.held = true;
                        break 'drain;
                    }
                    if let Some(event) = stream.try_next() {
                        drained.events.push(event);
                        taken = true;
                    }
                }
                if let Some(cursor) = &mut subscribed.process {
                    if drained.events.len() >= room {
                        // Held only for an event that waits, so a full connection does not keep
                        // polling for a log it has read out.
                        drained.held |= process_events.pending(*cursor);
                        break 'drain;
                    }
                    if let Some(event) = process_events.next(cursor) {
                        drained.events.push(event);
                        taken = true;
                    }
                }
            }
        }
        for subscribed in self.live.values_mut() {
            subscribed.streams.retain(|stream| !stream.is_finished());
        }
        drained
    }
}

impl Subscribed {
    /// Asks a stream of every window not reached yet, and takes the streams the owners
    /// answered. A window whose owner was busy (a full inbox, its subscriptions at their cap)
    /// is asked again at the next drain; one that closed, or refused for good, is not.
    fn reach(
        &mut self,
        windows: &[WindowId],
        registry: &Registry,
        drained: &mut Drained,
        waker: &Waker,
    ) {
        // A subscription that selects only the application's events asks no window.
        let windows = if selects_windows(&self.filters) {
            windows
        } else {
            &[]
        };
        for &id in windows {
            if self.reached.contains(&id) {
                continue;
            }
            let Lookup::Open(window) = registry.lookup(id) else {
                self.reached.insert(id);
                continue;
            };
            match window.subscribe(self.filters.clone()) {
                Ok(answer) => {
                    self.reached.insert(id);
                    self.asked.push((id, answer));
                }
                Err(error) if error.retry == Retry::Soon => drained.retry = true,
                Err(error) => {
                    self.reached.insert(id);
                    drained.refused.push((id, error.code));
                }
            }
        }
        let mut waiting = Vec::with_capacity(self.asked.len());
        for (id, mut answer) in self.asked.drain(..) {
            answer.register(waker);
            match answer.try_take() {
                Some(Ok(stream)) => self.streams.push(stream),
                Some(Err(error)) if error.retry == Retry::Soon => {
                    self.reached.remove(&id);
                    drained.retry = true;
                }
                // The window closed in between, or refused for good.
                Some(Err(error)) => {
                    if error.code != ErrorCode::Gone {
                        drained.refused.push((id, error.code));
                    }
                }
                None => waiting.push((id, answer)),
            }
        }
        self.asked = waiting;
    }
}

/// Start `recording.start`: ask the window `params` name (the only one when they name none) for a
/// recording of its runtime.
fn record(shared: &Shared, recordings: &Recordings, params: RecordParams) -> Work {
    if recordings.live.len() >= shared.limits.recordings {
        return Work::Done(Some(Err(ErrorObject::new(
            ErrorCode::Busy,
            format!(
                "a connection holds at most {} recordings; stop one first",
                shared.limits.recordings
            ),
        ))));
    }
    let window = match params.window {
        Some(id) => window(&shared.registry, id),
        None => only_window(&shared.registry),
    };
    let window = match window {
        Ok(window) => window,
        Err(error) => return Work::Done(Some(Err(error))),
    };
    match window.record(params) {
        Ok(answer) => Work::Record(Starting {
            window: window.id(),
            answer,
        }),
        Err(error) => Work::Done(Some(Err(error))),
    }
}

/// A recording waiting for the window's owner to start it.
struct Starting {
    window: WindowId,
    answer: AgentAnswer<AgentRecording>,
}

impl Starting {
    /// The recording's number and first line, registered on `recordings`, once the owner
    /// started it; the owner's refusal.
    fn poll(
        &mut self,
        recordings: &mut Recordings,
        waker: &Waker,
    ) -> Option<Result<Value, ErrorObject>> {
        // Registered before the answer is looked at, so one sent in between still wakes.
        self.answer.register(waker);
        let recording = match self.answer.try_take()? {
            Ok(recording) => recording,
            Err(error) => return Some(Err(error)),
        };
        let header = recording.header().clone();
        let number = recordings.insert(self.window, recording);
        Some(encode::<RecordingStart>(Recording::new(number, header)))
    }
}

/// One conversation's recordings, numbered from 1 in the order they started. Their rows go out
/// as `recording.row` events, to this conversation only; one that ended is held with what it came to
/// until `recording.stop` names it or the conversation ends.
#[derive(Default)]
pub(super) struct Recordings {
    next: u64,
    live: BTreeMap<u64, Recorded>,
}

/// One recording a conversation holds.
struct Recorded {
    /// The window it was started on.
    window: WindowId,
    /// `None` once its last row was taken.
    recording: Option<AgentRecording>,
    /// What it came to so far.
    summary: RecordSummary,
}

impl Recorded {
    /// Count `row` in the summary.
    fn count(&mut self, row: &RecordRow) {
        match row {
            RecordRow::Input(Row::Gap { rows }) => {
                self.summary.lost_rows = self.summary.lost_rows.saturating_add(*rows);
            }
            // The `end` row counts every input row the recording lost.
            RecordRow::Input(Row::End { lost_rows }) => {
                self.summary.lost_rows = *lost_rows;
                self.summary.complete = true;
            }
            RecordRow::Input(_) => self.summary.rows = self.summary.rows.saturating_add(1),
            RecordRow::Native {
                line: native_recording::Line::Gap { rows },
                ..
            } => {
                self.summary.native_lost_rows = self.summary.native_lost_rows.saturating_add(*rows);
            }
            RecordRow::Native { .. } => {}
        }
    }
}

/// What one drain of a conversation's recordings found.
pub(super) struct DrainedRows {
    /// The rows taken, as `recording.row` events, oldest first per recording.
    pub(super) events: Vec<Event>,
    /// The drain stopped at its room with rows still queued.
    pub(super) held: bool,
    /// A recording's last row was taken: a `recording.stop` waiting on it can be answered.
    pub(super) ended: bool,
}

impl Recordings {
    fn insert(&mut self, window: WindowId, recording: AgentRecording) -> u64 {
        self.next += 1;
        self.live.insert(
            self.next,
            Recorded {
                window,
                recording: Some(recording),
                summary: RecordSummary::default(),
            },
        );
        self.next
    }

    /// Ask recording `number` to end; its `end` row follows the rows recorded before.
    fn stop(&mut self, number: u64) -> Result<(), ErrorObject> {
        let recorded = self.live.get_mut(&number).ok_or_else(|| {
            ErrorObject::new(
                ErrorCode::UnknownHandle,
                format!("recording {number} is not this connection's"),
            )
            .handle(HandleKind::Recording, number.to_string())
        })?;
        if let Some(recording) = &mut recorded.recording {
            recording.stop();
        }
        Ok(())
    }

    /// What recording `number` came to, once its last row was taken; it is let go then.
    fn stopped(&mut self, number: u64) -> Option<Result<Value, ErrorObject>> {
        let Entry::Occupied(recorded) = self.live.entry(number) else {
            return Some(Err(ErrorObject::new(
                ErrorCode::UnknownHandle,
                format!("recording {number} is not this connection's"),
            )
            .handle(HandleKind::Recording, number.to_string())));
        };
        if recorded.get().recording.is_some() {
            return None;
        }
        Some(encode::<RecordingStop>(recorded.remove().summary))
    }

    /// Up to `room` rows the recordings hold now, taken in turn from each and oldest first per
    /// recording, as `recording.row` events. `waker` is registered with every recording still running.
    pub(super) fn drain(&mut self, room: usize, waker: &Waker) -> DrainedRows {
        let mut drained = DrainedRows {
            events: Vec::new(),
            held: false,
            ended: false,
        };
        for recorded in self.live.values_mut() {
            if let Some(recording) = &mut recorded.recording {
                // Registered before the recording is read, so a row queued in between wakes.
                recording.register(waker);
            }
        }
        let mut taken = true;
        while taken {
            taken = false;
            for (&number, recorded) in &mut self.live {
                let Some(recording) = &mut recorded.recording else {
                    continue;
                };
                if drained.events.len() >= room {
                    drained.held = true;
                    break;
                }
                if let Some(row) = recording.try_next() {
                    recorded.count(&row);
                    drained.events.push(match row {
                        RecordRow::Native { stream, line } => Event::RecordingNativeLine(Box::new(
                            RecordNativeEvent::new(number, recorded.window, stream, line),
                        )),
                        RecordRow::Input(row) => Event::RecordingRow(Box::new(RecordEvent::new(
                            number,
                            recorded.window,
                            row,
                        ))),
                    });
                    taken = true;
                }
            }
            if drained.held {
                break;
            }
        }
        for recorded in self.live.values_mut() {
            if recorded
                .recording
                .as_ref()
                .is_some_and(AgentRecording::is_finished)
            {
                recorded.recording = None;
                drained.ended = true;
            }
        }
        drained
    }
}

/// The input leases one connection holds, one per window it injected into: what its input holds
/// stays the connection's, and is let go when the connection goes and they are dropped.
#[derive(Default)]
pub(super) struct Leases(BTreeMap<WindowId, InputLease>);

impl Leases {
    /// Ask `window` `M` through the connection's lease on it, taken on first use; taking one lets
    /// go the leases on windows that have closed since.
    fn call<M: WindowMethod>(
        &mut self,
        window: &AgentWindow,
        params: M::Params,
    ) -> Result<AgentAnswer<M::Output>, ErrorObject> {
        if !self.0.contains_key(&window.id()) {
            self.0.retain(|_, lease| lease.is_open());
        }
        let lease = match self.0.entry(window.id()) {
            Entry::Occupied(held) => held.into_mut(),
            Entry::Vacant(free) => {
                let lease = window.input_lease()?;
                free.insert(lease)
            }
        };
        lease.call::<M>(params)
    }
}

#[cfg(test)]
mod tests {
    use flui_protocol::method::{
        ElementActionability, ElementDoubleTap, ElementDragTo, ElementFling, ElementLongPress,
        ElementPerformAction, ElementPinch, ElementPressKeys, ElementScrollIntoView,
        ElementScrollUntilVisible, ElementSwipe, ElementTap, ElementTypeText, InputInject,
        InputReleaseActions, PerfStart, PerfStop,
    };
    use flui_protocol::method::{METHODS, Method, MethodEffect, ServedBy};
    use flui_protocol::session::ClientRole;

    use super::{may_call, through_lease};

    /// The window methods the dispatcher asks through the connection's lease are exactly those
    /// whose effect stays the connection's: each that may inject synthetic input, and a perf span.
    /// A semantics action holds nothing, and a read never goes through it. Fails when an entry
    /// leaves the lease's list, or when the table gains an acting `element.*` method this table
    /// does not name.
    #[test]
    fn the_dispatcher_asks_through_the_lease_what_stays_the_connections() {
        let leased = [
            InputInject::NAME,
            InputReleaseActions::NAME,
            PerfStart::NAME,
            PerfStop::NAME,
            ElementDoubleTap::NAME,
            ElementDragTo::NAME,
            ElementFling::NAME,
            ElementLongPress::NAME,
            ElementPinch::NAME,
            ElementPressKeys::NAME,
            ElementScrollUntilVisible::NAME,
            ElementSwipe::NAME,
            ElementTap::NAME,
            ElementTypeText::NAME,
        ];
        let not_leased = [
            ElementScrollIntoView::NAME,
            ElementPerformAction::NAME,
            ElementActionability::NAME,
        ];
        for name in leased {
            assert!(through_lease(name), "{name} goes through the lease");
        }
        for name in not_leased {
            assert!(!through_lease(name), "{name} does not");
        }
        for method in METHODS
            .iter()
            .filter(|method| method.served_by == ServedBy::Agent)
        {
            if method.name.starts_with("element.") && method.effect.changes_app() {
                assert!(
                    leased.contains(&method.name) || not_leased.contains(&method.name),
                    "{} is named by this table",
                    method.name
                );
            }
            if !leased.contains(&method.name) {
                assert!(!through_lease(method.name), "{} does not", method.name);
            }
        }
    }

    /// Over every method of the table, an observer may call exactly those that read or only
    /// annotate, and the driver every one. Fails if an observer is let act, or refused an
    /// annotation.
    #[test]
    fn an_observer_may_call_what_reads_or_annotates_and_nothing_else() {
        for method in METHODS {
            let observes = matches!(
                method.effect,
                MethodEffect::ReadOnly | MethodEffect::Annotates
            );
            assert_eq!(
                may_call(ClientRole::Observer, method),
                observes,
                "{} ({:?})",
                method.name,
                method.effect
            );
            assert!(may_call(ClientRole::Driver, method), "{}", method.name);
        }
        assert!(
            METHODS
                .iter()
                .any(|method| method.effect == MethodEffect::Annotates),
            "the table holds an annotating method for the rule to cover"
        );
    }
}
