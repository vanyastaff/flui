//! What each method the agent serves does: parse its typed parameters, ask the window's owner
//! through the conversation's lease on it, and write the typed output once the owner answers.
//!
//! A window method ([`WindowMethod`]) takes one route, generated from the protocol's table: its
//! parameters name the window it asks, and it is asked through the conversation's one lease on
//! that window ([`Leases`], ADR-0421 §1), opened in the conversation's role on the window's
//! first call. What the call leaves (held input, a clock rate, who answers the dialogs, the emulated
//! preferences, a perf span, a recording, the build status, a
//! subscription) is a hold of that lease, and goes when the lease ends. The app's own methods
//! (`app.trail`, `window.list`) and the subscriptions to the app's events (`app.reloaded`) are
//! answered here:
//! an app subscription is a cursor on the service's log, held by the conversation
//! ([`AppSubscriptions`]).
//!
//! Nothing here waits. A request [starts](start) at once and is then [polled](Running::poll)
//! until its answer comes or its deadline passes; the waker a poll registers is woken when the
//! owner answers.

use std::collections::BTreeMap;
use std::task::Waker;
use std::time::Duration;

use flui_foundation::CreationSite;
use flui_protocol::app::{AppMemoryReading, HeapReading};
use flui_protocol::method::{
    AppBuild, AppConfig, AppMemory, AppTrail, EventsSubscribe, EventsUnsubscribe, Method,
    SessionHolds, TargetsWindow, WindowList, WindowMethod, WindowRenderedScreenshot,
    WindowScreenshot,
};
use flui_protocol::{
    act::Effect, act::EffectKind, envelope::RequestId, error::ErrorCode, error::ErrorObject,
    error::HandleKind, error::Retry, events::Event, events::EventFilter, events::EventName,
    events::Subscription, events::SubscriptionNumber, method::METHODS, method::MethodRow,
    method::ServedBy, session::ClientRole, session::Empty, session::Holds, session::WindowHolds,
    tree::WindowId,
};
use flui_view::dev_agent::{AgentAnswer, AgentWindow, QueuedCall, WindowLease, Withdrawal};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use web_time::Instant;

use super::payload::{Payloads, RequestAnswer, capture};
use super::process_events::{Cursor, ProcessEvents};
use super::registry::{Lookup, Registry};
use super::service::Shared;

/// The methods the conversation answers itself, not through one window's lease: the app's build,
/// the memory it holds,
/// the code of it that ran, which needs no turn of the windows' owner (ADR-0496), its windows, and
/// what its leases hold, which it asks of each. `app.config` is one more, where the host handed
/// the service a configuration.
const APPS_OWN: &[&str] = &[
    AppBuild::NAME,
    AppMemory::NAME,
    AppTrail::NAME,
    SessionHolds::NAME,
    WindowList::NAME,
];

/// Whether the agent answers `method`: the app's own, or a window method this build's windows
/// answer (`window.screenshot` only when the host draws pixels, ADR-0472 §4, and `app.config` only
/// when it handed a configuration, ADR-0403 §6).
pub(super) fn serves(shared: &Shared, method: &MethodRow) -> bool {
    if method.served_by != ServedBy::Agent {
        return false;
    }
    if method.name == WindowScreenshot::NAME {
        return shared.serves_window_screenshot;
    }
    if method.name == AppTrail::NAME {
        // A build that keeps no creation sites records nothing to answer.
        return CreationSite::KEPT;
    }
    if method.name == AppConfig::NAME {
        return shared.description.has_config();
    }
    APPS_OWN.contains(&method.name) || crate::ui_runtime::window_answers(method.name)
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
pub(super) fn served(shared: &Shared, role: ClientRole) -> Vec<String> {
    METHODS
        .iter()
        .filter(|method| serves(shared, method) && may_call(role, method))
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
pub(super) struct AdmittedRequest {
    pub(super) id: RequestId,
    pub(super) method: &'static MethodRow,
    /// Whether its client is told once it is queued.
    pub(super) tells_queued: bool,
    pub(super) params: Value,
}

/// The request a conversation runs: started, and answered once [`Self::poll`] says so.
pub(super) struct Running {
    pub(super) id: RequestId,
    pub(super) method: &'static MethodRow,
    pub(super) started: Instant,
    /// When it is withdrawn unless its window's owner opened the lease it goes through by then: what the
    /// window may hold it for counts from there. `None` waits without a deadline.
    queued_by: Option<Instant>,
    /// When it is withdrawn once it went to the window; `None` waits without a deadline.
    answered_by: Option<Instant>,
    /// The window it was asked of: every line that window's lease stream holds when the answer
    /// comes goes out before the answer, so a recording's `end` row precedes the answer to the
    /// `recording.stop` that wrote it.
    pub(super) window: Option<WindowId>,
    /// Whether the call may be sent again when its answer does not arrive ([`Method::repeats`]).
    repeats: bool,
    /// Whether its client withdrew it.
    is_cancelled: bool,
    /// Whether its client is still to be told that it is queued.
    tells_queued: bool,
    work: Work,
    /// What it left queued with the windows' owner when it was withdrawn.
    pub(super) left: Withdrawn,
}

/// The calls of a withdrawn request that wait in the inbox of the windows' owner.
#[derive(Default)]
pub(super) struct Withdrawn(Vec<QueuedCall>);

impl Withdrawn {
    /// Whether the owner has yet to pass over one of them. The request keeps its place in the
    /// conversation until then, so a client that asks and withdraws in a loop fills no inbox.
    pub(super) fn is_queued(&self) -> bool {
        self.0.iter().any(QueuedCall::is_queued)
    }
}

enum Work {
    /// Answered when it started.
    Done(Option<Result<RequestAnswer, ErrorObject>>),
    /// A window method, waiting for the conversation's lease on the window and then for the
    /// window's answer.
    Window(Box<dyn WindowAnswer>),
    /// `session.holds`, waiting for each window's answer through the conversation's lease on it.
    Holds(HoldsAsked),
}

/// Why a conversation waits for a request's answer no longer.
#[derive(Clone, Copy)]
enum Why {
    /// Its budget ran out.
    OutOfTime,
    /// Its client withdrew it.
    Cancelled,
}

impl Running {
    /// Its client waits for it no longer: the next poll withdraws it, unless its answer has come.
    pub(super) fn cancel(&mut self) {
        self.is_cancelled = true;
    }

    /// Whether its client withdrew it.
    pub(super) const fn is_cancelled(&self) -> bool {
        self.is_cancelled
    }

    /// Whether its client is told now that it stands in the inbox of its window's owner: once, and only
    /// where it asked for that. The inbox is the owner's one queue, so what any conversation sends there
    /// from here on is taken after it.
    pub(super) fn tells_queued(&mut self) -> bool {
        let is_queued = matches!(&self.work, Work::Window(answer) if answer.is_sent());
        self.tells_queued && is_queued && {
            self.tells_queued = false;
            true
        }
    }

    /// When it is withdrawn as things stand. A window whose owner takes no turn refuses a wait of an hour as
    /// soon as any other request, so those who come after it are not held up for the hour.
    pub(super) fn deadline(&self) -> Option<Instant> {
        match &self.work {
            Work::Window(answer) if !answer.is_sent() => self.queued_by,
            _ => self.answered_by,
        }
    }

    /// Its answer, once the owner gave it, or its withdrawal's, once its client withdrew it or its
    /// deadline passed; `None` while it waits, with `waker` registered to be woken when the owner
    /// answers.
    pub(super) fn poll(
        &mut self,
        leases: &mut Leases,
        payloads: &mut Payloads,
        now: Instant,
        waker: &Waker,
    ) -> Option<Result<RequestAnswer, ErrorObject>> {
        let why = if self.is_cancelled {
            Some(Why::Cancelled)
        } else if self.deadline().is_some_and(|deadline| now >= deadline) {
            Some(Why::OutOfTime)
        } else {
            None
        };
        let request_answer = match &mut self.work {
            Work::Done(outcome) => outcome.take(),
            // Its lease may have come meanwhile: nothing is sent that nobody waits for.
            Work::Window(answer) if why.is_some() && !answer.is_sent() => None,
            Work::Window(answer) => answer.poll(leases, payloads, waker),
            Work::Holds(asked) => asked
                .poll(leases, waker)
                .map(|holds| holds.map(RequestAnswer::from)),
        };
        if request_answer.is_some() {
            return request_answer;
        }
        let why = why?;
        let was_taken = self.withdraw(leases);
        Some(Err(let_go(why, was_taken, self.repeats)))
    }

    /// Withdraws what it asked of the windows; whether an owner had taken any of it.
    pub(super) fn withdraw(&mut self, leases: &mut Leases) -> bool {
        match std::mem::replace(&mut self.work, Work::Done(None)) {
            Work::Done(_) => false,
            // A lease it waited on stays the conversation's.
            Work::Holds(asked) => {
                let mut was_taken = !asked.answered.is_empty();
                for ask in asked.asked.into_values() {
                    match ask.withdraw() {
                        Withdrawal::Taken => was_taken = true,
                        Withdrawal::Unrun(queued) => self.left.0.push(queued),
                    }
                }
                was_taken
            }
            Work::Window(answer) => match answer.withdraw() {
                Some(Withdrawal::Taken) => true,
                Some(Withdrawal::Unrun(queued)) => {
                    self.left.0.push(queued);
                    false
                }
                // The lease it waited on is withdrawn with it: a refusal meant for this request is
                // never handed to the next, which asks for the lease again.
                None => {
                    let opening = self
                        .window
                        .and_then(|window| leases.withdraw_opening(window));
                    self.left.0.extend(opening);
                    false
                }
            },
        }
    }
}

/// What a request that was withdrawn answers (ADR-0421 §4). One its window had not taken never
/// runs, whatever it asks, and is retried `soon`. Of those the window had taken, a call that
/// [repeats](Method::repeats) is retried `soon`, and any other answers the `may_have_run` effect
/// with retry `never`, so a start is not made twice and a stop's report is not lost to a repeat
/// that finds nothing to stop.
///
/// A build status repeats: the window keeps only the last report it took for the lease
/// (`overlay.show_build_status` sets it), and the conversation runs its requests in order, so the
/// resend cannot put an older report over a newer one the client sends after it.
fn let_go(why: Why, was_taken: bool, repeats: bool) -> ErrorObject {
    let message = match (why, was_taken) {
        (Why::OutOfTime, false) => {
            "the window did not take the request in time; it was withdrawn and never runs"
        }
        (Why::OutOfTime, true) => "the window did not answer in time",
        (Why::Cancelled, false) => "withdrawn before the window took it; it never runs",
        (Why::Cancelled, true) => "withdrawn after the window took it",
    };
    let error = ErrorObject::new(ErrorCode::Timeout, message);
    if was_taken && !repeats {
        error
            .retry(Retry::Never)
            .effect(Effect::new(EffectKind::MayHaveRun))
    } else {
        error.retry(Retry::Soon)
    }
}

/// The answer to a request its client withdrew before its turn came.
pub(super) fn never_started() -> ErrorObject {
    let_go(Why::Cancelled, false, true)
}

/// What the application holds of memory now, as its host reads it.
fn read_memory(shared: &Shared) -> AppMemoryReading {
    AppMemoryReading::new(shared.read_heap.map_or_else(
        || HeapReading::NotMeasured {
            reason: "the host of this application reads no heap".to_owned(),
        },
        |read| read(),
    ))
}

/// Start `admitted_request` at `now`, for a conversation admitted as `role`.
pub(super) fn start(
    shared: &Shared,
    role: ClientRole,
    app: &mut AppSubscriptions,
    leases: &mut Leases,
    admitted_request: AdmittedRequest,
    now: Instant,
) -> Running {
    let AdmittedRequest {
        id,
        method,
        tells_queued,
        params,
    } = admitted_request;
    let route_target = match method.name {
        AppTrail::NAME => RouteTarget::done(serve::<AppTrail>(params, |asked| {
            let trail = shared.registry.trail();
            Ok(trail.map_or_default(|trail| crate::ui_runtime::read_trail(&trail, asked)))
        })),
        AppBuild::NAME => {
            RouteTarget::done(serve::<AppBuild>(params, |_| Ok(shared.description.app())))
        }
        AppConfig::NAME => RouteTarget::done(serve::<AppConfig>(params, |_| {
            shared
                .description
                .config()
                .ok_or_else(|| not_supported(method))
        })),
        AppMemory::NAME => {
            RouteTarget::done(serve::<AppMemory>(params, |_| Ok(read_memory(shared))))
        }
        WindowList::NAME => {
            RouteTarget::done(serve::<WindowList>(params, |_| Ok(shared.registry.list())))
        }
        SessionHolds::NAME => match parse::<SessionHolds>(params) {
            Ok(Empty {}) => RouteTarget {
                work: Work::Holds(HoldsAsked::new(app, leases)),
                holds_for: Duration::ZERO,
                window: None,
                repeats: SessionHolds::repeats(&Empty {}),
            },
            Err(error) => RouteTarget::done(Err(error)),
        },
        EventsSubscribe::NAME => match parse::<EventsSubscribe>(params.clone()) {
            Ok(asked) => match app_events(&asked.events) {
                Ok(true) => RouteTarget::done(app.subscribe(shared)),
                Ok(false) => window_route(shared, role, leases, method, params),
                Err(error) => RouteTarget::done(Err(error)),
            },
            Err(error) => RouteTarget::done(Err(error)),
        },
        EventsUnsubscribe::NAME => match parse::<EventsUnsubscribe>(params.clone()) {
            Ok(asked) if asked.window.is_none() => {
                RouteTarget::done(app.unsubscribe(asked.subscription))
            }
            Ok(_) => window_route(shared, role, leases, method, params),
            Err(error) => RouteTarget::done(Err(error)),
        },
        _ => window_route(shared, role, leases, method, params),
    };
    // A timeout too long to reach is no deadline at all.
    let reply_timeout = shared.limits.reply_timeout;
    let queued_by = now.checked_add(reply_timeout);
    let answered_by = now.checked_add(reply_timeout.saturating_add(route_target.holds_for));
    Running {
        id,
        method,
        started: now,
        queued_by,
        answered_by,
        window: route_target.window,
        repeats: route_target.repeats,
        is_cancelled: false,
        tells_queued,
        work: route_target.work,
        left: Withdrawn::default(),
    }
}

/// Where a request was routed.
struct RouteTarget {
    work: Work,
    /// How long the window may hold it past the reply timeout.
    holds_for: Duration,
    window: Option<WindowId>,
    /// Whether the call it asks repeats ([`Method::repeats`]); a request answered as it starts
    /// never reaches its deadline.
    repeats: bool,
}

impl RouteTarget {
    fn done(outcome: Result<Value, ErrorObject>) -> Self {
        Self {
            work: Work::Done(Some(outcome.map(RequestAnswer::from))),
            holds_for: Duration::ZERO,
            window: None,
            repeats: true,
        }
    }
}

/// Whether `filters` select the app's events, which a conversation reads on its own cursor,
/// rather than one window's; a subscription that mixes the two, or names no event, is refused.
fn app_events(filters: &[EventFilter]) -> Result<bool, ErrorObject> {
    if filters.is_empty() {
        // A subscription that selects nothing would stream nothing, whether or not a window
        // is open to ask.
        return Err(ErrorObject::new(
            ErrorCode::InvalidArgument,
            "a subscription names at least one event",
        ));
    }
    let app = filters
        .iter()
        .filter(|filter| filter.event == EventName::AppReloaded)
        .count();
    if app == 0 {
        return Ok(false);
    }
    if app < filters.len() || filters.iter().any(|filter| filter.window.is_some()) {
        return Err(ErrorObject::new(
            ErrorCode::InvalidArgument,
            "a subscription selects the app's events or one window's, not both",
        ));
    }
    Ok(true)
}

/// Start a window method through the conversation's lease on the window it addresses: the
/// route generated for each one the table declares.
fn window_route(
    shared: &Shared,
    role: ClientRole,
    leases: &mut Leases,
    method: &MethodRow,
    params: Value,
) -> RouteTarget {
    macro_rules! routes {
        ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {
            match method.name {
                WindowScreenshot::NAME => {
                    ask_as_sent::<WindowScreenshot>(shared, role, leases, params, capture)
                }
                WindowRenderedScreenshot::NAME => {
                    ask_as_sent::<WindowRenderedScreenshot>(shared, role, leases, params, capture)
                }
                $($name => ask_as_sent::<flui_protocol::method::$ty>(shared, role, leases, params, plain::<flui_protocol::method::$ty>),)+
                _ => RouteTarget::done(Err(not_supported(method))),
            }
        };
    }
    flui_protocol::for_each_window_method!(routes)
}

/// [`ask`] with the request's parameters as they came.
fn ask_as_sent<M: WindowMethod>(
    shared: &Shared,
    role: ClientRole,
    leases: &mut Leases,
    params: Value,
    finish: Finish<M>,
) -> RouteTarget
where
    M::Params: DeserializeOwned,
    M::Output: Serialize,
{
    match parse::<M>(params) {
        Ok(params) => ask::<M>(shared, role, leases, params, finish),
        Err(error) => RouteTarget::done(Err(error)),
    }
}

/// Ask the window `params` address `M` through the conversation's lease on it: the work that
/// waits for the lease and then for the answer.
fn ask<M: WindowMethod>(
    shared: &Shared,
    role: ClientRole,
    leases: &mut Leases,
    params: M::Params,
    finish: Finish<M>,
) -> RouteTarget
where
    M::Params: DeserializeOwned,
    M::Output: Serialize,
{
    let window = match params.window() {
        Some(id) => window(&shared.registry, id),
        None => only_window(&shared.registry),
    };
    let window = match window {
        Ok(window) => window,
        Err(error) => return RouteTarget::done(Err(error)),
    };
    let holds_for = params.holds_for();
    let repeats = M::repeats(&params);
    if let Err(error) = leases.open(&window, role) {
        return RouteTarget::done(Err(error));
    }
    RouteTarget {
        work: Work::Window(Box::new(LeasedCall::<M> {
            window: window.id(),
            params: Some(params),
            answer: None,
            finish,
        })),
        holds_for,
        window: Some(window.id()),
        repeats,
    }
}

/// A window method's answer, as the JSON value the reply carries.
trait WindowAnswer: Send {
    /// Whether the call went to the window: false while it waits for the lease.
    fn is_sent(&self) -> bool;

    /// Withdraws the call; `None` when it was still waiting for the lease, and was never sent.
    fn withdraw(self: Box<Self>) -> Option<Withdrawal>;

    /// The answer once the owner gave it, registering `waker` while it has not.
    fn poll(
        &mut self,
        leases: &mut Leases,
        payloads: &mut Payloads,
        waker: &Waker,
    ) -> Option<Result<RequestAnswer, ErrorObject>>;
}

/// How a window method's output becomes the answer the conversation writes.
type Finish<M> = fn(<M as Method>::Output, &mut Payloads) -> Result<RequestAnswer, ErrorObject>;

/// A window method asked through the conversation's lease: its parameters until the lease is
/// open, then its answer.
struct LeasedCall<M: WindowMethod> {
    window: WindowId,
    params: Option<M::Params>,
    answer: Option<AgentAnswer<M::Output>>,
    /// What its output becomes as the conversation writes it.
    finish: Finish<M>,
}

impl<M: WindowMethod> WindowAnswer for LeasedCall<M>
where
    M::Output: Serialize,
{
    fn is_sent(&self) -> bool {
        self.answer.is_some()
    }

    fn withdraw(self: Box<Self>) -> Option<Withdrawal> {
        self.answer.map(AgentAnswer::withdraw)
    }

    fn poll(
        &mut self,
        leases: &mut Leases,
        payloads: &mut Payloads,
        waker: &Waker,
    ) -> Option<Result<RequestAnswer, ErrorObject>> {
        if self.answer.is_none() {
            let lease = match leases.ready(self.window, waker)? {
                Ok(lease) => lease,
                Err(error) => return Some(Err(error)),
            };
            let params = self
                .params
                .take()
                .expect("BUG: a leased call is asked once, when its lease is open");
            match lease.call::<M>(params) {
                Ok(answer) => self.answer = Some(answer),
                Err(error) => return Some(Err(error)),
            }
        }
        let answer = self.answer.as_mut()?;
        // Registered before the answer is looked at, so one sent in between still wakes.
        answer.register(waker);
        let outcome = answer.try_take()?;
        Some(outcome.and_then(|output| (self.finish)(output, payloads)))
    }
}

/// `session.holds` asked of each window the conversation holds a lease on (ADR-0421 §6): each
/// window is asked through its lease once the lease is open, and its owner answers in the drain
/// that takes the ask, after every call the lease sent before it; `input_queued` names the input
/// those calls still have to play. A window that closed, or whose owner went, before the ask or
/// while it was asked, is left out: its lease holds nothing. Any other failure, `busy` and a
/// panic while the owner read the record among them, fails the whole answer.
struct HoldsAsked {
    /// The windows whose lease is not open yet, or is open and not asked yet.
    unasked: Vec<WindowId>,
    /// The asks sent, by window.
    asked: BTreeMap<WindowId, AgentAnswer<WindowHolds>>,
    /// The answers taken, by window.
    answered: BTreeMap<WindowId, WindowHolds>,
    /// The conversation's subscriptions to the app's events, read as the request started.
    app_subscriptions: Vec<SubscriptionNumber>,
}

impl HoldsAsked {
    /// The ask of every lease the conversation holds; the leases spent are let go first.
    fn new(app: &AppSubscriptions, leases: &mut Leases) -> Self {
        Self {
            unasked: leases.live_windows(),
            asked: BTreeMap::new(),
            answered: BTreeMap::new(),
            app_subscriptions: app.numbers(),
        }
    }

    /// The answer once every window asked has answered, registering `waker` while one has not.
    fn poll(&mut self, leases: &mut Leases, waker: &Waker) -> Option<Result<Value, ErrorObject>> {
        let mut waiting = Vec::new();
        for window in std::mem::take(&mut self.unasked) {
            let lease = match leases.ready(window, waker) {
                None => {
                    waiting.push(window);
                    continue;
                }
                Some(Ok(lease)) => lease,
                // A lease the window refused, or whose window closed, holds nothing.
                Some(Err(_)) => continue,
            };
            if lease.is_ended() {
                continue;
            }
            match lease.holds() {
                Ok(answer) => {
                    self.asked.insert(window, answer);
                }
                Err(error) if holds_nothing(&error) => {}
                Err(error) => return Some(Err(error)),
            }
        }
        self.unasked = waiting;
        let mut failed = None;
        self.asked.retain(|window, answer| {
            // Registered before the answer is looked at, so one sent in between still wakes.
            answer.register(waker);
            match answer.try_take() {
                None => true,
                Some(Ok(holds)) => {
                    self.answered.insert(*window, holds);
                    false
                }
                // The window closed, or its owner went, while it was asked: its lease ended,
                // holding nothing.
                Some(Err(error)) if holds_nothing(&error) => false,
                Some(Err(error)) => {
                    failed.get_or_insert(error);
                    false
                }
            }
        });
        if let Some(error) = failed {
            return Some(Err(error));
        }
        if !self.unasked.is_empty() || !self.asked.is_empty() {
            return None;
        }
        let windows: Vec<WindowHolds> = std::mem::take(&mut self.answered).into_values().collect();
        let holds = Holds::new(windows, std::mem::take(&mut self.app_subscriptions));
        Some(encode::<SessionHolds>(holds))
    }
}

/// Whether `error`, from a window asked what its lease holds, says the lease holds nothing: the
/// window closed (`gone`), or its owner went without answering (`shutting_down`), which ended
/// every lease of it. The owner answers a panic while it reads the record (`platform`), so a
/// reply dropped unsent means only that the owner went with the ask in its inbox.
fn holds_nothing(error: &ErrorObject) -> bool {
    matches!(error.code, ErrorCode::Gone | ErrorCode::ShuttingDown)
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

/// `M`'s output with nothing following it.
fn plain<M: Method>(output: M::Output, _: &mut Payloads) -> Result<RequestAnswer, ErrorObject>
where
    M::Output: Serialize,
{
    encode::<M>(output).map(RequestAnswer::from)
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
        Lookup::Closed => Err(window_gone(id)),
        Lookup::Unknown => Err(ErrorObject::new(
            ErrorCode::UnknownHandle,
            format!("window {id} was never issued"),
        )
        .handle(HandleKind::Window, id.to_string())),
    }
}

/// What a call on window `id`, which closed, answers.
fn window_gone(id: WindowId) -> ErrorObject {
    ErrorObject::new(ErrorCode::Gone, "the window has closed")
        .retry(Retry::Never)
        .handle(HandleKind::Window, id.to_string())
}

/// The app's only window, for a locator that names none.
fn only_window(registry: &Registry) -> Result<AgentWindow, ErrorObject> {
    match registry.list().windows.as_slice() {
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

/// What one drain of a conversation's streams found.
pub(super) struct DrainOutcome {
    /// The lines taken, oldest first per stream.
    pub(super) events: Vec<Event>,
    /// The drain stopped at its room with lines still queued.
    pub(super) held: bool,
}

/// One conversation's subscriptions to the app's events (`app.reloaded`): a cursor each on the
/// service's log, numbered by the service. They hold nothing in a window, and end with the
/// conversation.
#[derive(Default)]
pub(super) struct AppSubscriptions {
    live: BTreeMap<SubscriptionNumber, Cursor>,
}

impl AppSubscriptions {
    /// The numbers of the conversation's subscriptions to the app's events, in order.
    fn numbers(&self) -> Vec<SubscriptionNumber> {
        self.live.keys().copied().collect()
    }

    /// A subscription reading the app's events from now on, within the conversation's bound.
    fn subscribe(&mut self, shared: &Shared) -> Result<Value, ErrorObject> {
        if self.live.len() >= shared.limits.subscriptions {
            return Err(ErrorObject::new(
                ErrorCode::Busy,
                format!(
                    "a connection holds at most {} subscriptions to the app's events",
                    shared.limits.subscriptions
                ),
            )
            .retry(Retry::Soon));
        }
        let number = shared.app_subscriptions.next().map_err(|_| {
            ErrorObject::new(
                ErrorCode::Busy,
                "the app has given every number a subscription to its events can have",
            )
            .retry(Retry::Never)
        })?;
        let number = SubscriptionNumber::new(number);
        self.live.insert(number, shared.process_events.cursor());
        encode::<EventsSubscribe>(Subscription::new(None, number))
    }

    fn unsubscribe(&mut self, subscription: SubscriptionNumber) -> Result<Value, ErrorObject> {
        if self.live.remove(&subscription).is_some() {
            encode::<EventsUnsubscribe>(Empty::default())
        } else {
            Err(ErrorObject::new(
                ErrorCode::UnknownHandle,
                format!("subscription {subscription} to the app's events is not this connection's"),
            )
            .handle(HandleKind::Subscription, subscription.to_string()))
        }
    }

    /// Up to `room` events of the app's log, taken in turn from each subscription's cursor.
    pub(super) fn drain(&mut self, process_events: &ProcessEvents, room: usize) -> DrainOutcome {
        let mut drain_outcome = DrainOutcome {
            events: Vec::new(),
            held: false,
        };
        let mut taken = true;
        'drain: while taken {
            taken = false;
            for cursor in self.live.values_mut() {
                if drain_outcome.events.len() >= room {
                    // Held only for an event that waits, so a full connection does not keep
                    // polling for a log it has read out.
                    drain_outcome.held |= process_events.pending(*cursor);
                    break 'drain;
                }
                if let Some(event) = process_events.next(cursor) {
                    drain_outcome.events.push(event);
                    taken = true;
                }
            }
        }
        drain_outcome
    }
}

/// The conversation's lease on one window.
enum Slot {
    /// Asked of the window's owner, not answered yet.
    Opening(AgentAnswer<WindowLease>),
    Open(WindowLease),
}

impl Slot {
    /// Whether the lease ended (its window closed) and its stream was read out.
    fn is_spent(&self) -> bool {
        match self {
            Self::Opening(_) => false,
            Self::Open(lease) => lease.is_ended() && lease.stream().is_finished(),
        }
    }
}

/// The leases one conversation holds, one per window it called (ADR-0421 §1): each opened in
/// the conversation's role on the window's first call, and ended when the conversation goes and
/// they are dropped. A lease whose window closed is let go once its stream is read out, and
/// before another is opened.
#[derive(Default)]
pub(super) struct Leases(BTreeMap<WindowId, Slot>);

impl Leases {
    /// The windows whose lease is asked for, or delivered and not ended, in window order; the
    /// leases spent are let go first.
    fn live_windows(&mut self) -> Vec<WindowId> {
        self.0.retain(|_, slot| !slot.is_spent());
        self.0
            .iter()
            .filter(|(_, slot)| !matches!(slot, Slot::Open(lease) if lease.is_ended()))
            .map(|(window, _)| *window)
            .collect()
    }

    /// Ask `window` for a lease in `role`, unless the conversation holds one on it; the leases
    /// of windows that closed are let go first.
    fn open(&mut self, window: &AgentWindow, role: ClientRole) -> Result<(), ErrorObject> {
        let id = window.id();
        if self.0.get(&id).is_some_and(Slot::is_spent) {
            self.0.remove(&id);
        }
        if self.0.contains_key(&id) {
            return Ok(());
        }
        self.0.retain(|_, slot| !slot.is_spent());
        let answer = window.lease(role)?;
        self.0.insert(id, Slot::Opening(answer));
        Ok(())
    }

    /// The lease on `window`, once its owner delivered it; the refusal, which lets the slot go.
    /// `None` while it is asked, with `waker` registered.
    fn ready(
        &mut self,
        window: WindowId,
        waker: &Waker,
    ) -> Option<Result<&WindowLease, ErrorObject>> {
        let Some(slot) = self.0.get_mut(&window) else {
            return Some(Err(window_gone(window)));
        };
        if let Slot::Opening(answer) = slot {
            // Registered before the answer is looked at, so one sent in between still wakes.
            answer.register(waker);
            match answer.try_take()? {
                Ok(lease) => *slot = Slot::Open(lease),
                Err(error) => {
                    self.0.remove(&window);
                    return Some(Err(error));
                }
            }
        }
        match self.0.get(&window) {
            Some(Slot::Open(lease)) => Some(Ok(lease)),
            _ => unreachable!("BUG: the slot was just opened"),
        }
    }

    /// Withdraw the ask for the lease on `window` while it is not delivered: the owner takes back
    /// a lease nobody holds. What it still has in the owner's inbox.
    fn withdraw_opening(&mut self, window: WindowId) -> Option<QueuedCall> {
        match self.0.remove(&window)? {
            Slot::Opening(answer) => match answer.withdraw() {
                Withdrawal::Unrun(queued) => Some(queued),
                Withdrawal::Taken => None,
            },
            open @ Slot::Open(_) => {
                self.0.insert(window, open);
                None
            }
        }
    }

    /// Up to `room` lines the open leases' streams hold, taken in turn from each, oldest first
    /// per stream; `waker` is registered with each. A lease whose stream ended and is read out
    /// is let go.
    pub(super) fn drain(&mut self, room: usize, waker: &Waker) -> DrainOutcome {
        let mut drain_outcome = DrainOutcome {
            events: Vec::new(),
            held: false,
        };
        for slot in self.0.values() {
            if let Slot::Open(lease) = slot {
                // Registered before the stream is read, so a line queued in between wakes.
                lease.stream().register(waker);
            }
        }
        let mut taken = true;
        'drain: while taken {
            taken = false;
            for slot in self.0.values() {
                let Slot::Open(lease) = slot else {
                    continue;
                };
                if drain_outcome.events.len() >= room {
                    // Held only for a line that waits, so a connection whose streams are read
                    // out does not keep polling while it has no room.
                    drain_outcome.held = self.0.values().any(
                        |slot| matches!(slot, Slot::Open(lease) if !lease.stream().is_empty()),
                    );
                    break 'drain;
                }
                if let Some(event) = lease.stream().try_next() {
                    drain_outcome.events.push(event);
                    taken = true;
                }
            }
        }
        self.0.retain(|_, slot| !slot.is_spent());
        drain_outcome
    }

    /// Up to `room` lines of `window`'s lease stream.
    pub(super) fn drain_window(&mut self, window: WindowId, room: usize) -> DrainOutcome {
        let mut drain_outcome = DrainOutcome {
            events: Vec::new(),
            held: false,
        };
        let Some(Slot::Open(lease)) = self.0.get(&window) else {
            return drain_outcome;
        };
        while let Some(event) = (drain_outcome.events.len() < room)
            .then(|| lease.stream().try_next())
            .flatten()
        {
            drain_outcome.events.push(event);
        }
        // Held only while a line is still queued: an answer waits for no room it does not need.
        drain_outcome.held = !lease.stream().is_empty();
        drain_outcome
    }

    /// Ends every lease: the owners release what each held.
    pub(super) fn end_all(&mut self) {
        self.0.clear();
    }

    /// How many windows a lease is held on, asked for or delivered.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use flui_protocol::error::{ErrorCode, Retry};
    use flui_protocol::method::{METHODS, MethodEffect};
    use flui_protocol::session::{AppDescription, ClientRole, Epoch};

    use super::{AppSubscriptions, may_call};
    use crate::agent::service::{Limits, Service, ServiceConfig};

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

    /// The last number a subscription to the app's events can have is given once, and the next
    /// start is refused for good, never numbered past it or again from one.
    #[test]
    fn an_app_that_gave_every_subscription_number_refuses_the_next() {
        let service = Service::new(ServiceConfig {
            token: "0123456789abcdef0123456789abcdef".to_owned(),
            epoch: "0000001".parse::<Epoch>().expect("an epoch"),
            app: AppDescription::new("numbers", "headless"),
            limits: Limits::default(),
            on_driver_gone: None,
            records_native: false,
            config: None,
            serves_window_screenshot: false,
            read_heap: None,
        });
        service
            .shared
            .app_subscriptions
            .reserve_through(u64::from(u32::MAX) - 1);
        let mut held = AppSubscriptions::default();
        let last = held.subscribe(&service.shared).expect("the last number");
        assert_eq!(last["subscription"], u32::MAX, "{last}");
        let refused = held
            .subscribe(&service.shared)
            .expect_err("no number is left");
        assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
        assert_eq!(refused.retry, Retry::Never, "{refused:?}");
    }
}
