//! The development-agent seam (ADR-0095 §3).
//!
//! A development tool that serves the application's windows to an agent —
//! `flui-app`'s driver agent (ADR-0239) — implements [`DevAgentHook`]; the
//! host or the application installs the instance on its configuration
//! (`flui_app::AppConfig::dev_agent`), and the host hands it an
//! [`AgentWindow`] for each window that has content to read. The trait lives
//! here, below the runtime, so the host never names the tool and the tool
//! never names the runtime: `flui-app` has no edge to any devtools crate, and
//! a package reaches this module through `flui-sdk`
//! (`flui_sdk::view::dev_agent`).
//!
//! An [`AgentWindow`] opens [`WindowLease`]s, one client's standing in the window each
//! (ADR-0421): [`WindowLease::call`] takes a window method's ([`WindowMethod`]) typed
//! parameters and answers its typed output, or the protocol's [`ErrorObject`], so a tool adds
//! nothing per method, and what the call leaves in the window is the lease's until it ends.
//!
//! # What the host promises
//!
//! | Host | `attach` / `detach` | `window_opened` |
//! |------|---------------------|-----------------|
//! | desktop, iOS, Android | yes | each window that mounts a root view |
//! | web | attach only: the page's loop never ends | the page's window |
//!
//! - The event loop that starts first with the hook's configuration takes the
//!   hook and owns it until it ends (ADR-0288 §7). [`DevAgentHook::attach`]
//!   runs once, on that loop's owner thread, before its first window opens.
//!   When it answers that it serves, [`DevAgentHook::detach`] runs once when
//!   that loop ends and the hook is then dropped; when it answers that it
//!   does not, it is dropped at once and nothing else is called.
//! - [`DevAgentHook::window_opened`] runs on the owner thread once a window's
//!   UI runtime is installed, and only between `attach` and `detach`. A window
//!   whose installation fails is never handed over.
//! - [`DevAgentHook::code_reloaded`] runs on the owner thread, between `attach`
//!   and `detach`, for each outcome of a loop that drives a reload hook (the
//!   desktop and iOS loops; [`dev_reload`](crate::dev_reload) has the table).
//! - A hook that panics in any method is dropped and never called again;
//!   the window being opened opens without it.
//!
//! There is no close notification: an [`AgentWindow`] holds its window
//! weakly, so once the window closes every call answers `gone` with kind
//! `window`, [`AgentWindow::is_open`] turns `false`, and each of its leases
//! [`is_ended`](WindowLease::is_ended).
//!
//! While any clone of a window's [`AgentWindow`] is alive, that window
//! collects semantics on every frame, as it does while assistive technology
//! is on; once the hook has dropped every clone (at detach, or with the hook
//! itself when it panics), collection stops at the next frame. A hook that
//! does not serve answers so from `attach` and is handed no window, so it
//! costs the application nothing.
//!
//! # What a hook promises
//!
//! - It never waits on an [`AgentAnswer`] inside a hook method, and never on
//!   the owner thread at all: the owner fills an answer only at its next
//!   drain, a frame boundary, so waiting there waits forever. Serve agents
//!   from threads of the hook's own.
//! - It keeps what it logs free of labels and values: a read returns the
//!   application's text.
//! - It drops every [`AgentWindow`] at `detach`, and keeps none it does not
//!   serve.

use std::any::Any;
use std::fmt;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Weak};
use std::task::Waker;
use std::time::Duration;

use flui_foundation::trail::Trail;
use flui_protocol::events::Event;
use flui_protocol::method::{Addressed, WindowMethod};
use flui_protocol::session::{ClientRole, WindowHolds};
use flui_protocol::{
    error::ErrorCode, error::ErrorObject, error::HandleKind, error::Retry, tree::WindowId,
};

use crate::__runtime::{
    AgentPort, Claim, LeaseEnd, LeaseId, LeaseLines, WakeOnDrop, WakeSlot, WindowCall, reply_pair,
};

/// A development tool that serves the application's windows to an agent,
/// installed by the application and called by the host on the owner thread.
/// See the [module docs](self) for the call order.
///
/// `Send` because the instance travels inside the application's
/// configuration, which is `Send`; the host still calls it only on the owner
/// thread, so an implementation needs no `Sync` and no locking of its own
/// for the calls themselves.
///
/// # Example
///
/// ```
/// use flui_view::dev_agent::{AgentWindow, DevAgentHook};
///
/// /// Keeps every window it is handed, for a server thread to read.
/// #[derive(Default)]
/// struct Windows(Vec<AgentWindow>);
///
/// impl DevAgentHook for Windows {
///     fn attach(&mut self) -> bool {
///         true
///     }
///
///     fn detach(&mut self) {
///         self.0.clear();
///     }
///
///     fn window_opened(&mut self, window: AgentWindow) {
///         self.0.push(window);
///     }
/// }
/// ```
pub trait DevAgentHook: Send + 'static {
    /// Once, when the event loop that took the hook starts, before its first
    /// window: start serving (bind an endpoint, start the threads that answer
    /// agents), and answer whether it serves.
    ///
    /// `false` (the endpoint could not be bound, the build or the
    /// credentials rule serving out) leaves the hook unattached: it is
    /// dropped, handed no window and not detached, so the application
    /// collects no semantics for it.
    #[must_use = "the host attaches the hook only when it serves"]
    fn attach(&mut self) -> bool;

    /// The loop is ending: stop serving and let go of every window. The
    /// host pairs an `attach` that answered `true` with one `detach`, then
    /// drops the hook.
    fn detach(&mut self) {}

    /// A window with content to read has opened.
    fn window_opened(&mut self, window: AgentWindow);

    /// What the host's reload loop did with a version of the code (ADR-0393 §5): each outcome
    /// it gives its reload hook's [`applied`](crate::dev_reload::DevReloadHook::applied), once,
    /// after the reload hook has it. A version that reassembles is reported once, for every UI
    /// runtime that reassembled to it. The default ignores it.
    fn code_reloaded(&mut self, _outcome: &crate::dev_reload::ReloadOutcome<'_>) {}
}

/// The answer to one call on an [`AgentWindow`], filled by the window's
/// owner at its next drain, or later for a request the window holds (a wait,
/// an action's reading, a read of the next scene's layers).
///
/// Dropping it tells the owner nobody takes the answer: a request the window
/// holds is let go at its next look, and a call the owner has yet to take
/// still runs. [`Self::withdraw`] keeps one it has not taken from running.
///
/// Never wait on it on the owner thread, or inside a [`DevAgentHook`] method:
/// the owner answers only at its drain.
#[must_use = "an answer carries the result of the call"]
pub struct AgentAnswer<T> {
    rx: Receiver<Result<T, ErrorObject>>,
    /// Held while someone can take the answer; the owner's reply holds it
    /// weakly.
    _asker: Arc<()>,
    taken: bool,
    /// Woken when the answer can be taken.
    wake: Arc<WakeSlot>,
    claim: Arc<Claim>,
    queued: QueuedCall,
}

/// What became of a call its asker withdrew ([`AgentAnswer::withdraw`]).
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the owner has a call or it does not"
)]
pub enum Withdrawal {
    /// The owner had not taken the call, and never runs it; a lease it opened for one ends as this
    /// answer goes. Its place in the owner's inbox is free once the owner has passed over it.
    Unrun(QueuedCall),
    /// The owner had taken the call: a request it holds is let go at its next look, and any other
    /// runs to its end.
    Taken,
}

/// The place a call that was withdrawn still has in its owner's inbox.
#[derive(Debug)]
pub struct QueuedCall(Weak<WakeOnDrop>);

impl QueuedCall {
    /// The place of the call that `reply` answers: the call goes, and its reply with it.
    pub(crate) fn of(reply: &Arc<WakeOnDrop>) -> Self {
        Self(Arc::downgrade(reply))
    }

    /// Whether the owner has yet to pass over the call.
    #[must_use]
    pub fn is_queued(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl<T> AgentAnswer<T> {
    pub(crate) fn new(
        rx: Receiver<Result<T, ErrorObject>>,
        asker: Arc<()>,
        wake: Arc<WakeSlot>,
        queued: QueuedCall,
    ) -> Self {
        Self {
            rx,
            _asker: asker,
            taken: false,
            wake,
            claim: Arc::default(),
            queued,
        }
    }

    /// What the owner's side of the call takes it by.
    pub(crate) fn claim(&self) -> Arc<Claim> {
        Arc::clone(&self.claim)
    }

    /// Withdraw the call, whose asker waits for it no longer (ADR-0421 §4). Whether the owner had
    /// taken it is settled here, once: a call it had not taken never runs. An answer that came
    /// already goes with this; [`Self::try_take`] takes it first.
    #[must_use = "it says whether the call runs"]
    pub fn withdraw(self) -> Withdrawal {
        if self.claim.withdraw() {
            Withdrawal::Unrun(self.queued)
        } else {
            Withdrawal::Taken
        }
    }

    /// Wake `waker` once the answer can be taken: when the owner sends it,
    /// or when the owner goes without answering. Only the waker registered
    /// last is woken, once; register again for another wake. Take the
    /// answer after registering, so one that arrived first is not missed.
    pub fn register(&self, waker: &Waker) {
        self.wake.register(waker);
    }

    /// The answer, if the owner has sent it; `None` while it has not, and
    /// after the answer has been taken once.
    ///
    /// An owner that went without answering answers `shutting_down`.
    pub fn try_take(&mut self) -> Option<Result<T, ErrorObject>> {
        if self.taken {
            return None;
        }
        let answer = match self.rx.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(owner_gone()),
        };
        self.taken = true;
        Some(answer)
    }

    /// The answer, waiting up to `timeout` for it; `None` if it has not come
    /// by then, and after the answer has been taken once.
    ///
    /// An owner that went without answering answers `shutting_down`.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Option<Result<T, ErrorObject>> {
        if self.taken {
            return None;
        }
        let answer = match self.rx.recv_timeout(timeout) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => Err(owner_gone()),
        };
        self.taken = true;
        Some(answer)
    }
}

impl<T> fmt::Debug for AgentAnswer<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentAnswer")
            .field("taken", &self.taken)
            .finish_non_exhaustive()
    }
}

/// What an answer is when the owner dropped the request unanswered: it shut
/// down, or its UI runtime went.
fn owner_gone() -> ErrorObject {
    ErrorObject::new(
        ErrorCode::ShuttingDown,
        "the window's owner went without answering",
    )
}

/// A window's development seam: ask it for a [`WindowLease`], through which every call is made.
///
/// Handed to [`DevAgentHook::window_opened`] by the host. `Clone + Send +
/// Sync`. It holds the window weakly, so it never keeps a closed window
/// alive, and it keeps the window's semantics collected while any clone is
/// alive: a hook that lets go of every clone ends that work. Its element
/// handles are scoped to this window: another window can report the same
/// `e<n>` for a different element.
#[derive(Clone)]
pub struct AgentWindow {
    id: WindowId,
    port: Weak<dyn AgentPort>,
    /// The application's trail, which what runs for the window is added to.
    trail: Trail,
    /// Keeps the window's semantics collected; opaque to this crate.
    _collecting: Arc<dyn Any + Send + Sync>,
}

// A refusal is the protocol's error object itself, which the caller answers with: boxing it
// would add an allocation to each refusal to save moving a few hundred bytes.
// The error object is under the lint's size only where a pointer is 32 bits.
#[cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::result_large_err,
        reason = "the error object is the answer, returned once per call"
    )
)]
impl AgentWindow {
    pub(crate) fn new(
        id: WindowId,
        port: Weak<dyn AgentPort>,
        collecting: Arc<dyn Any + Send + Sync>,
        trail: Trail,
    ) -> Self {
        Self {
            id,
            port,
            trail,
            _collecting: collecting,
        }
    }

    /// The window's handle, `w<n>` on the wire. Unique within the process.
    #[must_use]
    pub fn id(&self) -> WindowId {
        self.id
    }

    /// The application's trail (ADR-0496): what ran for this window and for every other one the
    /// same host serves. Read on any thread, without the window's owner.
    #[must_use]
    pub const fn trail(&self) -> &Trail {
        &self.trail
    }

    /// Whether the window is still open. A window reported open can close
    /// before the next call, which then answers `gone`.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open_port().is_some()
    }

    /// The port, while the window is open. A call on another thread may
    /// still hold the port after the window closed, so the port's own flag
    /// is read too.
    fn open_port(&self) -> Option<Arc<dyn AgentPort>> {
        self.port.upgrade().filter(|port| port.is_open())
    }

    /// Ask the window for a lease in `role`: the one way to ask it anything (ADR-0421 §1). The
    /// owner admits the lease by delivering it at its next drain; a lease whose answer nobody
    /// takes is withdrawn there, and holds nothing.
    ///
    /// A window admits one driver lease at a time and a bounded number of observers' leases:
    /// the answer is `not_driver`, retry `soon`, while another driver lease is held, and `busy`,
    /// retry `soon`, when the window or its runtime holds as many observers' leases as it
    /// admits.
    ///
    /// # Errors
    ///
    /// `gone` (kind `window`) once the window has closed; `busy`, retry `soon`, when the owner's
    /// inbox has no place for the request; `shutting_down` when the owner has gone.
    pub fn lease(&self, role: ClientRole) -> Result<AgentAnswer<WindowLease>, ErrorObject> {
        let port = self.open_port().ok_or_else(|| window_gone(self.id))?;
        let (reply, answer) = reply_pair::<WindowLease>();
        port.open_lease(role, reply)?;
        Ok(answer)
    }
}

/// One client's standing in one window, from [`AgentWindow::lease`]: the calls it asks and
/// everything they leave in the window (held input, a clock rate, a perf span, recordings,
/// subscriptions, the build status it reported) are the lease's, and its end lets all of it go
/// in one owner turn (ADR-0421 §1, §2).
///
/// `Send`, not `Clone`: one holder, one end. Dropping it ends it, as [`Self::end`] does.
pub struct WindowLease {
    window: WindowId,
    id: LeaseId,
    role: ClientRole,
    port: Weak<dyn AgentPort>,
    /// `None` once ended or withdrawn.
    end: Option<Box<dyn LeaseEnd>>,
    stream: LeaseStream,
}

// As `AgentWindow::lease`: a refusal is the protocol's error object.
#[cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::result_large_err,
        reason = "the error object is the answer, returned once per call"
    )
)]
impl WindowLease {
    pub(crate) fn new(
        window: WindowId,
        id: LeaseId,
        role: ClientRole,
        port: Weak<dyn AgentPort>,
        end: Box<dyn LeaseEnd>,
        lines: Arc<LeaseLines>,
    ) -> Self {
        Self {
            window,
            id,
            role,
            port,
            end: Some(end),
            stream: LeaseStream(lines),
        }
    }

    /// The window the lease stands in.
    #[must_use]
    pub fn window(&self) -> WindowId {
        self.window
    }

    /// The role the lease was opened in.
    #[must_use]
    pub fn role(&self) -> ClientRole {
        self.role
    }

    /// Ask the window `M` with `params` through this lease: the owner answers at its next
    /// drain, or later for a request the window holds (`wait.until`, an action's reading,
    /// `inspect.layer_tree`). What each method answers is the protocol's, documented on its type
    /// in [`flui_protocol::method`], and what it leaves in the window is the lease's.
    ///
    /// Element handles in the answer are this window's. A method the window does not answer in
    /// this build answers `not_supported` naming it.
    ///
    /// # Errors
    ///
    /// The protocol's error object when the call cannot be asked: `invalid_argument` when
    /// `params` name another window; `gone` (kind `window`) once the window has closed and
    /// ended the lease; `busy` when the owner's inbox is full; `shutting_down` when the owner
    /// has gone. The answer carries the rest.
    pub fn call<M: WindowMethod>(
        &self,
        params: M::Params,
    ) -> Result<AgentAnswer<M::Output>, ErrorObject> {
        if let Some(named) = params.window()
            && named != self.window
        {
            return Err(ErrorObject::new(
                ErrorCode::InvalidArgument,
                format!(
                    "{}'s parameters name window {named}; this is window {}",
                    M::NAME,
                    self.window
                ),
            ));
        }
        let (call, answer) = WindowCall::new::<M>(params);
        self.send(call)?;
        Ok(answer)
    }

    /// Ask the window what this lease holds in it (`session.holds`, ADR-0421 §6): the owner
    /// answers at its next drain, after every call the lease sent before this one, from the
    /// lease's record and the input it holds then; `input_queued` says input those calls queued
    /// is still to play.
    ///
    /// # Errors
    ///
    /// `gone` (kind `window`) once the window has closed and ended the lease; `busy` when the
    /// owner's inbox is full; `shutting_down` when the owner has gone. The answer is `gone` when
    /// the window closes or the lease ends before the owner reads the record, `platform` when
    /// reading it panicked, and `shutting_down` when the owner goes first.
    pub fn holds(&self) -> Result<AgentAnswer<WindowHolds>, ErrorObject> {
        let (call, answer) = WindowCall::holds();
        self.send(call)?;
        Ok(answer)
    }

    /// Enqueue `call` on the window's owner, while the window is open and the lease not ended.
    fn send(&self, call: WindowCall) -> Result<(), ErrorObject> {
        let port = self
            .port
            .upgrade()
            .filter(|port| port.is_open() && !self.is_ended())
            .ok_or_else(|| window_gone(self.window))?;
        port.call(self.id, call)
    }

    /// The lease's one stream: its subscriptions' events and its recordings' rows, bounded, with
    /// a gap counted for what it had no room for. It ends when the lease does.
    #[must_use]
    pub fn stream(&self) -> &LeaseStream {
        &self.stream
    }

    /// Whether the window's close ended the lease (ADR-0421 §2): it holds nothing, and every
    /// call answers `gone`.
    #[must_use]
    pub fn is_ended(&self) -> bool {
        self.end.as_ref().is_none_or(|end| end.is_ended())
    }

    /// End the lease now: the owner lets go of everything it holds in one turn, after every call
    /// it sent and before any command sent after this returns. Never unwinds.
    pub fn end(self) {
        drop(self);
    }

    /// Spend the lease's end place without sending its end: the owner's, for a lease it could
    /// not deliver ([`crate::__runtime::withdraw_lease`]).
    pub(crate) fn withdraw(mut self) {
        if let Some(end) = self.end.take() {
            end.withdraw();
        }
    }
}

impl Drop for WindowLease {
    /// Ends the lease. Never unwinds: the end is sent with a place kept for it and the owner's
    /// wake runs contained, so a lease dropped while another unwinds cannot abort the process.
    fn drop(&mut self) {
        if let Some(end) = self.end.take() {
            end.end();
        }
    }
}

impl fmt::Debug for WindowLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowLease")
            .field("window", &self.window)
            .field("lease", &self.id.get())
            .field("role", &self.role)
            .field("ended", &self.is_ended())
            .finish_non_exhaustive()
    }
}

/// A lease's one stream (ADR-0421 §1): the events its subscriptions select, as `window.*`,
/// `input.entry_added` and `events.gap` events, and its recordings' rows, as
/// `recording.row` and `recording.native_line` events, in the order the window queued them.
///
/// Bounded: when lines outrun the reader, the ones that do not fit are counted, and the next line
/// that fits is preceded by an `events.gap` naming how many were missed; a recording counts the
/// rows it lost in its own `gap` and `end` rows. The stream ends when the lease does.
///
/// Never wait on it on the owner thread, or inside a [`DevAgentHook`] method: the owner fills it
/// at frame boundaries.
pub struct LeaseStream(Arc<LeaseLines>);

impl LeaseStream {
    /// The next line, if one is queued.
    #[must_use]
    pub fn try_next(&self) -> Option<Event> {
        self.0.try_next()
    }

    /// The next line, waiting up to `timeout` for one; `None` if none came by then, and once the
    /// stream has ended. Never call this on the owner thread.
    #[must_use]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Event> {
        self.0.recv_timeout(timeout)
    }

    /// Whether the stream has ended and every line it queued was taken.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    /// Whether no line is queued now: a reader that keeps a line back for want of room holds
    /// on only while this is false.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Wake `waker` once a line is queued or the stream ends. Only the waker registered last is
    /// woken, once; register again for another wake, and read after registering.
    pub fn register(&self, waker: &Waker) {
        self.0.register(waker);
    }
}

impl fmt::Debug for LeaseStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LeaseStream")
            .field("finished", &self.is_finished())
            .finish_non_exhaustive()
    }
}

/// What every call on a closed window answers.
fn window_gone(window: WindowId) -> ErrorObject {
    ErrorObject::new(ErrorCode::Gone, "the window has closed")
        .retry(Retry::Never)
        .handle(HandleKind::Window, window.to_string())
}

impl fmt::Debug for AgentWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentWindow")
            .field("id", &self.id)
            .field("open", &self.is_open())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use flui_protocol::method::{ElementPerformAction, WindowSnapshot};
    use flui_protocol::{tree::ReadParams, tree::Tree};

    use super::*;
    use crate::__runtime::Reply;

    static_assertions::assert_impl_all!(AgentWindow: Send, Sync, Clone);
    static_assertions::assert_impl_all!(AgentAnswer<Tree>: Send);
    static_assertions::assert_impl_all!(WindowLease: Send);
    static_assertions::assert_not_impl_any!(WindowLease: Clone);

    /// Delivers every lease it is asked for, answers every read with an empty tree, and counts
    /// the ends it is sent.
    #[derive(Default)]
    struct Leasing {
        ends: std::sync::atomic::AtomicUsize,
        closed: AtomicBool,
        me: std::sync::OnceLock<Weak<dyn AgentPort>>,
    }

    /// The port's end of one lease.
    struct End {
        port: Arc<Leasing>,
        spent: Arc<AtomicBool>,
    }

    impl LeaseEnd for End {
        fn is_ended(&self) -> bool {
            self.spent.load(Ordering::Acquire)
        }

        fn end(self: Box<Self>) {
            if !self.spent.swap(true, Ordering::AcqRel) {
                self.port.ends.fetch_add(1, Ordering::AcqRel);
            }
        }

        fn withdraw(self: Box<Self>) {
            self.spent.store(true, Ordering::Release);
        }
    }

    struct Port(Arc<Leasing>);

    impl AgentPort for Port {
        fn is_open(&self) -> bool {
            !self.0.closed.load(Ordering::Acquire)
        }

        fn open_lease(
            &self,
            role: ClientRole,
            reply: Reply<WindowLease>,
        ) -> Result<(), ErrorObject> {
            let id = LeaseId::new(std::num::NonZeroU64::new(1).expect("non-zero"));
            let end = Box::new(End {
                port: Arc::clone(&self.0),
                spent: Arc::default(),
            });
            let port = self.0.me.get().expect("set at construction").clone();
            let lease = crate::__runtime::window_lease(
                WindowId::from_u64(3).expect("non-zero"),
                id,
                role,
                port,
                end,
                Arc::default(),
            );
            if let Err(Ok(lease)) = reply.deliver(Ok(lease)) {
                crate::__runtime::withdraw_lease(lease);
            }
            Ok(())
        }

        fn call(&self, _: LeaseId, call: WindowCall) -> Result<(), ErrorObject> {
            let call = call.take().expect("nobody withdrew it");
            if let Ok((_, reply)) = call.open::<WindowSnapshot>() {
                reply.send(Ok(Tree::new(Vec::new(), false)));
            }
            Ok(())
        }
    }

    fn port() -> (Arc<Leasing>, Arc<dyn AgentPort>) {
        let leasing = Arc::new(Leasing::default());
        let port: Arc<dyn AgentPort> = Arc::new(Port(Arc::clone(&leasing)));
        leasing
            .me
            .set(Arc::downgrade(&port))
            .unwrap_or_else(|_| unreachable!("set once"));
        (leasing, port)
    }

    /// A window is asked through a lease the owner delivered; a call naming another window is
    /// refused before it is sent; ending the lease sends its end once, and so does dropping an
    /// answer that holds a delivered lease; a closed window refuses a lease `gone`.
    #[test]
    fn a_window_is_asked_through_the_lease_its_owner_delivered() {
        let id = WindowId::from_u64(3).expect("non-zero");
        let other = WindowId::from_u64(4).expect("non-zero");
        let (leasing, port) = port();
        let collecting: Arc<dyn Any + Send + Sync> = Arc::new(());
        let window = crate::__runtime::agent_window(
            id,
            Arc::downgrade(&port),
            Arc::clone(&collecting),
            Trail::new(),
        );
        assert_eq!(Arc::strong_count(&collecting), 2, "the window holds it");

        let lease = window
            .lease(ClientRole::Driver)
            .expect("the window is open")
            .try_take()
            .expect("delivered at once")
            .expect("admitted");
        assert_eq!((lease.window(), lease.role()), (id, ClientRole::Driver));
        assert!(!lease.is_ended());
        let mut answer = lease
            .call::<WindowSnapshot>(ReadParams::new(id))
            .expect("the port is alive");
        assert!(matches!(answer.try_take(), Some(Ok(_))));
        assert!(answer.try_take().is_none(), "an answer is taken once");
        let elsewhere = lease
            .call::<WindowSnapshot>(ReadParams::new(other))
            .expect_err("the parameters name another window");
        assert_eq!(elsewhere.code, ErrorCode::InvalidArgument);
        assert_eq!(leasing.ends.load(Ordering::Acquire), 0);
        lease.end();
        assert_eq!(
            leasing.ends.load(Ordering::Acquire),
            1,
            "the end is sent once"
        );

        // An answer dropped untaken holds the lease the owner delivered into it, whose end is
        // sent as it drops: the owner admitted it. (An asker gone before the delivery is the
        // owner's to withdraw, which the runtime's `an_open_whose_asker_went_is_not_admitted`
        // holds.)
        drop(
            window
                .lease(ClientRole::Observer)
                .expect("the window is open"),
        );
        assert_eq!(leasing.ends.load(Ordering::Acquire), 2);

        leasing.closed.store(true, Ordering::Release);
        assert!(!window.is_open());
        let gone = window.lease(ClientRole::Driver).expect_err("closed");
        assert_eq!(
            (gone.code, gone.retry, gone.kind, gone.handle.as_deref()),
            (
                ErrorCode::Gone,
                Retry::Never,
                Some(HandleKind::Window),
                Some("w3")
            )
        );
        drop(window);
        assert_eq!(Arc::strong_count(&collecting), 1, "dropping lets go");
    }

    /// A lease's stream counts what it has no room for and says so before the next line that
    /// fits; a writer that counts its own losses is given its line back; the end follows.
    #[test]
    fn a_lease_stream_counts_a_gap_before_the_next_line_that_fits() {
        use flui_protocol::events::{GapEvent, WindowEvent};
        let lines = crate::__runtime::LeaseLines::default();
        let closed = Event::WindowClosed(WindowEvent::new(WindowId::from_u64(3).expect("w3")));
        for _ in 0..crate::__runtime::LeaseLines::CAPACITY {
            assert!(lines.push(closed.clone()));
        }
        assert!(!lines.push(closed.clone()), "past the bound it is missed");
        assert!(
            lines.try_push(closed.clone()).is_err(),
            "and refused uncounted"
        );
        assert!(lines.try_next().is_some());
        assert!(lines.try_next().is_some());
        assert!(lines.push(closed.clone()));
        assert_eq!(lines.len(), crate::__runtime::LeaseLines::CAPACITY);
        let tail: Vec<Event> = std::iter::from_fn(|| lines.try_next()).collect();
        assert_eq!(
            tail[tail.len() - 2..],
            [Event::EventsGap(GapEvent::new(1)), closed.clone()]
        );
        lines.end();
        assert!(lines.is_finished());
        assert!(!lines.push(closed));
    }

    /// A queued call's `Debug` names its method and leaves its parameters out, so a value an
    /// agent sets never reaches a log, and the call opens only as the method it was made for.
    #[test]
    fn a_window_call_shows_only_its_method_and_opens_only_as_it() {
        const VALUE: &str = "correct horse battery staple";
        let element = flui_protocol::tree::ElementRef::new(
            WindowId::from_u64(3).expect("non-zero"),
            flui_protocol::tree::ElementId::from_u64(7).expect("non-zero"),
        );
        let (call, _answer) = WindowCall::new::<ElementPerformAction>(
            flui_protocol::act::ActParams::set_value(element, VALUE),
        );
        let shown = format!("{call:?}");
        assert!(shown.contains("element.perform_action"), "{shown}");
        assert!(!shown.contains(VALUE), "a value reached Debug: {shown}");

        let call = call
            .take()
            .expect("nobody withdrew it")
            .open::<WindowSnapshot>()
            .expect_err("an act is not a read");
        let (params, _reply) = call
            .open::<ElementPerformAction>()
            .expect("an act opens as one");
        assert_eq!(params.value.as_deref(), Some(VALUE));
    }
}
