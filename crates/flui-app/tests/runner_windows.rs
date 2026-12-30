//! A window opened through `Windows` on the desktop runner (ADR-0446): one a
//! widget opens from `init_state` and one `on_ready` opens each reach `Open`
//! with a handle and a platform window of the loop, and dropping the
//! `OpenWindow` asks that window to close for its owner, which a hold of the
//! window's guard refuses as `CloseReason::Owner`; `close_now` passes the
//! hold; a user close reads `Closed`; a drop before the owner turn leaves no
//! window; a root that panics as it mounts, or whose first paint panics, fails as `Panicked`, and the
//! application's own frame-failure handler still hears that panic; a quit the
//! application asks for closes an opened window; and a window the last
//! window opens as it closes opens and keeps the loop.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_app::testing::{HeadlessRun, HeadlessRunHandle};
use flui_app::{
    AppConfig, Application, CloseRequestHandler, CloseResponse, ExitPolicy, FrameFailureHandler,
    FrameFailureHandlerFactory, FrameFailureKind,
};
use flui_native::testing::HeadlessPlatform;
use flui_platform::{IconImage, WindowIcon};
use flui_view::{
    BuildContext, CloseGuard, CloseHold, CloseReason, IntoView, LifecycleContext, NewWindow,
    OpenError, OpenState, OpenWindow, StatefulView, View, ViewState, Windows,
};
use flui_widgets::SizedBox;

/// The window an [`Opener`] or `on_ready` opened, kept beyond its opener.
type Kept = Rc<RefCell<Option<OpenWindow>>>;

/// Opens one window from `init_state` through the capability its state was
/// born with.
#[derive(Clone)]
struct Opener {
    kept: Kept,
}

struct OpenerState {
    windows: Option<Windows>,
    kept: Kept,
}

impl StatefulView for Opener {
    type State = OpenerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        OpenerState {
            windows: ctx.windows(),
            kept: Rc::clone(&self.kept),
        }
    }
}

impl View for Opener {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl ViewState<Opener> for OpenerState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        let windows = self
            .windows
            .as_ref()
            .expect("the desktop runner gives every window the capability");
        let window = windows
            .open(NewWindow::new().title("Opened"), SizedBox::new(10.0, 10.0))
            .expect("the runner admits the open");
        self.kept.replace(Some(window));
    }

    fn build(&self, _view: &Opener, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// Runs owner turns until `kept` leaves `Opening`, at most a few.
fn settle(run: &HeadlessRunHandle, kept: &Kept) -> OpenState {
    for _ in 0..8 {
        run.run_owner_turn();
        let state = kept
            .borrow()
            .as_ref()
            .expect("the window was opened")
            .state();
        if !matches!(state, OpenState::Opening) {
            return state;
        }
    }
    OpenState::Opening
}

/// Asserts the window `kept` opened is open, with an open handle, beside the
/// main window.
fn assert_open(run: &HeadlessRunHandle, kept: &Kept) {
    let state = settle(run, kept);
    assert!(state.is_open(), "the window opens: {state:?}");
    let kept = kept.borrow();
    let window = kept.as_ref().expect("the window was opened");
    let handle = window.handle().expect("an open window has a handle");
    assert!(handle.is_open(), "its handle reads open");
    assert!(window.address().is_some(), "an open window has an address");
    assert_eq!(
        run.open_windows().len(),
        2,
        "the loop holds the main window and the opened one"
    );
}

pub(crate) fn a_widget_opens_a_window_through_windows() {
    let kept = Kept::default();
    let run = HeadlessRun::start(
        Application::new(),
        Opener {
            kept: Rc::clone(&kept),
        },
    );
    assert_open(&run, &kept);
    drop(run);
}

pub(crate) fn on_ready_opens_a_window_through_windows() {
    let kept = Kept::default();
    let ready = Rc::clone(&kept);
    let application = Application::new().on_ready(move |_, windows| {
        let windows = windows.expect("the desktop runner hands on_ready the capability");
        let window = windows
            .open(NewWindow::new().title("Ready"), SizedBox::new(10.0, 10.0))
            .expect("the runner admits the open");
        ready.replace(Some(window));
    });
    let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
    assert_open(&run, &kept);
    drop(run);
}

/// Every window of an application opens with its icon, and a window given
/// another through its handle leaves the others theirs.
pub(crate) fn every_window_opens_with_the_applications_icon() {
    let icon = |pixel: u8| {
        WindowIcon::from(IconImage::try_new(1, vec![pixel; 4]).expect("one pixel is an image"))
    };
    let kept = Kept::default();
    let run = HeadlessRun::start(
        Application::new().config(AppConfig::new().icon(icon(1))),
        Opener {
            kept: Rc::clone(&kept),
        },
    );
    assert_open(&run, &kept);
    let shown = || {
        let mut shown: Vec<Option<u8>> = run
            .open_windows()
            .iter()
            .map(|window| window.icon().map(|icon| icon.images()[0].rgba()[0]))
            .collect();
        shown.sort_unstable();
        shown
    };
    assert_eq!(shown(), [Some(1), Some(1)]);

    let give = |icon| {
        kept.borrow()
            .as_ref()
            .and_then(OpenWindow::handle)
            .expect("the opened window has a handle")
            .set_icon(icon)
            .expect("a headless window takes an icon");
        run.run_owner_turn();
    };
    give(Some(icon(2)));
    assert_eq!(shown(), [Some(1), Some(2)]);
    give(None);
    assert_eq!(shown(), [None, Some(1)]);
    drop(run);
}

/// Dropping the `OpenWindow` asks its window to close for the owner; with
/// nothing holding the close, the window closes and the main one stays.
pub(crate) fn dropping_the_open_window_closes_it() {
    let kept = Kept::default();
    let run = HeadlessRun::start(
        Application::new(),
        Opener {
            kept: Rc::clone(&kept),
        },
    );
    assert_open(&run, &kept);
    drop(kept.borrow_mut().take());
    for _ in 0..4 {
        run.run_owner_turn();
    }
    assert_eq!(
        run.open_windows().len(),
        1,
        "the dropped window closes and the main window stays"
    );
    assert!(run.is_running(), "the run goes on with its main window");
    drop(run);
}

/// The user closes the opened window: its `OpenWindow` reads `Closed`, and
/// the main window stays.
pub(crate) fn a_window_the_user_closes_reads_closed() {
    let kept = Kept::default();
    let run = HeadlessRun::start(
        Application::new(),
        Opener {
            kept: Rc::clone(&kept),
        },
    );
    assert_open(&run, &kept);
    let opened = run
        .open_windows()
        .pop()
        .expect("the opened window is the last the loop opened");
    assert!(opened.simulate_close(), "the opened window closes");
    for _ in 0..4 {
        run.run_owner_turn();
    }
    let state = kept
        .borrow()
        .as_ref()
        .expect("the window was opened")
        .state();
    assert!(
        matches!(state, OpenState::Closed),
        "the table hears of the close: {state:?}"
    );
    assert_eq!(run.open_windows().len(), 1, "the main window stays");
    drop(run);
}

/// An application that asks to quit as it opens a window ends the open as
/// `Closed`: the open is installed at the owner turn before the quit's, and
/// the quit asks every window to close, the opened one included. A quit the
/// platform delivers fails an open still waiting or mounting as `Quitting`
/// instead (in-crate, `an_open_not_finished_fails_as_the_application_ends`; the restart
/// drives that cancel).
pub(crate) fn a_quit_closes_a_window_on_ready_opened() {
    let kept = Kept::default();
    let ready = Rc::clone(&kept);
    let application = Application::new().on_ready(move |handle, windows| {
        let windows = windows.expect("the desktop runner hands on_ready the capability");
        let window = windows
            .open(NewWindow::new().title("Ready"), SizedBox::new(10.0, 10.0))
            .expect("the runner admits the open");
        ready.replace(Some(window));
        handle.request_quit().expect("the loop accepts a quit");
    });
    let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
    for _ in 0..8 {
        if !run.is_running() {
            break;
        }
        run.run_owner_turn();
    }
    let state = kept
        .borrow()
        .as_ref()
        .expect("the window was opened")
        .state();
    assert!(
        matches!(state, OpenState::Closed),
        "the quit closes the opened window: {state:?}"
    );
    drop(run);
}

/// What an [`Content`] shares with the test.
#[derive(Clone, Default)]
struct Shared {
    /// The close guard of the opened window's content, once it is built.
    guard: Rc<RefCell<Option<CloseGuard>>>,
    /// The holds the content took over its window's close.
    holds: Rc<RefCell<Vec<CloseHold>>>,
}

/// How the opened window's content fails in its first frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// It mounts and paints.
    None,
    /// Its root panics as it is built.
    Mount,
    /// Its root mounts and its paint panics.
    Paint,
}

/// Panics in paint, every time it is asked to paint.
#[derive(Debug)]
struct PanickingPainter;

impl flui_rendering::delegates::CustomPainter for PanickingPainter {
    fn paint(&self, _ctx: &mut flui_rendering::delegates::CustomPaintContext<'_>) {
        panic!("the opened window's paint panics");
    }

    fn should_repaint(&self, _old: &dyn flui_rendering::delegates::CustomPainter) -> bool {
        false
    }
}

/// The content of a window `on_ready` opens: acquires its window's close
/// guard, holds the close when `hold` is set, and fails as `fault` says.
#[derive(Clone)]
struct Content {
    shared: Shared,
    hold: bool,
    fault: Fault,
}

struct ContentState;

impl StatefulView for Content {
    type State = ContentState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        assert!(
            self.fault != Fault::Mount,
            "the opened window's root panics"
        );
        let guard = ctx.close_guard().expect("a hosted window has a guard");
        if self.hold {
            self.shared.holds.borrow_mut().push(guard.hold());
        }
        self.shared.guard.replace(Some(guard));
        ContentState
    }
}

impl View for Content {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl ViewState<Content> for ContentState {
    fn build(&self, view: &Content, _ctx: &dyn BuildContext) -> impl IntoView {
        let content =
            flui_widgets::CustomPaint::new().size(flui_foundation::geometry::Size::new(10.0, 10.0));
        if view.fault == Fault::Paint {
            content.painter(PanickingPainter)
        } else {
            content
        }
    }
}

/// A run whose `on_ready` opens a window showing `content`, kept in the
/// returned cell.
fn opening(content: Content) -> (HeadlessRunHandle, Kept) {
    let kept = Kept::default();
    let ready = Rc::clone(&kept);
    let application = Application::new().on_ready(move |_, windows| {
        let windows = windows.expect("the desktop runner hands on_ready the capability");
        let window = windows
            .open(NewWindow::new().title("Content"), content)
            .expect("the runner admits the open");
        ready.replace(Some(window));
    });
    (
        HeadlessRun::start(application, SizedBox::new(10.0, 10.0)),
        kept,
    )
}

/// A window whose root panics while it mounts, in its first frame, fails as
/// `Panicked` with the panic's text, and the runner closes it, as the
/// headless host does.
pub(crate) fn a_root_that_panics_while_mounting_fails_as_panicked() {
    let (run, kept) = opening(Content {
        shared: Shared::default(),
        hold: false,
        fault: Fault::Mount,
    });
    match settle(&run, &kept) {
        OpenState::Failed(OpenError::Panicked(text)) => {
            assert!(text.contains("the opened window's root panics"), "{text}");
        }
        other => panic!("the window fails as panicked, got {other:?}"),
    }
    for _ in 0..4 {
        run.run_owner_turn();
    }
    assert_eq!(run.open_windows().len(), 1, "the failed window closes");
    drop(run);
}

/// A window whose root mounts and whose first frame's paint panics fails its open as `Panicked`
/// with the panic's text, and the runner closes it, as it does a root that panics while mounting:
/// the frame is presented with the painter's box filled (ADR-0478), and the opener asked for
/// content that did not paint whole.
///
/// Fails against a runner whose first-mount witness matches only a recovered view panic: the
/// window reaches `Open`.
pub(crate) fn a_window_whose_first_frame_paint_panics_fails_its_open() {
    let (run, kept) = opening(Content {
        shared: Shared::default(),
        hold: false,
        fault: Fault::Paint,
    });
    match settle(&run, &kept) {
        OpenState::Failed(OpenError::Panicked(text)) => {
            assert!(text.contains("the opened window's paint panics"), "{text}");
        }
        other => panic!("the window fails as panicked, got {other:?}"),
    }
    for _ in 0..4 {
        run.run_owner_turn();
    }
    assert_eq!(run.open_windows().len(), 1, "the failed window closes");
    drop(run);
}

/// Dropping the `OpenWindow` before the owner turn that opens it cancels the
/// open: no window appears and its root is never built.
pub(crate) fn dropping_an_opening_window_leaves_no_window() {
    let shared = Shared::default();
    let content = Content {
        shared: shared.clone(),
        hold: false,
        fault: Fault::None,
    };
    let application = Application::new().on_ready(move |_, windows| {
        let windows = windows.expect("the desktop runner hands on_ready the capability");
        let window = windows
            .open(NewWindow::new().title("Dropped"), content)
            .expect("the runner admits the open");
        assert!(matches!(window.state(), OpenState::Opening));
        drop(window);
    });
    let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
    for _ in 0..4 {
        run.run_owner_turn();
    }
    assert_eq!(run.open_windows().len(), 1, "only the main window is open");
    assert!(shared.guard.borrow().is_none(), "the root was never built");
    drop(run);
}

/// Dropping the `OpenWindow` asks its window to close for its owner: a hold
/// of the content's guard refuses, records the refusal as
/// `CloseReason::Owner` and keeps the window with the loop; `close_now`
/// closes a window past the hold.
pub(crate) fn a_held_window_refuses_its_owner_and_close_now_passes_the_hold() {
    for drop_first in [true, false] {
        let shared = Shared::default();
        let (run, kept) = opening(Content {
            shared: shared.clone(),
            hold: true,
            fault: Fault::None,
        });
        assert!(settle(&run, &kept).is_open(), "the window opens");
        let window = kept.borrow_mut().take().expect("on_ready opened a window");
        if drop_first {
            drop(window);
            for _ in 0..4 {
                run.run_owner_turn();
            }
            assert_eq!(run.open_windows().len(), 2, "the hold keeps the window");
            let guard = shared.guard.borrow().clone().expect("guard acquired");
            assert_eq!(
                guard.pending().map(|pending| pending.reason()),
                Some(CloseReason::Owner),
                "the refusal is recorded as the owner's close"
            );
        } else {
            window.close_now();
            for _ in 0..4 {
                run.run_owner_turn();
            }
            assert_eq!(run.open_windows().len(), 1, "close_now passes the hold");
        }
        drop(run);
    }
}

/// Opens one window from `dispose` through the capability its state was
/// born with.
#[derive(Clone)]
struct DisposeOpener {
    kept: Kept,
}

struct DisposeOpenerState {
    windows: Option<Windows>,
    kept: Kept,
}

impl StatefulView for DisposeOpener {
    type State = DisposeOpenerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        DisposeOpenerState {
            windows: ctx.windows(),
            kept: Rc::clone(&self.kept),
        }
    }
}

impl View for DisposeOpener {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl ViewState<DisposeOpener> for DisposeOpenerState {
    fn build(&self, _view: &DisposeOpener, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }

    fn dispose(&mut self) {
        let windows = self
            .windows
            .as_ref()
            .expect("the runner gives the capability");
        let window = windows
            .open(NewWindow::new().title("After"), SizedBox::new(10.0, 10.0))
            .expect("the runner admits the open");
        self.kept.replace(Some(window));
    }
}

/// Where the last window's code opens a window as that window closes.
#[derive(Clone, Copy, Debug)]
enum LastClose {
    /// The application's close-request handler, which lets the close through.
    Handler,
    /// The `dispose` of a state of the closing window.
    Dispose,
}

/// A window the last window's code opens as it closes, from the close
/// handler or from a `dispose`, opens, and the loop goes on under
/// `ExitPolicy::OnLastWindowClosed` with it as its one window.
pub(crate) fn an_open_from_the_last_window_keeps_the_loop() {
    for case in [LastClose::Handler, LastClose::Dispose] {
        let kept = Kept::default();
        let capability: Rc<RefCell<Option<Windows>>> = Rc::default();
        let (opened, windows) = (Rc::clone(&kept), Rc::clone(&capability));
        let mut config = AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed);
        if matches!(case, LastClose::Handler) {
            config = config.close_request_handler(CloseRequestHandler::new(move |_| {
                if opened.borrow().is_none() {
                    let windows = windows.borrow().clone().expect("on_ready kept it");
                    let window = windows
                        .open(NewWindow::new().title("After"), SizedBox::new(10.0, 10.0))
                        .expect("the runner admits the open");
                    opened.replace(Some(window));
                }
                CloseResponse::Close
            }));
        }
        let ready = Rc::clone(&capability);
        let application = Application::new()
            .config(config)
            .on_ready(move |_, windows| {
                ready.replace(windows);
            });
        let platform = HeadlessPlatform::new();
        let exit = platform.exit_reevaluation();
        let root = DisposeOpener {
            kept: Rc::clone(&kept),
        };
        let run = match case {
            LastClose::Handler => {
                HeadlessRun::start_on(application, SizedBox::new(10.0, 10.0), platform)
            }
            LastClose::Dispose => HeadlessRun::start_on(application, root, platform),
        };
        run.run_owner_turn();
        let main = run.open_windows().pop().expect("the main window is open");
        assert!(main.simulate_close(), "{case:?}: the main window closes");
        // The loop asks whether to exit once the close is through.
        exit.drive();
        assert!(
            kept.borrow().is_some(),
            "{case:?}: the closing window opened one"
        );
        assert!(
            run.is_running(),
            "{case:?}: the opened window keeps the loop"
        );
        let state = settle(&run, &kept);
        assert!(state.is_open(), "{case:?}: the window opens: {state:?}");
        assert_eq!(run.open_windows().len(), 1, "{case:?}: the opened window");
        drop(run);
    }
}

/// The application's own frame-failure handler hears a root panic of a window
/// opened through `Windows`, beside the runner's watch that fails the open:
/// the open reads `Failed(Panicked)` and the handler heard the panic once.
pub(crate) fn the_application_handler_hears_a_root_panic_of_an_opened_window() {
    let heard = Arc::new(AtomicUsize::new(0));
    let reports = Arc::clone(&heard);
    let config =
        AppConfig::new().frame_failure_handler(FrameFailureHandlerFactory::new(move || {
            let reports = Arc::clone(&reports);
            FrameFailureHandler::new(move |report| {
                if matches!(report.kind, FrameFailureKind::RecoveredPanic { .. }) {
                    reports.fetch_add(1, Ordering::SeqCst);
                }
            })
        }));
    let kept = Kept::default();
    let ready = Rc::clone(&kept);
    let application = Application::new()
        .config(config)
        .on_ready(move |_, windows| {
            let windows = windows.expect("the desktop runner hands on_ready the capability");
            let window = windows
                .open(
                    NewWindow::new().title("Content"),
                    Content {
                        shared: Shared::default(),
                        hold: false,
                        fault: Fault::Mount,
                    },
                )
                .expect("the runner admits the open");
            ready.replace(Some(window));
        });
    let run = HeadlessRun::start(application, SizedBox::new(10.0, 10.0));
    let state = settle(&run, &kept);
    assert!(
        matches!(state, OpenState::Failed(OpenError::Panicked(_))),
        "the runner's watch fails the open: {state:?}"
    );
    assert_eq!(
        heard.load(Ordering::SeqCst),
        1,
        "the application's handler hears the root's panic once"
    );
    drop(run);
}

/// A host that defers the creation of a window cannot open one for
/// `Windows`: the open fails and names the deferral, and the loop waits for
/// it no longer.
pub(crate) fn an_open_the_host_defers_fails() {
    let kept = Kept::default();
    let ready = Rc::clone(&kept);
    let platform = flui_native::testing::HeadlessPlatform::new();
    let deferred = platform.enable_deferred_window_open();
    // A resident run opens no main window, which the host would defer too.
    let run = HeadlessRun::start_resident_on(
        Application::new().on_ready(move |_, windows| {
            let window = windows
                .expect("the desktop runner hands on_ready the capability")
                .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
                .expect("the runner admits the open");
            ready.replace(Some(window));
        }),
        |_| SizedBox::new(10.0, 10.0),
        platform,
    );
    let state = settle(&run, &kept);
    assert!(
        matches!(
            &state,
            OpenState::Failed(OpenError::Native(cause))
                if cause.to_string().contains("defer")
        ),
        "the open names the deferral: {state:?}"
    );
    // The window the host makes after all belongs to no open.
    drop(deferred.resolve_next());
    run.run_owner_turn();
    assert!(matches!(
        settle(&run, &kept),
        OpenState::Failed(OpenError::Native(_))
    ));
    run.join().expect("the run ends");
}
