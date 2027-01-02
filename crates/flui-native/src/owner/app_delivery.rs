//! What the platform delivers to the application's handler (ADR-0254 §4).
//!
//! A loop keeps one owner-local [`AppDelivery`] (`!Send + !Sync`).
//! [`Platform::run`] binds the application's [`AppHandler`] to it on the owner
//! thread, so the handler is reached, called and dropped only there; the loop's
//! sources report to it on the owner thread from then on, and before then too.
//!
//! What the platform *reports* (a quit, a reopen, what it opened, a host
//! notice) goes through
//! one causal FIFO. A report accepted while the handler cannot hear it yet,
//! before [`AppHandler::ready`] has returned or while another method runs,
//! waits in order and is delivered on the owner thread right after `ready` or
//! the running method returns. Nothing accepted is dropped for want of a
//! handler. What
//! the platform *asks* (a session end's answer, the exit policy, the wake
//! deadline) cannot wait: it is asked at once, re-entrantly if a method is
//! running, and the host answers it itself when no handler is bound; a report
//! raised while it answers is delivered right after the answer.
//!
//! Every method is called through the call point (`call_point::call`) on a
//! clone of the handler, with no lock of the delivery or the host held, so a
//! method may report, ask, quit or open a window. A panicking method is
//! contained: the reports queued behind it are still delivered, each in its
//! own containment, and the first panic is returned to the caller to resume or
//! contain (ADR-0207 §7); a later one never replaces it.
//!
//! The owner capability each method borrows is minted for the call from the
//! platform and the owner hooks of the run, which the delivery holds weakly:
//! the platform owns the loop that owns this delivery, so a strong hold would
//! keep both alive. Once the platform is gone nothing can be delivered.
//!
//! [`Platform::run`]: crate::Platform::run

use std::cell::RefCell;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::rc::{Rc, Weak as RcWeak};

use flui_foundation::panic::FirstPanic;
use flui_platform::{
    Launch, MAX_OPENED_ITEMS, OpenedItems, SessionEndAnswer, SessionEndPhase, SystemNotice,
};
use static_assertions::assert_not_impl_any;

use super::call_point::{CallOutcome, Failure, HandlerSlot, call, retire};
use super::{OwnerHooks, OwnerPlatform};
use crate::RefusedLinks;
use crate::error::BootstrapError;
use crate::platform::{AppHandler, ExitAnswer, Platform, QuitAnswer};

/// The most [`Report::Opened`] that wait for the handler at once. Each is
/// bounded where the host makes it ([`OpenedItems::bounded`]); this bounds how many a host that
/// keeps opening (a second instance forwarding in a loop, a flood of links before `ready`)
/// can hold in the queue, and a later one is dropped with a warning.
const MAX_PENDING_OPENED: usize = 16;

/// How a question ended: the handler's answer, and the panic of a report
/// delivered right after the answer.
///
/// The answer is kept; the report's panic is not the question's and takes
/// the path a report's panic takes when it is delivered alone: resumed where
/// a Rust frame waits ([`Self::or_resume`]), contained and logged where the
/// operating system called (`or_contain`).
#[must_use = "a report's panic after the answer is a failure: resume or contain it"]
pub(crate) struct QuestionOutcome<R> {
    answer: CallOutcome<R>,
    after: Option<Failure>,
}

impl<R> QuestionOutcome<R> {
    /// An answer no handler gave and no report followed.
    fn answered(answer: R) -> Self {
        Self {
            answer: CallOutcome::Returned(answer),
            after: None,
        }
    }

    /// What the handler answered, or `vacant` when none ran. A panic, the
    /// question's own or else a report's after it, resumes here, as a
    /// report's does for a caller with a Rust frame to unwind into.
    pub(crate) fn or_resume(self, vacant: R) -> R {
        let Self { answer, after } = self;
        if let Some(after) = after {
            after.resume();
        }
        answer.or_resume(vacant)
    }

    /// [`Self::or_resume`], with `act` run on the answer before a report's
    /// panic after it resumes: what the answer asks of the host is carried
    /// out whatever a later report raised.
    pub(crate) fn or_resume_after(self, vacant: R, act: impl FnOnce(&R)) -> R {
        let Self { answer, after } = self;
        let answer = answer.or_resume(vacant);
        act(&answer);
        if let Some(after) = after {
            after.resume();
        }
        answer
    }

    /// What the handler answered, or `fallback` when none ran or it
    /// panicked, for a caller with no frame to unwind into (an OS callback):
    /// the question's panic and a report's after the answer are logged under
    /// `handler` and their payloads discarded, and the answer stands.
    #[cfg(any(target_os = "windows", apple_host, target_arch = "wasm32", test))]
    pub(crate) fn or_contain(self, fallback: R, handler: &'static str) -> R {
        let Self { answer, after } = self;
        if let Some(after) = after {
            after.contain(handler);
        }
        answer.or_contain(fallback, handler)
    }
}

/// What follows an accepted report.
enum Next {
    /// Deliver the queue now: this call set `delivering`.
    Drain,
    /// Nothing: the run's `ready` or the delivery under way reaches it.
    Wait,
}

/// What the platform reports to the application, accepted in order.
#[derive(Debug, Clone, PartialEq)]
enum Report {
    Quit,
    Reopen,
    Opened(OpenedItems),
    Notice(SystemNotice),
}

impl Report {
    fn deliver(self, handler: &dyn AppHandler, owner: &OwnerPlatform) {
        match self {
            Self::Quit => handler.quit_requested(owner),
            Self::Reopen => handler.reopen(owner),
            Self::Opened(opened_items) => handler.opened(owner, opened_items),
            Self::Notice(notice) => handler.host_notice(owner, notice),
        }
    }

    /// What the report is, for a log line that outlives it.
    fn kind(&self) -> &'static str {
        match self {
            Self::Quit => "quit",
            Self::Reopen => "reopen",
            Self::Opened(_) => "opened",
            Self::Notice(_) => "notice",
        }
    }
}

/// What a run binds on the owner thread.
#[derive(Clone)]
struct OwnerBindings {
    handler: Rc<dyn AppHandler>,
    platform: RcWeak<dyn Platform>,
    hooks: RcWeak<dyn OwnerHooks>,
}

#[derive(Default)]
struct State {
    binding: Option<OwnerBindings>,
    /// Accepted, in order, and not yet heard.
    pending: VecDeque<Report>,
    /// A method runs on the owner thread (`ready`, or a report being
    /// delivered), or the run bound its handler and has yet to call `ready`:
    /// a report accepted now waits behind it.
    delivering: bool,
    /// The run bound its handler and has yet to call `ready`: `delivering`
    /// holds the reports for it, and a release does not wait for it.
    awaiting_ready: bool,
    /// The exit policy panicked: the run's end is decided, and the policy is
    /// not asked again.
    policy_failed: bool,
    /// The quit was accepted: a later one is the same quit.
    quit_accepted: bool,
    /// The loop ended while a delivery ran: the handler is released once the
    /// delivery has heard what is queued behind the running method.
    release_after_delivery: bool,
}

impl State {
    /// End the running delivery; whether the loop's release waited for it.
    fn end_delivery(&mut self) -> bool {
        self.delivering = false;
        std::mem::take(&mut self.release_after_delivery)
    }

    fn has_binding(&self) -> bool {
        self.binding.is_some()
    }
}

/// What a loop delivers to the application's handler. Owner-local (`!Send + !Sync`).
pub(crate) struct AppDelivery {
    state: RefCell<State>,
    /// The run's terminal failure (ADR-0258 §2): the exit policy's panic,
    /// parked so the host can carry out its default answer first. The loop
    /// resumes it once its run ended ([`Self::resume_after_run`]); a later
    /// one is contained.
    terminal: RefCell<Option<Failure>>,
    /// The native capture this delivery reports to, in builds that have one.
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    journal: crate::journal::capture::Journal,
    _owner_affine: PhantomData<*const ()>,
}

assert_not_impl_any!(AppDelivery: Send, Sync);

/// Only the hosts whose run returns to a Rust frame ask the exit policy, so
/// only they park: UIKit, the web page and the Android Activity never ask it,
/// and a question's panic there takes its own path at once (`QuestionOutcome`).
/// A run abandoned before its end (a bootstrap that failed) logs it here.
impl Drop for AppDelivery {
    fn drop(&mut self) {
        let state = self.state.get_mut();
        let binding = state.binding.take();
        let pending = std::mem::take(&mut state.pending);
        retire(binding);
        for report in pending {
            retire(Some(report));
        }
        if let Some(failure) = self.terminal.get_mut().take() {
            failure.contain("the application handler, at the run's end");
        }
    }
}

/// The bound handler as a call-point slot: a call takes a clone, so the
/// handler stays bound while one of its methods runs and may be called again
/// from inside it. Only a clone that turns out to be the last, because the
/// run released its handler meanwhile, goes back to the call point, which
/// drops it outside every lock under containment, after a failed method too.
struct Resident<'a>(&'a AppDelivery);

impl HandlerSlot for Resident<'_> {
    type Handler = Rc<dyn AppHandler>;

    fn take(&self) -> Option<Self::Handler> {
        self.0
            .state
            .borrow()
            .binding
            .as_ref()
            .map(|owner_bindings| Rc::clone(&owner_bindings.handler))
    }

    fn restore(&self, handler: Self::Handler) -> Option<Self::Handler> {
        (Rc::strong_count(&handler) == 1).then_some(handler)
    }

    fn replace(&self, handler: Self::Handler) -> Option<Self::Handler> {
        // A run binds its handler once (`AppDelivery::bind`); nothing installs
        // one through the call point.
        Some(handler)
    }
}

/// Ends a delivery that unwinds out of a method or a bootstrap that fails, so
/// the next report delivers again, and carries out a release that waited for
/// it. One that runs out of reports has already ended under the lock and
/// disarms this.
struct Walk<'a>(&'a AppDelivery);

impl Walk<'_> {
    fn disarm(self) {
        #[expect(
            clippy::mem_forget,
            reason = "disarms the guard once the delivery ended under the lock"
        )]
        std::mem::forget(self);
    }
}

impl Drop for Walk<'_> {
    fn drop(&mut self) {
        // A method unwound or the bootstrap failed: what is still queued is
        // not delivered from here, so a release that waited for this
        // delivery lets it go.
        let release = self.0.state.borrow_mut().end_delivery();
        if release {
            self.0.release();
        }
    }
}

impl AppDelivery {
    /// A delivery with no handler bound: what is reported waits for one.
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(all(debug_assertions, feature = "native-capture"))]
            journal: crate::journal::capture::Journal::open_stream(
                flui_protocol::native_recording::Stream::App,
            ),
            state: RefCell::default(),
            terminal: RefCell::default(),
            _owner_affine: PhantomData,
        }
    }

    /// Bind the run's `handler` on the calling owner thread, over the run's
    /// `platform` and owner `hooks`. Reports accepted before, and from here
    /// until [`Self::ready`] is called, stay queued for it; they are delivered
    /// once `ready` returns.
    pub(crate) fn bind(
        &self,
        handler: Rc<dyn AppHandler>,
        platform: &Rc<dyn Platform>,
        hooks: &Rc<dyn OwnerHooks>,
    ) {
        let previous = {
            let mut state = self.state.borrow_mut();
            state.delivering = true;
            state.awaiting_ready = true;
            state.policy_failed = false;
            state.binding.replace(OwnerBindings {
                handler,
                platform: Rc::downgrade(platform),
                hooks: Rc::downgrade(hooks),
            })
        };
        retire(previous);
    }

    /// Release the run's handler: its loop ended. It is dropped here, outside
    /// every borrow; a report still queued has no handler left to hear it.
    ///
    /// A loop that ends from inside a method (the handler quit the page, or
    /// a quit raised while it answers) has queued reports the running
    /// delivery has yet to hear, its quit among them: the release waits for
    /// that delivery and happens when it ends.
    pub(crate) fn release(&self) {
        let (binding, unheard) = {
            let mut state = self.state.borrow_mut();
            if state.delivering && !state.awaiting_ready && state.has_binding() {
                state.release_after_delivery = true;
                return;
            }
            // A run that ends before it calls `ready` holds no delivery.
            if std::mem::take(&mut state.awaiting_ready) {
                state.delivering = false;
            }
            (state.binding.take(), std::mem::take(&mut state.pending))
        };
        if !unheard.is_empty() {
            tracing::debug!(
                unheard = unheard.len(),
                "the run ended with reports its handler never heard"
            );
        }
        retire(binding);
    }

    /// Call [`AppHandler::ready`] with `owner`, then deliver what was
    /// reported before and during it. A report raised from inside `ready`
    /// waits for it to return. A panic in `ready` or in a report after it
    /// resumes here, the first one.
    ///
    /// # Errors
    /// What `ready` returned. The reports wait for a later delivery then.
    pub(crate) fn ready(&self, owner: OwnerPlatform) -> Result<(), BootstrapError> {
        let launch = {
            let mut state = self.state.borrow_mut();
            state.delivering = true;
            state.awaiting_ready = false;
            take_launch(&mut state.pending)
        };
        // `ready` may take what launched the application
        // (`OwnerPlatform::take_launch_opened`); what it leaves is reported
        // first after it, on every exit, so it is never lost.
        let launch = Rc::new(std::cell::Cell::new(launch));
        let owner = owner.with_launch(Rc::clone(&launch));
        let walk = Walk(self);
        let call_outcome = call(&Resident(self), |handler| handler.ready(owner));
        if let Some(left) = launch.take() {
            self.state
                .borrow_mut()
                .pending
                .push_front(Report::Opened(left));
        }
        match call_outcome {
            CallOutcome::Returned(result) => result?,
            CallOutcome::Panicked(failure) => failure.resume(),
            CallOutcome::Vacant => {
                return Err(
                    "the run has no application handler on this thread to bootstrap".into(),
                );
            }
        }
        walk.disarm();
        self.drain().or_resume(());
        Ok(())
    }

    /// The platform quits ([`AppHandler::quit_requested`]); once per run.
    pub(crate) fn quit_requested(&self) -> CallOutcome<()> {
        self.report(Report::Quit)
    }

    /// The user reopened the application ([`AppHandler::reopen`]).
    pub(crate) fn reopen(&self) -> CallOutcome<()> {
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        self.journal
            .record(crate::journal::capture::CapturedCall::Reopen);
        self.report(Report::Reopen)
    }

    /// The operating system opened URLs or files ([`AppHandler::opened`]).
    /// An empty one reports nothing.
    pub(crate) fn opened(&self, opened_items: OpenedItems) -> CallOutcome<()> {
        if opened_items.is_empty() {
            return CallOutcome::Vacant;
        }
        self.report(Report::Opened(opened_items))
    }

    /// A system notice ([`AppHandler::host_notice`]). The lifecycle feature's
    /// notice channel marks what a wake makes stale before it reports one.
    pub(crate) fn host_notice(&self, notice: SystemNotice) -> CallOutcome<()> {
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        self.journal
            .record(crate::journal::capture::CapturedCall::Notice(notice));
        self.report(Report::Notice(notice))
    }

    /// Ask the handler about a phase of the session ending
    /// ([`AppHandler::session_end`]); vacant with no handler to ask.
    pub(crate) fn session_end(&self, phase: SessionEndPhase) -> QuestionOutcome<SessionEndAnswer> {
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        self.journal
            .record(crate::journal::capture::CapturedCall::SessionEnd(phase));
        self.question(|handler, owner| handler.session_end(owner, phase))
    }

    /// Ask the handler whether the platform quits on the quit the user or the
    /// system asked for ([`AppHandler::quit_asked`]). [`QuitAnswer::Quit`]
    /// with no handler to ask; [`QuitAnswer::KeepRunning`] when it panics,
    /// for every host, since a panic is no consent to close the windows past
    /// their handlers. The panic is contained and logged here, so the answer
    /// stands on a host whose caller is a native callback and on one whose
    /// caller is a test alike.
    pub(crate) fn quit_asked(&self) -> QuestionOutcome<QuitAnswer> {
        let QuestionOutcome { answer, after } = self.question(<dyn AppHandler>::quit_asked);
        let answer = match answer {
            CallOutcome::Panicked(failure) => {
                failure.contain("the application's quit question");
                CallOutcome::Returned(QuitAnswer::KeepRunning)
            }
            answer => answer,
        };
        QuestionOutcome { answer, after }
    }

    /// Ask the handler whether the loop may end ([`AppHandler::exit_policy`]).
    ///
    /// [`ExitAnswer::HostDecides`] with no handler to ask, and when the
    /// handler panics. The question is asked as the loop may be ending, so
    /// the policy's own panic is the one terminal failure a question has
    /// (ADR-0258 §2), decided here for every host: the host's default answer
    /// ([`ExitAnswer::ends_loop`]) lets the teardown proceed, the panic is
    /// parked as the run's first failure, which the loop resumes once its run
    /// ended ([`Self::resume_after_run`]), and the policy is not asked again,
    /// so one that panics on every call neither spins nor floods. Only the
    /// hosts whose run returns to a Rust frame ask it (Win32, AppKit, X11,
    /// Wayland, headless). A report delivered after the answer that panics
    /// takes a report's own path ([`QuestionOutcome`]).
    pub(crate) fn exit_policy(&self) -> QuestionOutcome<ExitAnswer> {
        if self.state.borrow().policy_failed {
            return QuestionOutcome::answered(ExitAnswer::HostDecides);
        }
        let QuestionOutcome { answer, after } = self.question(<dyn AppHandler>::exit_policy);
        let answer = match answer {
            CallOutcome::Panicked(failure) => {
                self.state.borrow_mut().policy_failed = true;
                self.park(failure);
                CallOutcome::Returned(ExitAnswer::HostDecides)
            }
            answer => answer,
        };
        QuestionOutcome { answer, after }
    }

    /// End a run whose loop ran under `failure`: the exit policy's parked
    /// panic is the run's first failure and comes out ahead of any panic the
    /// loop or its teardown raised later (ADR-0258 §2: the first payload is
    /// kept); with neither, nothing happens.
    pub(crate) fn resume_after_run(&self, failure: FirstPanic) {
        let mut ordered = FirstPanic::new();
        let parked = self.terminal.borrow_mut().take();
        if let Some(first) = parked {
            ordered.record(first.into_payload());
        }
        ordered.absorb(failure);
        ordered.resume();
    }

    /// Resume the exit policy's parked panic, if there is one: for the
    /// headless platform, whose caller is the run's Rust frame.
    pub(crate) fn resume_terminal(&self) {
        self.resume_after_run(FirstPanic::new());
    }

    /// Park `failure` as the run's terminal failure; a later one is
    /// contained and logged, the first kept.
    fn park(&self, failure: Failure) {
        let refused = {
            let mut terminal = self.terminal.borrow_mut();
            if terminal.is_some() {
                Some(failure)
            } else {
                *terminal = Some(failure);
                None
            }
        };
        if let Some(later) = refused {
            later.contain("the application handler");
        }
    }

    /// Ask the handler for its wake deadline ([`AppHandler::wake_deadline`]);
    /// vacant with no handler to ask.
    #[cfg_attr(
        not(any(native_loop, test)),
        expect(dead_code, reason = "the headless host has no idle wait")
    )]
    pub(crate) fn wake_deadline(&self) -> QuestionOutcome<Option<web_time::Instant>> {
        self.question(<dyn AppHandler>::wake_deadline)
    }

    /// Ask the handler for its turn deadline ([`AppHandler::turn_deadline`]);
    /// vacant with no handler to ask. Every host with a loop asks it.
    #[cfg_attr(
        not(any(feature = "scripted", native_loop)),
        expect(
            dead_code,
            reason = "only a native loop and the headless host's test controls ask it"
        )
    )]
    pub(crate) fn turn_deadline(&self) -> QuestionOutcome<Option<web_time::Instant>> {
        self.question(<dyn AppHandler>::turn_deadline)
    }

    /// Whether the run's handler is bound.
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "only the Win32 loop arms a deadline it validates")
    )]
    pub(crate) fn is_bound_here(&self) -> bool {
        self.state.borrow().has_binding()
    }

    /// Deliver, on the owner thread, what was reported while nothing could
    /// hear it; nothing when a delivery already runs there, which reaches it
    /// in order.
    #[cfg(test)]
    pub(crate) fn deliver_queued(&self) -> CallOutcome<()> {
        {
            let mut state = self.state.borrow_mut();
            if !state.has_binding() || state.delivering || state.pending.is_empty() {
                return CallOutcome::Vacant;
            }
            state.delivering = true;
        }
        self.drain()
    }

    /// Accept `report` and deliver it unless it has to wait.
    fn report(&self, report: Report) -> CallOutcome<()> {
        match self.admit(report) {
            Ok(next) => self.proceed(next),
            Err(Some(dropped)) => {
                drop(dropped);
                tracing::warn!(
                    max = MAX_PENDING_OPENED,
                    "the operating system opened more while the application could not hear it \
                     than it keeps waiting; the newest is dropped"
                );
                CallOutcome::Vacant
            }
            Err(None) => CallOutcome::Vacant,
        }
    }

    /// `opened_items`, queued for the handler, or handed back when
    /// [`MAX_PENDING_OPENED`] reports wait already. `admitted` runs once it
    /// is queued, before the handler hears it: a host that answers whoever
    /// handed it the launch answers there, so a launch is answered as taken
    /// only once it cannot be dropped.
    ///
    /// # Errors
    ///
    /// `opened_items` itself, when the queue is full; `admitted` has not run.
    #[cfg_attr(
        not(any(all(windows, feature = "single-instance"), linux_host, test)),
        expect(
            dead_code,
            reason = "only the hosts that keep one instance answer a launch"
        )
    )]
    pub(crate) fn try_opened(
        &self,
        opened_items: OpenedItems,
        admitted: impl FnOnce(),
    ) -> Result<CallOutcome<()>, OpenedItems> {
        if opened_items.is_empty() {
            admitted();
            return Ok(CallOutcome::Vacant);
        }
        match self.admit(Report::Opened(opened_items)) {
            Ok(next) => {
                admitted();
                Ok(self.proceed(next))
            }
            Err(Some(Report::Opened(opened_items))) => Err(opened_items),
            Err(_) => unreachable!("BUG: only a full queue refuses an opened report"),
        }
    }

    /// The links of `opened_items` the application does not open
    /// ([`AppHandler::refused_links`]), asked as a launch is answered, while
    /// another report is being handled too. `None` when the application
    /// cannot say or panics, which leaves the launch to its own process;
    /// with no handler to ask, none is refused.
    #[cfg_attr(
        not(any(all(windows, feature = "single-instance"), linux_host)),
        expect(
            dead_code,
            reason = "only the hosts that keep one instance answer a launch"
        )
    )]
    pub(crate) fn refused_links(&self, opened_items: &OpenedItems) -> Option<RefusedLinks> {
        if opened_items.urls.is_empty() {
            return Some(RefusedLinks::default());
        }
        match self.ask(|handler, owner| handler.refused_links(owner, opened_items)) {
            CallOutcome::Returned(refused) => refused,
            CallOutcome::Panicked(failure) => {
                failure.contain("the application's answer to a launch's links");
                None
            }
            CallOutcome::Vacant => Some(RefusedLinks::default()),
        }
    }

    /// Queue `report` and say what follows: `Err(None)` for a quit accepted
    /// before, `Err(Some(report))` for an opened report past
    /// [`MAX_PENDING_OPENED`], handed back with the borrow released.
    fn admit(&self, report: Report) -> Result<Next, Option<Report>> {
        let mut state = self.state.borrow_mut();
        if matches!(report, Report::Quit) {
            if state.quit_accepted {
                return Err(None);
            }
            state.quit_accepted = true;
        }
        if matches!(report, Report::Opened(_))
            && state
                .pending
                .iter()
                .filter(|queued| matches!(queued, Report::Opened(_)))
                .count()
                == MAX_PENDING_OPENED
        {
            drop(state);
            return Err(Some(report));
        }
        state.pending.push_back(report);
        if !state.has_binding() || state.delivering {
            return Ok(Next::Wait);
        }
        state.delivering = true;
        Ok(Next::Drain)
    }

    /// Do what [`Self::admit`] said follows, with the borrow released.
    fn proceed(&self, next: Next) -> CallOutcome<()> {
        match next {
            Next::Drain => self.drain(),
            Next::Wait => CallOutcome::Vacant,
        }
    }

    /// Deliver the queue in order, with `delivering` set by the caller, until
    /// it is empty; the walk ends under the borrow that finds it so.
    fn drain(&self) -> CallOutcome<()> {
        let walk = Walk(self);
        let mut first: Option<Failure> = None;
        let mut heard = false;
        let mut release = false;
        loop {
            let next = {
                let mut state = self.state.borrow_mut();
                let next = state.pending.pop_front();
                if next.is_none() {
                    release = state.end_delivery();
                }
                next
            };
            let Some(report) = next else { break };
            let kind = report.kind();
            match self.ask(|handler, owner| report.deliver(handler, owner)) {
                CallOutcome::Returned(()) => heard = true,
                CallOutcome::Panicked(failure) => match first {
                    None => first = Some(failure),
                    Some(_) => failure.contain("the application handler"),
                },
                CallOutcome::Vacant => tracing::debug!(
                    kind,
                    "a report has no handler to hear it: the platform is gone"
                ),
            }
        }
        walk.disarm();
        if release {
            self.release();
        }
        match first {
            Some(failure) => CallOutcome::Panicked(failure),
            None if heard => CallOutcome::Returned(()),
            None => CallOutcome::Vacant,
        }
    }

    /// Ask the handler with `body` at once. A report raised while it answers
    /// waits for the answer, as one raised inside any method does, and is
    /// delivered right after it. The answer is kept beside the panic of a
    /// report delivered after it, which takes the path that report's panic
    /// takes when it is delivered alone ([`QuestionOutcome`]): the same whether or not
    /// the question had an answer. When the question itself panicked, that
    /// panic is the outcome and the report's is contained, the first kept.
    fn question<R>(
        &self,
        body: impl FnOnce(&dyn AppHandler, &OwnerPlatform) -> R,
    ) -> QuestionOutcome<R> {
        let begun = {
            let mut state = self.state.borrow_mut();
            let begun = state.has_binding() && !state.delivering;
            if begun {
                state.delivering = true;
            }
            begun
        };
        if !begun {
            // Nested in a method that delivers what this one raises after it,
            // or before a handler is bound.
            return QuestionOutcome {
                answer: self.ask(body),
                after: None,
            };
        }
        let walk = Walk(self);
        let answer = self.ask(body);
        walk.disarm();
        match (answer, self.drain()) {
            (answer @ CallOutcome::Panicked(_), CallOutcome::Panicked(later)) => {
                later.contain("the application handler");
                QuestionOutcome {
                    answer,
                    after: None,
                }
            }
            (answer, CallOutcome::Panicked(later)) => QuestionOutcome {
                answer,
                after: Some(later),
            },
            (answer, _) => QuestionOutcome {
                answer,
                after: None,
            },
        }
    }

    /// Call `body` on a clone of the bound handler with the run's owner
    /// capability; vacant before the run binds a handler, after it released
    /// it, and once the platform is gone.
    fn ask<R>(&self, body: impl FnOnce(&dyn AppHandler, &OwnerPlatform) -> R) -> CallOutcome<R> {
        let Some(owner) = self.owner() else {
            return CallOutcome::Vacant;
        };
        let call_outcome = call(&Resident(self), |handler| body(&**handler, &owner));
        // The capability may hold the last of the platform: its teardown runs
        // with no borrow held, contained.
        retire(owner);
        call_outcome
    }

    /// The run's owner capability, minted for one call on the owner thread.
    fn owner(&self) -> Option<OwnerPlatform> {
        let OwnerBindings {
            handler,
            platform,
            hooks,
        } = self.state.borrow().binding.clone()?;
        retire(handler);
        let platform = platform.upgrade()?;
        let Some(hooks) = hooks.upgrade() else {
            retire(platform);
            return None;
        };
        Some(OwnerPlatform::new(platform, hooks))
    }
}

/// Take what launched the application out of the reports queued before
/// `ready`: the [`Launch::Cold`] reports of what was opened for the first
/// one's target, joined in order while the join holds at most
/// [`MAX_OPENED_ITEMS`] items. The first that would not fit, the ones after it
/// and the reports for another target stay queued, so the join drops nothing
/// the host accepted.
fn take_launch(pending: &mut VecDeque<Report>) -> Option<OpenedItems> {
    let target = pending.iter().find_map(|report| match report {
        Report::Opened(opened_items) if opened_items.launch == Launch::Cold => {
            Some(opened_items.target)
        }
        _ => None,
    })?;
    let mut urls = Vec::new();
    let mut files = Vec::new();
    let mut joining = true;
    pending.retain(|report| match report {
        Report::Opened(opened_items)
            if joining && opened_items.launch == Launch::Cold && opened_items.target == target =>
        {
            // Each report holds at most `MAX_OPENED_ITEMS`, so the sum is far
            // from overflowing.
            let joined =
                urls.len() + files.len() + opened_items.urls.len() + opened_items.files.len();
            if joined > MAX_OPENED_ITEMS {
                joining = false;
                return true;
            }
            urls.extend(opened_items.urls.iter().cloned());
            files.extend(opened_items.files.iter().cloned());
            false
        }
        _ => true,
    });
    // Each joined report was bounded where the host made it, and the join
    // stops at the bound, so bounding drops nothing here.
    let (launch, overflow) = OpenedItems::bounded(urls, files, target, Launch::Cold);
    debug_assert!(overflow.is_empty(), "BUG: the join stops at the bound");
    Some(launch)
}

#[cfg(test)]
pub(crate) mod testing;

#[cfg(test)]
mod tests;
