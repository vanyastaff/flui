//! The runner's side of a window opened through `Windows` (ADR-0446), from
//! the owner turn that starts its native open until its installation: the
//! reservation that keeps the loop waiting for the window, the native open
//! after its placement read, and the completion a later owner turn installs.
//! `window_host` admits the open and answers its table with the outcome.

use std::{rc::Rc, sync::Arc};

use flui_foundation::panic::FirstPanic;
use flui_view::{BoxedView, OpenError};

use super::host::{APP_RUNTIME, with_owner_platform};
use super::window_host::{RootSlot, TableOpen};
use crate::app::{AppConfig, AppWindowError, FrameFailureDetail};

mod queue;
pub(in crate::app) use queue::SecondaryWindowQueue;

/// The loop's secondary-window queue, cloned out of a shared borrow of
/// `APP_RUNTIME` that ends before the caller uses it.
fn secondary_windows() -> Rc<SecondaryWindowQueue> {
    APP_RUNTIME.with(|slot| Rc::clone(&slot.borrow().secondary_windows))
}

/// A native window-open failure, retained whole as the typed error's
/// `source`: the same shape `main_window.rs` gives the primary window's.
fn native_error(source: impl std::error::Error + Send + Sync + 'static) -> AppWindowError {
    AppWindowError::Native {
        source: Arc::new(source),
    }
}

/// The platform answered a content window's open `Pending`: a content window
/// installs only a window created at once, on the owner thread.
#[derive(Debug, thiserror::Error)]
#[error("the platform deferred the window's creation, which a content window does not wait for")]
struct CreationDeferred;

/// What an installation keeps of the window's admission until it settles.
struct SecondaryWindowInstallConfig {
    /// The loop the open was admitted on.
    loop_identity: Arc<()>,
    /// The window the loop waits for until the installation settles.
    reservation: WindowReservation,
    /// How the text of an installer's panic is kept.
    frame_failure_detail: FrameFailureDetail,
}

/// A window whose native open resolved, waiting for an owner turn to install
/// it and answer its open.
struct PendingCompletion {
    open: Rc<TableOpen>,
    config: SecondaryWindowInstallConfig,
    window: Rc<dyn flui_native::HostWindow>,
    stage: CompletionStage,
}

enum CompletionStage {
    Content(SecondaryWindowInstall),
    Publishing(super::installed_host::Installation),
}

/// Owns the root until preparation and returns its publication receipt.
type SecondaryWindowInstall = Box<
    dyn FnOnce(
        Rc<dyn flui_native::HostWindow>,
    ) -> Result<super::installed_host::Installation, AppWindowError>,
>;

impl PendingCompletion {
    /// Moves the completion one stage on; a publication still settling goes back
    /// to `queue`, the drain's own, which is the one queue `AppRuntime` holds.
    fn advance(
        self,
        queue: &SecondaryWindowQueue,
    ) -> Result<Option<flui_foundation::PresentationAddress>, AppWindowError> {
        let Self {
            open,
            config,
            window,
            stage,
        } = self;
        if !secondary_install_admitted(&config.loop_identity) {
            return Err(AppWindowError::Cancelled);
        }
        let receipt = match stage {
            CompletionStage::Content(install) => {
                if !config.reservation.begin_install() {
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
                    open,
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

/// Where a [`WindowReservation`] stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReservationPhase {
    /// The window is not installing yet.
    Waiting,
    /// The window's installation began.
    Installing,
    /// The reservation was released.
    Settled,
}

/// A window the loop waits for: while it is held, `ExitPolicy::OnLastWindowClosed`
/// does not end the loop, and settling it asks the exit policy again.
pub(super) struct WindowReservation {
    phase: std::cell::Cell<ReservationPhase>,
    /// The loop's `pending_window_reservations`.
    count: Arc<std::sync::atomic::AtomicUsize>,
    /// The loop's proxy, which a release asks the exit policy through.
    proxy: flui_native::PlatformProxy,
}

impl WindowReservation {
    /// Count one window the loop waits for in `count`, the loop's
    /// `pending_window_reservations`; its release asks the exit policy again
    /// through `proxy`.
    pub(super) fn hold(
        count: Arc<std::sync::atomic::AtomicUsize>,
        proxy: flui_native::PlatformProxy,
    ) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self {
            phase: std::cell::Cell::new(ReservationPhase::Waiting),
            count,
            proxy,
        }
    }

    /// Mark the installation as begun; `false` when it began or settled
    /// already.
    fn begin_install(&self) -> bool {
        if self.phase.get() != ReservationPhase::Waiting {
            return false;
        }
        self.phase.set(ReservationPhase::Installing);
        true
    }

    /// Release the reservation once, and ask the exit policy again.
    fn settle(&self) {
        if self.phase.replace(ReservationPhase::Settled) == ReservationPhase::Settled {
            return;
        }
        let previous = self.count.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        debug_assert!(
            previous > 0,
            "BUG: pending window reservation released twice"
        );
        super::host::reevaluate_exit_policy(&self.proxy);
    }
}

impl Drop for WindowReservation {
    fn drop(&mut self) {
        self.settle();
    }
}

/// Cancel the windows still waiting for their installation, and fail the
/// opens `Windows` admitted that did not start; native and user cleanup runs
/// outside the queue's borrows.
pub(super) fn cancel_pending_secondary_windows() {
    cancel_queued_windows(
        &secondary_windows(),
        super::window_host::cancel_waiting_opens,
    );
}

/// [`cancel_pending_secondary_windows`] for a loop that is letting `windows`,
/// its table, go: the opens hear of the quit while their table can still tell
/// them.
pub(super) fn cancel_windows_of(windows: &super::window_host::LoopWindows) {
    cancel_queued_windows(&secondary_windows(), || windows.cancel_waiting_opens());
}

fn cancel_queued_windows(queue: &SecondaryWindowQueue, cancel_waiting_opens: impl FnOnce()) {
    let completions = queue.take_completions();
    let mut panic = FirstPanic::new();
    // The opens `Windows` admitted that never started fail with them.
    panic.contain(cancel_waiting_opens);
    for completion in completions {
        // A cancelled open's window discard is contained; first failure kept.
        panic.contain(|| {
            super::discard_window(completion.window.as_ref(), "a cancelled pending open");
        });
        // The open's answer runs the wakers of its record; contained, the
        // first failure kept.
        panic.contain(|| completion.open.fail(OpenError::Quitting));
        // Settle framework liveness before the envelope is destroyed (under
        // containment, after a failure too: ADR-0281 §3). Reservation settling
        // runs contained; the first failure is kept.
        panic.contain(|| completion.config.reservation.settle());
        // A cancelled completion's drop runs contained; first failure kept.
        panic.contain(|| drop(completion));
    }
    panic.resume();
}

fn secondary_install_admitted(identity: &Arc<()>) -> bool {
    APP_RUNTIME.with(|slot| {
        let state = slot.borrow();
        state.quit_notification == crate::app::runtime::QuitNotification::Active
            && Arc::ptr_eq(identity, &state.loop_identity)
    })
}

/// Start the opens `Windows` admitted since the last owner turn, then install
/// the queued windows in request order after runtime checkout returns.
/// Reentrant draining is suppressed until the current batch finishes;
/// logical/native publication is admitted through the installed host.
///
/// Typed installation failures are traced and answer the window's open.
/// Callback and installer panics preserve the first failure while eligible
/// completions and cleanup progress, then propagate it.
pub(super) fn drain_pending_secondary_window_completions(
    recovery: flui_runtime::owner::RecoveryState,
) {
    // Held for the whole drain, so the installers and answers below run with
    // no `APP_RUNTIME` borrow open.
    let queue = secondary_windows();
    if APP_RUNTIME.with(|slot| {
        slot.borrow().quit_notification != crate::app::runtime::QuitNotification::Active
    }) {
        cancel_queued_windows(&queue, super::window_host::cancel_waiting_opens);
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
    let mut first_panic = FirstPanic::new();
    let mut retry_needed = false;
    // The opens `Windows` admitted since the last turn start here, outside
    // any frame; their installations join the completions below.
    if recovery == flui_runtime::owner::RecoveryState::Healthy {
        first_panic.contain(super::window_host::serve_opens);
    } else {
        retry_needed |= super::window_host::opens_waiting();
    }
    let completed = queue.take_completions();
    for completion in completed {
        // Settling an accepted publication releases its reservation even during
        // recovery. Starting another installer must wait.
        if (recovery != flui_runtime::owner::RecoveryState::Healthy || first_panic.is_held())
            && !matches!(completion.stage, CompletionStage::Publishing(_))
        {
            retry_needed = true;
            queue.push_completion(completion);
            continue;
        }
        let window = Rc::clone(&completion.window);
        let open = Rc::clone(&completion.open);
        let detail = completion.config.frame_failure_detail;
        // A pending completion's panic is caught so its answer still goes out.
        let mut advance_failure = FirstPanic::new();
        let result = advance_failure.contain(|| completion.advance(&queue));
        let failed = !matches!(&result, Some(Ok(_)));
        let (answer, error) = match result {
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
        if let Some(answer) = answer {
            // The open's answer runs the wakers of its record; contained, the
            // first failure kept.
            first_panic.contain(|| TableOpen::answer(&open, answer));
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
    first_panic.resume();
}

/// Open a content window for a [`Windows`](flui_view::Windows) open
/// (ADR-0446): the window `config` describes, its root taken from `root` when
/// its installation begins and its outcome given to `open`. The window keeps
/// `reservation`, the one the open held since its admission, until it is
/// installed or fails.
///
/// The window opens once its placement read settled, and its installation is
/// queued for the drain that started the open, which installs it in the same
/// owner turn and answers `open`. A read that has not answered holds the open
/// until the turn that takes its answer; a window opened through `Windows`
/// remembers no placement (`opened_window_config`), so none waits today.
///
/// # Errors
///
/// A refusal before the window was opened or queued, after which nothing
/// answers `open`: [`AppWindowError::Cancelled`] when the application quits
/// or, once a placement read held the open, its loop was replaced, and
/// [`AppWindowError::Native`] when the platform cannot create the window or
/// defers its creation. An open whose loop has no owner platform left is
/// answered [`OpenError::LoopGone`] here, and the call returns `Ok`.
pub(super) fn open_table_window(
    config: AppConfig,
    root: RootSlot<BoxedView>,
    reservation: WindowReservation,
    open: Rc<TableOpen>,
) -> Result<(), AppWindowError> {
    let loop_identity = APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity));
    if !secondary_install_admitted(&loop_identity) {
        return Err(AppWindowError::Cancelled);
    }
    // The placement read starts before the window opens. A read that has not
    // answered yet holds the open until it does or reaches its bound; the
    // window's failures then reach the open instead of this return.
    let mut opening = super::desktop::OpeningWindow::new(&config);
    if opening.recall_settled() {
        return open_content_window(opening, config, root, loop_identity, reservation, open);
    }
    super::placement::when_recalled(
        opening,
        Box::new(move |opening| {
            let result = if secondary_install_admitted(&loop_identity) {
                open_content_window(
                    opening,
                    config,
                    root,
                    loop_identity,
                    reservation,
                    Rc::clone(&open),
                )
            } else {
                Err(AppWindowError::Cancelled)
            };
            if let Err(error) = result {
                TableOpen::answer(&open, Err(error));
            }
        }),
    );
    Ok(())
}

/// Open the content window `opening` describes, whose placement read
/// settled, and queue its installation for the loop's drain, which answers
/// `open`. The installation takes the root out of `root`: one a cancel took
/// back first fails it as [`AppWindowError::Cancelled`], and the window is
/// discarded. With no owner platform left, `open` is failed as
/// [`OpenError::LoopGone`] and nothing is queued.
fn open_content_window(
    opening: super::desktop::OpeningWindow,
    config: AppConfig,
    root: RootSlot<BoxedView>,
    loop_identity: Arc<()>,
    reservation: WindowReservation,
    open: Rc<TableOpen>,
) -> Result<(), AppWindowError> {
    use flui_native::WindowOpen;
    // Deferred reveal: the content install below goes through
    // `install_desktop_window`, which performs the reveal.
    let Some(created) = with_owner_platform(|owner| opening.open(&config, owner)) else {
        // No owner platform: the loop the open was admitted on has ended,
        // though its state may still read as running.
        open.fail(OpenError::LoopGone);
        return Ok(());
    };
    let created = created.map_err(native_error)?;

    let WindowOpen::Ready(window) = created else {
        return Err(native_error(CreationDeferred));
    };
    opening.adopt(&window);
    // Preparation consumes the captured root once. The completion then
    // retains the native window and liveness reservation until the owner's
    // publication receipt settles, including when this open originates inside
    // a widget callback.
    let install_config = SecondaryWindowInstallConfig {
        loop_identity,
        reservation,
        frame_failure_detail: config.frame_failure_detail,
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
    let first_mount = open.first_mount();
    secondary_windows().push_completion(PendingCompletion {
        open,
        config: install_config,
        window: Rc::clone(&window),
        stage: CompletionStage::Content(Box::new(move |window| {
            // Taken once the installation begins; a cancel that took it back
            // first leaves nothing to install.
            let root = root.borrow_mut().take().ok_or(AppWindowError::Cancelled)?;
            super::desktop::install_desktop_window(
                &|runtime| runtime.attach_root_widget(&flui_widgets::app_root(root.clone())),
                &config,
                reload,
                Rc::clone(&window),
                host,
                opening,
                super::desktop::InstalledWindow::Opened(first_mount),
            )
            .map(|rendered| rendered.installation)
        })),
    });
    // Wake the loop so the next owner turn drains the completion. The
    // reservation itself does not wake anything: the loop's drain runs on
    // its regular wake points (see
    // `drain_pending_secondary_window_completions`'s own callers), but an
    // idle loop with no other work would never reach one.
    with_owner_platform(|owner| owner.proxy().wake());
    Ok(())
}

/// A window reservation the loop on this thread waits for.
#[cfg(test)]
fn reserve_window() -> WindowReservation {
    let proxy = with_owner_platform(flui_native::OwnerPlatform::proxy)
        .expect("BUG: the test installed an owner platform");
    let count = APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().pending_window_reservations));
    WindowReservation::hold(count, proxy)
}

/// What a test's queued installation keeps of its admission on the loop
/// this thread runs.
#[cfg(test)]
fn install_config() -> SecondaryWindowInstallConfig {
    SecondaryWindowInstallConfig {
        loop_identity: APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity)),
        reservation: reserve_window(),
        frame_failure_detail: AppConfig::new().frame_failure_detail,
    }
}

/// An open through a window table of its own, over a host that answers
/// nothing itself, and the runner's record of it, which a test's queued
/// installation answers. The test keeps `table` alive while it reads
/// `window`.
#[cfg(test)]
struct TestOpen {
    table: Rc<flui_view::__runtime::WindowTable>,
    host: Rc<flui_view::testing::windows::ScriptedWindowHost>,
    window: flui_view::OpenWindow,
    open: Rc<TableOpen>,
}

#[cfg(test)]
impl TestOpen {
    fn new() -> Self {
        let host = Rc::new(flui_view::testing::windows::ScriptedWindowHost::new());
        let table = Rc::new(flui_view::__runtime::WindowTable::new(
            Rc::clone(&host) as Rc<dyn flui_view::__runtime::WindowHost>
        ));
        let window = table
            .windows()
            .open(
                flui_view::NewWindow::new(),
                flui_widgets::SizedBox::new(10.0, 10.0),
            )
            .expect("the scripted host admits the open");
        let open = TableOpen::for_test(&table, host.last_ticket());
        Self {
            table,
            host,
            window,
            open,
        }
    }

    /// Where the open stands.
    fn state(&self) -> flui_view::OpenState {
        self.window.state()
    }
}

/// Whether `state` is the failure of an open whose window closed before its
/// root was installed.
#[cfg(test)]
fn closed_while_installed(state: &flui_view::OpenState) -> bool {
    matches!(
        state,
        flui_view::OpenState::Failed(OpenError::Mount(cause))
            if cause.to_string() == "the window closed before its root was installed"
    )
}

#[cfg(test)]
mod tests {
    use super::super::owner_dispatch::{RuntimeTask, dispatch_platform_ui_runtime};
    use super::*;
    use crate::app::runner::RunRaising as _;
    use crate::app::runner::window_routes::OwnerOpenRouted as _;

    use flui_native::testing::HeadlessPlatform;
    use flui_runtime::{owner::WindowObservation, ui_runtime::UiRuntime};
    use flui_testing::window_commands::AdmitAndApply as _;
    use flui_view::OpenState;
    use flui_view::testing::windows::HostCall;
    use std::{cell::Cell, rc::Rc, sync::atomic::Ordering};

    /// Prepare `runtime` in `window` with the window's control registered, as
    /// the runner's own construction does, so the installed address resolves
    /// to the window's handle when the open is answered.
    fn prepare_with_control(
        runtime: UiRuntime,
        window: Rc<dyn flui_platform::PlatformWindow>,
    ) -> super::super::window_install::WindowInstall {
        super::super::host::attach_window_control(&runtime, &window);
        super::super::owner_dispatch::prepare_ui_runtime_alongside(runtime, window)
    }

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

    fn rendered_secondary_installs_after_its_owner_lets_it_go() {
        installation_case(InstallCase::OwnerDropped);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum InstallCase {
        Ready,
        Closed,
        ClosedDuringInitialization,
        ClosedDuringInitializationThenPanic,
        InitializationPanic,
        /// The `OpenWindow` is dropped once its installation was queued: the
        /// open finishes, and then its window is asked to close.
        OwnerDropped,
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
                let TestOpen {
                    table: _table,
                    host,
                    window: opened,
                    open,
                } = TestOpen::new();
                assert!(
                    matches!(opened.state(), OpenState::Opening),
                    "admission is not completion"
                );
                let mut opened = Some(opened);
                    secondary_windows().push_completion(PendingCompletion {
                        open,
                        config: install_config(),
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
                                prepare_with_control(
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
                if case == InstallCase::OwnerDropped {
                    // The installation is queued, so the runner's host lets
                    // the cancel go and the open continues.
                    host.answer_cancel(false);
                    drop(opened.take());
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
                let installed = address.get().expect("prepared address");
                let registered = APP_RUNTIME.with(|slot| {
                    slot.borrow()
                        .installed_host
                        .native()
                        .contains_address(installed)
                });
                assert_eq!(
                    registered,
                    matches!(case, InstallCase::Ready | InstallCase::OwnerDropped),
                    "only a completed installation retains membership"
                );
                assert_eq!(
                    *failures.borrow(),
                    if matches!(case, InstallCase::InitializationPanic | InstallCase::ClosedDuringInitializationThenPanic) {
                        vec![installed]
                    } else {
                        Vec::new()
                    },
                    "initialization failure reaches its configured handler exactly once"
                );
                match opened {
                    Some(opened) => {
                        let state = opened.state();
                        match case {
                            InstallCase::Ready => {
                                assert!(state.is_open(), "{state:?}");
                                assert_eq!(opened.address(), Some(installed));
                            }
                            InstallCase::Closed | InstallCase::ClosedDuringInitialization => {
                                assert!(
                                    closed_while_installed(&state),
                                    "failure is typed after rollback: {state:?}"
                                );
                            }
                            InstallCase::ClosedDuringInitializationThenPanic
                            | InstallCase::InitializationPanic
                            | InstallCase::OwnerDropped => {
                                assert!(
                                    matches!(state, OpenState::Failed(OpenError::Mount(_)))
                                        && !closed_while_installed(&state),
                                    "failure is typed after rollback: {state:?}"
                                );
                            }
                        }
                    }
                    None => assert!(
                        host.calls().contains(&HostCall::AskClose(installed)),
                        "the open its owner let go finishes, then asks its window to close: {:?}",
                        host.calls()
                    ),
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
                    "rendered_secondary_retains_reservation_through_initialization",
                    rendered_secondary_retains_reservation_through_initialization as fn(),
                ),
                (
                    "rendered_secondary_installs_after_its_owner_lets_it_go",
                    rendered_secondary_installs_after_its_owner_lets_it_go as fn(),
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
                let mut opens = Vec::new();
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
                    let test_open = TestOpen::new();
                    secondary_windows().push_completion(PendingCompletion {
                        open: Rc::clone(&test_open.open),
                        config: install_config(),
                        window,
                        stage: CompletionStage::Content(Box::new(|_| {
                            panic!("BUG: a cancelled completion is never installed")
                        })),
                    });
                    opens.push(test_open);
                }
                let waker = panicking_waker("cancelled receiver wake");
                let mut changed = opens[0].window.changed();
                assert!(matches!(
                    Pin::new(&mut changed).poll(&mut Context::from_waker(&waker)),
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
                for open in &opens {
                    let state = open.state();
                    assert!(
                        matches!(state, OpenState::Failed(OpenError::Quitting)),
                        "{state:?}"
                    );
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
        let opens = Rc::new(std::cell::RefCell::new(Vec::new()));
        let saved = Rc::clone(&opens);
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
                    let stage = if first {
                        let receipt = prepare_with_control(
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
                            Ok(prepare_with_control(UiRuntime::for_test(), window).submit())
                        }))
                    };
                    let test_open = TestOpen::new();
                    let changed = first.then(|| {
                        let waker = panicking_waker("installed receiver wake");
                        let mut changed = test_open.window.changed();
                        assert!(matches!(
                            Pin::new(&mut changed).poll(&mut Context::from_waker(&waker)),
                            Poll::Pending
                        ));
                        changed
                    });
                    secondary_windows().push_completion(PendingCompletion {
                        open: Rc::clone(&test_open.open),
                        config: install_config(),
                        window,
                        stage,
                    });
                    saved.borrow_mut().push((test_open, changed));
                }
                with_owner_platform(|owner| owner.proxy().wake())
                    .expect("owner")
                    .expect("initial completion wake");
                Ok(())
            }))
            .expect("headless run");
        turns.drive();
        assert!(opens.borrow()[0].0.state().is_open());
        assert_eq!(calls.get(), 0, "failure defers new construction");
        assert!(matches!(opens.borrow()[1].0.state(), OpenState::Opening));
        turns.drive();
        assert_eq!(calls.get(), 1, "the accepted tail posts its own retry");
        assert!(opens.borrow()[1].0.state().is_open());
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
                    let test_open = TestOpen::new();
                    secondary_windows().push_completion(PendingCompletion {
                        open: Rc::clone(&test_open.open),
                        config: install_config(),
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
                    let state = test_open.state();
                    assert!(
                        match (failure, &state) {
                            (Failure::Renderer, OpenState::Failed(OpenError::Renderer(source))) =>
                                source.to_string() == "renderer unavailable",
                            (
                                Failure::InstallerPanic,
                                OpenState::Failed(OpenError::Panicked(_)),
                            )
                            | (Failure::OwnerReplacement, OpenState::Failed(OpenError::LoopGone)) =>
                                true,
                            _ => false,
                        },
                        "the open keeps the installation failure, or that its loop went: {state:?}"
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
}

#[cfg(test)]
mod pending_tests;
