//! The composition-root seam of ADR-0081 §4.
//!
//! These items let the crates that own a UI runtime build and drive a
//! [`WidgetsBinding`] from outside `flui-view`: the owners themselves (the
//! binding, its [`BuildOwner`] and [`ElementTree`], the root element and
//! render view it mounts, the presentation's [`CapabilitySource`] and
//! [`GlobalKeyScope`], and what a frame's build and a contained panic report);
//! activating the binding's `GlobalKey` registry for one UI runtime entry,
//! stamping the frame phase at the build-to-finalize boundary, and running the
//! presentation's terminal lifecycle ladder; the host's sides of a
//! presentation's close guard ([`CloseGuardSource`]) and of the flush registry
//! ([`FlushHost`]), and the [`OwnerNotify`] channel both signal through; the
//! loop's window table ([`WindowTable`]), the [`WindowHost`] seam a host
//! implements for it and the [`OpenTicket`] it names an open by (ADR-0446); and
//! the development agent's port ([`AgentPort`]) and a lease's end
//! ([`LeaseEnd`]), which only the runtime
//! implements and through which it builds the [`AgentWindow`]s a
//! [`DevAgentHook`](crate::dev_agent::DevAgentHook) is handed. Their intended
//! users are `flui-runtime`, `flui-app`, `flui-testing`, `flui-hot-reload`, and
//! tests that drive a bare owner.
//!
//! **No semver promise.** Anything here may change or disappear in any
//! release. The module is always compiled and `#[doc(hidden)]`, and the
//! whole-crate re-exports in `flui-sdk` and the `flui` facade shadow it, so
//! `flui_sdk::view::__runtime` and `flui::view::__runtime` do not resolve.
//! The seam's methods on [`WidgetsBinding`] live on the sealed
//! [`BindingRuntime`] trait rather than as inherent methods, so they are not
//! part of the binding's public surface either: they resolve only where the
//! trait is imported.

use std::any::{Any, TypeId};
use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Weak};
use std::task::Waker;
use std::time::Duration;

use flui_foundation::PressId;
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::sync::{CrossThreadCondvar, WaitEnd};
use flui_foundation::trail::Trail;
use flui_protocol::events::{Event, GapEvent};
use flui_protocol::method::{Method, SessionHolds, WindowMethod};
use flui_protocol::session::ClientRole;
use flui_protocol::session::WindowHolds;
use flui_protocol::{error::ErrorObject, tree::WindowId};

// The owners a composition root builds and drives: the binding, the build
// owner and its element tree, the root element they mount, the presentation's
// capability source and key scope, and what a frame's build reports.
use crate::WriterSource;
pub use crate::binding::{AttachError, WidgetsBinding};
pub use crate::close_guard::{CloseGuardSource, SettledClose};
use crate::dev_agent::{AgentAnswer, AgentWindow, QueuedCall, WindowLease};
pub use crate::element::render_object_element::RenderTreeRootElement;
pub use crate::element::root::{RootElement, RootElementImpl};
pub use crate::flush_registry::{
    FlushChanged, FlushHost, FlushPublisher, FlushRegistry, FlushReport, FlushState, FlushWrite,
    FlushWriter, SESSION_END_BUDGET, UnstoredWrites,
};
pub use crate::lifecycle::{CloseDelivery, LifecycleCloseWindow, LifecycleSource};
pub use crate::navigation::url_owner::{
    BackParticipant, BackRootRegistration, PredictiveBackEvent, UrlOwnerRegistration, UrlOwnerSlot,
};
pub use crate::owner::{
    BuildOwner, BuildPremise, BuildProfile, BuildTotals, CapabilitySource, DuplicateGlobalKey,
    FrameBuildReport, GlobalKeyScope, LifecycleHook, PresentationCapabilities, RecoveredAt,
    RecoveredPanic, ViewBuilds,
};
pub use crate::owner_notify::{LifecycleEvent, OwnerNotify, Undeliverable};
pub use crate::reactive::{BuildInProgress, SlotInfo};
pub use crate::tree::{ElementNode, ElementTree};
pub use crate::view::{RootRenderElement, RootRenderView};
pub use crate::window_handle::WindowSource;
pub use crate::windows::{OpenTicket, WindowHost, WindowTable};

/// What an [`AgentWindow`] and its [`WindowLease`]s call: one window's requests, enqueued on its
/// owner. The runtime's development-agent port is the implementation.
pub trait AgentPort: Send + Sync {
    /// Whether the window is still open. A port a call still holds outlives
    /// its window's close, so this, not the port's lifetime, says whether
    /// the next call may be enqueued.
    fn is_open(&self) -> bool;

    /// Enqueue the open of a lease in `role` on the window's owner, which admits it by
    /// delivering it through `reply` (ADR-0421 §2).
    ///
    /// # Errors
    ///
    /// When the open cannot be enqueued: the reply is dropped with it.
    fn open_lease(&self, role: ClientRole, reply: Reply<WindowLease>) -> Result<(), ErrorObject>;

    /// Enqueue `call`, asked through `lease`, on the window's owner, which answers it through
    /// the call's reply.
    ///
    /// # Errors
    ///
    /// When the call cannot be enqueued: the call, and with it its reply, is
    /// dropped.
    fn call(&self, lease: LeaseId, call: WindowCall) -> Result<(), ErrorObject>;
}

/// The runtime's end of one [`WindowLease`]: the place kept for its end, which the lease's end
/// and the window's close may each spend once, the first taking it (ADR-0421 §2).
pub trait LeaseEnd: Send {
    /// Whether the place is spent: the window's close ended the lease, or it was withdrawn.
    fn is_ended(&self) -> bool;

    /// Send the lease's end when the place is still unspent, and wake the owner. Never unwinds:
    /// a wake that panics is traced and its payload discarded, and its ticket stays owed.
    fn end(self: Box<Self>);

    /// Spend the place without sending an end: the owner's, for a lease it did not deliver.
    fn withdraw(self: Box<Self>);
}

/// One lease of a window, minted by the window's owner, never reused within it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LeaseId(NonZeroU64);

impl LeaseId {
    /// The lease `value`.
    #[must_use]
    pub const fn new(value: NonZeroU64) -> Self {
        Self(value)
    }

    /// The lease's value.
    #[must_use]
    pub const fn get(self) -> NonZeroU64 {
        self.0
    }
}

/// Whose a call is, settled once by whichever comes first (ADR-0421 §4): the owner that takes it,
/// or the asker that withdraws it. So a call that was withdrawn untaken never runs, and its asker
/// knows that it did not.
#[derive(Default)]
pub(crate) struct Claim(AtomicU8);

impl Claim {
    const OPEN: u8 = 0;
    const TAKEN: u8 = 1;
    const WITHDRAWN: u8 = 2;

    /// The owner takes the call; `false` when it was withdrawn.
    fn take(&self) -> bool {
        self.settle(Self::TAKEN)
    }

    /// The asker withdraws the call; `false` when the owner had taken it.
    pub(crate) fn withdraw(&self) -> bool {
        self.settle(Self::WITHDRAWN)
    }

    fn settle(&self, whose: u8) -> bool {
        self.0
            .compare_exchange(Self::OPEN, whose, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// One window method's call on its way to the window's owner, who has it once it
/// [takes](Self::take) it. Only [`WindowLease::call`] makes one for a method, and
/// [`WindowLease::holds`] the one call that is no window method, the ask of `session.holds`
/// through a lease.
pub struct WindowCall {
    call: TakenCall,
    claim: Arc<Claim>,
}

impl WindowCall {
    /// A call of `M` with `params`, and the answer its reply fills.
    pub(crate) fn new<M: WindowMethod>(params: M::Params) -> (Self, AgentAnswer<M::Output>) {
        Self::erased::<M, _>(params)
    }

    /// The ask of `session.holds` through a lease: what the lease holds in its window, and the
    /// answer its reply fills (ADR-0421 §6). It travels as a call, so it follows every call the
    /// lease sent before it.
    pub(crate) fn holds() -> (Self, AgentAnswer<WindowHolds>) {
        Self::erased::<SessionHolds, _>(())
    }

    fn erased<M: Method, T: Send + 'static>(params: impl Any + Send) -> (Self, AgentAnswer<T>) {
        let (reply, answer) = reply_pair::<T>();
        let call = TakenCall {
            method: TypeId::of::<M>(),
            name: M::NAME,
            params: Box::new(params),
            reply: Box::new(reply),
        };
        let claim = answer.claim();
        (Self { call, claim }, answer)
    }

    /// Takes the call to be answered; `None` when its asker withdrew it, and nothing is to run.
    #[must_use]
    pub fn take(self) -> Option<TakenCall> {
        self.claim.take().then_some(self.call)
    }
}

impl fmt::Debug for WindowCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowCall")
            .field("method", &self.call.name)
            .finish_non_exhaustive()
    }
}

/// A call its owner took: the method, its parameters and the reply its answer goes to, with the
/// method's types erased so one port method and one command carry every method. The owner opens it
/// as the method it is ([`Self::open`]), so the types inside always are that method's.
pub struct TakenCall {
    method: TypeId,
    name: &'static str,
    params: Box<dyn Any + Send>,
    reply: Box<dyn Any + Send>,
}

impl TakenCall {
    /// The reply of an ask of what the lease holds ([`WindowLease::holds`]), or the call back
    /// when it is a window method's.
    ///
    /// # Errors
    ///
    /// The call itself, untouched, when it is a window method's.
    pub fn open_holds(self) -> Result<Reply<WindowHolds>, Self> {
        if self.method != TypeId::of::<SessionHolds>() {
            return Err(self);
        }
        let reply = self
            .reply
            .downcast::<Reply<WindowHolds>>()
            .expect("BUG: an ask of a lease's holds carries a reply of them");
        Ok(*reply)
    }

    /// The parameters and reply of a call of `M`, or the call back when it
    /// is another method's.
    ///
    /// # Errors
    ///
    /// The call itself, untouched, when it is not `M`'s.
    pub fn open<M: WindowMethod>(self) -> Result<(M::Params, Reply<M::Output>), Self> {
        if self.method != TypeId::of::<M>() {
            return Err(self);
        }
        let params = self
            .params
            .downcast::<M::Params>()
            .expect("BUG: a window call carries its own method's parameters");
        let reply = self
            .reply
            .downcast::<Reply<M::Output>>()
            .expect("BUG: a window call carries its own method's reply");
        Ok((*params, *reply))
    }
}

impl fmt::Debug for TakenCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TakenCall")
            .field("method", &self.name)
            .finish_non_exhaustive()
    }
}

/// Where the owner sends one call's answer. `Clone`, so an owner that keeps
/// a request can still answer it if serving it panics; the first answer
/// sent is the one taken.
///
/// Sending wakes the waker the asker registered, and so does the last clone
/// going unsent, which the answer reads as the owner gone. A waker is
/// `Send + Sync` and cannot reach the owner's state, so it may run while the
/// owner holds that state borrowed; its panic is contained (see [`WakeSlot`]).
pub struct Reply<T> {
    tx: SyncSender<Result<T, ErrorObject>>,
    /// The asker's answer holds the other end: once it is dropped nobody
    /// takes the answer.
    asker: Weak<Asker>,
    /// Shared by every clone: woken on a send, and when the last clone drops.
    wake: Arc<WakeOnDrop>,
}

impl<T> Clone for Reply<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            asker: Weak::clone(&self.asker),
            wake: Arc::clone(&self.wake),
        }
    }
}

impl<T> Reply<T> {
    /// Send the answer. `false` when nobody takes it: the asker dropped its
    /// answer, or an answer was sent already. The value is then dropped here.
    pub fn send(&self, answer: Result<T, ErrorObject>) -> bool {
        let sent = self.tx.try_send(answer).is_ok();
        if sent {
            self.wake.0.wake();
        }
        sent
    }

    /// Send the answer, or give it back when nobody takes it: the asker dropped its answer, or
    /// an answer was sent already. An owner that admits a value only by delivering it (a lease,
    /// ADR-0421 §2) takes back what was not delivered and lets it go itself.
    ///
    /// # Errors
    ///
    /// The answer, when nobody takes it.
    pub fn deliver(&self, answer: Result<T, ErrorObject>) -> Result<(), Result<T, ErrorObject>> {
        match self.tx.try_send(answer) {
            Ok(()) => {
                self.wake.0.wake();
                Ok(())
            }
            Err(TrySendError::Full(answer) | TrySendError::Disconnected(answer)) => Err(answer),
        }
    }

    /// Tell the asker that the owner holds the request and answers it later. Sent once the request is
    /// where the owner's next look finds it, so what happens after it is seen by it; the wake it
    /// runs is contained, as a [`Self::send`]'s.
    pub fn parked(&self) {
        // An asker that went has nobody to tell.
        if let Some(asker) = self.asker.upgrade() {
            asker.is_parked.store(true, Ordering::Release);
            drop(asker);
            self.wake.0.wake();
        }
    }

    /// Whether anyone can still take the answer.
    #[must_use]
    pub fn is_awaited(&self) -> bool {
        self.asker.strong_count() > 0
    }
}

impl<T> fmt::Debug for Reply<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reply")
            .field("awaited", &self.is_awaited())
            .finish_non_exhaustive()
    }
}

/// The asker's end of one call: held by its answer alone, so a reply finds it gone once nobody
/// takes the answer.
#[derive(Default)]
pub(crate) struct Asker {
    /// Whether the owner said that it holds the call ([`Reply::parked`]). Set on the owner's thread and
    /// read on the asker's.
    is_parked: AtomicBool,
}

impl Asker {
    pub(crate) fn is_parked(&self) -> bool {
        self.is_parked.load(Ordering::Acquire)
    }
}

/// Wakes its slot when the last reply that shares it drops: the answer can
/// be taken then, as the owner gone if nothing was sent.
pub(crate) struct WakeOnDrop(Arc<WakeSlot>);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        self.0.wake();
    }
}

/// The one waker an answer or a stream wakes when it can be read: the last
/// registered, woken once, and registered again by whoever wants the next
/// wake. No lock is held while a waker is cloned, woken or dropped.
#[derive(Default)]
pub struct WakeSlot(CrossThreadMutex<Option<Waker>>);

impl WakeSlot {
    /// Keep `waker` for the next wake, in place of the one kept before.
    pub fn register(&self, waker: &Waker) {
        let kept = self
            .0
            .lock()
            .as_ref()
            .is_some_and(|held| held.will_wake(waker));
        if kept {
            return;
        }
        let candidate = waker.clone();
        let displaced = self.0.lock().replace(candidate);
        drop(displaced);
    }

    /// Wake the kept waker, if any. A waker that panics is contained and
    /// reported, never resumed into the owner that woke it: what it announces
    /// is already in place, and an agent's failure does not fail the app it
    /// serves (ADR-0288 §3).
    pub fn wake(&self) {
        let woken = self.0.lock().take();
        let mut caught = FirstPanic::new();
        if let Some(waker) = woken
            && caught.contain(|| waker.wake()).is_none()
        {
            // The report is contained too; the collectors destroy both
            // payloads under containment when they drop.
            FirstPanic::new().contain(|| {
                tracing::error!(
                    panic = caught.held().and_then(flui_foundation::panic::payload_text),
                    "a development agent's waker panicked; its answer or event stays readable"
                );
            });
        }
    }
}

impl Drop for WakeSlot {
    /// The kept waker's destructor is its registrant's code, and the slot's last owner may be
    /// a lease dropped while its thread unwinds: it is destroyed contained, as it is woken.
    fn drop(&mut self) {
        if let Some(waker) = self.0.get_mut().take() {
            flui_foundation::panic::drop_contained(waker);
        }
    }
}

impl fmt::Debug for WakeSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WakeSlot").finish_non_exhaustive()
    }
}

/// A reply and the answer it fills, for a request the runtime answers that is not a window
/// method (a lease's open).
pub fn reply_pair<T>() -> (Reply<T>, AgentAnswer<T>) {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let asker = Arc::<Asker>::default();
    let wake = Arc::new(WakeSlot::default());
    let reply = Reply {
        tx,
        asker: Arc::downgrade(&asker),
        wake: Arc::new(WakeOnDrop(Arc::clone(&wake))),
    };
    let queued = QueuedCall::of(&reply.wake);
    (reply, AgentAnswer::new(rx, asker, wake, queued))
}

/// The [`AgentWindow`] for window `id`, answering through `port` while the
/// port is alive and `gone` after, and holding `collecting` (the window's
/// semantics handle) while any clone of it is alive. `trail` is the application's, which what runs
/// for the window is added to.
#[must_use]
pub fn agent_window(
    id: WindowId,
    port: Weak<dyn AgentPort>,
    collecting: Arc<dyn Any + Send + Sync>,
    trail: Trail,
) -> AgentWindow {
    AgentWindow::new(id, port, collecting, trail)
}

/// Says in the trail of `source`'s window that a key other than a modifier went down, and whether
/// anyone took it (ADR-0496 §1). Which key is not said.
pub fn trail_key(source: &WriterSource, taken: bool) {
    source.enter_key(taken);
}

/// Run `f`, which dispatches an event of `press` to the window of `source`: what it opens may need
/// the press ([`WriterSource::answered_press`]).
pub fn answer_press<R>(source: &WriterSource, press: Option<PressId>, f: impl FnOnce() -> R) -> R {
    source.answer_press(press, f)
}

/// The lease `id` of window `window`, opened in `role`: calls go through `port`, its end through
/// `end`, and its stream reads `lines`. The owner builds it as it admits the lease.
#[must_use]
pub fn window_lease(
    window: WindowId,
    id: LeaseId,
    role: ClientRole,
    port: Weak<dyn AgentPort>,
    end: Box<dyn LeaseEnd>,
    lines: Arc<LeaseLines>,
) -> WindowLease {
    WindowLease::new(window, id, role, port, end, lines)
}

/// The owner's, for a lease it could not deliver (the asker went): spends its end place and
/// sends no end (ADR-0421 §2).
pub fn withdraw_lease(lease: WindowLease) {
    lease.withdraw();
}

#[derive(Default)]
struct LinesState {
    lines: VecDeque<Event>,
    /// Lines that did not fit since the last `events.gap` was queued.
    missed: u64,
    /// The lease ended: nothing is queued after what is there.
    ended: bool,
}

/// The queue behind a lease's [`LeaseStream`](crate::dev_agent::LeaseStream): the owner writes
/// it, the lease's holder reads it. Bounded at [`Self::CAPACITY`] lines.
#[derive(Default)]
pub struct LeaseLines {
    state: CrossThreadMutex<LinesState>,
    arrived: CrossThreadCondvar,
    /// The reader's waker, woken by the owner once its own state is let go.
    wake: WakeSlot,
}

impl LeaseLines {
    /// The most lines a lease's stream holds before it counts the rest as missed.
    pub const CAPACITY: usize = 1024;

    /// Queue `event`, or count it missed when the stream is full: the next line that fits is
    /// preceded by an `events.gap` naming how many were missed. Whether a line was queued, a gap
    /// alone included. The reader is not woken: [`Self::wake`] does, where no owner state is
    /// borrowed.
    pub fn push(&self, event: Event) -> bool {
        let mut state = self.state.lock();
        if state.ended {
            return false;
        }
        if state.lines.len() >= Self::CAPACITY {
            state.missed = state.missed.saturating_add(1);
            return false;
        }
        if state.missed > 0 {
            let missed = std::mem::take(&mut state.missed);
            state
                .lines
                .push_back(Event::EventsGap(GapEvent::new(missed)));
            if state.lines.len() >= Self::CAPACITY {
                // The gap took the last place: this line is missed too, and the next gap says so.
                state.missed = 1;
                drop(state);
                self.arrived.notify_all();
                return true;
            }
        }
        state.lines.push_back(event);
        drop(state);
        self.arrived.notify_all();
        true
    }

    /// Queue `event` when there is room for it and for a gap still owed, or give it back
    /// uncounted: for a writer that counts what it loses in rows of its own (a recording's `gap`
    /// and `end` rows).
    ///
    /// # Errors
    ///
    /// The event, when the stream has no room for it or has ended.
    pub fn try_push(&self, event: Event) -> Result<(), Event> {
        let mut state = self.state.lock();
        let owed = usize::from(state.missed > 0);
        if state.ended || state.lines.len().saturating_add(owed) >= Self::CAPACITY {
            return Err(event);
        }
        if owed > 0 {
            let missed = std::mem::take(&mut state.missed);
            state
                .lines
                .push_back(Event::EventsGap(GapEvent::new(missed)));
        }
        state.lines.push_back(event);
        drop(state);
        self.arrived.notify_all();
        Ok(())
    }

    /// Queue `event` past the bound: a line that closes what the reader follows (a recording's
    /// `end` row, `window.closed`), so a reader that fell behind still sees it.
    pub fn push_last(&self, event: Event) {
        let mut state = self.state.lock();
        if state.ended {
            return;
        }
        if state.missed > 0 {
            let missed = std::mem::take(&mut state.missed);
            state
                .lines
                .push_back(Event::EventsGap(GapEvent::new(missed)));
        }
        state.lines.push_back(event);
        drop(state);
        self.arrived.notify_all();
    }

    /// The lease ended: a gap still owed is queued, and nothing after it.
    pub fn end(&self) {
        let mut state = self.state.lock();
        if state.ended {
            return;
        }
        if state.missed > 0 {
            let missed = std::mem::take(&mut state.missed);
            state
                .lines
                .push_back(Event::EventsGap(GapEvent::new(missed)));
        }
        state.ended = true;
        drop(state);
        self.arrived.notify_all();
    }

    /// Wake the reader's waker, contained ([`WakeSlot::wake`]).
    pub fn wake(&self) {
        self.wake.wake();
    }

    /// The next line, if one is queued.
    pub fn try_next(&self) -> Option<Event> {
        self.state.lock().lines.pop_front()
    }

    /// The next line, waiting up to `timeout`; `None` if none came, and once the stream ended.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Event> {
        let deadline = std::time::Instant::now().checked_add(timeout);
        let mut state = self.state.lock();
        loop {
            if let Some(event) = state.lines.pop_front() {
                return Some(event);
            }
            if state.ended {
                return None;
            }
            match deadline {
                Some(deadline) => {
                    if self.arrived.wait_until(&mut state, deadline) == WaitEnd::TimedOut {
                        return state.lines.pop_front();
                    }
                }
                None => self.arrived.wait(&mut state),
            }
        }
    }

    /// Whether the stream ended and every line it queued was taken.
    pub fn is_finished(&self) -> bool {
        let state = self.state.lock();
        state.ended && state.lines.is_empty()
    }

    /// Wake `waker` once a line is queued or the stream ends (see [`WakeSlot`]).
    pub fn register(&self, waker: &Waker) {
        self.wake.register(waker);
    }

    /// How many lines are queued.
    pub fn len(&self) -> usize {
        self.state.lock().lines.len()
    }

    /// Whether no line is queued.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl fmt::Debug for LeaseLines {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.lock();
        f.debug_struct("LeaseLines")
            .field("queued", &state.lines.len())
            .field("missed", &state.missed)
            .field("ended", &state.ended)
            .finish_non_exhaustive()
    }
}

/// Data-only phase cell shared with an internal frame composition driver.
///
/// It lets the widget binding stamp an externally-owned `Copy` phase value
/// at its exact build-to-finalize boundary without invoking foreign code
/// while the binding's inner write guard is held.
#[derive(Debug)]
pub struct FramePhaseMarker<T: Copy> {
    phase: Cell<T>,
    /// Data-only fault injection for downstream `testing` consumers.
    /// Consumed at the next build-to-finalize boundary.
    #[cfg(any(test, feature = "testing"))]
    panic_once_at_boundary: Cell<bool>,
}

impl<T: Copy> FramePhaseMarker<T> {
    /// Create a marker with its initial phase.
    pub fn new(initial_phase: T) -> Self {
        Self {
            phase: Cell::new(initial_phase),
            #[cfg(any(test, feature = "testing"))]
            panic_once_at_boundary: Cell::new(false),
        }
    }

    /// Store the phase that is about to run.
    pub fn set(&self, phase: T) {
        self.phase.set(phase);
    }

    pub(crate) fn set_at_frame_boundary(&self, phase: T) {
        self.phase.set(phase);
        #[cfg(any(test, feature = "testing"))]
        let should_panic = self.panic_once_at_boundary.replace(false);
        #[cfg(any(test, feature = "testing"))]
        assert!(
            !should_panic,
            "frame phase marker — intentional one-shot test panic"
        );
    }

    /// Read the last phase stored.
    #[must_use]
    pub fn get(&self) -> T {
        self.phase.get()
    }

    /// Arm a fixed one-shot panic at the next build-to-finalize boundary.
    ///
    /// This is a data-only runtime test seam: it stores only a phase value
    /// and never accepts executable code across the widget binding's lock.
    #[cfg(any(test, feature = "testing"))]
    pub fn arm_test_panic_once(&self) {
        self.panic_once_at_boundary.set(true);
    }
}

/// A UI runtime-level `GlobalKey` registry spanning several [`WidgetsBinding`]s,
/// one per presentation sharing a UI runtime's `GlobalKeyScope` (ADR-0043 §1).
///
/// Assembled once over the presentations installed at the time
/// [`Self::assemble`] runs, tried in the given order (a UI runtime's mount
/// order). `GlobalKeyScope`'s uniqueness invariant guarantees at most one
/// binding ever answers a given key, so both `lookup` and `visit` try each
/// member by key in turn and stop at the owning presentation without retaining
/// a per-id correlation cache.
#[derive(Debug)]
pub struct GlobalKeyRegistryComposite(crate::key::registry::GlobalKeyRegistryHandle);

impl GlobalKeyRegistryComposite {
    /// Assemble a composite spanning `bindings`' own registries, in order.
    ///
    /// A composite of one binding is that binding's own registry: with a
    /// single member, trying each in turn reduces to asking it directly, so a
    /// UI runtime with one presentation enters its scope without allocating a
    /// composite wrapper.
    #[must_use]
    pub fn assemble<'a>(bindings: impl IntoIterator<Item = &'a WidgetsBinding>) -> Self {
        let mut bindings = bindings.into_iter();
        let first = bindings.next();
        let second = bindings.next();
        if let (Some(only), None) = (first, second) {
            return Self(only.global_key_registry_handle());
        }
        let handles: Vec<crate::key::registry::GlobalKeyRegistryHandle> = first
            .into_iter()
            .chain(second)
            .chain(bindings)
            .map(WidgetsBinding::global_key_registry_handle)
            .collect();
        Self(crate::key::registry::build_composite(handles))
    }

    /// Activate this composite for the dynamic extent of `f` — the
    /// multi-presentation counterpart to
    /// [`BindingRuntime::with_global_key_registry`].
    pub fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        crate::key::registry::with_active_registry(&self.0, f)
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for crate::binding::WidgetsBinding {}
}

/// One GlobalKey claim withdrawn from a closing owner. Dropping it retires
/// the key, during an unwind too (ADR-0281).
pub struct WithdrawnKey(
    #[expect(dead_code, reason = "held only so dropping it retires the key")]
    crate::owner::ScopedKeyOwner,
);

impl std::fmt::Debug for WithdrawnKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WithdrawnKey").finish_non_exhaustive()
    }
}

/// The composition root's access to one [`WidgetsBinding`].
///
/// Sealed: [`WidgetsBinding`] is its only implementation. Callers import it
/// as `use flui_view::__runtime::BindingRuntime as _;` and keep calling the
/// methods on the binding.
pub trait BindingRuntime: sealed::Sealed {
    /// Withdraw graph, rebuild and key authority without invoking widget code.
    fn withdraw_root_owner(&self, preserving: bool);
    /// Withdraw graph, rebuild and key authority without dropping anything:
    /// the withdrawn key owners are returned for the caller to retire.
    fn withdraw_owner_authority(&self) -> Vec<WithdrawnKey>;
    /// Run one owner-runtime entry with this binding's `GlobalKey` registry
    /// active on the current thread.
    ///
    /// Activation is nested and unwind-safe; after `f` returns or panics the
    /// previous UI runtime is restored. Raw TLS/registry handles remain private to
    /// `flui-view`.
    fn with_global_key_registry<R>(&self, f: impl FnOnce() -> R) -> R;

    /// Pump a widget frame and stamp `finalize_phase` at the exact boundary
    /// between the build drain and inactive-element finalization.
    ///
    /// The caller goes on to [`WidgetsBinding::settle_layout_with_builders`],
    /// which unmounts the elements the layout did not claim.
    ///
    /// Only a [`FramePhaseMarker`] write occurs while the binding's inner
    /// write guard and debug building-flag guard remain active; no external
    /// executable callback crosses that lock boundary. Ordinary users call
    /// [`WidgetsBinding::draw_frame`].
    fn draw_frame_with_phase_marker<T: Copy>(
        &self,
        marker: &FramePhaseMarker<T>,
        finalize_phase: T,
    );

    /// This binding's exact local lifecycle source.
    fn lifecycle_source(&self) -> &LifecycleSource;

    /// Deliver to the lifecycle subscribers a state already
    /// committed through [`Self::lifecycle_source`] (the terminal ladder
    /// commits with `commit_terminal`, which
    /// [`WidgetsBinding::handle_app_lifecycle_state_changed`] refuses).
    fn notify_committed_lifecycle(&self);
}

impl BindingRuntime for WidgetsBinding {
    fn withdraw_root_owner(&self, preserving: bool) {
        WidgetsBinding::withdraw_root_owner(self, preserving);
    }
    fn withdraw_owner_authority(&self) -> Vec<WithdrawnKey> {
        WidgetsBinding::withdraw_owner_authority(self)
            .into_iter()
            .map(WithdrawnKey)
            .collect()
    }
    fn with_global_key_registry<R>(&self, f: impl FnOnce() -> R) -> R {
        crate::key::registry::with_active_registry(&self.global_key_registry, f)
    }

    fn draw_frame_with_phase_marker<T: Copy>(
        &self,
        marker: &FramePhaseMarker<T>,
        finalize_phase: T,
    ) {
        self.draw_frame_impl(
            crate::binding::BuildPass::FrameEntry,
            crate::binding::Layout::Follows,
            || marker.set_at_frame_boundary(finalize_phase),
        );
    }

    fn lifecycle_source(&self) -> &LifecycleSource {
        &self.lifecycle
    }

    fn notify_committed_lifecycle(&self) {
        self.lifecycle.drain();
    }
}
