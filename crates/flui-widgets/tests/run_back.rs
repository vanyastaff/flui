//! Going back from the pages of a run (ADR-0443 §2): what a page's back
//! button, its `pop` and a system Back take off the Router's one stack.
//!
//! # Scenarios
//!
//! Every page of a run, and its shell, says it can pop exactly when an entry
//! lies below it in the stack, the bottom page of the run included. A pop of
//! the shell page takes the run's top entry and keeps the shell until the
//! last one, which takes the shell; a pop of the run's bottom page takes the
//! shell too, and delivers its value. A run that is the whole stack keeps its
//! last page. A scope on the shell is asked only for the last entry. An entry
//! no `Outlet` placed goes alone.
//! A swipe takes one entry wherever it starts.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_protocol::geometry::LogicalPoint;
use flui_testing::host::{HeadlessHost, HeadlessWindow, HeadlessWindowId};
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_widgets::prelude::*;
use flui_widgets::{
    Nested, Outlet, PageHandle, PageTransitions, ParallaxPageTransition, PopScope, SizedBox,
};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/settings")]
    Settings(Nested<PaneRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PaneRoute {
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
}

fn index() -> AppRoute {
    AppRoute::Settings(Nested::new(PaneRoute::Index))
}

fn privacy() -> AppRoute {
    AppRoute::Settings(Nested::new(PaneRoute::Privacy))
}

/// What the pages saw when each last built.
#[derive(Default)]
struct Seen {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    /// The shell's page, with whether it could pop.
    shell: RefCell<Option<(PageHandle, bool)>>,
    index: RefCell<Option<(PageHandle, bool)>>,
    privacy: RefCell<Option<(PageHandle, bool)>>,
    /// Whether the shell's scope refuses, and how many pops it was asked.
    refuses: Cell<bool>,
    asked: Cell<u32>,
    /// Whether the shell mounts its `Outlet`.
    no_outlet: Cell<bool>,
    /// Whether the `Outlet` has transitions of its own.
    own_transitions: Cell<bool>,
}

impl Seen {
    fn router(&self) -> RouterHandle<AppRoute> {
        self.router.borrow().clone().expect("a page was built")
    }

    fn stack(&self) -> Vec<AppRoute> {
        self.router().stack()
    }
}

fn page(cell: &RefCell<Option<(PageHandle, bool)>>) -> PageHandle {
    cell.borrow()
        .as_ref()
        .expect("the page was built")
        .0
        .clone()
}

/// What a back button in the page showed when the page last built.
fn button(cell: &RefCell<Option<(PageHandle, bool)>>) -> bool {
    cell.borrow().as_ref().expect("the page was built").1
}

/// A page that reads its handle, as an app bar does.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct Bar {
    seen: Rc<Seen>,
    page: fn(&Seen) -> &RefCell<Option<(PageHandle, bool)>>,
}

impl StatelessView for Bar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let page = PageHandle::of(ctx).expect("a page of a Router");
        let can_pop = page.can_pop();
        *(self.page)(&self.seen).borrow_mut() = Some((page, can_pop));
        SizedBox::new(10.0, 10.0)
    }
}

/// The app under test in its one window.
struct App {
    host: HeadlessHost,
    window: HeadlessWindowId,
}

impl App {
    fn back(&mut self) -> bool {
        self.host.simulate_system_back(self.window)
    }
}

fn router(stack: Vec<AppRoute>, seen: &Rc<Seen>) -> Router<AppRoute> {
    let pages = Rc::clone(seen);
    Router::from_stack(stack, move |route: &AppRoute, ctx: &dyn BuildContext| {
        *pages.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        if *route == AppRoute::Home {
            return SizedBox::new(10.0, 10.0).boxed();
        }
        let bar = Bar {
            seen: Rc::clone(&pages),
            page: |seen| &seen.shell,
        };
        let mut children = vec![bar.boxed()];
        if !pages.no_outlet.get() {
            let seen = Rc::clone(&pages);
            let outlet = Outlet::new(move |pane: &PaneRoute, _ctx: &dyn BuildContext| {
                Bar {
                    seen: Rc::clone(&seen),
                    page: match pane {
                        PaneRoute::Index => |seen| &seen.index,
                        PaneRoute::Privacy => |seen| &seen.privacy,
                    },
                }
                .boxed()
            });
            let outlet = if pages.own_transitions.get() {
                outlet.transitions(|_ctx, _animation, _secondary, child| child)
            } else {
                outlet
            };
            children.push(Expanded::new(outlet).boxed());
        }
        let asked = Rc::clone(&pages);
        PopScope::new(Column::new(children))
            .can_pop(!pages.refuses.get())
            .on_pop_invoked(move |_ctx, _did_pop| asked.asked.set(asked.asked.get() + 1))
            .boxed()
    })
    .expect("a stack that is not empty")
}

fn open(stack: Vec<AppRoute>, seen: &Rc<Seen>) -> App {
    let router = router(stack, seen);
    let host = HeadlessHost::new(HeadlessWindow::new(200, 200));
    host.attach(&router).expect("a fresh window");
    let window = host.primary_window();
    let mut host = App { host, window };
    settle(&mut host);
    host
}

fn settle(app: &mut App) {
    for _ in 0..10 {
        let _ = app.host.pump(FRAME);
    }
}

#[test]
fn the_runs_bottom_page_can_pop_when_back_would_pop_the_shell() {
    let seen = Rc::new(Seen::default());
    let _app = open(vec![AppRoute::Home, index(), privacy()], &seen);
    assert!(button(&seen.shell) && button(&seen.index) && button(&seen.privacy));

    // The run alone: its bottom page and its shell have nothing below them,
    // until an entry joins the run.
    let seen = Rc::new(Seen::default());
    let mut host = open(vec![index()], &seen);
    assert!(!button(&seen.shell) && !button(&seen.index));
    assert_eq!(page(&seen.index).pop(), Ok(false), "the last page stays");
    assert!(!page(&seen.shell).maybe_pop());
    assert_eq!(seen.router().push(privacy()), Ok(()));
    settle(&mut host);
    assert!(button(&seen.shell), "the shell goes back to Index");
    assert!(button(&seen.privacy) && !page(&seen.index).can_pop());
    assert_eq!(page(&seen.shell).pop(), Ok(true));
    settle(&mut host);
    assert_eq!(seen.stack(), [index()]);
    assert!(!button(&seen.shell), "nothing is left to go back to");
}

/// A way to go back from the page `page` names, taking one entry.
type Back = fn(&Seen, &RefCell<Option<(PageHandle, bool)>>, &mut App) -> bool;

#[test]
fn each_way_back_takes_one_entry_and_the_shell_with_the_last() {
    let ways: [(&str, Back); 5] = [
        ("the page pops", |_, top, _| page(top).pop() == Ok(true)),
        ("its back button", |_, top, _| page(top).maybe_pop()),
        ("the shell pops", |seen, _, _| {
            page(&seen.shell).pop_with(7) == Ok(true)
        }),
        ("the shell's back button", |seen, _, _| {
            page(&seen.shell).maybe_pop()
        }),
        ("a system Back", |_, _, app| app.back()),
    ];
    for (name, back) in ways {
        let seen = Rc::new(Seen::default());
        let mut host = open(vec![AppRoute::Home, index(), privacy()], &seen);
        let shell = page(&seen.shell);
        assert!(back(&seen, &seen.privacy, &mut host), "{name}");
        settle(&mut host);
        assert_eq!(seen.stack(), [AppRoute::Home, index()], "{name}");
        assert_eq!(page(&seen.shell), shell, "{name}: the shell stays");
        assert!(shell.is_current(), "{name}");
        assert_eq!(seen.asked.get(), 0, "{name}: the shell's scope");
        assert!(back(&seen, &seen.index, &mut host), "{name}");
        settle(&mut host);
        assert_eq!(seen.stack(), [AppRoute::Home], "{name}");
        assert_eq!(seen.asked.get(), 1, "{name}: the shell's scope");
    }
}

#[test]
fn a_scope_of_the_shell_refuses_the_back_that_would_take_the_shell() {
    let seen = Rc::new(Seen::default());
    seen.refuses.set(true);
    let mut host = open(vec![AppRoute::Home, index(), privacy()], &seen);
    assert!(page(&seen.privacy).maybe_pop());
    settle(&mut host);
    assert_eq!(seen.stack(), [AppRoute::Home, index()]);
    assert!(page(&seen.index).maybe_pop(), "refused, so handled");
    settle(&mut host);
    assert_eq!(seen.stack(), [AppRoute::Home, index()]);
    assert_eq!(seen.asked.get(), 1);
}

#[test]
fn a_result_of_the_run_is_delivered_by_a_pop_of_its_page_and_of_its_shell() {
    let seen = Rc::new(Seen::default());
    let mut host = open(vec![AppRoute::Home], &seen);
    let router = seen.router();
    let push = |route| router.push_for_result::<i32>(route).expect("a push");
    let first = push(index());
    settle(&mut host);
    let second = push(privacy());
    settle(&mut host);
    assert_eq!(page(&seen.shell).pop_with(1), Ok(true));
    assert_eq!(page(&seen.index).pop_with(2), Ok(true));
    settle(&mut host);
    assert_eq!(second.try_take(), Some(Ok(Some(1))));
    assert_eq!(first.try_take(), Some(Ok(Some(2))));
    assert_eq!(seen.stack(), [AppRoute::Home]);
}

#[test]
fn an_entry_no_outlet_placed_goes_back_alone() {
    let ways: [(&str, Back); 3] = [
        ("the shell pops", |seen, _, _| {
            page(&seen.shell).pop() == Ok(true)
        }),
        ("its back button", |seen, _, _| {
            page(&seen.shell).maybe_pop()
        }),
        ("a system Back", |_, _, app| app.back()),
    ];
    for (name, back) in ways {
        let seen = Rc::new(Seen::default());
        seen.no_outlet.set(true);
        let mut host = open(vec![AppRoute::Home, index(), privacy()], &seen);
        assert!(back(&seen, &seen.shell, &mut host), "{name}");
        settle(&mut host);
        assert_eq!(seen.stack(), [AppRoute::Home, index()], "{name}");
        assert!(back(&seen, &seen.shell, &mut host), "{name}");
        settle(&mut host);
        assert_eq!(seen.stack(), [AppRoute::Home], "{name}");
    }
}

#[test]
fn a_swipe_takes_one_entry_wherever_it_starts() {
    // Under the ambient transitions a pane takes the swipe over it; an
    // `Outlet` with transitions of its own takes none, and the swipe reaches
    // the shell, which waits for the run's last entry.
    for (own, after_first) in [
        (false, vec![AppRoute::Home, index()]),
        (true, vec![AppRoute::Home, index(), privacy()]),
    ] {
        let seen = Rc::new(Seen::default());
        seen.own_transitions.set(own);
        let app = PageTransitions::new(router(vec![AppRoute::Home, index(), privacy()], &seen))
            .page(Rc::new(ParallaxPageTransition::new()));
        let mut t = Tester::mount(app);
        let settle = |t: &mut Tester| {
            for _ in 0..20 {
                t.pump_for(FRAME);
            }
        };
        settle(&mut t);
        let shell = page(&seen.shell);
        let swipe = Gesture::new()
            .pointer(
                Pointer::touch(LogicalPoint::new(4.0, 200.0))
                    .down()
                    .move_to(LogicalPoint::new(700.0, 200.0), Duration::from_millis(200))
                    .up(),
            )
            .build();
        t.perform(&swipe);
        settle(&mut t);
        assert_eq!(seen.stack(), after_first, "own transitions: {own}");
        assert!(shell.is_current(), "own transitions: {own}");
        if own {
            assert_eq!(page(&seen.privacy).pop(), Ok(true));
            settle(&mut t);
        }
        t.perform(&swipe);
        settle(&mut t);
        assert_eq!(seen.stack(), [AppRoute::Home], "own transitions: {own}");
    }
}
