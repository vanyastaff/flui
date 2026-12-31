//! Closed cross-thread application commands. UI factories never enter this state.
use flui_engine::device::DeviceReport;
use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use flui_foundation::{ClaimHandle, ClaimOutcome, ClaimSlot, PresentationAddress, claim_slot};
use flui_native::PlatformProxy;
use flui_runtime::owner_turn::{
    QuitAnswered, QuitConsultation, QuitFinished, QuitRequest, QuitVerdict,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
};

/// Failure to admit an application command.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AppControlError {
    /// The application has committed to shutdown.
    #[error("application owner is closed")]
    OwnerGone,
    /// Too many outstanding result receivers.
    #[error("main-window request capacity {capacity} is exhausted")]
    Capacity {
        /// Maximum simultaneous result receivers.
        capacity: usize,
    },
    /// The operating system rejected the owner notification.
    #[error("application wake failed: {message}")]
    WakeFailed {
        /// Operating-system notification diagnostic.
        message: String,
    },
}

/// Failure to register a fragment program through
/// [`AppHandle::register_fragment_program`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FragmentProgramError {
    /// The application owner is closed or could not be woken.
    #[error(transparent)]
    Control(#[from] AppControlError),
    /// `naga` rejected the fragment program's WGSL module.
    #[error("invalid fragment program `{label}`: {reason}")]
    InvalidShader {
        /// The program's label.
        label: String,
        /// Validation diagnostic.
        reason: String,
    },
    /// [`MAX_REGISTERED_PROGRAMS`](flui_engine::MAX_REGISTERED_PROGRAMS) other
    /// programs are already registered.
    #[error("registered fragment program limit ({limit}) reached")]
    LimitReached {
        /// Maximum concurrently registered programs.
        limit: usize,
    },
}

/// A main window could not be opened or shown.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum AppWindowError {
    /// Native creation failed; retains the original platform error.
    #[error("native window creation failed: {source}")]
    Native {
        /// Original error, shared across coalesced request replies.
        #[source]
        source: Arc<dyn std::error::Error + Send + Sync>,
    },
    /// GPU initialization failed.
    #[error("renderer initialization failed: {source}")]
    Renderer {
        /// Original renderer error.
        #[source]
        source: Arc<dyn std::error::Error + Send + Sync>,
    },
    /// Runtime construction, registration or root mounting failed.
    #[error("root mount failed: {source}")]
    Mount {
        /// Original initialization error.
        #[source]
        source: Arc<dyn std::error::Error + Send + Sync>,
    },
    /// The user factory unwound; text follows the configured failure policy.
    #[error("root factory panicked: {message}")]
    FactoryPanicked {
        /// Materialized panic text; arbitrary payloads are never retained.
        message: super::PanicText,
    },
    /// Installation unwound after native creation.
    #[error("window installation panicked: {message}")]
    InstallerPanicked {
        /// Materialized panic text; arbitrary payloads are never retained.
        message: super::PanicText,
    },
    /// The existing window could not be revealed.
    #[error("window could not be shown: {source}")]
    Show {
        /// Original native reveal error.
        #[source]
        source: Arc<dyn std::error::Error + Send + Sync>,
    },
    /// Shutdown cancelled an admitted intent before installation completed.
    #[error("application shutdown cancelled the window request")]
    Cancelled,
}

pub(crate) type Reply = ClaimSlot<Result<PresentationAddress, AppWindowError>>;
const WAITER_CAPACITY: usize = 64;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Accepting,
    Quitting,
    Closed,
}
struct State {
    phase: Phase,
    /// A quit the application or the platform asked for, until the owner
    /// commits it or it is cancelled.
    quit: QuitRequest,
    intent: bool,
    /// A reopen asked while a quit was asked, consulted or deferred: shown
    /// once the quit is abandoned, dropped once it commits.
    reopen_after_quit: bool,
    /// How many openings of the main window failed (`settle` with an error,
    /// `fail_pending`), saturating.
    failed_openings: u64,
    active: bool,
    batch: Option<Arc<()>>,
    superseded: bool,
    closing: Option<PresentationAddress>,
    open_address: Option<PresentationAddress>,
    active_replies: Vec<Reply>,
    outstanding: usize,
    replies: Vec<Reply>,
}

/// Thread-safe application control. It never retains a widget tree or UI factory.
#[derive(Clone)]
pub struct AppHandle {
    pub(crate) ingress: Arc<Ingress>,
}
impl std::fmt::Debug for AppHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppHandle").finish_non_exhaustive()
    }
}
impl AppHandle {
    /// Admit a coalesced show request. Dropping its receiver does not cancel intent.
    ///
    /// # Errors
    ///
    /// [`AppControlError::OwnerGone`] once the application has shut down,
    /// [`AppControlError::Capacity`] while too many show requests are waiting
    /// for their reply, and [`AppControlError::WakeFailed`] when the owner
    /// could not be woken to ask.
    pub fn request_show_main_window(&self) -> Result<WindowRequest, AppControlError> {
        self.ingress.request_show()
    }
    /// Ask to quit the application.
    ///
    /// The quit is a close every presentation may refuse, as
    /// [`CloseReason::Program`](crate::app::CloseReason::Program). On the
    /// owner's next turn each one is asked: its close guard first, then its
    /// close-request handler. When none refuses, new work is fenced and the
    /// application shuts down as it always did. When some refuse, each
    /// records the close on its guard and the quit is deferred: it goes ahead
    /// once every record is carried out (the holds released, or
    /// `PendingClose::discard_and_close`), without asking again, and is
    /// cancelled when one is resolved with `PendingClose::stay_open`. A
    /// refusal that records nothing, a handler that panicked or a
    /// presentation without a guard, cancels the quit at once. A second call
    /// while the quit is deferred asks every presentation again.
    ///
    /// # Errors
    ///
    /// [`AppControlError::OwnerGone`] once the application has shut down,
    /// and [`AppControlError::WakeFailed`] when the owner could not be woken
    /// to ask.
    pub fn request_quit(&self) -> Result<(), AppControlError> {
        let mut state = self.ingress.state.lock();
        match state.phase {
            Phase::Closed => return Err(AppControlError::OwnerGone),
            Phase::Quitting => return Ok(()),
            Phase::Accepting => {}
        }
        self.ingress.proxy.wake().map_err(control_error)?;
        state.quit.ask();
        Ok(())
    }
    /// Ask every window whose GPU device rebuild was given up to try for
    /// another device now (ADR-0267).
    ///
    /// A device that keeps failing to rebuild is given up after ten failures
    /// at the one-second retry ceiling, about twelve seconds after the loss
    /// when each attempt fails at once (each request whose driver hangs adds
    /// its five-second deadline, so about ninety seconds when every one does):
    /// the window reports
    /// [`DeviceRecovery::Abandoned`](crate::DeviceRecovery::Abandoned) through
    /// its [`FrameFailureHandler`](crate::FrameFailureHandler) and shows its last
    /// frame until another device came. The host tries for one by itself, on a
    /// delay that grows to minutes and ends, and when the user acts (ADR-0602);
    /// this call tries at once, typically after the user installed a driver or
    /// reconnected a GPU. A window whose device is healthy, still being rebuilt,
    /// or whose renderer is
    /// [`DeviceRecovery::Dead`](crate::DeviceRecovery::Dead) ignores the
    /// request: a dead raster thread still holds the device, so no rebuild
    /// can replace it.
    ///
    /// Every rendering window of the application this handle controls follows
    /// the request.
    ///
    /// # Errors
    ///
    /// [`AppControlError::OwnerGone`] once the application has shut down.
    pub fn retry_render_device(&self) -> Result<(), AppControlError> {
        if self.ingress.state.lock().phase == Phase::Closed {
            return Err(AppControlError::OwnerGone);
        }
        self.ingress.device_retry.request();
        Ok(())
    }

    /// The GPU device the application's windows draw on: the backend the
    /// probe chose, the adapter under it, whether that adapter is software
    /// (WARP, llvmpipe, lavapipe, SwiftShader) and each limit it lowered from
    /// what the engine asks for. A host reads it to say why rendering is
    /// slow or to turn effects down on a software adapter.
    ///
    /// `None` before the first window placed the renderer, while the device
    /// is lost (until a rebuild or a retried device is installed, when the
    /// report names the adapter that answered), once the application shut
    /// down, and on a renderer that draws on no GPU adapter a probe chose.
    /// Callable from any thread.
    #[must_use]
    pub fn device_report(&self) -> Option<DeviceReport> {
        self.ingress.device_reports.current()
    }

    /// Register `draws`' fragment program so the GPU context compiles its
    /// pipelines ahead of the frames that draw it and retains them across
    /// critical memory trims and device rebuilds (ADR-0456 §1).
    ///
    /// Registering a program already registered replaces its earlier
    /// [`ProgramDraws`](flui_engine::ProgramDraws). Callable from any thread,
    /// before the first window opens (such as from
    /// [`Application::on_ready`](crate::Application::on_ready)) or while
    /// windows are open.
    ///
    /// # Errors
    /// [`FragmentProgramError::Control`] once the application has shut down or
    /// when waking the owner fails, [`FragmentProgramError::InvalidShader`]
    /// when `naga` rejects the program, and
    /// [`FragmentProgramError::LimitReached`] when
    /// [`MAX_REGISTERED_PROGRAMS`](flui_engine::MAX_REGISTERED_PROGRAMS) other
    /// programs are already registered.
    pub fn register_fragment_program(
        &self,
        draws: flui_engine::ProgramDraws,
    ) -> Result<(), FragmentProgramError> {
        crate::app::runner::raster_host::HostPrograms::validate(&draws)?;
        let state = self.ingress.state.lock();
        if state.phase == Phase::Closed {
            return Err(AppControlError::OwnerGone.into());
        }
        let staged = self.ingress.programs.stage_register(draws)?;
        if let Err(error) = self.ingress.proxy.wake() {
            self.ingress.programs.rollback_register(staged);
            drop(state);
            return Err(control_error(error).into());
        }
        drop(state);
        crate::app::runner::raster_host::HostPrograms::commit_register(staged);
        Ok(())
    }

    /// Drop `program`'s registration and the pipelines it kept (ADR-0456 §1).
    ///
    /// # Errors
    /// [`AppControlError::OwnerGone`] once the application has shut down, and
    /// [`AppControlError::WakeFailed`] when waking the owner fails.
    pub fn unregister_fragment_program(
        &self,
        program: &flui_painting::paint::FragmentProgram,
    ) -> Result<(), AppControlError> {
        let state = self.ingress.state.lock();
        if state.phase == Phase::Closed {
            return Err(AppControlError::OwnerGone);
        }
        let staged = self.ingress.programs.stage_unregister(program);
        if let Err(error) = self.ingress.proxy.wake() {
            self.ingress.programs.rollback_unregister(staged);
            drop(state);
            return Err(control_error(error));
        }
        drop(state);
        crate::app::runner::raster_host::HostPrograms::commit_unregister(staged);
        Ok(())
    }
}

/// Receipt for showing the main window. Success means mounted/wired and redraw requested,
/// not that the compositor presented a frame or the OS granted focus.
/// Dropping the receipt abandons observation, without cancelling admitted work.
#[derive(Debug)]
#[must_use = "observe window installation success or failure"]
pub struct WindowRequest {
    reply: ClaimHandle<Result<PresentationAddress, AppWindowError>>,
}
impl WindowRequest {
    /// Take a completed result without blocking the owner thread.
    pub fn try_result(&mut self) -> Option<Result<PresentationAddress, AppWindowError>> {
        let mut ctx = Context::from_waker(std::task::Waker::noop());
        match Pin::new(&mut *self).poll(&mut ctx) {
            Poll::Ready(result) => Some(result),
            Poll::Pending => None,
        }
    }
}
impl Future for WindowRequest {
    type Output = Result<PresentationAddress, AppWindowError>;
    fn poll(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.reply).poll(ctx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(ClaimOutcome::Delivered(result)) => Poll::Ready(result),
            Poll::Ready(ClaimOutcome::OwnerGone | ClaimOutcome::AlreadyClaimed) => {
                Poll::Ready(Err(AppWindowError::Cancelled))
            }
        }
    }
}

/// The application's requests to rebuild a given-up GPU device (ADR-0267),
/// shared by [`AppHandle`] and the windows that render.
#[derive(Default)]
pub(crate) struct DeviceRetry {
    /// Requests so far; a window compares it with the count it last acted on.
    requests: AtomicU64,
    /// Each rendering window's frame wake, held weakly so a closed window's
    /// UI runtime is not kept alive.
    wakes: CrossThreadMutex<Vec<Weak<dyn Fn() + Send + Sync>>>,
}
impl DeviceRetry {
    /// Follow the requests on behalf of a window that `wake` asks a frame of.
    pub(crate) fn watch(self: &Arc<Self>, wake: &Arc<dyn Fn() + Send + Sync>) -> DeviceRetryWatch {
        let mut wakes = self.wakes.lock();
        wakes.retain(|wake| wake.strong_count() > 0);
        wakes.push(Arc::downgrade(wake));
        drop(wakes);
        DeviceRetryWatch {
            seen: self.requests.load(Ordering::Acquire),
            retry: Arc::clone(self),
        }
    }
    /// Count a request and ask every live window for a frame, which acts on
    /// it. The wakes run without the list's lock held.
    fn request(&self) {
        self.requests.fetch_add(1, Ordering::AcqRel);
        let wakes: Vec<_> = self.wakes.lock().iter().filter_map(Weak::upgrade).collect();
        for wake in wakes {
            wake();
        }
    }
}

/// One window's view of [`DeviceRetry`]: whether a request arrived since its
/// last frame.
pub(crate) struct DeviceRetryWatch {
    retry: Arc<DeviceRetry>,
    seen: u64,
}
impl DeviceRetryWatch {
    /// Whether the application asked for a rebuild since the last call.
    pub(crate) fn take_request(&mut self) -> bool {
        let requests = self.retry.requests.load(Ordering::Acquire);
        let requested = requests != self.seen;
        self.seen = requests;
        requested
    }
}
pub(crate) struct Ingress {
    state: CrossThreadMutex<State>,
    proxy: PlatformProxy,
    device_retry: Arc<DeviceRetry>,
    /// The device the loop's executor draws on.
    device_reports: crate::app::runner::raster_host::DeviceReports,
    /// Fragment programs registered with the loop's raster host.
    programs: crate::app::runner::raster_host::HostPrograms,
}
impl Ingress {
    pub(crate) fn new(
        proxy: PlatformProxy,
        startup_open: bool,
        device_reports: crate::app::runner::raster_host::DeviceReports,
        programs: crate::app::runner::raster_host::HostPrograms,
    ) -> Arc<Self> {
        Arc::new(Self {
            device_retry: Arc::default(),
            device_reports,
            programs,
            proxy,
            state: CrossThreadMutex::new(State {
                phase: Phase::Accepting,
                quit: QuitRequest::new(),
                intent: startup_open,
                reopen_after_quit: false,
                failed_openings: 0,
                active: false,
                batch: None,
                superseded: false,
                closing: None,
                open_address: None,
                active_replies: Vec::new(),
                outstanding: 0,
                replies: Vec::new(),
            }),
        })
    }
    pub(crate) fn device_retry(&self) -> &Arc<DeviceRetry> {
        &self.device_retry
    }
    pub(crate) fn handle(self: &Arc<Self>) -> AppHandle {
        AppHandle {
            ingress: Arc::clone(self),
        }
    }
    fn request_show(&self) -> Result<WindowRequest, AppControlError> {
        let (reply, receiver) = claim_slot(Arc::new(|| {}));
        let mut state = self.state.lock();
        if state.phase != Phase::Accepting {
            return Err(AppControlError::OwnerGone);
        }
        if state.outstanding == WAITER_CAPACITY {
            return Err(AppControlError::Capacity {
                capacity: WAITER_CAPACITY,
            });
        }
        // Notification is nonblocking and invokes no user code. Serialize it
        // with admission so another sender cannot acknowledge a failed post.
        self.proxy.wake().map_err(control_error)?;
        state.outstanding += 1;
        if state.active && !state.superseded && state.closing.is_none() {
            state.active_replies.push(reply);
        } else {
            state.intent = true;
            state.replies.push(reply);
        }
        Ok(WindowRequest { reply: receiver })
    }
    /// Show the main window for the platform's reopen or for opened URLs
    /// that found no window. A reopen made while a quit is asked, consulted
    /// or deferred (a close guard waiting on the user) waits for the quit:
    /// it is shown if the quit is abandoned and dropped if it commits, as
    /// AppKit ignores a reopen once it terminates.
    ///
    /// Answers whether it took the reopen: `false` once the application no
    /// longer accepts windows or its owner cannot be woken.
    #[must_use = "a reopen not taken opens no window"]
    pub(crate) fn request_native_show(&self) -> bool {
        let mut state = self.state.lock();
        if state.phase != Phase::Accepting {
            return false;
        }
        if state.quit.is_pending() {
            state.reopen_after_quit = true;
            return true;
        }
        Self::show_for_reopen(state, &self.proxy)
    }

    /// Ask the owner to show the main window for a reopen, unless one is
    /// shown and stays; whether the owner was asked.
    fn show_for_reopen(mut state: CrossThreadMutexGuard<'_, State>, proxy: &PlatformProxy) -> bool {
        if let Err(error) = proxy.wake() {
            drop(state);
            tracing::error!(%error, "native reopen could not notify application owner");
            return false;
        }
        if !state.active || state.superseded || state.closing.is_some() {
            state.intent = true;
        }
        true
    }

    /// The main window's address while it is open.
    pub(crate) fn open_address(&self) -> Option<PresentationAddress> {
        self.state.lock().open_address
    }

    /// How many openings of the main window have failed: an opened URL bound
    /// to an opening is refused once this grows.
    pub(crate) fn failed_openings(&self) -> u64 {
        self.state.lock().failed_openings
    }

    /// Whether a main window is being opened, or is asked for and about to
    /// be: an opened URL that arrives now is bound to that opening.
    pub(crate) fn is_opening(&self) -> bool {
        let state = self.state.lock();
        state.phase == Phase::Accepting && (state.active || state.intent)
    }

    /// The quit was abandoned: show the main window a reopen asked for while
    /// it was pending.
    fn quit_abandoned(mut state: CrossThreadMutexGuard<'_, State>, proxy: &PlatformProxy) {
        if std::mem::take(&mut state.reopen_after_quit) {
            Self::show_for_reopen(state, proxy);
        }
    }
    /// Ask the owner for a turn through this ingress's proxy, from any
    /// thread (a pending window's waker settles the opening off the owner):
    /// the next turn routes the opened URLs bound to the opening. A refused
    /// wake means the owner is ending, whose end refuses what waits; it is
    /// not logged, so a waker runs no subscriber.
    fn request_turn(&self) {
        let _ = self.proxy.wake();
    }
    pub(crate) fn wake_owner(&self) {
        if let Err(error) = self.proxy.wake() {
            tracing::debug!(%error, "application owner wake unavailable");
        }
    }
    pub(crate) fn accepting(&self) -> bool {
        self.state.lock().phase == Phase::Accepting
    }
    pub(crate) fn begin(&self) -> bool {
        let mut state = self.state.lock();
        if state.phase != Phase::Accepting
            || state.active
            || state.closing.is_some()
            || !state.intent
        {
            return false;
        }
        state.intent = false;
        state.active = true;
        state.batch = Some(Arc::new(()));
        state.superseded = false;
        state.active_replies = std::mem::take(&mut state.replies);
        true
    }
    /// Fence a closing generation even when its controller is checked out.
    pub(crate) fn begin_close(&self, address: PresentationAddress) {
        let mut state = self.state.lock();
        if state.open_address == Some(address) || (state.open_address.is_none() && state.active) {
            state.closing = Some(address);
            state.superseded = true;
        }
    }
    pub(crate) fn finish_close(&self, address: PresentationAddress) {
        let mut state = self.state.lock();
        if state.closing == Some(address) {
            state.closing = None;
            state.open_address = None;
            // Superseded remains latched until the old active batch settles.
        }
    }
    pub(crate) fn settle(&self, result: Result<PresentationAddress, AppWindowError>) {
        let (replies, result) = {
            let mut state = self.state.lock();
            let result = if state.phase != Phase::Accepting || !state.active {
                Err(AppWindowError::Cancelled)
            } else {
                result
            };
            state.active = false;
            state.batch = None;
            state.superseded = false;
            match &result {
                Ok(address) if state.phase == Phase::Accepting => {
                    state.open_address = Some(*address);
                }
                Ok(_) => {}
                Err(_) => state.failed_openings = state.failed_openings.saturating_add(1),
            }
            let replies = std::mem::take(&mut state.active_replies);
            state.outstanding = state
                .outstanding
                .checked_sub(replies.len())
                .expect("BUG: active reply count exceeds admitted requests");
            (replies, result)
        };
        Self::deliver(replies, result);
        // The main window opened or failed to: opened URLs bound to this
        // opening are delivered or refused on the next owner turn.
        self.request_turn();
        // A close/dispose callback may have reserved the next generation.
        let pending = {
            let state = self.state.lock();
            state.phase == Phase::Accepting && state.intent
        };
        if pending {
            self.wake_owner();
        }
    }
    pub(crate) fn active_batch(&self) -> Arc<()> {
        self.state
            .lock()
            .batch
            .clone()
            .expect("BUG: pending creation has an active batch")
    }
    /// Settle exactly the failed pending generation, never a replacement request.
    pub(crate) fn fail_pending(&self, batch: &Arc<()>, error: AppWindowError) -> bool {
        let replies = {
            let mut state = self.state.lock();
            if !state
                .batch
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, batch))
            {
                return false;
            }
            state.active = false;
            state.batch = None;
            state.failed_openings = state.failed_openings.saturating_add(1);
            let replies = std::mem::take(&mut state.active_replies);
            state.outstanding = state
                .outstanding
                .checked_sub(replies.len())
                .expect("BUG: failed batch exceeds admitted requests");
            replies
        };
        Self::deliver(replies, Err(error));
        // Opened URLs bound to this opening are refused on the next turn.
        self.request_turn();
        true
    }
    fn deliver(replies: Vec<Reply>, result: Result<PresentationAddress, AppWindowError>) {
        for reply in replies {
            contain(|| {
                let _ = reply.deliver(result.clone());
            });
            contain(|| drop(reply));
        }
    }
    /// The quit the user or the system asked the platform for (AppKit's
    /// Quit): asked of every presentation as
    /// [`AppHandle::request_quit`] asks it, so the platform keeps running and
    /// the owner's next turn decides. Quit at once only when the application
    /// has shut down already; a quit already committed goes on by itself. An
    /// owner that cannot be woken to ask keeps the application running: the
    /// user's quit is lost, which the user sees and repeats, where quitting
    /// past the presentations would lose what they hold.
    pub(crate) fn platform_quit_asked(self: &Arc<Self>) -> flui_native::QuitAnswer {
        match self.handle().request_quit() {
            Ok(()) => flui_native::QuitAnswer::KeepRunning,
            Err(AppControlError::OwnerGone) => flui_native::QuitAnswer::Quit,
            Err(error) => {
                tracing::error!(%error, "the platform's quit could not be asked of the windows");
                flui_native::QuitAnswer::KeepRunning
            }
        }
    }

    /// Quit now, past every presentation: the application's own failure
    /// (its initial window, a service that would not start, `on_ready`
    /// panicking), which no presentation may refuse. New work is fenced at
    /// once.
    pub(crate) fn quit_now(&self) -> Result<(), AppControlError> {
        let mut state = self.state.lock();
        if state.phase == Phase::Closed {
            return Err(AppControlError::OwnerGone);
        }
        Self::commit_quit(&mut state, &self.proxy)
    }

    fn commit_quit(state: &mut State, proxy: &PlatformProxy) -> Result<(), AppControlError> {
        state.phase = Phase::Quitting;
        state.quit.clear();
        state.reopen_after_quit = false;
        proxy.request_quit().map_err(control_error)
    }

    /// Carry out what a change of the quit asks: commit it, or show the main
    /// window a reopen asked for while it was pending.
    fn follow_quit(&self, mut state: CrossThreadMutexGuard<'_, State>, verdict: QuitVerdict) {
        match verdict {
            QuitVerdict::Commit => {
                if let Err(error) = Self::commit_quit(&mut state, &self.proxy) {
                    drop(state);
                    tracing::error!(%error, "quit notification failed");
                }
            }
            QuitVerdict::Abandoned => Self::quit_abandoned(state, &self.proxy),
            // Nothing for the owner to do; a verdict added later asks
            // nothing of this host either.
            QuitVerdict::Unchanged | QuitVerdict::Deferred | _ => {}
        }
    }

    /// Whether a quit is asked, being asked or deferred
    /// ([`QuitRequest::is_pending`]).
    pub(crate) fn is_quit_pending(&self) -> bool {
        self.state.lock().quit.is_pending()
    }

    /// Start the owner's consultation of a quit the application asked for:
    /// the consultation when one is asked and nothing has fenced the
    /// application yet.
    pub(crate) fn begin_quit_consult(&self) -> Option<QuitConsultation> {
        let mut state = self.state.lock();
        if state.phase != Phase::Accepting {
            return None;
        }
        state.quit.begin_consult()
    }

    /// End the consultation [`begin_quit_consult`](Self::begin_quit_consult)
    /// started with what the presentations answered
    /// ([`QuitRequest::finish_consult`]) and follow its verdict; the caller
    /// resumes the consultation's panic, with nothing of this state held.
    pub(crate) fn finish_quit_consult(&self, answered: QuitAnswered) -> QuitFinished {
        let mut state = self.state.lock();
        let mut finished = state.quit.finish_consult(answered);
        let (verdict, panicked) = (finished.verdict(), finished.cancelled_by_panic());
        // A panic of the follow-up or of a subscriber stays behind the
        // consultation's own, so the first failure is the one resumed.
        finished.contain(|| self.follow_quit(state, verdict));
        // With the state unlocked: a subscriber is user code.
        if verdict == QuitVerdict::Abandoned {
            finished.contain(|| {
                if panicked {
                    tracing::info!(
                        "asking the presentations about the quit panicked; quit cancelled"
                    );
                } else {
                    tracing::info!(
                        "a presentation refused the quit without recording it; quit cancelled"
                    );
                }
            });
        }
        finished
    }

    /// The presentation at `address` gave the deferred quit its consent: its
    /// recorded close was carried out ([`QuitRequest::consented`]).
    pub(crate) fn quit_consented(&self, address: PresentationAddress) {
        let mut state = self.state.lock();
        let verdict = state.quit.consented(address);
        self.follow_quit(state, verdict);
    }

    /// Every presentation the deferred quit waits on and that `registered`
    /// no longer holds consents ([`QuitRequest::forget_gone`]).
    pub(crate) fn quit_forget_gone(&self, registered: &[PresentationAddress]) {
        let mut state = self.state.lock();
        let verdict = state.quit.forget_gone(registered);
        self.follow_quit(state, verdict);
    }

    /// The presentation at `address` kept itself open: the deferred quit it
    /// was waited on for is cancelled ([`QuitRequest::declined`]).
    pub(crate) fn quit_declined(&self, address: PresentationAddress) {
        let mut state = self.state.lock();
        let verdict = state.quit.declined(address);
        self.follow_quit(state, verdict);
        // With the state unlocked: a subscriber is user code.
        if verdict == QuitVerdict::Abandoned {
            tracing::info!(
                ?address,
                "a presentation stayed open; deferred quit cancelled"
            );
        }
    }

    pub(crate) fn try_auto_quit(&self) -> bool {
        let mut state = self.state.lock();
        if state.phase != Phase::Accepting {
            return true;
        }
        if state.intent || state.active || state.outstanding != 0 {
            return false;
        }
        state.phase = Phase::Quitting;
        // The native admission fence is synchronous even if posting fails.
        let result = self.proxy.request_quit();
        drop(state);
        if let Err(error) = result {
            tracing::error!(%error, "automatic quit notification failed");
        }
        true
    }
    pub(crate) fn close(&self) {
        let replies = {
            let mut state = self.state.lock();
            state.phase = Phase::Closed;
            state.batch = None;
            state.active = false;
            state.intent = false;
            state.outstanding = 0;
            state.closing = None;
            state.open_address = None;
            let mut replies = std::mem::take(&mut state.active_replies);
            replies.append(&mut state.replies);
            replies
        };
        Self::deliver(replies, Err(AppWindowError::Cancelled));
    }
}
fn control_error(error: flui_native::ProxySendError<()>) -> AppControlError {
    match error {
        flui_native::ProxySendError::OwnerGone { .. } => AppControlError::OwnerGone,
        other @ (flui_native::ProxySendError::WakeFailed { .. }
        | flui_native::ProxySendError::Full { .. }
        | flui_native::ProxySendError::Unsupported { .. }) => AppControlError::WakeFailed {
            message: other.to_string(),
        },
    }
}
pub(crate) use crate::app::runner::discard_contained as contain;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::runner::RunRaising as _;

    use flui_native::testing::HeadlessPlatform;
    use std::{cell::RefCell, rc::Rc};

    fn ingress() -> (Arc<Ingress>, flui_native::OwnerPlatform) {
        let saved = Rc::new(RefCell::new(None));
        let returned = Rc::clone(&saved);
        Box::new(HeadlessPlatform::new())
            .run_raising(crate::app::runner::app_handler(move |owner| {
                returned.replace(Some(owner));
                Ok(())
            }))
            .expect("headless owner");
        let owner = saved.take().expect("owner was delivered");
        (
            Ingress::new(
                owner.proxy(),
                false,
                crate::app::runner::raster_host::DeviceReports::default(),
                crate::app::runner::raster_host::HostPrograms::default(),
            ),
            owner,
        )
    }
    fn main_window_exit_and_admission_linearize_on_same_ingress() {
        let (ingress, _owner) = ingress();
        let handle = ingress.handle();
        let first = handle.request_show_main_window().expect("admitted first");
        assert!(!ingress.try_auto_quit());
        assert!(ingress.begin());
        assert!(
            !ingress.try_auto_quit(),
            "checked-out intent remains reserved"
        );
        ingress.settle(Err(AppWindowError::Cancelled));
        drop(first);
        assert!(ingress.try_auto_quit());
        assert!(matches!(
            handle.request_show_main_window(),
            Err(AppControlError::OwnerGone)
        ));
    }
    fn main_window_worker_admission_races_autoexit_without_lost_accepted_intent() {
        for _ in 0..24 {
            let (ingress, _owner) = ingress();
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let worker_barrier = Arc::clone(&barrier);
            let handle = ingress.handle();
            let worker = std::thread::spawn(move || {
                worker_barrier.wait();
                handle.request_show_main_window()
            });
            barrier.wait();
            let exited = ingress.try_auto_quit();
            let admitted = worker.join().expect("worker did not panic");
            assert!(
                !(exited && admitted.is_ok()),
                "exit and show cannot both win"
            );
            assert!(exited || admitted.is_ok(), "one serialized operation wins");
            ingress.close();
        }
    }

    /// Panics as it drops, as a handler's capture whose destructor fails does.
    struct FailsToDrop;

    impl Drop for FailsToDrop {
        fn drop(&mut self) {
            panic!("the handler's capture failed to drop");
        }
    }

    /// A reopen held while a quit is asked is shown once that quit's
    /// consultation panics: the panicked answer cancels the quit, its
    /// follow-up releases the reopen, the cancel is reported as a panic and
    /// not as a refusal, and the panic resumes once, with the ingress free.
    ///
    /// Fails against a finish that does not follow a panicked answer's
    /// verdict: the reopen stays held and no window is asked for.
    fn a_panicked_quit_consultation_releases_the_held_reopen() {
        use flui_runtime::owner_turn::{
            CloseRequestHandler, CloseRequestRouter, CloseResponse, PreparedCloseRequest,
        };

        let (ingress, _owner) = ingress();
        ingress
            .handle()
            .request_quit()
            .expect("the quit is accepted");
        assert!(ingress.request_native_show(), "the reopen is taken");
        assert!(!ingress.is_opening(), "the reopen waits for the quit");

        let router = Rc::new(CloseRequestRouter::new());
        let window: Rc<dyn flui_platform::PlatformWindow> =
            Rc::new(flui_platform::testing::MockWindow::new());
        let at = PresentationAddress {
            ui_runtime_id: flui_foundation::UiRuntimeId::new(1),
            presentation_id: flui_foundation::PresentationId::new(1),
        };
        let own_router = Rc::downgrade(&router);
        let capture = FailsToDrop;
        let prepared = PreparedCloseRequest::new(
            at,
            &window,
            Some(CloseRequestHandler::new(move |_| {
                let _ = &capture;
                let router = own_router.upgrade().expect("the router asks");
                drop(router.take(at));
                CloseResponse::Close
            })),
        );
        router
            .publication(&prepared)
            .expect("a fresh router has room")
            .publish(prepared);

        let consultation = ingress.begin_quit_consult().expect("the quit is asked");
        let answered = consultation.ask(&router, [at]);
        let (finished, log) =
            flui_testing::log_capture::capture(|| ingress.finish_quit_consult(answered));
        assert_eq!(finished.verdict(), QuitVerdict::Abandoned);
        assert!(finished.cancelled_by_panic());
        assert!(
            log.records()
                .iter()
                .any(|record| record.message.contains("quit panicked")),
            "the cancel is reported as a panic"
        );
        assert!(
            !log.records()
                .iter()
                .any(|record| record.message.contains("refused the quit")),
            "not as a refusal"
        );
        assert!(!ingress.is_quit_pending(), "the quit is cancelled");
        assert!(ingress.is_opening(), "the held reopen asks for the window");
        let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| finished.resume()))
            .expect_err("the consultation's panic resumes");
        assert_eq!(
            resumed.downcast_ref::<&str>().copied(),
            Some("the handler's capture failed to drop")
        );
        ingress.close();
    }

    #[test]
    fn application_control_admission_matrix() {
        crate::table_test::run_table(
            "application_control_admission_matrix",
            &[
                (
                    "main_window_exit_and_admission_linearize_on_same_ingress",
                    main_window_exit_and_admission_linearize_on_same_ingress as fn(),
                ),
                (
                    "main_window_worker_admission_races_autoexit_without_lost_accepted_intent",
                    main_window_worker_admission_races_autoexit_without_lost_accepted_intent
                        as fn(),
                ),
                (
                    "a_panicked_quit_consultation_releases_the_held_reopen",
                    a_panicked_quit_consultation_releases_the_held_reopen as fn(),
                ),
            ],
        );
    }
}
