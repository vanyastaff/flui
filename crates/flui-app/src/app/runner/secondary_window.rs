#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use std::{rc::Rc, sync::Arc};

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use flui_foundation::panic::catch;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use flui_foundation::panic::FirstPanic;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use flui_runtime::owner_turn::CloseRequestHandler;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use super::host::{APP_RUNTIME, with_owner_platform};
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use super::owner_dispatch::{
    PresentationDispatcher, close_this_window, install_input_wiring,
    prepare_presentation_alongside, prepare_ui_runtime_alongside,
};
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use crate::app::AppWindowError;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use crate::app::runtime::WindowPolicy;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
mod queue;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(in crate::app) use queue::SecondaryWindowQueue;

/// The loop's secondary-window queue, cloned out of a shared borrow of
/// `APP_RUNTIME` that ends before the caller uses it.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn secondary_windows() -> Rc<SecondaryWindowQueue> {
    APP_RUNTIME.with(|slot| Rc::clone(&slot.borrow().secondary_windows))
}

/// A native window-open failure, retained whole as the typed error's
/// `source` — the same shape `main_window.rs` gives the primary window's.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn native_error(source: flui_native::OpenWindowError) -> AppWindowError {
    AppWindowError::Native {
        source: Arc::new(source),
    }
}

/// A ui_runtime/presentation install failure, retained whole as
/// [`AppWindowError::Mount`]'s `source`.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn mount_error(source: impl std::error::Error + Send + Sync + 'static) -> AppWindowError {
    AppWindowError::Mount {
        source: Arc::new(source),
    }
}
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use crate::app::{AppConfig, FrameFailureDetail};
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use flui_view::View;

// ============================================================================
// Multi-window embedder seam (`WindowPolicy`)
// ============================================================================

/// Opens an additional top-level window while the platform loop
/// `run_app` started is already running — the
/// embedder-facing seam whose [`WindowPolicy`] governs which
/// ui_runtime/presentation topology the new window becomes. Must be called from
/// the owner thread while a loop is live (mirrors `bootstrap_desktop`'s own
/// `OwnerPlatform` access constraint: reachable only from inside, or after,
/// `on_ready` — e.g. from the input or close-request route of the FIRST
/// window).
///
/// # [`WindowPolicy::Isolated`]
///
/// Opens a fully independent second ui_runtime: its own `UiRuntime`, its own
/// `GlobalKeyScope`, its own `UpdateScheduler`, prepared for alongside publication.
/// `two_ui_runtimes_via_isolated_policy_share_nothing` pins
/// the "share nothing but `SharedEngineServices`" guarantee this policy
/// claims. Input/close/should-close/focus/visibility/resize dispatch are
/// wired and addressed to this new UI runtime exactly like the FIRST window's
/// own dispatch.
///
/// # [`WindowPolicy::Shared`]
///
/// Installs a second PRESENTATION into the FIRST UI runtime hosted on this
/// thread (via `prepare_presentation_alongside`) — real forest membership,
/// a real `WindowRegistry` mapping, real addressed
/// input/close/should-close/focus/visibility dispatch.
/// `one_ui_runtime_two_windows_policy_routes_by_presentation` pins that this
/// really is forest-membership routing, not a second UI runtime in disguise.
///
/// # Completion and ownership
///
/// Native creation and owner publication can each defer completion. A reservation
/// holds loop liveness until both finish. Native `Pending` is polled on
/// window-independent owner turns. Worker completion
/// wakes that loop through its stamped `PlatformProxy`; no UI runtime scheduler or
/// visible window is needed. Unwoken futures are not polled on unrelated turns.
/// An accepted separate-UI runtime request survives closure of its originating ui_runtime.
/// Shared-UI runtime requests capture the exact target identity at admission and fail
/// if that UI runtime disappears; they never retarget another UI runtime.
///
/// Polling and installation run outside runtime borrows. Installation waits for
/// any active UI runtime checkout to finish. Quit and loop replacement invalidate
/// outstanding requests, including a batch currently being polled. Resolved but
/// uninstalled windows are closed and reservations released on every failure.
/// Asynchronous creation failures are traced. A failed physical wake releases
/// the reservation and marks the request failed; owner-local cleanup requires a
/// subsequent successful owner turn or shutdown. OS posting failure cannot
/// guarantee progress and is not retried in a busy loop.
///
/// # Rendering limitation
///
/// These windows have real registry membership and addressed native event
/// routing, but no mounted widget content or per-window renderer/frame callback.
/// Rendering secondary windows and exposing a resident root factory remain
/// separate work; this completion transport does not provide those features.
///
/// # Errors
///
/// Window creation ([`AppWindowError::Native`]) and (`WindowPolicy::Isolated` only)
/// `UiRuntime` construction ([`AppWindowError::Mount`]) surface as `Err`
/// exactly like `bootstrap_desktop`'s own first-window failures — this call
/// does not tear down or exit the loop on failure, unlike a first-window
/// bootstrap failure (which propagates out of `Platform::run` and ends the
/// loop): the caller decides what a failed secondary-window open means for
/// their app. A call from a thread with no running loop is
/// [`AppWindowError::NoOwnerLoop`]; one made while the application is
/// quitting is [`AppWindowError::AdmissionClosed`]; `WindowPolicy::Shared` with no
/// UI runtime hosted on this thread yet is [`AppWindowError::UnsupportedPolicy`].
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[cfg_attr(
    not(feature = "unstable-windows"),
    expect(
        dead_code,
        reason = "published only under `unstable-windows` until ADR-0091 §3–§5 are built; its tests turn the feature on"
    )
)]
pub fn open_secondary_window(
    config: AppConfig,
    policy: WindowPolicy,
) -> Result<(), AppWindowError> {
    open_secondary_window_impl(config, policy).map(|_| ())
}

/// Opens an additional top-level window with mounted widget content and its
/// own renderer — the content-bearing companion of
/// [`open_secondary_window`]'s bare shell.
///
/// Must be called from the owner thread while the platform loop is live.
/// The window becomes a real presentation target: it owns its own render
/// lane, drives its own frame pump, and accepts input routed to its own
/// UI runtime — the same contract `run_app`'s primary window satisfies. The
/// `root` widget is mounted as the new window's root, sharing nothing
/// widget-visible with any sibling presentation on this host.
///
/// # Policy
///
/// `WindowPolicy::Isolated` is the only policy that admits content:
/// each such window owns its own `UiRuntime`, its own widget tree, its own
/// raster slot. `WindowPolicy::Shared` currently refuses content at
/// admission with an `Err` — the UI runtime's single-presentation raster contract would
/// have to be relaxed before a presentation inside one shared UI runtime could
/// own its own renderer, and that relaxation is deliberately not smuggled
/// in through this API.
///
/// # Errors
///
/// The returned `Result` describes admission and native creation. Await the
/// [`crate::app::WindowRequest`] or poll its `try_result` to observe completed
/// publication/initialization or a renderer/mount failure. Success identifies
/// the installed presentation; it does not promise a presented compositor frame.
/// Dropping the receiver does not cancel an admitted open.
/// `WindowPolicy::Shared` is refused as [`AppWindowError::UnsupportedPolicy`].
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[cfg_attr(
    not(feature = "unstable-windows"),
    expect(
        dead_code,
        reason = "published only under `unstable-windows` until ADR-0091 §3–§5 are built; its tests turn the feature on"
    )
)]
pub fn open_window<V>(
    config: AppConfig,
    policy: WindowPolicy,
    root: V,
) -> Result<crate::app::WindowRequest, AppWindowError>
where
    V: View + Clone + 'static,
{
    open_window_with_content_impl(config, policy, root)
}

/// Configuration retained until a secondary window is installed.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
struct SecondaryWindowInstallConfig {
    loop_identity: Arc<()>,
    policy: WindowPolicy,
    shared_with: Option<flui_foundation::UiRuntimeId>,
    reservation: WindowReservation,
    close_request_handler: Option<CloseRequestHandler>,
    frame_failure_detail: FrameFailureDetail,
    pointer_resampling: flui_runtime::presentation::PointerResampling,
    motion_override: flui_animation::MotionOverride,
    error_view_builder: Option<flui_view::ErrorViewBuilder>,
    input_tap: Option<flui_runtime::InputTapFactory>,
    dev_tree_observer: Option<crate::app::dev_tree_observer::DevTreeObserver>,
}

/// Where the outcome of a content window's open goes: the
/// [`WindowRequest`](crate::app::WindowRequest) [`open_window`] returned, or
/// the loop's window table's record of an open through `Windows` (ADR-0446).
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[derive(Clone)]
pub(super) enum Answer {
    Request(Arc<crate::app::application_control::Reply>),
    Table(Rc<super::window_host::TableOpen>),
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl Answer {
    fn deliver(&self, result: Result<flui_foundation::PresentationAddress, AppWindowError>) {
        match self {
            Self::Request(reply) => {
                let _ = reply.deliver(result);
            }
            Self::Table(open) => super::window_host::TableOpen::answer(open, result),
        }
    }

    /// Answer an open the loop cancelled because the application quits, or
    /// a development restart retires it: a request hears
    /// [`AppWindowError::Cancelled`], a table's record
    /// [`OpenError::Quitting`](flui_view::OpenError::Quitting).
    fn cancel(&self) {
        match self {
            Self::Request(reply) => {
                let _ = reply.deliver(Err(AppWindowError::Cancelled));
            }
            Self::Table(open) => open.fail(flui_view::OpenError::Quitting),
        }
    }

    /// The first frame a window opened through `Windows` answers its open at.
    fn first_mount(&self) -> Option<Rc<super::window_host::FirstMount>> {
        match self {
            Self::Request(_) => None,
            Self::Table(open) => Some(open.first_mount()),
        }
    }
}

/// A resolved `Pending`-arm window waiting for installation.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
struct PendingCompletion {
    reply: Option<Answer>,
    config: SecondaryWindowInstallConfig,
    window: Rc<dyn flui_native::HostWindow>,
    stage: CompletionStage,
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
enum CompletionStage {
    Bare,
    Content(SecondaryWindowInstall),
    Publishing(super::installed_host::Installation),
}

/// A window the open path resolved synchronously: its UI runtime dispatcher and
/// the platform window it drives. `None` from the open functions means the
/// window was accepted but its creation is deferred to a later owner turn.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) type OpenedWindow = (
    PresentationDispatcher,
    Rc<dyn flui_platform::PlatformWindow>,
);

/// Owns the generic root until preparation and returns its publication receipt.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
type SecondaryWindowInstall = Box<
    dyn FnOnce(
        Rc<dyn flui_native::HostWindow>,
    ) -> Result<super::installed_host::Installation, AppWindowError>,
>;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl PendingCompletion {
    /// Moves the completion one stage on; a publication still settling goes back
    /// to `queue`, the drain's own, which is the one queue `AppRuntime` holds
    /// (a `Bare` completion reaches it through `finish_open_secondary_window`).
    fn advance(
        self,
        queue: &SecondaryWindowQueue,
    ) -> Result<Option<flui_foundation::PresentationAddress>, AppWindowError> {
        let Self {
            reply,
            config,
            window,
            stage,
        } = self;
        if !secondary_install_admitted(&config.loop_identity) {
            return Err(AppWindowError::Cancelled);
        }
        let receipt = match stage {
            CompletionStage::Bare => {
                return finish_open_secondary_window(config, window).map(|_| None);
            }
            CompletionStage::Content(install) => {
                if !config.reservation.0.begin_install() {
                    return Err(AppWindowError::Cancelled);
                }
                install(Rc::clone(&window))?
            }
            CompletionStage::Publishing(receipt) => receipt,
        };
        if !secondary_install_admitted(&config.loop_identity) {
            return Err(AppWindowError::Cancelled);
        }
        match receipt.outcome() {
            None => {
                queue.push_completion(Self {
                    reply,
                    config,
                    window,
                    stage: CompletionStage::Publishing(receipt),
                });
                Ok(None)
            }
            Some(Ok(())) => Ok(Some(receipt.address)),
            Some(Err(error)) => Err(error.into()),
        }
    }
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
/// A window the loop waits for: while it is held, `ExitPolicy::OnLastWindowClosed`
/// does not end the loop, and settling it asks the exit policy again.
pub(super) struct WindowReservation(Arc<PendingRequestState>);
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
enum PendingPhase {
    Waiting,
    Installing,
    Settled,
    Failed,
}
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
struct PendingRequestState {
    state: flui_foundation::sync::CrossThreadMutex<(PendingPhase, bool)>,
    count: Arc<std::sync::atomic::AtomicUsize>,
    proxy: flui_native::PlatformProxy,
}
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl PendingRequestState {
    fn release(&self) {
        let previous = self.count.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        debug_assert!(
            previous > 0,
            "BUG: pending window reservation released twice"
        );
        super::host::reevaluate_exit_policy(&self.proxy);
    }
    fn fail(&self) -> bool {
        let failed = {
            let mut state = self.state.lock();
            if state.0 == PendingPhase::Waiting {
                state.0 = PendingPhase::Failed;
                true
            } else {
                false
            }
        };
        if failed {
            self.release();
        }
        failed
    }
    fn settle(&self) {
        let release = {
            let mut state = self.state.lock();
            let release = matches!(state.0, PendingPhase::Waiting | PendingPhase::Installing);
            state.0 = PendingPhase::Settled;
            release
        };
        if release {
            self.release();
        }
    }
    fn begin_install(&self) -> bool {
        let mut state = self.state.lock();
        if state.0 != PendingPhase::Waiting {
            return false;
        }
        state.0 = PendingPhase::Installing;
        true
    }
    fn mark_ready(&self) -> bool {
        let mut state = self.state.lock();
        if state.0 != PendingPhase::Waiting {
            return false;
        }
        state.1 = true;
        true
    }
    fn take_ready(&self) -> bool {
        let mut state = self.state.lock();
        state.0 == PendingPhase::Waiting && std::mem::take(&mut state.1)
    }
    fn is_ready(&self) -> bool {
        let state = self.state.lock();
        state.0 == PendingPhase::Waiting && state.1
    }
    fn failed(&self) -> bool {
        self.state.lock().0 == PendingPhase::Failed
    }
}
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl Drop for WindowReservation {
    fn drop(&mut self) {
        self.0.settle();
    }
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn reserve_window() -> Result<WindowReservation, AppWindowError> {
    let proxy = with_owner_platform(flui_native::OwnerPlatform::proxy)
        .ok_or(AppWindowError::NoOwnerLoop)?;
    let count = APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().pending_window_reservations));
    Ok(WindowReservation::hold(count, proxy))
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl WindowReservation {
    /// Count one window the loop waits for in `count`, the loop's
    /// `pending_window_reservations`; its release asks the exit policy again
    /// through `proxy`.
    pub(super) fn hold(
        count: Arc<std::sync::atomic::AtomicUsize>,
        proxy: flui_native::PlatformProxy,
    ) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self(Arc::new(PendingRequestState {
            state: flui_foundation::sync::CrossThreadMutex::new((PendingPhase::Waiting, true)),
            count,
            proxy,
        }))
    }
}
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
struct PendingOpen {
    request_id: Arc<()>,
    config: SecondaryWindowInstallConfig,
    pending: flui_native::PendingWindow,
    waker: std::task::Waker,
    /// The handler the window was opened with, adopted once it resolves.
    routes: std::rc::Rc<super::window_routes::WindowRoutes>,
}
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
struct PendingOpenWake {
    proxy: flui_native::PlatformProxy,
    request: Arc<PendingRequestState>,
}
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl std::task::Wake for PendingOpenWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if !self.request.mark_ready() {
            return;
        }
        if let Err(error) = self.proxy.wake() {
            let report = matches!(
                &error,
                flui_native::ProxySendError::WakeFailed { .. }
                    | flui_native::ProxySendError::Unsupported { .. }
            );
            if self.request.fail() && report {
                tracing::error!(%error, "pending window wake failed; request cancelled, native cleanup awaits an owner turn or shutdown");
            }
        }
    }
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn discard_pending_open(mut request: PendingOpen) {
    if let Some(Ok(window)) = request
        .pending
        .try_take()
        .map(|taken| taken.and_then(super::opened_window))
    {
        super::discard_window(window.as_ref(), "an open nobody waits for");
    }
    // An unresolved handle is disclaimed; a delivered handle is explicitly
    // closed above, since dropping an Arc alone need not destroy a native window.
}

/// Cancel only uninstalled secondary windows; user/native cleanup runs outside
/// the queue's borrows.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) fn cancel_pending_secondary_windows() {
    cancel_queued_windows(&secondary_windows());
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn cancel_queued_windows(queue: &SecondaryWindowQueue) {
    let tokens = queue.take_opens();
    let completions = queue.take_completions();
    let mut panic = FirstPanic::new();
    // The opens `Windows` admitted that never started fail with them.
    panic.contain(super::window_host::cancel_waiting_opens);
    for token in tokens {
        // A pending open's discard is contained; the first failure is kept.
        panic.contain(|| discard_pending_open(token));
    }
    for completion in completions {
        // A cancelled open's window discard is contained; first failure kept.
        panic.contain(|| {
            super::discard_window(completion.window.as_ref(), "a cancelled pending open");
        });
        // A cancelled reply's delivery is contained; the first failure kept.
        panic.contain(|| {
            if let Some(reply) = &completion.reply {
                reply.cancel();
            }
        });
        // Settle framework liveness before the envelope is destroyed (under
        // containment, after a failure too: ADR-0281 §3). Reservation settling
        // runs contained; the first failure is kept.
        panic.contain(|| {
            completion.config.reservation.0.settle();
        });
        // A cancelled completion's drop runs contained; first failure kept.
        panic.contain(|| drop(completion));
    }
    if let Some(payload) = panic.into_payload() {
        std::panic::resume_unwind(payload);
    }
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn secondary_install_admitted(identity: &Arc<()>) -> bool {
    APP_RUNTIME.with(|slot| {
        let state = slot.borrow();
        state.quit_notification == crate::app::runtime::QuitNotification::Active
            && Arc::ptr_eq(identity, &state.loop_identity)
    })
}

/// Apply queued native-window completions in request order after runtime
/// checkout returns. Reentrant polling is suppressed until the current batch
/// finishes; logical/native publication is admitted through the installed host.
///
/// Typed installation failures are traced and settle the content window's
/// request receipt. Callback and installer panics preserve the first failure
/// while eligible completions and cleanup progress, then propagate it.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) fn drain_pending_secondary_window_completions(
    recovery: flui_runtime::owner::RecoveryState,
) {
    use std::future::Future;
    // Held for the whole drain, so the polls, installers and replies below
    // run with no `APP_RUNTIME` borrow open.
    let queue = secondary_windows();
    if APP_RUNTIME.with(|slot| {
        slot.borrow().quit_notification != crate::app::runtime::QuitNotification::Active
    }) {
        cancel_queued_windows(&queue);
        return;
    }
    if APP_RUNTIME.with(|slot| {
        let state = slot.borrow();
        state
            .installed_host
            .logical()
            .is_executing()
            .unwrap_or(true)
    }) {
        // An open `Windows` admitted waits for a turn that can start it.
        super::window_host::ask_turn_if_opens_wait();
        return;
    }
    let Some(_polling) = queue.begin_polling() else {
        // The drain under way serves what it took; an open admitted since
        // waits for the next turn.
        super::window_host::ask_turn_if_opens_wait();
        return;
    };
    let pending = queue.take_opens();
    let mut first_panic = FirstPanic::new();
    let mut retry_needed = false;
    // The opens `Windows` admitted since the last turn start here, outside
    // any frame; their installations join the completions below.
    if recovery == flui_runtime::owner::RecoveryState::Healthy {
        first_panic.contain(super::window_host::serve_opens);
    } else {
        retry_needed |= super::window_host::opens_waiting();
    }
    for mut request in pending {
        if !secondary_install_admitted(&request.config.loop_identity)
            || request.config.reservation.0.failed()
        {
            // A refused open's discard is contained; the first failure is kept.
            first_panic.contain(|| {
                discard_pending_open(request);
            });
            continue;
        }
        if recovery != flui_runtime::owner::RecoveryState::Healthy || first_panic.is_held() {
            retry_needed |= request.config.reservation.0.is_ready();
            queue.push_open(request);
            continue;
        }
        if !request.config.reservation.0.take_ready() {
            queue.push_open(request);
            continue;
        }
        // Polling a pending open is contained; the window is then failed.
        let result = first_panic.contain(|| {
            std::pin::Pin::new(&mut request.pending)
                .poll(&mut std::task::Context::from_waker(&request.waker))
        });
        match result {
            Some(std::task::Poll::Pending)
                if secondary_install_admitted(&request.config.loop_identity)
                    && !request.config.reservation.0.failed() =>
            {
                queue.push_open(request);
            }
            // `None`: the poll panicked, and `first_panic` holds it.
            Some(std::task::Poll::Pending) | None => {}
            Some(std::task::Poll::Ready(Ok(opened))) => match super::opened_window(opened) {
                Ok(window) => {
                    request.routes.adopt(&window);
                    queue.push_completion(PendingCompletion {
                        reply: None,
                        config: request.config,
                        window,
                        stage: CompletionStage::Bare,
                    });
                }
                Err(error) => {
                    tracing::error!(%error, "pending secondary window creation failed");
                }
            },
            Some(std::task::Poll::Ready(Err(error))) => {
                tracing::error!(%error, "pending secondary window creation failed");
            }
        }
    }
    let completed = queue.take_completions();
    for completion in completed {
        // Settling an accepted publication releases its reservation even during
        // recovery. Starting another installer or polling a future must wait.
        if (recovery != flui_runtime::owner::RecoveryState::Healthy || first_panic.is_held())
            && !matches!(completion.stage, CompletionStage::Publishing(_))
        {
            retry_needed = true;
            queue.push_completion(completion);
            continue;
        }
        let window = Rc::clone(&completion.window);
        let reply = completion.reply.clone();
        let detail = completion.config.frame_failure_detail;
        // A pending completion's panic is caught so its replies still go out.
        let mut advance_failure = FirstPanic::new();
        let result = advance_failure.contain(|| completion.advance(&queue));
        let failed = !matches!(&result, Some(Ok(_)));
        let (reply_result, error) = match result {
            Some(Ok(address)) => (address.map(Ok), FirstPanic::new()),
            Some(Err(error)) => {
                // A trace subscriber's panic must not hide the install error.
                let mut diagnostic = FirstPanic::new();
                diagnostic.contain(|| {
                    tracing::error!(%error, "installing resolved secondary window failed");
                });
                (Some(Err(error)), diagnostic)
            }
            None => {
                let message = flui_runtime::frame_failure::panic_text(
                    detail,
                    advance_failure
                        .held()
                        .expect("BUG: a failed advance holds its panic"),
                );
                (
                    Some(Err(AppWindowError::InstallerPanicked { message })),
                    advance_failure,
                )
            }
        };
        first_panic.absorb(error);
        if failed {
            // A failed install's window discard is contained; first failure kept.
            first_panic.contain(|| {
                super::discard_window(window.as_ref(), "a failed installation");
            });
        }
        if let (Some(reply), Some(result)) = (reply, reply_result) {
            // A reply's delivery runs contained; the first failure is kept.
            first_panic.contain(|| {
                reply.deliver(result);
            });
        }
    }
    if retry_needed {
        // These queues are outside the logical owner's FIFO. Retain delivery
        // independently of the failure that deferred their next healthy turn.
        let wake = APP_RUNTIME.with(|slot| slot.borrow().owner_turn_wake.clone());
        if let Some(wake) = wake {
            // The owner-turn wake runs contained; the first failure is kept.
            first_panic.contain(|| wake());
        }
    }
    if let Some(payload) = first_panic.into_payload() {
        std::panic::resume_unwind(payload);
    }
}

/// [`open_secondary_window`]'s real body, additionally returning the exact
/// native window it opened and wired — the public function discards it
/// (embedders address the window only through dispatched events, never a
/// held handle); this module's own tests need it to drive a REAL close
/// (`WindowCommand::Close`) instead of reaching for the internal
/// `close_this_window`/`request_ui_runtime_uninstall` primitives directly, which
/// would prove the primitives work without proving THIS function's own
/// `on_close` wiring calls them.
///
/// Returns `Ok(None)` for the `Pending` arm (see
/// [`spawn_pending_secondary_window_completion`]): `OwnerPlatform::
/// open_window` resolves synchronously on every native backend; a backend
/// that defers a call after `on_ready` (the headless test owner does, to
/// exercise this arm) answers `Pending` — and that is exactly the calling
/// convention this function documents as its own intended use (from a
/// callback the FIRST window already registered) — so a caller reachable ONLY through that
/// convention must handle `None` as "accepted, completing asynchronously",
/// not assume `Some` unconditionally.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) fn open_secondary_window_impl(
    config: AppConfig,
    policy: WindowPolicy,
) -> Result<Option<OpenedWindow>, AppWindowError> {
    use flui_native::WindowOpen;
    use flui_platform::WindowOptions;
    warn_window_storage_dir(&config);
    let loop_identity = APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity));
    if !secondary_install_admitted(&loop_identity) {
        return Err(AppWindowError::AdmissionClosed);
    }

    let shared_with = if policy == WindowPolicy::Shared {
        Some(
            APP_RUNTIME
                .with(|slot| {
                    slot.borrow().installed_host.logical().runtime_ids()
                        .expect("BUG: window admission runs outside pure publication")
                        .into_iter().next()
                })
                .ok_or(AppWindowError::UnsupportedPolicy {
                    reason: "WindowPolicy::Shared requires a ui_runtime already hosted on this thread to \
                             share with",
                })?,
        )
    } else {
        None
    };
    let reservation = reserve_window()?;
    // Reveal at open (`AppConfig::window_options`' default): a bare secondary
    // window has no renderer and no frame loop, so nothing here would
    // ever call `reveal_after_first_frame` — see
    // `desktop::OpeningWindow::open` for the path that defers.
    let routes = super::window_routes::WindowRoutes::new();
    let open = with_owner_platform(|owner| {
        let options: WindowOptions = config.window_options(owner.display_snapshot().ok().as_ref());
        owner.open_window(options, routes.clone())
    })
    .ok_or(AppWindowError::NoOwnerLoop)?
    .map_err(native_error)?;

    let install_config = SecondaryWindowInstallConfig {
        loop_identity,
        policy,
        shared_with,
        reservation,
        close_request_handler: config.close_request_handler.clone(),
        frame_failure_detail: config.frame_failure_detail,
        pointer_resampling: config.pointer_resampling,
        motion_override: config.motion_override,
        error_view_builder: config.error_view_builder,
        input_tap: config.input_tap,
        dev_tree_observer: config.dev_tree_observer,
    };

    match open {
        WindowOpen::Ready(window) => {
            routes.adopt(&window);
            finish_open_secondary_window(install_config, window)
        }
        WindowOpen::Pending(pending) => {
            spawn_pending_secondary_window_completion(install_config, pending, routes)?;
            Ok(None)
        }
    }
}

/// The content-bearing companion of [`open_secondary_window_impl`]:
/// identical admission and reservation protocol, but the resolved window
/// is routed to a full `install_desktop_window`-style mount instead of
/// the bare-shell `finish_open_secondary_window` — the UI runtime owns a widget
/// tree, a GPU raster slot, and a frame pump.
///
/// `WindowPolicy::Shared` is refused at admission, before any window creation
/// work runs: the UI runtime's raster sink and content renderer are per-UI runtime,
/// not per-presentation today, so a shared UI runtime presenting N windows
/// with content would need a sink-per-presentation redesign before this
/// arm could be honoured.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) fn open_window_with_content_impl<V>(
    config: AppConfig,
    policy: WindowPolicy,
    root: V,
) -> Result<crate::app::WindowRequest, AppWindowError>
where
    V: View + Clone + 'static,
{
    warn_window_storage_dir(&config);

    if policy == WindowPolicy::Shared {
        return Err(AppWindowError::UnsupportedPolicy {
            reason: "open_window with content requires WindowPolicy::Isolated; WindowPolicy::Shared \
                     would imply a lane-per-presentation raster contract the ui_runtime does not \
                     provide today",
        });
    }

    let (reply, request) = crate::app::WindowRequest::new();
    admit_content_window(
        config,
        policy,
        Rc::new(std::cell::RefCell::new(Some(root))),
        None,
        Answer::Request(reply),
    )?;
    Ok(request)
}

/// Open a content window for a [`Windows`](flui_view::Windows) open
/// (ADR-0446): the window `config` describes, its root taken from `root` when
/// its installation begins and its outcome given to `answer`. `reservation`
/// is the one the open held since its admission, which the window keeps until
/// it is installed or fails; `None` takes one here.
///
/// # Errors
///
/// The refusals at admission [`open_window`] returns, after which nothing
/// answers `answer`.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(super) fn open_table_window(
    config: AppConfig,
    root: super::window_host::RootSlot<flui_view::BoxedView>,
    reservation: Option<WindowReservation>,
    answer: Answer,
) -> Result<(), AppWindowError> {
    admit_content_window(config, WindowPolicy::Isolated, root, reservation, answer)
}

/// Admit a content window's open and start it: the window opens once its
/// placement read settled, and its installation is queued for a later owner
/// turn, which answers `answer`. The window is counted as one the loop waits
/// for under `reservation`, or a reservation taken here. A refusal at
/// admission is returned, and nothing answers `answer` then.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn admit_content_window<V>(
    config: AppConfig,
    policy: WindowPolicy,
    root: super::window_host::RootSlot<V>,
    reservation: Option<WindowReservation>,
    answer: Answer,
) -> Result<(), AppWindowError>
where
    V: View + Clone + 'static,
{
    let loop_identity = APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity));
    if !secondary_install_admitted(&loop_identity) {
        return Err(AppWindowError::AdmissionClosed);
    }

    let reservation = match reservation {
        Some(held) => held,
        None => reserve_window()?,
    };
    // The placement read starts before the window opens. A read that has not
    // answered yet holds the open until it does or reaches its bound; the
    // window's failures then reach the answer instead of this return.
    let mut opening = super::desktop::OpeningWindow::new(&config);
    if opening.recall_settled() {
        return open_content_window(
            opening,
            config,
            policy,
            root,
            loop_identity,
            reservation,
            answer,
        );
    }
    super::placement::when_recalled(
        opening,
        Box::new(move |opening| {
            let result = if secondary_install_admitted(&loop_identity) {
                open_content_window(
                    opening,
                    config,
                    policy,
                    root,
                    loop_identity,
                    reservation,
                    answer.clone(),
                )
            } else {
                Err(AppWindowError::AdmissionClosed)
            };
            if let Err(error) = result {
                answer.deliver(Err(error));
            }
        }),
    );
    Ok(())
}

/// Open the content window `opening` describes, whose placement read
/// settled, and queue its installation for the next owner turn, which answers
/// `answer`. The installation takes the root out of `root`: one a cancel took
/// back first fails it as [`AppWindowError::Cancelled`], and the window is
/// discarded.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn open_content_window<V>(
    opening: super::desktop::OpeningWindow,
    config: AppConfig,
    policy: WindowPolicy,
    root: super::window_host::RootSlot<V>,
    loop_identity: Arc<()>,
    reservation: WindowReservation,
    answer: Answer,
) -> Result<(), AppWindowError>
where
    V: View + Clone + 'static,
{
    use flui_native::WindowOpen;
    // Deferred reveal: the content install below goes through
    // `install_desktop_window`, which performs the reveal.
    let open = with_owner_platform(|owner| opening.open(&config, owner))
        .ok_or(AppWindowError::NoOwnerLoop)?
        .map_err(native_error)?;

    match open {
        WindowOpen::Ready(window) => {
            opening.adopt(&window);
            // Preparation consumes the captured root once. The completion then
            // retains the native window and liveness reservation until the
            // owner's publication receipt settles, including when this request
            // originates inside a widget callback.
            let install_config = SecondaryWindowInstallConfig {
                loop_identity: Arc::clone(&loop_identity),
                policy,
                shared_with: None,
                reservation,
                close_request_handler: config.close_request_handler.clone(),
                frame_failure_detail: config.frame_failure_detail,
                pointer_resampling: config.pointer_resampling,
                motion_override: config.motion_override,
                error_view_builder: config.error_view_builder,
                input_tap: config.input_tap.clone(),
                dev_tree_observer: config.dev_tree_observer.clone(),
            };
            // The loop's development reload drives every window it renders,
            // whatever configuration the application opened the window with.
            let reload = APP_RUNTIME
                .with(|slot| {
                    slot.borrow()
                        .desktop_loop
                        .as_ref()
                        .map(|desktop| desktop.reload.reload())
                })
                .unwrap_or_default();
            let host = APP_RUNTIME.with(|slot| slot.borrow().main_host_lifecycle);
            let config_for_install = config;
            let first_mount = answer.first_mount();
            secondary_windows().push_completion(PendingCompletion {
                reply: Some(answer),
                config: install_config,
                window: Rc::clone(&window),
                stage: CompletionStage::Content(Box::new(move |window| {
                    // Taken once the installation begins; a cancel that took
                    // it back first leaves nothing to install.
                    let root = root.borrow_mut().take().ok_or(AppWindowError::Cancelled)?;
                    super::desktop::install_desktop_window(
                        root,
                        &config_for_install,
                        reload,
                        Rc::clone(&window),
                        host,
                        opening,
                        super::desktop::InstalledWindow::Other(first_mount),
                    )
                    .map(|rendered| rendered.installation)
                })),
            });
            // Wake the loop so the next owner turn drains the completion.
            // The reservation itself does not wake anything: the loop's
            // drain runs on its regular wake points (see
            // `drain_pending_secondary_window_completions`'s own callers),
            // but an idle loop with no other work would never reach one.
            // Poking the runtime's wake handle is the ordinary "I just
            // queued background work" signal and matches what
            // `UiRuntime::request_redraw` already does from
            // `request_redraw_for`.
            with_owner_platform(|owner| owner.proxy().wake());
            Ok(())
        }
        WindowOpen::Pending(_) => Err(AppWindowError::UnsupportedPolicy {
            reason: "open_window with content does not yet support deferred window creation \
                     (the `Pending` arm); call on the owner thread, where windows resolve Ready",
        }),
    }
}

/// Registers a loop-owned pending request and requests its first owner poll.
/// No UI runtime or frame is required. Synchronous posting failure returns an error
/// and removes the request; later errors are traced because the accepting caller
/// has already returned. A future resident controller may expose completion to
/// callers, but this existing public entry point remains fire-and-report.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn spawn_pending_secondary_window_completion(
    config: SecondaryWindowInstallConfig,
    pending: flui_native::PendingWindow,
    routes: std::rc::Rc<super::window_routes::WindowRoutes>,
) -> Result<(), AppWindowError> {
    let proxy = with_owner_platform(flui_native::OwnerPlatform::proxy)
        .ok_or(AppWindowError::NoOwnerLoop)?;
    let waker = std::task::Waker::from(Arc::new(PendingOpenWake {
        proxy: proxy.clone(),
        request: Arc::clone(&config.reservation.0),
    }));
    let request_id = Arc::new(());
    let queue = secondary_windows();
    queue.push_open(PendingOpen {
        request_id: Arc::clone(&request_id),
        config,
        pending,
        waker,
        routes,
    });
    if let Err(error) = proxy.wake() {
        let rejected = queue.remove_open(&request_id);
        drop(rejected);
        return Err(AppWindowError::Native {
            source: Arc::new(error),
        });
    }
    Ok(())
}

/// [`open_secondary_window_impl`]'s shared completion path — installs the
/// ui_runtime/presentation topology [`WindowPolicy`] governs and wires every
/// per-window callback, for a `window` that already exists (whether
/// obtained synchronously, `WindowOpen::Ready`, or asynchronously through
/// [`spawn_pending_secondary_window_completion`]'s own `Pending` resolution)
/// — so both arms install and wire a window identically, and neither
/// duplicates the other's bookkeeping.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn finish_open_secondary_window(
    config: SecondaryWindowInstallConfig,
    host: Rc<dyn flui_native::HostWindow>,
) -> Result<Option<OpenedWindow>, AppWindowError> {
    let window: Rc<dyn flui_platform::PlatformWindow> = Rc::clone(&host) as _;
    struct Uninstalled(Option<Rc<dyn flui_platform::PlatformWindow>>);
    impl Drop for Uninstalled {
        fn drop(&mut self) {
            if let Some(window) = self.0.take()
                && let Err(payload) = catch(|| {
                    super::discard_window(window.as_ref(), "an uninstalled secondary window");
                })
            {
                drop(payload);
            }
        }
    }
    let mut uninstalled = Uninstalled(Some(Rc::clone(&window)));
    if !secondary_install_admitted(&config.loop_identity) || !config.reservation.0.begin_install() {
        return Err(AppWindowError::Cancelled);
    }

    let policy = config.policy;
    let shared_with = config.shared_with;
    let mut installation =
        match policy {
            WindowPolicy::Shared => {
                // Failure detail is ui_runtime-scoped. A secondary presentation
                // inherits the already-hosted ui_runtime's policy; its window config
                // must not mutate that policy for existing siblings.
                let shared_with = APP_RUNTIME
                .with(|slot| {
                    let state = slot.borrow();
                    let ui_runtime_id = shared_with?;
                    let status = state.installed_host.logical().runtime_status(ui_runtime_id).ok()?;
                    Some(PresentationDispatcher {
                        owner_thread: state.loop_thread()?,
                        address: status.primary,
                    })
                })
                .ok_or(AppWindowError::UnsupportedPolicy {
                    reason: "WindowPolicy::Shared requires an already-hosted ui_runtime to share \
                             with; none is installed on this thread",
                })?;
                prepare_presentation_alongside(
                    shared_with,
                    super::presentation_window(Rc::clone(&host))
                        .with_pointer_resampling(config.pointer_resampling),
                )
                .map_err(mount_error)?
            }
            WindowPolicy::Isolated => {
                let scale_factor =
                    super::window_install::SurfaceGeometry::of(window.as_ref()).scale;
                let (ui_runtime, opened) = super::host::build_lending_ui_runtime(
                    super::presentation_window(Rc::clone(&host))
                        .with_pointer_resampling(config.pointer_resampling),
                    scale_factor,
                    false, // not the run's main window
                )
                .map_err(mount_error)?;
                ui_runtime.set_frame_failure_detail(config.frame_failure_detail);
                if let Some(factory) = &config.input_tap {
                    factory
                        .install_on(&ui_runtime)
                        .expect("BUG: a fresh runtime issues its first tap registration");
                }
                ui_runtime.set_motion_override(config.motion_override);
                ui_runtime.set_error_view_builder(config.error_view_builder);
                if let Some(factory) = &config.dev_tree_observer {
                    factory.install_on(&ui_runtime);
                }
                // No frame-failure handler is installed here. Under
                // `open_secondary_window`'s current contract this ui_runtime has no
                // root widget or renderer, so secondary handler ownership is
                // blocked on the documented secondary-window rendering contract.
                let mut installation = prepare_ui_runtime_alongside(ui_runtime, Rc::clone(&window));
                installation.lend_opened(opened);
                installation
            }
        };
    let owner_dispatch = installation.dispatcher();

    tracing::warn!(
        ?policy,
        ?owner_dispatch,
        "open_secondary_window: preparing an addressed window with no widget content and no \
         renderer -- see this function's own doc for the two named, scoped-out gaps"
    );

    // Wire this presentation into the close-request seam
    // through the same single implementation `run_desktop`'s primary window
    // uses. Unlike the frame-failure handler noted above, this one IS
    // threaded down from the caller's `AppConfig` -- a secondary window
    // that could not refuse its own close would leave the veto reachable
    // for exactly one window per process, and a window's answer is
    // addressed to its OWN presentation, so it can never affect a
    // sibling's.
    installation.close_requests(config.close_request_handler.clone());

    install_input_wiring(owner_dispatch, window.as_ref());

    // Window close -> close THIS window's own presentation, exactly like
    // `run_desktop`'s primary window (see `close_this_window`'s own doc):
    // `WindowPolicy::Isolated` reduces to a full uninstall of this new, independent
    // ui_runtime (its sole presentation); `WindowPolicy::Shared` removes just this
    // presentation from the shared ui_runtime's forest while the primary (and
    // any other sibling) survives untouched -- never a blind
    // `request_ui_runtime_uninstall`, which would tear down the WHOLE shared
    // ui_runtime out from under a still-open sibling window.
    //
    // No quit route here — that is the run's single route, which the FIRST
    // window's bootstrap already set (`route_quit` replaces, never stacks);
    // setting another here would silently steal the first window's
    // Detached-lifecycle notification on process quit instead of adding to
    // it. The loop-owned quit callback visits every installed ui_runtime once,
    // including this window's ui_runtime, after any active dispatch restores it.
    let closing_window_id = window.id();
    installation.on_close(move || {
        tracing::info!(?owner_dispatch, "Secondary window closed");
        let closed = flui_foundation::panic::catch(|| {
            close_this_window(owner_dispatch);
        });
        let released =
            APP_RUNTIME.with(|slot| slot.borrow().release_redraw_window_for(closing_window_id));
        drop(released);
        if let Err(payload) = closed {
            payload.raise();
        }
    });
    // The prepared close-request wiring publishes its router entry with the
    // window; its facts reach the presentation from its one snapshot
    // subscription.
    installation.observe_window();
    let receipt = installation.submit();
    match receipt.outcome() {
        Some(Err(error)) => return Err(error.into()),
        Some(Ok(())) => {}
        None => {
            secondary_windows().push_completion(PendingCompletion {
                reply: None,
                config,
                window: host,
                stage: CompletionStage::Publishing(receipt),
            });
            uninstalled.0 = None;
            return Ok(None);
        }
    }
    uninstalled.0 = None;
    Ok(Some((owner_dispatch, window)))
}

/// The host has one storage, from the run's configuration; a window's own
/// `storage_dir` cannot change it, so say so rather than ignore it silently.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn warn_window_storage_dir(config: &AppConfig) {
    if let Some(name) = &config.storage_dir {
        tracing::warn!(
            storage_dir = name.as_str(),
            "a window's storage_dir is ignored: storage comes from the run's configuration"
        );
    }
}

#[cfg(all(
    test,
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
mod tests {
    use super::super::owner_dispatch::{RuntimeTask, dispatch_platform_ui_runtime};
    use super::*;
    use crate::app::runner::RunRaising as _;
    use crate::app::runner::window_routes::OwnerOpenRouted as _;

    use flui_native::testing::HeadlessPlatform;
    use flui_runtime::{owner::WindowObservation, ui_runtime::UiRuntime};
    use flui_testing::window_commands::AdmitAndApply as _;
    use std::{cell::Cell, rc::Rc, sync::atomic::Ordering};

    // Inject a renderer through the same completion transport without requiring
    // a GPU. Initial metrics exercise the installed native driver, not a mock queue.
    fn rendered_secondary_retains_reservation_through_initialization() {
        installation_case(InstallCase::Ready);
    }

    fn rendered_secondary_closed_before_publication_releases_reservation() {
        installation_case(InstallCase::Closed);
    }

    fn rendered_secondary_closed_during_initialization_is_cancelled() {
        installation_case(InstallCase::ClosedDuringInitialization);
    }

    fn initialization_panic_after_native_close_remains_a_failure() {
        installation_case(InstallCase::ClosedDuringInitializationThenPanic);
    }

    fn rendered_secondary_initialization_failure_retires_membership() {
        installation_case(InstallCase::InitializationPanic);
    }

    fn rendered_secondary_installs_after_receipt_observer_is_dropped() {
        installation_case(InstallCase::ObserverDropped);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum InstallCase {
        Ready,
        Closed,
        ClosedDuringInitialization,
        ClosedDuringInitializationThenPanic,
        InitializationPanic,
        ObserverDropped,
    }

    fn installation_case(case: InstallCase) {
        let _clear = super::super::host::OwnerHostClearGuard::arm();
        Box::new(HeadlessPlatform::new())
            .run_raising(crate::app::runner::app_handler(move |owner| {
                let window = owner.open_routed(flui_platform::WindowOptions::default())
                    .expect("native window");
                let flui_native::WindowOpen::Ready(window) = window else {
                    panic!("headless ready window")
                };
                super::super::host::install_owner_platform(owner);
                let outer = super::super::owner_dispatch::install_platform_ui_runtime(
                    UiRuntime::for_test(),
                    &crate::app::window_test_support::headless_test_window(),
                );
                let count =
                    APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().pending_window_reservations));
                let during = Rc::new(Cell::new(None));
                let observed = Rc::clone(&during);
                let retained = Arc::clone(&count);
                let address = Rc::new(Cell::new(None));
                let installed_address = Rc::clone(&address);
                let failures = Rc::new(std::cell::RefCell::new(Vec::new()));
                let reports = Rc::clone(&failures);
                let (reply, mut request) = crate::app::WindowRequest::new();
                assert!(
                    request.try_result().is_none(),
                    "admission is not completion"
                );
                let mut request = Some(request);
                let config = SecondaryWindowInstallConfig {
                    loop_identity: APP_RUNTIME
                        .with(|slot| Arc::clone(&slot.borrow().loop_identity)),
                    policy: WindowPolicy::Isolated,
                    shared_with: None,
                    reservation: reserve_window().expect("reserve window"),
                    close_request_handler: None,
                    frame_failure_detail: AppConfig::new().frame_failure_detail,
                    pointer_resampling: AppConfig::new().pointer_resampling,
                    motion_override: AppConfig::new().motion_override,
                    error_view_builder: None,
                    input_tap: None,
                    dev_tree_observer: None,
                };
                    secondary_windows().push_completion(PendingCompletion {
                        reply: Some(Answer::Request(reply)),
                        config,
                        window,
                        stage: CompletionStage::Content(Box::new(move |window| {
                            let runtime = UiRuntime::for_test();
                            runtime.set_frame_failure_handler(Some(
                                flui_runtime::frame_failure::FrameFailureHandler::new(
                                    move |report| {
                                        reports.borrow_mut().push(report.address);
                                    },
                                ),
                            ));
                            runtime
                                .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 30.0))
                                .expect("root");
                            let window: Rc<dyn flui_platform::PlatformWindow> = window;
                            let closing_window = Rc::clone(&window);
                            let mut prepared =
                                super::super::owner_dispatch::prepare_ui_runtime_alongside(
                                    runtime,
                                    Rc::clone(&window),
                                );
                            installed_address.set(Some(prepared.dispatcher().address));
                            prepared
                                .frame_driver(super::super::frame_driver::FrameDriver::Test(
                                    super::super::frame_driver::TestFrameDriver {
                                        installed: None,
                                        sink: flui_runtime::testing::ScriptedSink::new(|_, _| {
                                            flui_runtime::sink::SubmitVerdict::Presented
                                        }),
                                        prelude: None,
                                        resize: Some(Box::new(move |_| {
                                            observed.set(Some(retained.load(Ordering::Acquire)));
                                            if matches!(case, InstallCase::ClosedDuringInitialization | InstallCase::ClosedDuringInitializationThenPanic) {
                                                closing_window.close_now();
                                            }
                                            assert!(
                                                !matches!(case, InstallCase::InitializationPanic | InstallCase::ClosedDuringInitializationThenPanic),
                                                "initial metrics failure"
                                            );
                                        })),
                                    },
                                ))
                                .expect("driver");
                            prepared.observe(WindowObservation::Metrics(
                                flui_foundation::geometry::WindowMetrics::from_logical(
                                    flui_foundation::geometry::Size::new(20.0, 30.0),
                                    flui_foundation::geometry::DevicePixelRatio::ONE,
                                )
                                .expect("valid metrics"),
                            ));
                            let receipt = prepared.submit();
                            assert!(
                                receipt.outcome().is_none(),
                                "publication is queued in the completion tail"
                            );
                            if case == InstallCase::Closed {
                                window.close_now();
                            }
                            Ok(receipt)
                        })),
                    });
                if case == InstallCase::ObserverDropped {
                    drop(request.take());
                }
                let delivery = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    dispatch_platform_ui_runtime(
                        outer,
                        RuntimeTask::TestCallback(Box::new(|_| {})),
                    )
                    .expect("drain publication");
                }));
                assert_eq!(
                    delivery.is_err(),
                    matches!(case, InstallCase::InitializationPanic | InstallCase::ClosedDuringInitializationThenPanic),
                    "initialization preserves its failure"
                );
                if let Err(failure) = delivery {
                    assert_eq!(failure.downcast_ref::<&str>(), Some(&"initial metrics failure"));
                }
                assert_eq!(
                    during.get(),
                    if case == InstallCase::Closed {
                        None
                    } else {
                        Some(1)
                    },
                    "loop liveness survives until initial native observations complete"
                );
                assert_eq!(
                    count.load(Ordering::Acquire),
                    0,
                    "completion releases its reservation"
                );
                let registered = APP_RUNTIME.with(|slot| {
                    slot.borrow()
                        .installed_host
                        .native()
                        .contains_address(address.get().expect("prepared address"))
                });
                assert_eq!(
                    registered,
                    matches!(case, InstallCase::Ready | InstallCase::ObserverDropped),
                    "only a completed installation retains membership"
                );
                assert_eq!(
                    *failures.borrow(),
                    if matches!(case, InstallCase::InitializationPanic | InstallCase::ClosedDuringInitializationThenPanic) {
                        vec![address.get().expect("prepared address")]
                    } else {
                        Vec::new()
                    },
                    "initialization failure reaches its configured handler exactly once"
                );
                if let Some(mut request) = request {
                    let completion = request
                        .try_result()
                        .expect("installation settles its caller's reply");
                    if case == InstallCase::Ready {
                        assert_eq!(completion.expect("ready"), address.get().expect("address"));
                    } else {
                        assert!(
                            match case {
                                InstallCase::Closed | InstallCase::ClosedDuringInitialization => {
                                    matches!(completion, Err(AppWindowError::Cancelled))
                                }
                                InstallCase::Ready
                                | InstallCase::ClosedDuringInitializationThenPanic
                                | InstallCase::InitializationPanic
                                | InstallCase::ObserverDropped => {
                                    matches!(completion, Err(AppWindowError::Mount { .. }))
                                }
                            },
                            "failure is typed after rollback: {completion:?}"
                        );
                    }
                }
                Ok(())
            }))
            .expect("headless run");
    }

    #[test]
    fn secondary_installation_contract() {
        crate::table_test::run_table(
            "secondary_installation_contract",
            &[
                (
                    "bare_secondary_reports_pending_during_owner_delivery",
                    bare_secondary_reports_pending_during_owner_delivery as fn(),
                ),
                (
                    "rendered_secondary_retains_reservation_through_initialization",
                    rendered_secondary_retains_reservation_through_initialization as fn(),
                ),
                (
                    "rendered_secondary_installs_after_receipt_observer_is_dropped",
                    rendered_secondary_installs_after_receipt_observer_is_dropped as fn(),
                ),
                (
                    "rendered_secondary_closed_before_publication_releases_reservation",
                    rendered_secondary_closed_before_publication_releases_reservation as fn(),
                ),
                (
                    "rendered_secondary_closed_during_initialization_is_cancelled",
                    rendered_secondary_closed_during_initialization_is_cancelled as fn(),
                ),
                (
                    "initialization_panic_after_native_close_remains_a_failure",
                    initialization_panic_after_native_close_remains_a_failure as fn(),
                ),
                (
                    "rendered_secondary_initialization_failure_retires_membership",
                    rendered_secondary_initialization_failure_retires_membership as fn(),
                ),
                (
                    "shutdown_settles_all_requests_when_a_receiver_waker_panics",
                    shutdown_settles_all_requests_when_a_receiver_waker_panics as fn(),
                ),
                (
                    "receipt_wake_failure_retries_the_accepted_installation_tail",
                    receipt_wake_failure_retries_the_accepted_installation_tail as fn(),
                ),
                (
                    "secondary_receipt_observes_late_installation_failures",
                    secondary_receipt_observes_late_installation_failures as fn(),
                ),
            ],
        );
    }

    fn shutdown_settles_all_requests_when_a_receiver_waker_panics() {
        use flui_foundation::testing::panicking_waker;
        use std::{
            future::Future,
            pin::Pin,
            sync::atomic::AtomicUsize,
            task::{Context, Poll},
        };
        let _clear = super::super::host::OwnerHostClearGuard::arm();
        Box::new(HeadlessPlatform::new())
            .run_raising(crate::app::runner::app_handler(|owner| {
                super::super::host::install_owner_platform(owner);
                let closed = Arc::new(AtomicUsize::new(0));
                let mut requests = Vec::new();
                for _ in 0..2 {
                    let window = with_owner_platform(|owner| {
                        owner.open_routed(flui_platform::WindowOptions::default())
                    })
                    .expect("owner")
                    .expect("open")
                    .try_ready()
                    .expect("headless ready");
                    let observed = Arc::clone(&closed);
                    crate::app::runner::window_routes::WindowRoutes::of(&*window).route_closed(
                        move || {
                            observed.fetch_add(1, Ordering::SeqCst);
                        },
                    );
                    let (reply, request) = crate::app::WindowRequest::new();
                    requests.push(request);
                    let config = SecondaryWindowInstallConfig {
                        loop_identity: APP_RUNTIME
                            .with(|slot| Arc::clone(&slot.borrow().loop_identity)),
                        policy: WindowPolicy::Isolated,
                        shared_with: None,
                        reservation: reserve_window().expect("reservation"),
                        close_request_handler: None,
                        frame_failure_detail: AppConfig::new().frame_failure_detail,
                        pointer_resampling: AppConfig::new().pointer_resampling,
                        motion_override: AppConfig::new().motion_override,
                        error_view_builder: None,
                        input_tap: None,
                        dev_tree_observer: None,
                    };
                    secondary_windows().push_completion(PendingCompletion {
                        reply: Some(Answer::Request(reply)),
                        config,
                        window,
                        stage: CompletionStage::Bare,
                    });
                }
                let waker = panicking_waker("cancelled receiver wake");
                assert!(matches!(
                    Pin::new(&mut requests[0]).poll(&mut Context::from_waker(&waker)),
                    Poll::Pending
                ));
                let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                    cancel_pending_secondary_windows,
                ))
                .expect_err("receiver failure propagates after cancellation");
                assert_eq!(
                    failure.downcast_ref::<&str>(),
                    Some(&"cancelled receiver wake")
                );
                assert_eq!(
                    closed.load(Ordering::SeqCst),
                    2,
                    "both native windows close despite a failing receiver"
                );
                for request in &mut requests {
                    assert!(matches!(
                        request.try_result(),
                        Some(Err(AppWindowError::Cancelled))
                    ));
                }
                assert_eq!(
                    APP_RUNTIME.with(|slot| slot
                        .borrow()
                        .pending_window_reservations
                        .load(Ordering::Acquire)),
                    0
                );
                Ok(())
            }))
            .expect("headless run");
    }

    fn receipt_wake_failure_retries_the_accepted_installation_tail() {
        use flui_foundation::testing::panicking_waker;
        use std::{
            future::Future,
            pin::Pin,
            task::{Context, Poll},
        };
        let _clear = super::super::host::OwnerHostClearGuard::arm();
        let platform = HeadlessPlatform::new();
        let turns = platform.owner_turns();
        let requests = Rc::new(std::cell::RefCell::new(Vec::new()));
        let saved = Rc::clone(&requests);
        let calls = Rc::new(Cell::new(0));
        let called = Rc::clone(&calls);
        Box::new(platform)
            .run_raising(crate::app::runner::app_handler(move |owner| {
                super::super::host::install_owner_platform(owner);
                for first in [true, false] {
                    let window = with_owner_platform(|owner| {
                        owner.open_routed(flui_platform::WindowOptions::default())
                    })
                    .expect("owner")
                    .expect("open")
                    .try_ready()
                    .expect("headless ready");
                    let config = SecondaryWindowInstallConfig {
                        loop_identity: APP_RUNTIME
                            .with(|slot| Arc::clone(&slot.borrow().loop_identity)),
                        policy: WindowPolicy::Isolated,
                        shared_with: None,
                        reservation: reserve_window().expect("reservation"),
                        close_request_handler: None,
                        frame_failure_detail: AppConfig::new().frame_failure_detail,
                        pointer_resampling: AppConfig::new().pointer_resampling,
                        motion_override: AppConfig::new().motion_override,
                        error_view_builder: None,
                        input_tap: None,
                        dev_tree_observer: None,
                    };
                    let stage = if first {
                        let receipt = super::super::owner_dispatch::prepare_ui_runtime_alongside(
                            UiRuntime::for_test(),
                            Rc::clone(&window) as Rc<dyn flui_platform::PlatformWindow>,
                        )
                        .submit();
                        assert!(matches!(receipt.outcome(), Some(Ok(()))));
                        CompletionStage::Publishing(receipt)
                    } else {
                        let called = Rc::clone(&called);
                        CompletionStage::Content(Box::new(move |window| {
                            called.set(called.get() + 1);
                            Ok(super::super::owner_dispatch::prepare_ui_runtime_alongside(
                                UiRuntime::for_test(),
                                window,
                            )
                            .submit())
                        }))
                    };
                    let (reply, mut request) = crate::app::WindowRequest::new();
                    if first {
                        let waker = panicking_waker("installed receiver wake");
                        assert!(matches!(
                            Pin::new(&mut request).poll(&mut Context::from_waker(&waker)),
                            Poll::Pending
                        ));
                    }
                    saved.borrow_mut().push(request);
                    secondary_windows().push_completion(PendingCompletion {
                        reply: Some(Answer::Request(reply)),
                        config,
                        window,
                        stage,
                    });
                }
                with_owner_platform(|owner| owner.proxy().wake())
                    .expect("owner")
                    .expect("initial completion wake");
                Ok(())
            }))
            .expect("headless run");
        turns.drive();
        assert!(matches!(requests.borrow_mut()[0].try_result(), Some(Ok(_))));
        assert_eq!(calls.get(), 0, "failure defers new construction");
        assert!(requests.borrow_mut()[1].try_result().is_none());
        turns.drive();
        assert_eq!(calls.get(), 1, "the accepted tail posts its own retry");
        assert!(matches!(requests.borrow_mut()[1].try_result(), Some(Ok(_))));
        assert_eq!(
            APP_RUNTIME.with(|slot| slot
                .borrow()
                .pending_window_reservations
                .load(Ordering::Acquire)),
            0,
            "both receipts release loop liveness reservations"
        );
    }

    fn secondary_receipt_observes_late_installation_failures() {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Failure {
            Renderer,
            InstallerPanic,
            OwnerReplacement,
        }
        for failure in [
            Failure::Renderer,
            Failure::InstallerPanic,
            Failure::OwnerReplacement,
        ] {
            let _clear = super::super::host::OwnerHostClearGuard::arm();
            Box::new(HeadlessPlatform::new())
                .run_raising(crate::app::runner::app_handler(move |owner| {
                    super::super::host::install_owner_platform(owner);
                    let window = with_owner_platform(|owner| {
                        owner.open_routed(flui_platform::WindowOptions::default())
                    })
                    .expect("owner")
                    .expect("open")
                    .try_ready()
                    .expect("headless ready");
                    let identity =
                        APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity));
                    let (reply, mut request) = crate::app::WindowRequest::new();
                    let config = SecondaryWindowInstallConfig {
                        loop_identity: Arc::clone(&identity),
                        policy: WindowPolicy::Isolated,
                        shared_with: None,
                        reservation: reserve_window().expect("reservation"),
                        close_request_handler: None,
                        frame_failure_detail: AppConfig::new().frame_failure_detail,
                        pointer_resampling: AppConfig::new().pointer_resampling,
                        motion_override: AppConfig::new().motion_override,
                        error_view_builder: None,
                        input_tap: None,
                        dev_tree_observer: None,
                    };
                    secondary_windows().push_completion(PendingCompletion {
                        reply: Some(Answer::Request(reply)),
                        config,
                        window,
                        stage: CompletionStage::Content(Box::new(move |window| match failure {
                            Failure::Renderer => Err(AppWindowError::Renderer {
                                source: Arc::new(std::io::Error::other("renderer unavailable")),
                            }),
                            Failure::InstallerPanic => panic!("secondary installer"),
                            Failure::OwnerReplacement => {
                                let runtime = UiRuntime::for_test();
                                runtime
                                    .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 30.0))
                                    .expect("root");
                                let receipt =
                                    super::super::owner_dispatch::prepare_ui_runtime_alongside(
                                        runtime, window,
                                    )
                                    .submit();
                                APP_RUNTIME
                                    .with(|slot| slot.borrow_mut().loop_identity = Arc::new(()));
                                Ok(receipt)
                            }
                        })),
                    });
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        drain_pending_secondary_window_completions(
                            flui_runtime::owner::RecoveryState::Healthy,
                        );
                    }));
                    APP_RUNTIME.with(|slot| slot.borrow_mut().loop_identity = identity);
                    assert_eq!(result.is_err(), failure == Failure::InstallerPanic);
                    let result = request
                        .try_result()
                        .expect("late failure settles its observer");
                    assert!(
                        match (failure, result) {
                            (Failure::Renderer, Err(AppWindowError::Renderer { source })) =>
                                source.to_string() == "renderer unavailable",
                            (
                                Failure::InstallerPanic,
                                Err(AppWindowError::InstallerPanicked { .. }),
                            )
                            | (Failure::OwnerReplacement, Err(AppWindowError::Cancelled)) => true,
                            _ => false,
                        },
                        "receipt retains the installation failure or accepted-request cancellation"
                    );
                    assert_eq!(
                        APP_RUNTIME.with(|slot| slot
                            .borrow()
                            .pending_window_reservations
                            .load(Ordering::Acquire)),
                        0
                    );
                    Ok(())
                }))
                .expect("headless run");
        }
    }

    fn bare_secondary_reports_pending_during_owner_delivery() {
        for policy in [WindowPolicy::Isolated, WindowPolicy::Shared] {
            let _clear = super::super::host::OwnerHostClearGuard::arm();
            Box::new(HeadlessPlatform::new())
                .run_raising(crate::app::runner::app_handler(move |owner| {
                    super::super::host::install_owner_platform(owner);
                    let outer = super::super::owner_dispatch::install_platform_ui_runtime(
                        UiRuntime::for_test(),
                        &crate::app::window_test_support::headless_test_window(),
                    );
                    dispatch_platform_ui_runtime(
                        outer,
                        RuntimeTask::TestCallback(Box::new(move |_| {
                            let opened = open_secondary_window_impl(AppConfig::new(), policy)
                                .expect("admit secondary");
                            assert!(
                                opened.is_none(),
                                "{policy:?}: queued publication cannot return a ready window"
                            );
                        })),
                    )
                    .expect("finish publication");
                    let pending = APP_RUNTIME.with(|slot| {
                        slot.borrow()
                            .pending_window_reservations
                            .load(Ordering::Acquire)
                    });
                    assert_eq!(pending, 0, "publication completion releases reservation");
                    Ok(())
                }))
                .expect("headless run");
        }
    }
}

#[cfg(all(
    test,
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
mod pending_tests;
