//! A window opened through `Windows` on the desktop runner (ADR-0446): one a
//! widget opens from `init_state` and one `on_ready` opens each reach `Open`
//! with a handle and a platform window of the loop, and dropping the
//! `OpenWindow` asks that window to close for its owner; a user close reads
//! `Closed`, and a quit ends an open the application just asked for.

use std::cell::RefCell;
use std::rc::Rc;

use flui_app::Application;
use flui_app::testing::{HeadlessRun, HeadlessRunHandle};
use flui_view::{
    BuildContext, IntoView, LifecycleContext, NewWindow, OpenError, OpenState, OpenWindow,
    StatefulView, View, ViewState, Windows,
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

/// An application that asks to quit as it opens a window ends the open: the
/// quit asks every window first, so the window opens and the quit closes it,
/// or the quit is noted first and fails the open as `Quitting`; the record
/// never stays `Opening` or `Open`.
pub(crate) fn a_quit_ends_an_open_on_ready_asked_for() {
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
        matches!(
            state,
            OpenState::Closed | OpenState::Failed(OpenError::Quitting)
        ),
        "the quit ends the open: {state:?}"
    );
    drop(run);
}
