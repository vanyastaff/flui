//! A window whose installation waits in the loop's queue: quit cancels what
//! is still in it, a drain reached from user code or from inside an owner
//! delivery returns before it installs anything, and a cancel whose discard
//! panics still answers its open.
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
use flui_view::OpenState;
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

fn is_closed(window: &dyn flui_platform::PlatformWindow) -> bool {
    matches!(
        window.admit_and_apply(WindowCommand::Close),
        Err(CommandRefusal::Apply(ApplyError::Closed))
    )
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

/// An installation that a cancel must never start.
fn never_installed() -> CompletionStage {
    CompletionStage::Content(Box::new(|_| {
        panic!("BUG: a cancelled completion is never installed")
    }))
}

fn quit_cancels_pending_work(through_drain: bool) {
    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let deferred = deferred_owner();
    let base = published_runtimes();
    // A resolved window waiting for installation, whose open waits for it.
    let waiting = routed_window(&deferred);
    let opened = TestOpen::new();
    secondary_windows().push_completion(PendingCompletion {
        open: Rc::clone(&opened.open),
        config: install_config(),
        window: Rc::clone(&waiting),
        stage: never_installed(),
    });
    assert!(matches!(opened.state(), OpenState::Opening));
    assert_eq!(reservations(), 1);

    if through_drain {
        APP_RUNTIME.with(|slot| {
            slot.borrow_mut().quit_notification = crate::app::runtime::QuitNotification::Notified;
        });
        drain_pending_secondary_window_completions(RecoveryState::Healthy);
    } else {
        cancel_pending_secondary_windows();
    }

    let state = opened.state();
    assert!(
        matches!(state, OpenState::Failed(OpenError::Quitting)),
        "a waiting open hears the cancellation: {state:?}"
    );
    assert!(is_closed(waiting.as_ref()), "its window is discarded");
    assert_eq!(reservations(), 0, "every reservation is settled");
    assert_eq!(published_runtimes(), base, "nothing was installed");
    // The queue is empty: a later drain finds nothing to do.
    assert!(secondary_windows().take_completions().is_empty());
}

#[test]
fn cancelling_pending_windows_discards_them_and_answers_their_opens() {
    quit_cancels_pending_work(false);
}

#[test]
fn a_drain_after_quit_cancels_pending_windows() {
    quit_cancels_pending_work(true);
}

/// A waker that runs its code once, at the moment its open changes.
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
    /// The completion an open's waker queues, which a `Send` closure cannot hold.
    static NESTED: std::cell::RefCell<Option<PendingCompletion>> =
        const { std::cell::RefCell::new(None) };
}

#[test]
fn a_drain_reached_from_an_open_waker_returns_without_installing() {
    use std::sync::atomic::AtomicBool;
    let _clear = super::super::host::OwnerHostClearGuard::arm();
    let deferred = deferred_owner();
    let first_window = routed_window(&deferred);
    let nested_window = routed_window(&deferred);

    // The first completion fails to install, which answers its open; that
    // open's waker queues a second completion and drains again.
    let nested_ran = Arc::new(AtomicBool::new(false));
    let ran = Arc::clone(&nested_ran);
    let nested = TestOpen::new();
    NESTED.with(|cell| {
        cell.replace(Some(PendingCompletion {
            open: Rc::clone(&nested.open),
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
    let outer = TestOpen::new();
    let mut changed = outer.window.changed();
    assert!(
        Pin::new(&mut changed)
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    secondary_windows().push_completion(PendingCompletion {
        open: Rc::clone(&outer.open),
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
        outer.state(),
        OpenState::Failed(OpenError::Renderer(_))
    ));
    assert!(
        !ran_in_nested_drain.load(Ordering::SeqCst),
        "a drain reached from user code returns before it installs anything"
    );
    assert!(
        matches!(nested.state(), OpenState::Opening),
        "the queued completion waits for a drain that is not nested"
    );
    drain_pending_secondary_window_completions(RecoveryState::Healthy);
    assert!(nested_ran.load(Ordering::SeqCst));
    assert!(matches!(
        nested.state(),
        OpenState::Failed(OpenError::Renderer(_))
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
    let opened = TestOpen::new();
    let mut completion = Some(PendingCompletion {
        open: Rc::clone(&opened.open),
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
    assert!(!matches!(opened.state(), OpenState::Opening));
}

/// An install that quit cancels discards its window under the owner's
/// containment: a discard that panics, here a subscriber that panics on the
/// warning `discard_window` logs for a window that had already closed, still
/// answers the open `Quitting` and settles its reservation, and the panic is
/// resumed after.
///
/// If reverted: discard the window outside a containment boundary and the
/// subscriber's panic leaves the open unanswered.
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
    let opened = TestOpen::new();
    secondary_windows().push_completion(PendingCompletion {
        open: Rc::clone(&opened.open),
        config: install_config(),
        window,
        stage: never_installed(),
    });

    let events = Arc::default();
    let cancelled = tracing::subscriber::with_default(PanicsOnEvent(Arc::clone(&events)), || {
        flui_foundation::panic::catch(cancel_pending_secondary_windows)
    });

    assert_eq!(
        events.load(Ordering::SeqCst),
        1,
        "the discard logged that the window did not close again"
    );
    let caught = cancelled.expect_err("the discard's panic is resumed after the cancel");
    assert_eq!(
        flui_foundation::panic::payload_text(caught.payload()),
        Some(PanicsOnEvent::PANIC),
    );
    let state = opened.state();
    assert!(
        matches!(state, OpenState::Failed(OpenError::Quitting)),
        "the open is answered: {state:?}"
    );
    assert_eq!(reservations(), 0, "its reservation is settled");
}
