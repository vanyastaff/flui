//! Strong logical/native ownership for one installed host incarnation.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{PresentationAddress, panic::FirstPanic};
use flui_runtime::owner::{
    InitializationOutcome, InstallInitialization, InstallToken, OwnerEffects, OwnerHost,
    PreparedInstall, PublicationError, RecoveryState,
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

struct PendingInstall {
    prepared: PreparedInstall,
    native: PreparedNativeWindow,
    result: Rc<Cell<Option<Result<(), InstallError>>>>,
    initial: InstallInitialization,
    window: InstallationWindow,
}

struct InitializingInstall {
    address: PresentationAddress,
    result: Rc<Cell<Option<Result<(), InstallError>>>>,
    window: InstallationWindow,
}

#[derive(Clone)]
pub(in crate::app) struct InstalledHost(Rc<HostState>);

struct HostState {
    logical: OwnerHost,
    native: NativeBindings,
    displays: DisplayHost,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    out_of_reach: OutOfReach,
    pending: RefCell<Vec<PendingInstall>>,
    initializing: RefCell<Vec<InitializingInstall>>,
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
            pending: RefCell::new(Vec::new()),
            initializing: RefCell::new(Vec::new()),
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

    pub(super) fn submit_window(
        &self,
        mut prepared: PreparedInstall,
        native: PreparedNativeWindow,
        initial: InstallInitialization,
        window: InstallationWindow,
    ) -> Installation {
        #[cfg(any(
            all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ),
            all(test, not(target_os = "android"), not(target_arch = "wasm32")),
            target_os = "ios"
        ))]
        let address = prepared.address();
        let token = prepared
            .take_delivery()
            .expect("BUG: a native bundle takes its publication token once");
        let result = Rc::new(Cell::new(None));
        let cancellation = window.cancellation();
        self.0.pending.borrow_mut().push(PendingInstall {
            prepared,
            native,
            result: Rc::clone(&result),
            initial,
            window,
        });
        if let Err(refused) = self.0.logical.queue_install(token, self.effects()) {
            let pending = self.0.take_install(refused.token);
            result.set(Some(Err(InstallError::Logical(refused.error))));
            drop(pending);
        }
        Installation {
            #[cfg(any(
                all(
                    not(target_os = "android"),
                    not(target_os = "ios"),
                    not(target_arch = "wasm32")
                ),
                all(test, not(target_os = "android"), not(target_arch = "wasm32")),
                target_os = "ios"
            ))]
            address,
            result,
            closed: cancellation,
        }
    }

    pub(in crate::app) fn has_pending_installs(&self) -> bool {
        !self.0.pending.borrow().is_empty() || !self.0.initializing.borrow().is_empty()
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
                let installing: Vec<Rc<dyn flui_platform::PlatformWindow>> = self
                    .0
                    .pending
                    .borrow()
                    .iter()
                    .filter_map(|pending| pending.window.platform_window().cloned())
                    .chain(
                        self.0
                            .initializing
                            .borrow()
                            .iter()
                            .filter_map(|entry| entry.window.platform_window().cloned()),
                    )
                    .collect();
                if installing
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

    fn take_install(&self, token: InstallToken) -> PendingInstall {
        let mut pending = self.pending.borrow_mut();
        let index = pending
            .iter()
            .position(|entry| entry.prepared.address() == token.address())
            .expect("BUG: accepted install token retains its complete native bundle");
        pending.remove(index)
    }

    fn complete_native(&self, first: &mut FirstPanic) {
        self.native.sweep_retired();
        self.native.retirement().drain(first);
    }

    fn installation_is_live(&self, entry: &InitializingInstall) -> bool {
        self.native.contains_address(entry.address)
            && self.logical.presentation_dispatcher(entry.address).is_ok()
            && !entry.window.is_closed()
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

    fn commit_install(
        &self,
        token: InstallToken,
        _: RecoveryState,
    ) -> Option<InstallInitialization> {
        let pending = self.take_install(token);
        if pending.window.is_closed() {
            pending.result.set(Some(Err(InstallError::WindowClosed)));
            drop(pending);
            return None;
        }
        self.initializing.borrow_mut().reserve(1);
        let PendingInstall {
            prepared,
            native,
            result,
            initial,
            window,
        } = pending;
        let address = prepared.address();
        let permit = match self.logical.publication(prepared) {
            Ok(permit) => permit,
            Err(refused) => {
                result.set(Some(Err(InstallError::Logical(refused.error))));
                drop(refused);
                return None;
            }
        };
        if let Err((error, native)) = self.native.publish(address, native) {
            result.set(Some(Err(InstallError::Native(error))));
            drop(permit);
            drop(native);
            return None;
        }
        let published = permit.commit();
        debug_assert_eq!(published, address);
        self.initializing.borrow_mut().push(InitializingInstall {
            address,
            result,
            window,
        });
        Some(initial)
    }

    fn finish_install(
        &self,
        address: PresentationAddress,
        outcome: InitializationOutcome,
        recovery: RecoveryState,
    ) {
        let mut entry = {
            let mut initializing = self.initializing.borrow_mut();
            let index = initializing
                .iter()
                .position(|entry| entry.address == address)
                .expect("BUG: published installation retains its completion receipt");
            initializing.remove(index)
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
            if self.is_current()
                && recovery == RecoveryState::Healthy
                && let Some(routing) = super::host::current_open_routing()
            {
                // The URLs' navigation is user code. Its panic fails this
                // installation, its loan refuses the URLs for it, and the run
                // goes on, as for a panic in a main window's installer
                // (ADR-0339 §6): the payload is discarded, not resumed.
                let mut lending = FirstPanic::new();
                if let Some(loan) = lending.contain(|| routing.lend_to_installing(address)) {
                    entry.window.lend(loan);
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
            first.contain(|| entry.window.native().request_redraw());
            if !navigation_panicked && !first.is_held() && self.installation_is_live(&entry) {
                first.contain(|| self.native.installed(address));
            }
            // Native activation can close the window or tear down its host.
            // The development hook sees only a still-live installation and
            // may itself close it before the readiness receipt is settled.
            if !navigation_panicked && !first.is_held() && self.installation_is_live(&entry) {
                first.contain(|| entry.window.notify_opened());
            }
            if !navigation_panicked && !first.is_held() && self.installation_is_live(&entry) {
                entry.window.publish();
                entry.result.set(Some(Ok(())));
                return;
            }
        }
        let error =
            if recovery == RecoveryState::Healthy && !first.is_held() && entry.window.is_closed() {
                InstallError::WindowClosed
            } else {
                InstallError::InitializationFailed
            };
        entry.result.set(Some(Err(error)));
        first.contain(|| {
            if let Ok(target) = self.logical.presentation_dispatcher(address) {
                self.native.fence_presentation(address);
                let _ = target.close(self);
            }
        });
        self.native.retire_presentation(address);
        self.complete_native(&mut first);
        first.contain(|| drop(entry.window));
        first.resume();
    }

    fn cancel_install(&self, token: InstallToken, _: RecoveryState) {
        let pending = self.take_install(token);
        pending
            .result
            .set(Some(Err(InstallError::Logical(PublicationError::Closed))));
        drop(pending);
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
