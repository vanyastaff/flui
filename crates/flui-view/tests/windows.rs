//! A window opened through `Windows` is owned by the `OpenWindow` its open
//! returns (ADR-0446): the window table admits the open, follows the host's
//! answers to `Open`, `Failed` or `Closed`, and a drop of the owner cancels an
//! open, or asks the window to close at once or once it is open.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::{Pin, pin};
use std::rc::{Rc, Weak};
use std::task::{Context, Poll};

use flui_foundation::panic::catch;
use flui_foundation::testing::CountingWaker;
use flui_foundation::{PresentationAddress, PresentationId, UiRuntimeId};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{
    BuildOwner, ElementTree, OpenTicket, WindowHost, WindowSource, WindowTable,
};
use flui_view::RebuildReason;
use flui_view::prelude::*;
use flui_view::testing::windows::{HostCall, SCRIPTED_PANIC, ScriptedWindowHost, window_source};
use flui_view::{NewWindow, OpenChanged, OpenError, OpenState, OpenWindow, Windows};

/// The content every opened window gets; the scripted host never mounts it.
#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }
    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

struct Loop {
    host: Rc<ScriptedWindowHost>,
    table: Rc<WindowTable>,
    windows: Windows,
}

fn start() -> Loop {
    let host = Rc::new(ScriptedWindowHost::new());
    let table = Rc::new(WindowTable::new(Rc::clone(&host) as Rc<dyn WindowHost>));
    let windows = table.windows();
    Loop {
        host,
        table,
        windows,
    }
}

fn address(presentation: usize) -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(presentation),
    }
}

impl Loop {
    fn open(&self, title: &str) -> OpenWindow {
        self.windows
            .open(NewWindow::new().title(title), Leaf)
            .expect("the open is admitted")
    }

    /// Install the last admitted open at `address`; the returned source keeps
    /// its handle open.
    fn install_last(&self, at: PresentationAddress) -> WindowSource {
        install(&self.table, self.host.last_ticket(), at)
    }

    /// The calls the table made of the host after its opens.
    fn closes(&self) -> Vec<HostCall> {
        self.host
            .calls()
            .into_iter()
            .filter(|call| !matches!(call, HostCall::Open { .. } | HostCall::Cancel(_)))
            .collect()
    }
}

/// Install the open of `ticket` at `at`; the returned source keeps its
/// handle open.
fn install(table: &WindowTable, ticket: OpenTicket, at: PresentationAddress) -> WindowSource {
    let source = window_source();
    table.installed(ticket, at, source.handle());
    source
}

/// A root whose last copy, when it drops, sets its flag, stops waiting on the
/// window it was opened in and opens a window, as user code in a destructor
/// may.
#[derive(Clone)]
struct Reopening {
    _reopens: Rc<ReopenOnDrop>,
}

struct ReopenOnDrop {
    dropped: Rc<Cell<bool>>,
    waiting: Rc<RefCell<Option<Pin<Box<OpenChanged>>>>>,
    windows: Windows,
    opened: Rc<RefCell<Vec<OpenWindow>>>,
}

impl Drop for ReopenOnDrop {
    fn drop(&mut self) {
        self.dropped.set(true);
        // A registered wait leaves its window's record when it drops, so
        // this destructor reaches the record of the open being cancelled.
        let waiting = self.waiting.borrow_mut().take();
        drop(waiting);
        let reopened = self
            .windows
            .open(NewWindow::new().title("Reopened"), Leaf)
            .expect("a root's destructor finds the table unborrowed");
        self.opened.borrow_mut().push(reopened);
    }
}

impl RenderView for Reopening {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }
    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Reopening {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

#[test]
fn an_installed_open_is_open_with_its_handle_and_address() {
    let app = start();
    let window = app.open("Inspector");
    assert!(matches!(window.state(), OpenState::Opening));
    assert!(window.handle().is_none() && window.address().is_none());
    assert!(matches!(
        app.host.calls().as_slice(),
        [HostCall::Open { title, .. }] if title == "Inspector"
    ));

    let _source = app.install_last(address(2));

    assert!(matches!(window.state(), OpenState::Open));
    assert_eq!(window.address(), Some(address(2)));
    assert!(
        window
            .handle()
            .expect("an open window has a handle")
            .is_open()
    );
    assert_eq!(app.table.len(), 1);
}

#[test]
fn a_failed_open_carries_its_cause_and_leaves_the_table() {
    let app = start();
    let window = app.open("Inspector");
    app.table.failed(
        app.host.last_ticket(),
        OpenError::Panicked("root panicked".to_owned()),
    );
    assert!(matches!(
        window.state(),
        OpenState::Failed(OpenError::Panicked(text)) if text == "root panicked"
    ));
    assert!(window.handle().is_none());
    assert!(app.table.is_empty());
}

#[test]
fn a_refusal_at_admission_is_returned_and_leaves_no_record() {
    let app = start();
    app.host.refuse_next(OpenError::Quitting);
    let refused = app.windows.open(NewWindow::new(), Leaf);
    assert!(matches!(refused, Err(OpenError::Quitting)));
    assert!(app.table.is_empty());
}

#[test]
fn an_open_after_the_loop_is_gone_is_loop_gone_and_a_pending_open_fails() {
    let app = start();
    let window = app.open("Inspector");
    let Loop { table, windows, .. } = app;
    drop(table);
    assert!(matches!(
        window.state(),
        OpenState::Failed(OpenError::LoopGone)
    ));
    assert!(matches!(
        windows.open(NewWindow::new(), Leaf),
        Err(OpenError::LoopGone)
    ));
}

#[test]
fn dropping_the_table_reads_an_open_window_as_closed_and_wakes_its_waiter() {
    let app = start();
    let window = app.open("Inspector");
    let _source = app.install_last(address(2));
    let counter = CountingWaker::new().shared();
    let waker = counter.waker();
    let mut ctx = Context::from_waker(&waker);
    let mut changed = pin!(window.changed());
    assert_eq!(changed.as_mut().poll(&mut ctx), Poll::Pending);

    let Loop { table, .. } = app;
    drop(table);

    assert!(matches!(window.state(), OpenState::Closed));
    assert!(window.handle().is_none() && window.address().is_none());
    assert_eq!(counter.count(), 1, "the loop's end wakes the waiting task");
    assert_eq!(changed.as_mut().poll(&mut ctx), Poll::Ready(()));
}

#[test]
fn dropping_an_opening_window_the_host_cancels_leaves_nothing() {
    let app = start();
    app.host.answer_cancel(true);
    let window = app.open("Inspector");
    let ticket = app.host.last_ticket();
    drop(window);
    assert_eq!(
        app.host.calls().last(),
        Some(&HostCall::Cancel(ticket)),
        "the drop cancels the open"
    );
    assert!(app.table.is_empty(), "a cancelled open releases its place");
}

#[test]
fn a_root_the_host_hands_back_on_cancel_drops_with_the_table_unborrowed() {
    let app = start();
    app.host.answer_cancel(true);
    let dropped = Rc::new(Cell::new(false));
    let waiting: Rc<RefCell<Option<Pin<Box<OpenChanged>>>>> = Rc::default();
    let opened: Rc<RefCell<Vec<OpenWindow>>> = Rc::default();
    let window = app
        .windows
        .open(
            NewWindow::new(),
            Reopening {
                _reopens: Rc::new(ReopenOnDrop {
                    dropped: Rc::clone(&dropped),
                    waiting: Rc::clone(&waiting),
                    windows: app.windows.clone(),
                    opened: Rc::clone(&opened),
                }),
            },
        )
        .expect("the open is admitted");
    let counter = CountingWaker::new().shared();
    let waker = counter.waker();
    let mut changed = Box::pin(window.changed());
    assert_eq!(
        changed.as_mut().poll(&mut Context::from_waker(&waker)),
        Poll::Pending
    );
    *waiting.borrow_mut() = Some(changed);
    drop(window);
    assert!(
        dropped.get(),
        "the table drops the root the host handed back"
    );
    assert_eq!(opened.borrow().len(), 1);
    assert_eq!(
        app.table.len(),
        1,
        "the cancelled open left; the one its root's destructor opened stays"
    );
    opened.borrow_mut().drain(..).for_each(OpenWindow::detach);
}

#[test]
fn installed_for_a_cancelled_open_closes_the_window_without_asking() {
    let app = start();
    app.host.answer_cancel(true);
    let window = app.open("Inspector");
    let ticket = app.host.last_ticket();
    drop(window);
    assert!(app.table.is_empty());

    let _source = install(&app.table, ticket, address(2));
    assert_eq!(app.closes(), [HostCall::CloseNow(address(2))]);
    assert!(app.table.is_empty());
}

#[test]
fn a_host_that_installs_and_then_refuses_in_open_has_the_window_closed() {
    let app = start();
    let table = Rc::downgrade(&app.table);
    let sources: Rc<RefCell<Vec<WindowSource>>> = Rc::default();
    {
        let sources = Rc::clone(&sources);
        app.host.on_open(move |ticket| {
            let table = table.upgrade().expect("the loop is up");
            sources
                .borrow_mut()
                .push(install(&table, ticket, address(2)));
        });
    }
    app.host.refuse_next(OpenError::Quitting);
    let refused = app.windows.open(NewWindow::new(), Leaf);
    assert!(matches!(refused, Err(OpenError::Quitting)));
    assert_eq!(app.closes(), [HostCall::CloseNow(address(2))]);
    assert!(app.table.is_empty());
}

#[test]
fn a_host_that_panics_in_open_resumes_the_panic_and_frees_its_place() {
    let app = start();
    app.host.panic_in_next_open();
    let caught = catch(|| app.windows.open(NewWindow::new(), Leaf))
        .expect_err("the host's panic is resumed from the open");
    assert_eq!(caught.text(), Some(SCRIPTED_PANIC));
    assert!(app.table.is_empty(), "the open's record is gone");

    let open: Vec<OpenWindow> = (0..WindowTable::MAX_OPEN)
        .map(|_| app.open("Window"))
        .collect();
    assert_eq!(
        open.len(),
        WindowTable::MAX_OPEN,
        "the panicked open holds no place"
    );
    open.into_iter().for_each(OpenWindow::detach);
}

#[test]
fn a_host_that_panics_in_cancel_keeps_the_open_owed_and_asks_once_installed() {
    let app = start();
    app.host.answer_cancel(true);
    app.host.panic_in_next_cancel();
    let window = app.open("Inspector");
    let caught = catch(|| drop(window)).expect_err("the host's panic is resumed from the drop");
    assert_eq!(caught.text(), Some(SCRIPTED_PANIC));
    assert_eq!(
        app.table.len(),
        1,
        "a cancel that panicked cancelled nothing"
    );

    let _source = app.install_last(address(2));
    assert_eq!(app.closes(), [HostCall::AskClose(address(2))]);
}

#[test]
fn dropping_an_opening_window_the_host_keeps_asks_it_to_close_once_installed() {
    let app = start();
    app.host.answer_cancel(false);
    let window = app.open("Inspector");
    let ticket = app.host.last_ticket();
    drop(window);
    assert_eq!(app.host.calls().last(), Some(&HostCall::Cancel(ticket)));
    assert_eq!(
        app.table.len(),
        1,
        "the loop keeps the open it could not cancel"
    );

    let _source = app.install_last(address(2));
    assert_eq!(
        app.host.calls().last(),
        Some(&HostCall::AskClose(address(2))),
        "the window is asked to close as soon as it is open"
    );
    app.table.closed(address(2));
    assert!(app.table.is_empty());
}

#[test]
fn dropping_an_open_window_asks_it_to_close_and_hands_it_to_the_loop() {
    let app = start();
    let window = app.open("Inspector");
    let _source = app.install_last(address(2));
    drop(window);
    let asks = app
        .host
        .calls()
        .iter()
        .filter(|call| **call == HostCall::AskClose(address(2)))
        .count();
    assert_eq!(asks, 1, "the drop asks once");
    assert_eq!(
        app.table.len(),
        1,
        "a window that may refuse stays the loop's until it closes"
    );

    // Another opener's window is untouched by the first one's close.
    let other = app.open("Other");
    let _other_source = app.install_last(address(3));
    app.table.closed(address(2));
    assert_eq!(app.table.len(), 1);
    assert!(matches!(other.state(), OpenState::Open));
    other.detach();
}

#[test]
fn close_now_closes_without_asking() {
    let app = start();
    let window = app.open("Inspector");
    let _source = app.install_last(address(2));
    window.close_now();
    let closes: Vec<HostCall> = app
        .host
        .calls()
        .into_iter()
        .filter(|call| !matches!(call, HostCall::Open { .. }))
        .collect();
    assert_eq!(closes, [HostCall::CloseNow(address(2))]);
}

#[test]
fn close_now_while_opening_closes_without_asking_once_installed() {
    let app = start();
    app.host.answer_cancel(false);
    let window = app.open("Inspector");
    window.close_now();
    assert_eq!(app.closes(), Vec::<HostCall>::new());

    let _source = app.install_last(address(2));
    assert_eq!(app.closes(), [HostCall::CloseNow(address(2))]);
}

#[test]
fn a_second_installed_at_another_address_closes_the_new_window() {
    let app = start();
    let window = app.open("Inspector");
    let _first = app.install_last(address(2));
    let _second = app.install_last(address(3));
    assert_eq!(app.closes(), [HostCall::CloseNow(address(3))]);
    assert_eq!(
        window.address(),
        Some(address(2)),
        "the record keeps its window"
    );

    let _again = app.install_last(address(2));
    assert_eq!(
        app.closes(),
        [HostCall::CloseNow(address(3))],
        "the window the record keeps reported again is not closed"
    );
    window.detach();
}

#[test]
fn failed_after_open_ends_as_failed_and_closes_the_window() {
    let app = start();
    let window = app.open("Inspector");
    let _source = app.install_last(address(2));
    app.table.failed(
        app.host.last_ticket(),
        OpenError::Panicked("the root panicked after mounting".to_owned()),
    );
    assert!(matches!(
        window.state(),
        OpenState::Failed(OpenError::Panicked(_))
    ));
    assert!(window.handle().is_none() && window.address().is_none());
    assert!(app.table.is_empty());
    assert_eq!(app.closes(), [HostCall::CloseNow(address(2))]);

    drop(window);
    assert_eq!(
        app.closes(),
        [HostCall::CloseNow(address(2))],
        "nothing is left to ask"
    );
}

#[test]
fn detach_neither_asks_nor_closes() {
    let app = start();
    let window = app.open("Inspector");
    let _source = app.install_last(address(2));
    window.detach();
    assert!(matches!(
        app.host.calls().as_slice(),
        [HostCall::Open { .. }]
    ));
    assert_eq!(
        app.table.len(),
        1,
        "a detached window stays until it closes"
    );
    app.table.closed(address(2));
    assert!(app.table.is_empty());
}

#[test]
fn the_sixty_fifth_open_is_too_many_until_one_closes() {
    let app = start();
    let open: Vec<(OpenWindow, WindowSource)> = (0..WindowTable::MAX_OPEN)
        .map(|presentation| {
            let window = app.open("Window");
            let source = app.install_last(address(presentation + 2));
            (window, source)
        })
        .collect();
    assert!(open.iter().all(|(window, _)| window.state().is_open()));
    assert!(matches!(
        app.windows.open(NewWindow::new(), Leaf),
        Err(OpenError::TooMany)
    ));
    app.table.closed(address(2));
    let admitted = app.windows.open(NewWindow::new(), Leaf);
    assert!(admitted.is_ok(), "a closed window releases its place");
}

#[test]
fn changed_resolves_at_the_next_state_change() {
    let app = start();
    let window = app.open("Inspector");
    let counter = CountingWaker::new().shared();
    let waker = counter.waker();
    let mut ctx = Context::from_waker(&waker);
    let mut changed = pin!(window.changed());
    assert_eq!(changed.as_mut().poll(&mut ctx), Poll::Pending);
    assert_eq!(counter.count(), 0);

    let _source = app.install_last(address(2));
    assert_eq!(counter.count(), 1, "the change wakes the waiting task");
    assert_eq!(changed.as_mut().poll(&mut ctx), Poll::Ready(()));

    let mut next = pin!(window.changed());
    assert_eq!(next.as_mut().poll(&mut ctx), Poll::Pending);
    app.table.closed(address(2));
    assert_eq!(next.as_mut().poll(&mut ctx), Poll::Ready(()));
    assert!(matches!(window.state(), OpenState::Closed));
}

#[test]
fn changed_taken_once_the_state_has_ended_is_ready_at_once() {
    let app = start();
    let failed = app.open("Failed");
    app.table
        .failed(app.host.last_ticket(), OpenError::LoopGone);
    let closed = app.open("Closed");
    let _source = app.install_last(address(2));
    app.table.closed(address(2));

    let counter = CountingWaker::new().shared();
    let waker = counter.waker();
    let mut ctx = Context::from_waker(&waker);
    for window in [&failed, &closed] {
        let mut changed = pin!(window.changed());
        assert_eq!(
            changed.as_mut().poll(&mut ctx),
            Poll::Ready(()),
            "no change follows {:?}",
            window.state()
        );
    }
}

#[test]
fn dropping_an_open_changed_removes_its_waker() {
    let app = start();
    let window = app.open("Inspector");
    let counter = CountingWaker::new().shared();
    let waker = counter.waker();
    let mut ctx = Context::from_waker(&waker);
    {
        let mut changed = pin!(window.changed());
        assert_eq!(changed.as_mut().poll(&mut ctx), Poll::Pending);
    }
    let _source = app.install_last(address(2));
    assert_eq!(counter.count(), 0, "a dropped future's task is not woken");
    window.detach();
}

#[test]
fn a_host_that_reenters_from_ask_close_finds_the_table_unborrowed() {
    let app = start();
    let first = app.open("First");
    let _first_source = app.install_last(address(2));
    let second = app.open("Second");
    let _second_source = app.install_last(address(3));

    let held: Rc<RefCell<Option<OpenWindow>>> = Rc::new(RefCell::new(Some(second)));
    let opened: Rc<RefCell<Vec<OpenWindow>>> = Rc::default();
    let table: Weak<WindowTable> = Rc::downgrade(&app.table);
    let windows = app.windows.clone();
    {
        let held = Rc::clone(&held);
        let opened = Rc::clone(&opened);
        app.host.on_ask_close(move |asked| {
            let table = table.upgrade().expect("the loop is up");
            // A host that closes at once reports the close from inside the ask.
            table.closed(asked);
            // User code the close runs opens a window and drops another.
            opened.borrow_mut().push(
                windows
                    .open(NewWindow::new().title("Reopened"), Leaf)
                    .expect("the open is admitted"),
            );
            drop(held.borrow_mut().take());
        });
    }

    drop(first);

    let asked: Vec<HostCall> = app
        .host
        .calls()
        .into_iter()
        .filter(|call| matches!(call, HostCall::AskClose(_)))
        .collect();
    assert_eq!(
        asked,
        [
            HostCall::AskClose(address(2)),
            HostCall::AskClose(address(3))
        ]
    );
    // The hook ran for the first ask only: the second ask came from inside it.
    assert_eq!(opened.borrow().len(), 1);
    assert!(held.borrow().is_none());
    assert_eq!(
        app.table.len(),
        2,
        "the second window stays the loop's until it closes, and the reopened one is opening"
    );
}

/// A view whose `init_state` records what `LifecycleContext::windows`
/// answered.
#[derive(Clone, StatefulView)]
struct Asker {
    taken: Rc<RefCell<Vec<Option<Windows>>>>,
}

struct AskerState;

impl StatefulView for Asker {
    type State = AskerState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.taken.borrow_mut().push(ctx.windows());
        AskerState
    }
}

impl ViewState<Asker> for AskerState {
    fn build(&self, _view: &Asker, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

fn windows_seen_by_a_widget(installed: Option<Windows>) -> Option<Windows> {
    let taken = Rc::new(RefCell::new(Vec::new()));
    let mut owner = BuildOwner::new();
    if let Some(windows) = installed {
        owner.set_windows(windows);
    }
    let mut tree = ElementTree::new();
    let root = tree.mount_root(
        &Asker {
            taken: Rc::clone(&taken),
        }
        .boxed(),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    taken.borrow().first().cloned().expect("create_state ran")
}

#[test]
fn lifecycle_context_windows_is_none_without_a_table() {
    assert!(windows_seen_by_a_widget(None).is_none());

    let app = start();
    let seen = windows_seen_by_a_widget(Some(app.windows.clone()))
        .expect("an installed capability reaches the widget");
    let window = seen
        .open(NewWindow::new().title("From a widget"), Leaf)
        .expect("the widget's capability opens through the table");
    assert_eq!(app.table.len(), 1);
    window.detach();
}
