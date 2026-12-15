//! The asynchronous secondary-window open: a request the platform answers
//! later waits in the loop's queue, and quit cancels what is still in it.
//!
//! The headless host holds a panic inside the application handler as the
//! run's terminal failure, and `RunRaising::run_raising` raises it once
//! `Platform::run` returns.

use super::super::owner_dispatch::{RuntimeTask, dispatch_platform_ui_runtime};
use super::*;
use crate::app::runner::RunRaising as _;
use flui_native::testing::{HeadlessDeferredWindowOpens, HeadlessPlatform};
use flui_platform::{ApplyError, CommandRefusal, WindowCommand};
use flui_runtime::{owner::RecoveryState, ui_runtime::UiRuntime};
use flui_testing::window_commands::AdmitAndApply as _;
use std::{cell::Cell, future::Future, pin::Pin, sync::atomic::Ordering, task::Context};

/// A headless platform whose window opens resolve only when the test says so,
/// with the owner installed on this thread.
fn deferred_owner() -> HeadlessDeferredWindowOpens {
    let platform = HeadlessPlatform::new();
    let deferred = platform.enable_deferred_window_open();
    Box::new(platform)
        .run_raising(crate::app::runner::app_handler(|owner| {
            super::super::host::install_owner_platform(owner);
            Ok(())
        }))
        .expect("headless run");
    deferred
}

fn reservations() -> usize {
    APP_RUNTIME.with(|slot| {
        slot.borrow()
            .pending_window_reservations
            .load(Ordering::Acquire)
    })
}

/// How many UI runtimes the installed host publishes.
fn published_runtimes() -> usize {
    APP_RUNTIME.with(|slot| {
        slot.borrow()
            .installed_host
            .logical()
            .runtime_ids()
            .expect("BUG: no publication runs here")
            .len()
    })
}

fn open_pending() {
    let opened = open_secondary_window_impl(AppConfig::new(), WindowPolicy::Isolated)
        .expect("the platform accepts the open");
    assert!(opened.is_none(), "a deferred open has no window yet");
}

fn is_closed(window: &dyn flui_platform::PlatformWindow) -> bool {
    matches!(
        window.admit_and_apply(WindowCommand::Close),
        Err(CommandRefusal::Apply(ApplyError::Closed))
    )
}

fn install_config() -> SecondaryWindowInstallConfig {
    SecondaryWindowInstallConfig {
        loop_identity: APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity)),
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
    }
}

#[test]
fn a_pending_open_is_kept_until_its_window_resolves_then_installed() {
    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let deferred = deferred_owner();
    let base = published_runtimes();
    open_pending();
    assert_eq!(reservations(), 1, "the open holds its reservation");

    // The first drain polls the unresolved open, which stays queued.
    drain_pending_secondary_window_completions(RecoveryState::Healthy);
    assert_eq!(reservations(), 1, "an unresolved open survives a poll");
    // Nothing woke it since, so it is not ready and stays queued unpolled.
    drain_pending_secondary_window_completions(RecoveryState::Healthy);
    assert_eq!(reservations(), 1, "an open that is not ready survives");
    assert_eq!(published_runtimes(), base);

    // Resolving wakes it; a drain that must not start new work keeps it.
    let window = deferred.resolve_next().expect("the platform made a window");
    drain_pending_secondary_window_completions(RecoveryState::PreservingFailure);
    assert_eq!(reservations(), 1, "recovery keeps a ready open queued");
    assert_eq!(published_runtimes(), base, "nothing installs in recovery");

    drain_pending_secondary_window_completions(RecoveryState::Healthy);
    assert_eq!(reservations(), 0, "installation settles the reservation");
    assert_eq!(
        published_runtimes(),
        base + 1,
        "the resolved window is installed by a later drain"
    );
    assert!(
        !is_closed(window.as_ref()),
        "an installed window stays open"
    );
}

/// A window the deferred platform has resolved for an open this test made
/// itself, not for the runner's queue.
fn routed_window(deferred: &HeadlessDeferredWindowOpens) -> Rc<dyn flui_native::HostWindow> {
    use crate::app::runner::window_routes::OwnerOpenRouted as _;
    let open =
        with_owner_platform(|owner| owner.open_routed(flui_platform::WindowOptions::default()))
            .expect("owner")
            .expect("open");
    let flui_native::WindowOpen::Pending(_pending) = open else {
        panic!("a deferred platform answers pending");
    };
    deferred.resolve_next().expect("the platform made a window")
}

fn quit_cancels_pending_work(through_drain: bool) {
    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let deferred = deferred_owner();
    let base = published_runtimes();
    // A resolved window waiting for installation with a caller, then two
    // opens of the queue: one resolved and not yet taken by a drain, one
    // unresolved. The platform resolves in the order it was asked.
    let waiting = routed_window(&deferred);
    open_pending();
    open_pending();
    let resolved = deferred.resolve_next().expect("first queued window");
    let (reply, mut request) = crate::app::WindowRequest::new();
    secondary_windows().push_completion(PendingCompletion {
        reply: Some(Answer::Request(reply)),
        config: install_config(),
        window: Rc::clone(&waiting),
        stage: CompletionStage::Bare,
    });
    assert!(request.try_result().is_none());
    assert_eq!(reservations(), 3);

    if through_drain {
        APP_RUNTIME.with(|slot| {
            slot.borrow_mut().quit_notification = crate::app::runtime::QuitNotification::Notified;
        });
        drain_pending_secondary_window_completions(RecoveryState::Healthy);
    } else {
        cancel_pending_secondary_windows();
    }

    assert!(
        matches!(request.try_result(), Some(Err(AppWindowError::Cancelled))),
        "a waiting caller hears the cancellation"
    );
    assert!(is_closed(waiting.as_ref()), "its window is discarded");
    assert!(
        is_closed(resolved.as_ref()),
        "a resolved open nobody installed is discarded"
    );
    assert_eq!(reservations(), 0, "every reservation is settled");
    assert_eq!(published_runtimes(), base, "nothing was installed");
    // The queue is empty: a later drain finds nothing to do.
    assert!(secondary_windows().take_opens().is_empty());
    assert!(secondary_windows().take_completions().is_empty());
}

#[test]
fn cancelling_pending_windows_discards_opens_and_answers_callers() {
    quit_cancels_pending_work(false);
}

#[test]
fn a_drain_after_quit_cancels_pending_windows() {
    quit_cancels_pending_work(true);
}

/// A waker that runs its code once, at the moment its request is answered.
struct RunOnWake(flui_foundation::sync::CrossThreadMutex<Option<Box<dyn FnOnce() + Send>>>);

impl std::task::Wake for RunOnWake {
    fn wake(self: Arc<Self>) {
        let code = self.0.lock().take();
        if let Some(code) = code {
            code();
        }
    }
}

std::thread_local! {
    /// The completion a reply waker queues, which a `Send` closure cannot hold.
    static NESTED: std::cell::RefCell<Option<PendingCompletion>> =
        const { std::cell::RefCell::new(None) };
}

#[test]
fn a_drain_reached_from_a_reply_waker_returns_without_polling() {
    use std::sync::atomic::AtomicBool;
    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let deferred = deferred_owner();
    let first_window = routed_window(&deferred);
    let nested_window = routed_window(&deferred);

    // The first completion fails to install, which answers its caller; that
    // caller's waker queues a second completion and drains again.
    let nested_ran = Arc::new(AtomicBool::new(false));
    let ran = Arc::clone(&nested_ran);
    let (nested_reply, mut nested_request) = crate::app::WindowRequest::new();
    NESTED.with(|cell| {
        cell.replace(Some(PendingCompletion {
            reply: Some(Answer::Request(nested_reply)),
            config: install_config(),
            window: nested_window,
            stage: CompletionStage::Content(Box::new(move |_| {
                ran.store(true, Ordering::SeqCst);
                Err(AppWindowError::Renderer {
                    source: Arc::new(std::io::Error::other("nested installer")),
                })
            })),
        }));
    });
    let ran_in_nested_drain = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ran_in_nested_drain);
    let nested_ran_seen = Arc::clone(&nested_ran);
    let waker = std::task::Waker::from(Arc::new(RunOnWake(
        flui_foundation::sync::CrossThreadMutex::new(Some(Box::new(move || {
            let completion = NESTED
                .with(std::cell::RefCell::take)
                .expect("BUG: the test stashed the nested completion");
            secondary_windows().push_completion(completion);
            drain_pending_secondary_window_completions(RecoveryState::Healthy);
            seen.store(nested_ran_seen.load(Ordering::SeqCst), Ordering::SeqCst);
        }))),
    )));
    let (outer_reply, mut outer_request) = crate::app::WindowRequest::new();
    assert!(
        Pin::new(&mut outer_request)
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    secondary_windows().push_completion(PendingCompletion {
        reply: Some(Answer::Request(outer_reply)),
        config: install_config(),
        window: first_window,
        stage: CompletionStage::Content(Box::new(|_| {
            Err(AppWindowError::Renderer {
                source: Arc::new(std::io::Error::other("outer installer")),
            })
        })),
    });

    drain_pending_secondary_window_completions(RecoveryState::Healthy);

    assert!(matches!(
        outer_request.try_result(),
        Some(Err(AppWindowError::Renderer { .. }))
    ));
    assert!(
        !ran_in_nested_drain.load(Ordering::SeqCst),
        "a drain reached from user code returns before it installs anything"
    );
    assert!(
        nested_request.try_result().is_none(),
        "the queued completion waits for a drain that is not nested"
    );
    drain_pending_secondary_window_completions(RecoveryState::Healthy);
    assert!(nested_ran.load(Ordering::SeqCst));
    assert!(matches!(
        nested_request.try_result(),
        Some(Err(AppWindowError::Renderer { .. }))
    ));
}

#[test]
fn a_drain_inside_an_owner_delivery_waits_for_it_to_finish() {
    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let deferred = deferred_owner();
    let window = routed_window(&deferred);
    let installs = Rc::new(Cell::new(0));
    let inside = Rc::new(Cell::new(None));
    let counted = Rc::clone(&installs);
    let observed = Rc::clone(&inside);
    let (reply, mut request) = crate::app::WindowRequest::new();
    let mut completion = Some(PendingCompletion {
        reply: Some(Answer::Request(reply)),
        config: install_config(),
        window,
        stage: CompletionStage::Content(Box::new(move |_| {
            counted.set(counted.get() + 1);
            Err(AppWindowError::Renderer {
                source: Arc::new(std::io::Error::other("installer")),
            })
        })),
    });
    let outer = super::super::owner_dispatch::install_platform_ui_runtime(
        UiRuntime::for_test(),
        &crate::app::window_test_support::headless_test_window(),
    );
    let seen = Rc::clone(&installs);
    dispatch_platform_ui_runtime(
        outer,
        RuntimeTask::TestCallback(Box::new(move |_| {
            secondary_windows().push_completion(completion.take().expect("runs once"));
            drain_pending_secondary_window_completions(RecoveryState::Healthy);
            observed.set(Some(seen.get()));
        })),
    )
    .expect("dispatch");
    assert_eq!(
        inside.get(),
        Some(0),
        "nothing installs while the owner delivers"
    );
    drain_pending_secondary_window_completions(RecoveryState::Healthy);
    assert_eq!(
        installs.get(),
        1,
        "the drain after the delivery installs it"
    );
    assert!(request.try_result().is_some());
}

#[test]
fn an_open_whose_first_wake_fails_is_refused_and_leaves_the_queue_empty() {
    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let platform = HeadlessPlatform::new();
    let _deferred = platform.enable_deferred_window_open();
    let turns = platform.owner_turns();
    Box::new(platform)
        .run_raising(crate::app::runner::app_handler(|owner| {
            super::super::host::install_owner_platform(owner);
            Ok(())
        }))
        .expect("headless run");
    turns.fail_next_wake();

    let refused = open_secondary_window_impl(AppConfig::new(), WindowPolicy::Isolated);

    assert!(
        matches!(refused, Err(AppWindowError::Native { .. })),
        "a wake that cannot be posted refuses the open"
    );
    assert!(
        secondary_windows().take_opens().is_empty(),
        "the refused request is not left in the queue"
    );
    assert_eq!(reservations(), 0, "its reservation is released");
}

/// An install that quit cancels discards its window under the owner's
/// containment: a discard that panics, here a subscriber that panics on the
/// warning `discard_window` logs for a window that had already closed, still
/// answers the open `Cancelled` and settles its reservation.
///
/// If reverted: discard the window outside a containment boundary and the
/// subscriber's panic leaves the install unanswered.
#[test]
fn a_cancelled_install_is_answered_when_its_discard_panics() {
    use crate::app::window_test_support::PanicsOnEvent;

    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let deferred = deferred_owner();
    let window = routed_window(&deferred);
    assert!(
        !is_closed(window.as_ref()),
        "the window was open, and this close shuts it"
    );
    let config = install_config();
    APP_RUNTIME.with(|slot| {
        slot.borrow_mut().quit_notification = crate::app::runtime::QuitNotification::Notified;
    });

    let events = Arc::default();
    let installed = tracing::subscriber::with_default(PanicsOnEvent(Arc::clone(&events)), || {
        finish_open_secondary_window(config, window)
    });

    assert_eq!(
        events.load(Ordering::SeqCst),
        1,
        "the discard logged that the window did not close again"
    );
    assert!(
        matches!(installed, Err(AppWindowError::Cancelled)),
        "the open is answered cancelled"
    );
    assert_eq!(reservations(), 0, "its reservation is settled");
}
