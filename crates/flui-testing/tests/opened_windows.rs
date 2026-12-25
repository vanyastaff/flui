//! A window a widget opens through `LifecycleContext::windows` on a headless
//! host (ADR-0446): the host installs it at its next turn, its `OpenWindow`
//! owns it, a drop asks it to close through its guard, whose hold refuses
//! until it is released or its record discarded, `close_now` closes it past
//! the guard, a drop's record and a quit's stay apart, a quit fails an open
//! still pending and closes an open window, and a host whose last window
//! closed fails an open still pending as `LoopGone`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_view::{
    BuildContext, CloseGuard, CloseHold, CloseReason, IntoView, LifecycleContext, NewWindow,
    OpenError, OpenState, OpenWindow, StatefulView, View, ViewState, Windows,
};

/// What an [`Opener`] and the window it opened share with the test.
#[derive(Clone, Default)]
struct Opened {
    /// The capability the opener's state was born with.
    windows: Rc<RefCell<Option<Windows>>>,
    /// The guard of the window the opener opened, kept beyond the opener.
    window: Rc<RefCell<Option<OpenWindow>>>,
    /// The close guard of the opened window's content, once it is built.
    guard: Rc<RefCell<Option<CloseGuard>>>,
    /// The holds the opened window's content took over its close.
    holds: Rc<RefCell<Vec<CloseHold>>>,
}

/// Opens one window from `init_state`, whose content is a [`Content`].
#[derive(Clone)]
struct Opener {
    opened: Opened,
    /// Whether the opened window's content holds its close.
    hold: bool,
    /// How the opened window's content fails, if it does.
    fault: Fault,
}

struct OpenerState {
    view: Opener,
}

impl StatefulView for Opener {
    type State = OpenerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.opened.windows.replace(ctx.windows());
        OpenerState { view: self.clone() }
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
            .view
            .opened
            .windows
            .borrow()
            .clone()
            .expect("a headless host gives every window the capability");
        let content = Content {
            opened: self.view.opened.clone(),
            hold: self.view.hold,
            fault: self.view.fault,
        };
        let window = windows
            .open(NewWindow::new().title("Second"), content)
            .expect("the host admits the open");
        self.view.opened.window.replace(Some(window));
    }

    fn build(&self, _view: &Opener, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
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

/// The opened window's content: acquires its window's close guard and holds
/// the close when `hold` is set, and fails as `fault` says.
#[derive(Clone)]
struct Content {
    opened: Opened,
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
            self.opened.holds.borrow_mut().push(guard.hold());
        }
        self.opened.guard.replace(Some(guard));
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

/// A host whose primary window's root opens a window, pumped until that
/// window is open.
fn opened_window(hold: bool) -> (HeadlessHost, Opened) {
    let opened = Opened::default();
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    host.attach(&Opener {
        opened: opened.clone(),
        hold,
        fault: Fault::None,
    })
    .expect("the primary root attaches");
    let _ = host.pump(Duration::ZERO);
    let _ = host.pump(Duration::ZERO);
    (host, opened)
}

fn state(opened: &Opened) -> OpenState {
    opened
        .window
        .borrow()
        .as_ref()
        .expect("the opener opened a window")
        .state()
}

/// A widget opens a window from `init_state`: it is `Opening` until the
/// host's next turn installs it, then `Open` with a handle and an address
/// the host knows; a close of the window reads `Closed`.
pub(crate) fn a_widget_opens_a_window_that_reaches_open_with_a_handle() {
    let opened = Opened::default();
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    host.attach(&Opener {
        opened: opened.clone(),
        hold: false,
        fault: Fault::None,
    })
    .expect("the primary root attaches");
    let _ = host.pump(Duration::ZERO);
    assert!(
        matches!(state(&opened), OpenState::Opening),
        "the open waits for the host's next turn"
    );

    let _ = host.pump(Duration::ZERO);
    assert!(
        state(&opened).is_open(),
        "the next turn installs the window"
    );
    let id = {
        let window = opened.window.borrow();
        let window = window.as_ref().expect("the opener opened a window");
        let handle = window.handle().expect("an open window has a handle");
        assert!(handle.is_open());
        let address = window.address().expect("an open window has an address");
        let id = host
            .window_at(address)
            .expect("the address names a window of the host");
        assert!(!host.is_closed(id));
        assert!(
            opened.guard.borrow().is_some(),
            "the opened window's root was built"
        );
        id
    };

    // The user closes it: the state follows.
    assert!(host.request_close(id, CloseReason::User));
    assert!(
        matches!(state(&opened), OpenState::Closed),
        "the table hears of the close"
    );
}

/// How the window a dropped `OpenWindow` asked to close is let go.
#[derive(Clone, Copy, Debug)]
enum LetGo {
    /// Nothing holds its close.
    Unheld,
    /// Its content holds the close, and releases the hold.
    Released,
    /// Its content holds the close, and discards the recorded close.
    Discarded,
}

/// Dropping the `OpenWindow` asks the window to close for its owner: a hold
/// of its guard refuses and records the close, the window stays with the
/// loop, and releasing the hold or discarding the recorded close with
/// `discard_and_close` closes it. Without a hold it closes at the next turn.
pub(crate) fn dropping_the_open_window_asks_it_through_its_guard() {
    for case in [LetGo::Unheld, LetGo::Released, LetGo::Discarded] {
        let (mut host, opened) = opened_window(!matches!(case, LetGo::Unheld));
        let address = opened
            .window
            .borrow()
            .as_ref()
            .and_then(OpenWindow::address)
            .expect("the window is open");
        let id = host.window_at(address).expect("the window is the host's");

        drop(opened.window.take());
        let _ = host.pump(Duration::ZERO);
        if matches!(case, LetGo::Unheld) {
            assert!(host.is_closed(id), "nothing holds the owner's close");
            continue;
        }
        assert!(
            !host.is_closed(id),
            "{case:?}: the hold keeps the window open"
        );
        let guard = opened.guard.borrow().clone().expect("guard acquired");
        let pending = guard.pending().expect("the refused close is recorded");
        assert_eq!(
            pending.reason(),
            CloseReason::Owner,
            "{case:?}: the refusal is recorded as the owner's close"
        );

        match case {
            LetGo::Released => opened.holds.borrow_mut().clear(),
            LetGo::Discarded => pending
                .discard_and_close()
                .expect("the recorded close is the current one"),
            LetGo::Unheld => unreachable!("handled above"),
        }
        let _ = host.pump(Duration::ZERO);
        assert!(
            host.is_closed(id),
            "{case:?}: the owner's close is carried out"
        );
    }
}

/// A drop's record and a quit's record stay apart: a held window keeps the
/// owner's close and the quit's close as two records, and keeping the
/// window after the drop (`stay_open` on the owner's record) does not cancel
/// the quit, which closes the window once the hold is released.
pub(crate) fn a_drop_and_a_quit_stay_apart() {
    let (mut host, opened) = opened_window(true);
    let address = opened
        .window
        .borrow()
        .as_ref()
        .and_then(OpenWindow::address)
        .expect("the window is open");
    let id = host.window_at(address).expect("the window is the host's");
    drop(opened.window.take());
    let _ = host.pump(Duration::ZERO);
    let guard = opened.guard.borrow().clone().expect("guard acquired");

    host.request_quit();
    let _ = host.pump(Duration::ZERO);
    assert!(!host.is_closed(id), "the hold refuses the quit too");
    let owner = guard.pending().expect("the owner's close is recorded");
    assert_eq!(owner.reason(), CloseReason::Owner, "the earliest record");
    owner
        .stay_open()
        .expect("the owner's record is the current one");
    assert_eq!(
        guard.pending().map(|pending| pending.reason()),
        Some(CloseReason::Program),
        "the quit's record stays when the owner's is withdrawn"
    );

    opened.holds.borrow_mut().clear();
    let _ = host.pump(Duration::ZERO);
    assert!(host.is_closed(id), "the quit closes the window");
}

/// `close_now` closes the window past its guard's hold.
pub(crate) fn close_now_closes_past_the_guard() {
    let (mut host, opened) = opened_window(true);
    let window = opened.window.take().expect("the opener opened a window");
    let address = window.address().expect("the window is open");
    let id = host.window_at(address).expect("the window is the host's");

    window.close_now();
    let _ = host.pump(Duration::ZERO);
    assert!(host.is_closed(id), "the hold does not keep it");
    assert!(
        host.window_at(address).is_none(),
        "the host forgot the window"
    );
}

/// A quit fails an open still pending as `Quitting` and refuses a later open
/// with it; a window already open closes with the quit and reads `Closed`.
pub(crate) fn a_quit_fails_a_pending_open_and_closes_an_open_one() {
    for installed in [false, true] {
        let opened = Opened::default();
        let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
        host.attach(&Opener {
            opened: opened.clone(),
            hold: false,
            fault: Fault::None,
        })
        .expect("the primary root attaches");
        let _ = host.pump(Duration::ZERO);
        if installed {
            let _ = host.pump(Duration::ZERO);
            assert!(state(&opened).is_open());
        } else {
            assert!(matches!(state(&opened), OpenState::Opening));
        }

        host.request_quit();
        let _ = host.pump(Duration::ZERO);
        let state = state(&opened);
        if installed {
            assert!(
                matches!(state, OpenState::Closed),
                "the quit closes the open window, got {state:?}"
            );
        } else {
            assert!(
                matches!(state, OpenState::Failed(OpenError::Quitting)),
                "the quit cancels the pending open, got {state:?}"
            );
        }
        let windows = opened.windows.borrow().clone().expect("capability taken");
        assert!(matches!(
            windows.open(NewWindow::new(), flui_widgets::SizedBox::new(1.0, 1.0)),
            Err(OpenError::Quitting)
        ));
    }
}

/// An open still pending when the host's last window closes fails as
/// `LoopGone` at the next turn, which refuses a later open with it.
pub(crate) fn an_open_pending_as_the_last_window_closes_fails_as_loop_gone() {
    let opened = Opened::default();
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    let primary = host.primary_window();
    host.attach(&Opener {
        opened: opened.clone(),
        hold: false,
        fault: Fault::None,
    })
    .expect("the primary root attaches");
    let _ = host.pump(Duration::ZERO);
    assert!(matches!(state(&opened), OpenState::Opening));

    assert!(host.request_close(primary, CloseReason::User));
    let _ = host.pump(Duration::ZERO);
    let state = state(&opened);
    assert!(
        matches!(state, OpenState::Failed(OpenError::LoopGone)),
        "the retired host fails the pending open, got {state:?}"
    );
    let windows = opened.windows.borrow().clone().expect("capability taken");
    assert!(matches!(
        windows.open(NewWindow::new(), flui_widgets::SizedBox::new(1.0, 1.0)),
        Err(OpenError::LoopGone)
    ));
}

/// A window whose root panics while it mounts, in its first frame, ends
/// `Failed(Panicked)` with the panic's text.
pub(crate) fn a_root_that_panics_while_mounting_fails_as_panicked() {
    let opened = Opened::default();
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    host.attach(&Opener {
        opened: opened.clone(),
        hold: false,
        fault: Fault::Mount,
    })
    .expect("the primary root attaches");
    let _ = host.pump(Duration::ZERO);
    // The tree recovers from the panic with its error view, as every tree
    // does; the host fails the open whose root it was.
    let _ = host.pump(Duration::ZERO);
    match state(&opened) {
        OpenState::Failed(OpenError::Panicked(text)) => {
            assert!(text.contains("the opened window's root panics"), "{text}");
        }
        other => panic!("the window fails as panicked, got {other:?}"),
    }
}

/// Dropping the `OpenWindow` before the host's turn installed the window
/// cancels the open: the turn installs nothing and its root is never built.
pub(crate) fn dropping_an_opening_window_cancels_it() {
    let opened = Opened::default();
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    host.attach(&Opener {
        opened: opened.clone(),
        hold: false,
        fault: Fault::None,
    })
    .expect("the primary root attaches");
    let _ = host.pump(Duration::ZERO);
    assert!(matches!(state(&opened), OpenState::Opening));

    drop(opened.window.take());
    let _ = host.pump(Duration::ZERO);
    let _ = host.pump(Duration::ZERO);
    assert!(
        opened.guard.borrow().is_none(),
        "no window was installed for the cancelled open"
    );
}

/// A window whose root mounts and whose first frame's paint panics fails its open as `Panicked`
/// with the panic's text, as a root that panics while mounting does: the frame is presented with
/// the painter's box filled (ADR-0478), and the opener asked for content that did not paint whole.
///
/// Fails against a host whose first-mount witness matches only a recovered view panic: the window
/// reaches `Open`.
pub(crate) fn a_window_whose_first_frame_paint_panics_fails_its_open() {
    let opened = Opened::default();
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    host.attach(&Opener {
        opened: opened.clone(),
        hold: false,
        fault: Fault::Paint,
    })
    .expect("the primary root attaches");
    let _ = host.pump(Duration::ZERO);
    let _ = host.pump(Duration::ZERO);
    let taken = host.take_paint_panics();
    assert_eq!(taken.len(), 1, "one paint panic, reported once: {taken:?}");
    match state(&opened) {
        OpenState::Failed(OpenError::Panicked(text)) => {
            assert!(text.contains("the opened window's paint panics"), "{text}");
        }
        other => panic!("the window fails as panicked, got {other:?}"),
    }
}
