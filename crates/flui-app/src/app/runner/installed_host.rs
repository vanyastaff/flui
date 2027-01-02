//! Strong logical/native ownership for one installed host incarnation.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::{PresentationAddress, panic::FirstPanic};
use flui_runtime::owner::{
    CommittedInstall, InitializationOutcome, InstallInitialization, InstallReceipt, NativeInstall,
    OwnerEffects, OwnerHost, PreparedInstall, PublicationError, RecoveryState,
    RefusedQueuedInstall,
};
use flui_runtime::ui_runtime::UiRuntime;

use super::display_host::DisplayHost;
use super::host::APP_RUNTIME;
use super::native_bindings::{NativeBindings, NativeInstallError, PreparedNativeWindow};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use super::way_back::OutOfReach;
use super::window_install::InstallationWindow;
use crate::app::window_registry::{OpenDestination, WindowRegistry};

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub(super) enum InstallError {
    #[error(transparent)]
    Logical(#[from] PublicationError),
    #[error(transparent)]
    Native(#[from] NativeInstallError),
    #[error("window initialization did not complete")]
    InitializationFailed,
    #[error("the native window closed before installation completed")]
    WindowClosed,
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl From<InstallError> for crate::app::AppWindowError {
    fn from(error: InstallError) -> Self {
        match error {
            InstallError::WindowClosed => Self::Cancelled,
            source @ (InstallError::Logical(_)
            | InstallError::Native(_)
            | InstallError::InitializationFailed) => Self::Mount {
                source: std::sync::Arc::new(source),
            },
        }
    }
}

/// Admission is distinct from publication. A pending receipt never represents
/// a ready window; the completion tail observes its eventual result.
#[must_use = "observe installation completion before reporting a window ready"]
pub(super) struct Installation {
    #[cfg(any(
        all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ),
        all(test, not(target_os = "android"), not(target_arch = "wasm32")),
        target_os = "ios"
    ))]
    pub(super) address: PresentationAddress,
    result: Rc<Cell<Option<Result<(), InstallError>>>>,
    closed: Rc<Cell<bool>>,
}

impl Installation {
    pub(super) fn outcome(&self) -> Option<Result<(), InstallError>> {
        self.result.get()
    }

    pub(super) fn cancel(&self) {
        self.closed.set(true);
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        if self.outcome().is_none() {
            self.cancel();
        }
    }
}

/// The windows whose installation is under way, each listed from its admission until its
/// installation ends. Held weakly: the installation owns its window.
#[derive(Default)]
struct Installing(RefCell<Vec<Rc<ListedWindow>>>);

struct ListedWindow(Weak<dyn flui_platform::PlatformWindow>);

impl Installing {
    fn list(self: &Rc<Self>, window: &InstallationWindow) -> InstallingEntry {
        let entry = Rc::new(ListedWindow(Rc::downgrade(window.native())));
        self.0.borrow_mut().push(Rc::clone(&entry));
        InstallingEntry {
            list: Rc::clone(self),
            entry,
        }
    }

    fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }

    fn windows(&self) -> Vec<Rc<dyn flui_platform::PlatformWindow>> {
        let listed = self.0.borrow();
        listed
            .iter()
            .filter_map(|entry| entry.0.upgrade())
            .collect()
    }
}

/// A window's place in [`Installing`], given up by its drop.
///
/// It goes before the window does: a window that closes while it is listed would be told that the
/// application may not exit, and nothing would ask again.
struct InstallingEntry {
    list: Rc<Installing>,
    entry: Rc<ListedWindow>,
}

impl Drop for InstallingEntry {
    fn drop(&mut self) {
        let mut listed = self.list.0.borrow_mut();
        listed.retain(|entry| !Rc::ptr_eq(entry, &self.entry));
    }
}

/// The one value that answers an [`Installation`]. Dropped unsettled, it answers that the
/// initialization failed, so nobody waits for an installation that is gone.
struct Answer(Rc<Cell<Option<Result<(), InstallError>>>>);

impl Answer {
    fn settle(self, result: Result<(), InstallError>) {
        self.0.set(Some(result));
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if self.0.get().is_none() {
            self.0.set(Some(Err(InstallError::InitializationFailed)));
        }
    }
}

/// A window's native half while its installation waits in the owner's queue.
pub(super) struct WindowHalf {
    // Field order is significant, here and in the receipt: a value that is only dropped leaves the
    // list and answers before its window is discarded.
    installing_entry: InstallingEntry,
    answer: Answer,
    native: PreparedNativeWindow,
    initial: InstallInitialization,
    window: InstallationWindow,
    host: Weak<HostState>,
}

/// A prepared window taken apart for the owner's queue.
pub(super) struct SplitInstall {
    pub(super) prepared: PreparedInstall,
    pub(super) native: WindowHalf,
    pub(super) receipt: Installation,
}

impl SplitInstall {
    pub(super) fn new(
        host: &InstalledHost,
        prepared: PreparedInstall,
        native: PreparedNativeWindow,
        initial: InstallInitialization,
        window: InstallationWindow,
    ) -> Self {
        let result = Rc::new(Cell::new(None));
        let receipt = Installation {
            #[cfg(any(
                all(
                    not(target_os = "android"),
                    not(target_os = "ios"),
                    not(target_arch = "wasm32")
                ),
                all(test, not(target_os = "android"), not(target_arch = "wasm32")),
                target_os = "ios"
            ))]
            address: prepared.address(),
            result: Rc::clone(&result),
            closed: window.cancellation(),
        };
        let native = WindowHalf {
            installing_entry: host.0.installing.list(&window),
            answer: Answer(result),
            native,
            initial,
            window,
            host: Rc::downgrade(&host.0),
        };
        Self {
            prepared,
            native,
            receipt,
        }
    }
}

impl NativeInstall for WindowHalf {
    fn commit(
        self: Box<Self>,
        prepared: PreparedInstall,
        recovery: RecoveryState,
    ) -> Option<CommittedInstall> {
        let Some(host) = self.host.upgrade() else {
            self.cancel(prepared, recovery);
            return None;
        };
        // Bindings drop in reverse: an unwind leaves the list, answers, then discards the window.
        let Self {
            window,
            initial,
            native,
            answer,
            installing_entry,
            host: _,
        } = *self;
        if window.is_closed() {
            drop(installing_entry);
            answer.settle(Err(InstallError::WindowClosed));
            drop(prepared);
            return None;
        }
        let address = prepared.address();
        let permit = match host.logical.publication(prepared) {
            Ok(permit) => permit,
            Err(refused) => {
                drop(installing_entry);
                answer.settle(Err(InstallError::Logical(refused.error)));
                drop(refused);
                return None;
            }
        };
        if let Err((error, native)) = host.native.publish(address, native) {
            drop(installing_entry);
            answer.settle(Err(InstallError::Native(error)));
            drop(permit);
            drop(native);
            return None;
        }
        let published = permit.commit();
        debug_assert_eq!(published, address);
        Some(CommittedInstall {
            initial,
            receipt: Box::new(WindowReceipt {
                installing_entry,
                answer,
                address,
                window,
                host: Rc::downgrade(&host),
            }),
        })
    }

    fn cancel(self: Box<Self>, prepared: PreparedInstall, _: RecoveryState) {
        let Self {
            window,
            initial: _,
            native,
            answer,
            installing_entry,
            host: _,
        } = *self;
        drop(installing_entry);
        answer.settle(Err(InstallError::Logical(PublicationError::Closed)));
        drop(prepared);
        drop(native);
        drop(window);
    }
}

/// A published window whose initialization has not been settled.
struct WindowReceipt {
    installing_entry: InstallingEntry,
    answer: Answer,
    address: PresentationAddress,
    window: InstallationWindow,
    host: Weak<HostState>,
}

impl InstallReceipt for WindowReceipt {
    fn finish(self: Box<Self>, outcome: InitializationOutcome, recovery: RecoveryState) {
        // Bindings drop in reverse, as in `commit`.
        let Self {
            mut window,
            address,
            answer,
            installing_entry,
            host,
        } = *self;
        drop(installing_entry);
        // The turn that finishes this is the host's own.
        let Some(host) = host.upgrade() else {
            return;
        };
        let mut first = FirstPanic::new();
        // A panic in a lent URL's navigation fails this installation.
        let mut navigation_panicked = false;
        if outcome == InitializationOutcome::Ready {
            // URLs that arrived before this presentation existed are queued
            // ahead of its first frame, so its first Router opens on them:
            // on loan to the installation until it commits, like those its
            // runtime took as it was built. Only this presentation's: what
            // waits for another goes on the owner's turn, so no other
            // window's navigation runs inside this installation.
            if host.is_current()
                && recovery == RecoveryState::Healthy
                && let Some(routing) = super::host::current_open_routing()
            {
                // The URLs' navigation is user code. Its panic fails this
                // installation, its loan refuses the URLs for it, and the run
                // goes on, as for a panic in a main window's installer
                // (ADR-0339 §6): the payload is discarded, not resumed.
                let mut lending = FirstPanic::new();
                if let Some(loan) = lending.contain(|| routing.lend_to_installing(address)) {
                    window.lend(loan);
                }
                if let Some(payload) = lending.into_payload() {
                    navigation_panicked = true;
                    first.contain(|| {
                        tracing::error!(
                            ?address,
                            "a URL's navigation panicked while its window was installed; the \
                             installation fails"
                        );
                    });
                    flui_foundation::panic::discard_payload(payload);
                }
                routing.request_turn_if_owed();
            }
            first.contain(|| window.native().request_redraw());
            if !navigation_panicked
                && !first.is_held()
                && host.installation_is_live(address, &window)
            {
                first.contain(|| host.native.installed(address));
            }
            // Native activation can close the window or tear down its host.
            // The development hook sees only a still-live installation and
            // may itself close it before the readiness receipt is settled.
            if !navigation_panicked
                && !first.is_held()
                && host.installation_is_live(address, &window)
            {
                first.contain(|| window.notify_opened());
            }
            if !navigation_panicked
                && !first.is_held()
                && host.installation_is_live(address, &window)
            {
                window.publish();
                answer.settle(Ok(()));
                return;
            }
        }
        let error = if recovery == RecoveryState::Healthy && !first.is_held() && window.is_closed()
        {
            InstallError::WindowClosed
        } else {
            InstallError::InitializationFailed
        };
        answer.settle(Err(error));
        first.contain(|| {
            if let Ok(target) = host.logical.presentation_dispatcher(address) {
                host.native.fence_presentation(address);
                let _ = target.close(host.as_ref());
            }
        });
        host.native.retire_presentation(address);
        host.complete_native(&mut first);
        first.contain(|| drop(window));
        first.resume();
    }
}

#[derive(Clone)]
pub(in crate::app) struct InstalledHost(Rc<HostState>);

struct HostState {
    logical: OwnerHost,
    native: NativeBindings,
    displays: DisplayHost,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    out_of_reach: OutOfReach,
    installing: Rc<Installing>,
    #[cfg(not(target_arch = "wasm32"))]
    closed_presentations: RefCell<Vec<PresentationAddress>>,
}

impl InstalledHost {
    pub(in crate::app) fn new() -> Self {
        Self(Rc::new(HostState {
            logical: OwnerHost::new(),
            native: NativeBindings::new(),
            displays: DisplayHost::default(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            out_of_reach: OutOfReach::default(),
            installing: Rc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            closed_presentations: RefCell::new(Vec::new()),
        }))
    }

    pub(in crate::app) fn logical(&self) -> &OwnerHost {
        &self.0.logical
    }

    /// The accepted display snapshot and the windows that follow it.
    pub(super) fn displays(&self) -> &DisplayHost {
        &self.0.displays
    }

    /// Whether anything still reaches the application whose windows are hidden.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(in crate::app) fn out_of_reach(&self) -> &OutOfReach {
        &self.0.out_of_reach
    }

    pub(super) fn same_host(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub(in crate::app) fn native(&self) -> &NativeBindings {
        &self.0.native
    }

    pub(super) fn effects(&self) -> &dyn OwnerEffects {
        self.0.as_ref()
    }

    pub(super) fn shutdown(&self) {
        self.0.logical.shutdown(self.effects());
    }

    /// Put `installation` into the owner's queue.
    pub(super) fn submit(&self, installation: SplitInstall) -> Installation {
        let SplitInstall {
            prepared,
            native,
            receipt,
        } = installation;
        if let Err(refused) =
            self.0
                .logical
                .queue_install(prepared, Box::new(native), self.effects())
        {
            let RefusedQueuedInstall {
                error,
                prepared,
                native,
            } = refused;
            receipt.result.set(Some(Err(InstallError::Logical(error))));
            // The native half leaves the list before the proposal's user code runs.
            drop(native);
            drop(prepared);
        }
        receipt
    }

    pub(in crate::app) fn has_pending_installs(&self) -> bool {
        !self.0.installing.is_empty()
    }

    /// Where what the operating system opened for `target` goes now: the
    /// window registry's answer ([`WindowRegistry::open_target`]), with a
    /// window that has no presentation told apart by whether its
    /// installation is under way ([`OpenDestination::Pending`]) or not
    /// ([`OpenDestination::NotOpen`]).
    ///
    /// [`WindowRegistry::open_target`]: crate::app::window_registry::WindowRegistry::open_target
    pub(super) fn open_target(
        &self,
        target: flui_platform::OpenTarget,
        main: Option<PresentationAddress>,
    ) -> OpenDestination {
        match self.0.native.open_target(target, main) {
            OpenDestination::Pending if matches!(target, flui_platform::OpenTarget::Window(_)) => {
                // The windows are platform code: asked with nothing borrowed.
                if self
                    .0
                    .installing
                    .windows()
                    .iter()
                    .any(|window| WindowRegistry::names_window(target, window.as_ref()))
                {
                    OpenDestination::Pending
                } else {
                    OpenDestination::NotOpen
                }
            }
            destination @ (OpenDestination::Presentation(_)
            | OpenDestination::Pending
            | OpenDestination::Closed
            | OpenDestination::NotOpen) => destination,
        }
    }
}

impl HostState {
    fn is_current(&self) -> bool {
        APP_RUNTIME
            .try_with(|slot| {
                slot.try_borrow()
                    .is_ok_and(|state| std::ptr::eq(state.installed_host.0.as_ref(), self))
            })
            .unwrap_or(false)
    }

    fn complete_native(&self, first: &mut FirstPanic) {
        self.native.sweep_retired();
        self.native.retirement().drain(first);
    }

    fn installation_is_live(
        &self,
        address: PresentationAddress,
        window: &InstallationWindow,
    ) -> bool {
        self.native.contains_address(address)
            && self.logical.presentation_dispatcher(address).is_ok()
            && !window.is_closed()
    }
}

impl OwnerEffects for HostState {
    fn runtime_lifecycle(
        &self,
        _: flui_foundation::UiRuntimeId,
        state: flui_scheduler::AppLifecycleState,
    ) {
        #[cfg(all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ))]
        if self.is_current() {
            APP_RUNTIME.with(|slot| slot.borrow_mut().main_host_lifecycle = state);
        }
        #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
        let _ = state;
        // In front again: the expiring clipboard entries the host could not
        // see the clipboard for are cleared now, if still there (ADR-0363).
        if state == flui_scheduler::AppLifecycleState::Resumed && self.is_current() {
            super::host::clipboard_expiries_in_front();
        }
    }

    fn runtimes_stopped(&self, _: RecoveryState) {
        #[cfg(all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ))]
        if self.is_current() {
            APP_RUNTIME.with(|slot| {
                let mut state = slot.borrow_mut();
                if state.quit_notification == crate::app::runtime::QuitNotification::Notifying {
                    state.quit_notification = crate::app::runtime::QuitNotification::Notified;
                }
            });
        }
    }

    fn retire_host(&self, _: &[PresentationAddress], _: RecoveryState) {
        // Each HostState owns its own native registry. No replacement shares it.
        self.native.retire_all();
        let mut first = FirstPanic::new();
        self.complete_native(&mut first);
        first.resume();
    }

    fn resize_surface(
        &self,
        address: PresentationAddress,
        metrics: flui_foundation::geometry::WindowMetrics,
    ) {
        self.native.resize(address, metrics);
    }

    fn frame(&self, address: PresentationAddress, runtime: &mut UiRuntime) {
        self.native.frame_address(address, runtime);
    }

    fn background(&self, id: flui_foundation::UiRuntimeId, runtime: &mut UiRuntime) {
        self.native.background(id, runtime);
    }

    fn retire_presentation(&self, address: PresentationAddress, _: Option<PresentationAddress>) {
        self.displays.unfollow(address);
        self.native.retire_presentation(address);
        #[cfg(not(target_arch = "wasm32"))]
        self.closed_presentations.borrow_mut().push(address);
        let mut first = FirstPanic::new();
        self.complete_native(&mut first);
        first.resume();
    }

    /// See [`requests_refresh_rate`].
    fn tracks_frame_rate_demand(&self) -> bool {
        requests_refresh_rate(std::env::consts::OS)
    }

    fn frame_rate_demand_changed(
        &self,
        address: PresentationAddress,
        demand: flui_runtime::frame_rate_demand::FrameRateDemand,
    ) {
        self.displays.set_frame_rate_demand(address, demand);
    }

    fn after_turn(&self, turn_recovery: RecoveryState) {
        #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
        let _ = turn_recovery;
        let mut first = FirstPanic::new();
        if self.is_current() && turn_recovery == RecoveryState::Healthy {
            first.contain(|| {
                self.native.refresh_text_sizing(&self.logical, self, false);
            });
        }
        // A held window placement is written on the wake its deadline brought,
        // not on a frame: a minimized window has none.
        #[cfg(all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ))]
        if self.is_current() {
            first.contain(super::placement::tick);
        }
        self.complete_native(&mut first);
        #[cfg(not(target_arch = "wasm32"))]
        let closed = std::mem::take(&mut *self.closed_presentations.borrow_mut());
        if self.is_current() {
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            for address in &closed {
                first.contain(|| {
                    super::main_window::main_window_closed(*address);
                });
            }
            #[cfg(not(target_arch = "wasm32"))]
            if !closed.is_empty() {
                let wake =
                    APP_RUNTIME.with(|slot| slot.borrow().exit_policy_reevaluation_notifier());
                if let Some(wake) = wake {
                    first.contain(|| wake());
                }
            }
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            {
                first.contain(super::owner_dispatch::drain_quit_notification);
                // Retire accepted work above, but do not start new window
                // construction while preserving a failure from this turn.
                let recovery = if first.is_held() {
                    RecoveryState::PreservingFailure
                } else {
                    turn_recovery
                };
                first.contain(|| {
                    super::secondary_window::drain_pending_secondary_window_completions(recovery);
                });
                if turn_recovery == RecoveryState::Healthy && !first.is_held() {
                    first.contain(super::main_window::drive_main_window);
                }
            }
            if turn_recovery == RecoveryState::Healthy && !first.is_held() {
                first.contain(super::host::answer_settled_waits);
            }
        }
        first.resume();
    }

    fn request_continuation(&self) -> bool {
        if !self.is_current() {
            return false;
        }
        let wake = APP_RUNTIME.with(|slot| slot.borrow().owner_turn_wake.clone());
        wake.is_some_and(|wake| wake())
    }

    fn text_sizing(
        &self,
        frontier: flui_runtime::owner::TextSizingFrontier,
        recovery: RecoveryState,
    ) -> Option<flui_runtime::owner::TextSizingFrontier> {
        if recovery == RecoveryState::PreservingFailure || !self.is_current() {
            return Some(frontier);
        }
        self.native.resolve_text_sizing(frontier, self)
    }
}

impl Drop for HostState {
    fn drop(&mut self) {
        self.logical.shutdown(self);
    }
}

/// Whether a host on `os` (a [`std::env::consts::OS`] value) has a
/// refresh-rate request to make: Android (`ANativeWindow_setFrameRate`) and
/// iOS (the display link's frame-rate range). iOS holds a ProMotion panel at
/// its maximum only while the presentation is active, and leaves a still
/// screen to the system's adaptive rate. Elsewhere the 250 ms hold would add a
/// wake for nothing.
fn requests_refresh_rate(os: &str) -> bool {
    matches!(os, "android" | "ios")
}

#[cfg(test)]
mod tests {
    use super::requests_refresh_rate;

    #[test]
    fn only_android_and_ios_follow_the_frame_rate_demand() {
        for (os, follows) in [
            ("android", true),
            ("ios", true),
            ("macos", false),
            ("windows", false),
            ("linux", false),
            ("unknown", false),
        ] {
            assert_eq!(requests_refresh_rate(os), follows, "{os}");
        }
    }
}
