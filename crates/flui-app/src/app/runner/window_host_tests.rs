//! The loop's wait for a window opened through `Windows` (ADR-0446): an
//! admitted open counts as a window the loop waits for from its admission,
//! so `ExitPolicy::OnLastWindowClosed` does not end the loop while the open
//! waits for the owner turn that starts it, and the count goes once the open
//! is cancelled or its window installed; and an installed window's open is
//! answered only after a frame that builds its root, so a window whose
//! frames are off stays `Opening` and a root that panics in that frame fails
//! the open. A drain that must not start an installation (the owner recovers
//! from a failure, or starting the opens panicked) keeps each open and its
//! queued installation for a later turn and asks for that turn, and an open
//! whose loop has no owner platform left fails as `LoopGone`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use flui_scheduler::AppLifecycleState;
use flui_view::prelude::*;
use flui_view::{NewWindow, OpenError, OpenState, OpenWindow, Windows};
use flui_widgets::SizedBox;

use crate::app::Application;
use crate::app::runner::host::APP_RUNTIME;
use crate::testing::HeadlessRun;

/// How many windows the loop waits for that are not installed yet.
fn waited_for() -> usize {
    APP_RUNTIME.with(|slot| {
        slot.borrow()
            .pending_window_reservations
            .load(Ordering::Acquire)
    })
}

/// An open is counted from its admission, before any owner turn starts it;
/// a cancel and an installation each end the count.
///
/// Fails if the reservation is taken only when the owner turn starts the
/// native open: an exit-policy question asked between the admission and
/// that turn finds no window and ends the loop.
#[test]
fn an_admitted_open_counts_until_it_is_cancelled_or_installed() {
    let capability: Rc<RefCell<Option<Windows>>> = Rc::default();
    let ready = Rc::clone(&capability);
    let application = Application::new().on_ready(move |_, windows| {
        ready.replace(windows);
    });
    let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
    run.run_owner_turn();
    let windows = capability
        .borrow()
        .clone()
        .expect("the desktop runner hands on_ready the capability");
    let before = waited_for();

    let cancelled = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");
    assert_eq!(waited_for(), before + 1, "the admitted open is waited for");
    drop(cancelled);
    assert_eq!(waited_for(), before, "the cancelled open is not");

    let opened = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");
    assert_eq!(waited_for(), before + 1, "the admitted open is waited for");
    for _ in 0..8 {
        run.run_owner_turn();
    }
    assert!(opened.state().is_open(), "the window opens");
    assert_eq!(
        waited_for(),
        before,
        "the installed window is not waited for"
    );
    drop::<OpenWindow>(opened);
    drop(run);
}

/// The root of an opened window, which panics as it is built when `panics`
/// is set.
#[derive(Clone, StatelessView)]
struct OpenedRoot {
    panics: bool,
}

impl StatelessView for OpenedRoot {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        assert!(!self.panics, "the opened root panics as it builds");
        SizedBox::new(10.0, 10.0)
    }
}

/// A window opened while the loop's windows are hidden is installed with its
/// frames off: its wakes pump the runtime's background work and build
/// nothing, and its open stays `Opening`. Once its frames come back, the
/// frame that builds the root answers it: `Open`, or `Failed(Panicked)` with
/// the text of a root that panics in that build.
///
/// Fails if a wake that built nothing answers the open: it reads `Open`
/// while the window is hidden, and the panic of the later first build is no
/// longer the first mount's, so the panicking root's window stays open.
#[test]
fn an_open_whose_frames_are_off_waits_for_the_frame_that_builds_its_root() {
    for panics in [false, true] {
        let capability: Rc<RefCell<Option<Windows>>> = Rc::default();
        let ready = Rc::clone(&capability);
        let application = Application::new().on_ready(move |_, windows| {
            ready.replace(windows);
        });
        let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
        run.run_owner_turn();
        let windows = capability
            .borrow()
            .clone()
            .expect("the desktop runner hands on_ready the capability");
        // A window the loop opens now starts with the host's lifecycle.
        APP_RUNTIME.with(|slot| slot.borrow_mut().main_host_lifecycle = AppLifecycleState::Hidden);
        let opened = windows
            .open(NewWindow::new(), OpenedRoot { panics })
            .expect("the runner admits the open");
        for _ in 0..8 {
            run.run_owner_turn();
        }
        let state = opened.state();
        assert!(
            matches!(state, OpenState::Opening),
            "panics: {panics}: a window whose frames are off is not answered: {state:?}"
        );
        let addresses = super::window_host::mounting_addresses();
        let [address] = addresses[..] else {
            panic!(
                "panics: {panics}: one installed window waits for its first frame: {addresses:?}"
            );
        };
        super::owner_dispatch::RuntimeDispatcher {
            owner_thread: std::thread::current().id(),
            id: address.ui_runtime_id,
        }
        .lifecycle(AppLifecycleState::Resumed)
        .expect("the opened window's runtime takes its lifecycle");
        for _ in 0..8 {
            if !matches!(opened.state(), OpenState::Opening) {
                break;
            }
            run.run_owner_turn();
        }
        match (panics, opened.state()) {
            (false, state) => assert!(state.is_open(), "the window opens: {state:?}"),
            (true, OpenState::Failed(OpenError::Panicked(text))) => {
                assert!(text.contains("the opened root panics"), "{text}");
            }
            (true, state) => panic!("the panicking root fails the open, got {state:?}"),
        }
        drop::<OpenWindow>(opened);
        drop(run);
    }
}

/// A widget that records, in `create_state`, whether its runtime lent it the
/// capability to open windows.
#[derive(Clone, StatefulView)]
struct WindowsProbe {
    lent: Rc<std::cell::Cell<Option<bool>>>,
}

struct WindowsProbeState;

impl StatefulView for WindowsProbe {
    type State = WindowsProbeState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.lent.set(Some(ctx.windows().is_some()));
        WindowsProbeState
    }
}

impl ViewState<WindowsProbe> for WindowsProbeState {
    fn build(&self, _view: &WindowsProbe, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// A UI runtime built on a thread that runs no desktop loop lends its
/// widgets no `Windows`, which is how the web, Android and iOS hosts build
/// theirs: `LifecycleContext::windows` is `None` there (ADR-0446). The
/// wasm32, Android and iOS build of `loop_windows` is that `None` alone.
///
/// Fails if a runtime reaches a window table no loop serves: an open on the
/// web host would be admitted and never answered.
#[test]
fn a_runtime_built_without_a_desktop_loop_lends_no_windows() {
    let lent = Rc::new(std::cell::Cell::new(None));
    let ui_runtime =
        super::host::build_ui_runtime(crate::app::window_test_support::headless_test_window(), 1.0)
            .expect("ui runtime");
    ui_runtime
        .attach_root_widget(&WindowsProbe {
            lent: Rc::clone(&lent),
        })
        .expect("root");
    let _ = ui_runtime.draw_frame(flui_rendering::constraints::BoxConstraints::tight(
        flui_foundation::geometry::Size::new(10.0, 10.0),
    ));
    assert_eq!(
        lent.get(),
        Some(false),
        "the root's create_state ran and found no Windows"
    );
}

/// A run that has given the owner its first turn, and the `Windows` its
/// `on_ready` received.
fn started_with_windows() -> (crate::testing::HeadlessRunHandle, Windows) {
    let capability: Rc<RefCell<Option<Windows>>> = Rc::default();
    let ready = Rc::clone(&capability);
    let application = Application::new().on_ready(move |_, windows| {
        ready.replace(windows);
    });
    let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
    run.run_owner_turn();
    let windows = capability
        .borrow()
        .clone()
        .expect("the desktop runner hands on_ready the capability");
    (run, windows)
}

/// Counts the owner turns the loop asks for, passing each request on.
fn count_owner_turn_wakes() -> Rc<std::cell::Cell<usize>> {
    let count = Rc::new(std::cell::Cell::new(0));
    let counted = Rc::clone(&count);
    APP_RUNTIME.with(|slot| {
        let mut state = slot.borrow_mut();
        let passed_on = state.owner_turn_wake.clone();
        state.owner_turn_wake = Some(Rc::new(move || {
            counted.set(counted.get() + 1);
            passed_on.as_ref().is_none_or(|wake| wake())
        }));
    });
    count
}

/// Give the owner turns until `opened` is answered, eight at most.
fn turns_until_answered(run: &crate::testing::HeadlessRunHandle, opened: &OpenWindow) {
    for _ in 0..8 {
        if !matches!(opened.state(), OpenState::Opening) {
            return;
        }
        run.run_owner_turn();
    }
}

/// A drain while the owner recovers from a failure starts no open and
/// installs no window: an admitted open keeps waiting for its start, a
/// queued installation stays queued, neither is answered, and the drain asks
/// for another owner turn for each. The next healthy turn installs the
/// window and answers its open.
///
/// Fails if the drain installs in recovery (the window is mounting), drops
/// the queued installation (the open fails) or asks for no turn after it.
#[test]
fn a_drain_in_recovery_keeps_the_open_for_a_healthy_turn() {
    use super::secondary_window::drain_pending_secondary_window_completions as drain;
    use flui_runtime::owner::RecoveryState;

    let (run, windows) = started_with_windows();
    let wakes = count_owner_turn_wakes();
    let opened = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");

    let asked = wakes.get();
    drain(RecoveryState::PreservingFailure);
    assert!(matches!(opened.state(), OpenState::Opening));
    assert!(
        super::window_host::opens_waiting(),
        "recovery does not start the admitted open"
    );
    assert_eq!(
        wakes.get(),
        asked + 1,
        "the drain asks for the turn that starts it"
    );

    // Started outside a drain, as a healthy turn starts it, the open's
    // installation waits in the loop's queue.
    super::window_host::serve_opens();
    assert!(!super::window_host::opens_waiting());
    let asked = wakes.get();
    drain(RecoveryState::PreservingFailure);
    let state = opened.state();
    assert!(
        matches!(state, OpenState::Opening),
        "the queued installation is kept, unanswered: {state:?}"
    );
    assert!(
        super::window_host::mounting_addresses().is_empty(),
        "nothing installs in recovery"
    );
    assert_eq!(
        wakes.get(),
        asked + 1,
        "the drain asks for the turn that installs it"
    );

    turns_until_answered(&run, &opened);
    let state = opened.state();
    assert!(
        state.is_open(),
        "a healthy turn installs the window: {state:?}"
    );
    drop::<OpenWindow>(opened);
    drop(run);
}

/// Run `during` with the loop's owner platform taken away, as a loop that
/// ended has none, and put it back.
fn without_owner_platform<R>(during: impl FnOnce() -> R) -> R {
    let owner = APP_RUNTIME.with(|slot| slot.borrow_mut().owner_platform.take());
    let result = flui_foundation::panic::catch(during);
    APP_RUNTIME.with(|slot| slot.borrow_mut().owner_platform = owner);
    result.unwrap_or_else(|caught| caught.raise())
}

/// An open whose start finds no owner platform fails as `LoopGone`: the
/// loop it was admitted on cannot open its window. The loop's state still
/// says it runs, so the failure is not read as a window that closed while it
/// was installed.
#[test]
fn an_open_started_without_an_owner_platform_fails_as_loop_gone() {
    let (run, windows) = started_with_windows();
    let opened = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");
    let before = waited_for();
    without_owner_platform(super::window_host::serve_opens);
    let state = opened.state();
    assert!(
        matches!(state, OpenState::Failed(OpenError::LoopGone)),
        "{state:?}"
    );
    assert_eq!(
        waited_for(),
        before - 1,
        "the loop no longer waits for its window"
    );
    drop::<OpenWindow>(opened);
    drop(run);
}

/// A drain whose start of the waiting opens panics installs no window in
/// that turn: the installation already queued waits for the next turn, which
/// the drain asks for before it resumes the panic, and that turn installs
/// it. Here the open started second finds no owner platform, and the waker
/// its failure runs panics.
///
/// Fails if the drain installs after the panic (the queued window mounts, or
/// fails with no owner platform to open on) or asks for no turn after it.
#[test]
fn a_drain_whose_opens_panic_installs_at_the_next_turn() {
    use super::secondary_window::drain_pending_secondary_window_completions as drain;
    use flui_runtime::owner::RecoveryState;
    use std::future::Future as _;

    let (run, windows) = started_with_windows();
    let queued = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");
    // Started outside a drain, its installation waits in the loop's queue.
    super::window_host::serve_opens();
    let panicking = windows
        .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
        .expect("the runner admits the open");
    let waker = flui_foundation::testing::panicking_waker("the open's waker panics");
    let mut changed = panicking.changed();
    assert!(
        std::pin::Pin::new(&mut changed)
            .poll(&mut std::task::Context::from_waker(&waker))
            .is_pending()
    );

    let wakes = count_owner_turn_wakes();
    let caught = without_owner_platform(|| {
        flui_foundation::panic::catch(|| drain(RecoveryState::Healthy))
            .expect_err("the drain resumes the waker's panic")
    });
    assert_eq!(
        flui_foundation::panic::payload_text(caught.payload()),
        Some("the open's waker panics")
    );
    drop(caught);
    assert!(matches!(
        panicking.state(),
        OpenState::Failed(OpenError::LoopGone)
    ));
    let state = queued.state();
    assert!(
        matches!(state, OpenState::Opening),
        "the queued open waits: {state:?}"
    );
    assert!(
        super::window_host::mounting_addresses().is_empty(),
        "nothing installs after the panic"
    );
    assert_eq!(wakes.get(), 1, "the drain asks for the next turn");

    turns_until_answered(&run, &queued);
    let state = queued.state();
    assert!(
        state.is_open(),
        "the next turn installs the queued window: {state:?}"
    );
    drop::<OpenWindow>(panicking);
    drop::<OpenWindow>(queued);
    drop(run);
}
