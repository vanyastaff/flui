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
//! A swipe takes one entry wherever it starts, and none when the page inside
//! refuses or the run gains an entry before the release. A run whose `Outlet`
//! is hidden or not mounted goes back one entry at a time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};
use flui_widgets::__test_access::LocalHistoryEntry;
use flui_widgets::prelude::*;
use flui_widgets::{
    Nested, Offstage, Outlet, PageError, PageHandle, PageTransitions, ParallaxPageTransition,
    PopOutcome, PopScope, Restore, SizedBox,
};

use crate::navigator::local_history::HandleProbe;

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/note/:id")]
    Note { id: u32 },
    #[route("/note/:id/more")]
    More { id: u32 },
    #[nest("/settings")]
    Settings(Nested<PaneRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PaneRoute {
    #[route("/", returns = u8)]
    Index,
    #[route("/privacy", returns = i32)]
    Privacy,
}

fn index() -> AppRoute {
    AppRoute::Settings(Nested::new(PaneRoute::Index))
}

fn privacy() -> AppRoute {
    AppRoute::Settings(Nested::new(PaneRoute::Privacy))
}

/// A page's handle, with whether it could pop when the page last built.
type PageCell = RefCell<Option<(PageHandle, bool)>>;

/// Picks the cell a page writes.
type PageOf = fn(&PageLog) -> &PageCell;

/// What the pages saw when each last built.
#[derive(Default)]
struct PageLog {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    /// The shell's page, with whether it could pop.
    shell: PageCell,
    index: PageCell,
    privacy: PageCell,
    note: PageCell,
    /// Whether the shell's scope refuses, and how many pops it was asked.
    refuses: Cell<bool>,
    asked: Cell<u32>,
    /// Whether the shell mounts its `Outlet`.
    no_outlet: Cell<bool>,
    /// Whether the shell keeps its `Outlet` mounted out of sight.
    hidden_outlet: Cell<bool>,
    /// Whether the scope of the `Index` page refuses.
    index_refuses: Cell<bool>,
    /// Runs once as the `Privacy` page, or a `Note` above 0, pops.
    on_leave: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Whether the `Outlet` has transitions of its own.
    own_transitions: Cell<bool>,
}

impl PageLog {
    fn router(&self) -> RouterHandle<AppRoute> {
        self.router.borrow().clone().expect("a page was built")
    }

    fn stack(&self) -> Vec<AppRoute> {
        self.router().stack()
    }
}

fn page(cell: &PageCell) -> PageHandle {
    cell.borrow()
        .as_ref()
        .expect("the page was built")
        .0
        .clone()
}

/// What a back button in the page showed when the page last built.
fn button(cell: &PageCell) -> bool {
    cell.borrow().as_ref().expect("the page was built").1
}

/// A page that reads its handle, as an app bar does.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct Bar {
    page_log: Rc<PageLog>,
    page: PageOf,
}

impl StatelessView for Bar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let page = PageHandle::of(ctx).expect("a page of a Router");
        let can_pop = page.can_pop();
        *(self.page)(&self.page_log).borrow_mut() = Some((page, can_pop));
        let cell: *const PageCell = (self.page)(&self.page_log);
        let top = [
            &raw const self.page_log.privacy,
            &raw const self.page_log.note,
        ]
        .contains(&cell);
        let index = std::ptr::eq(cell, &raw const self.page_log.index);
        let page_log = Rc::clone(&self.page_log);
        PopScope::new(SizedBox::new(10.0, 10.0))
            .can_pop(!(index && self.page_log.index_refuses.get()))
            .on_pop_invoked(move |_ctx, pop| {
                let left = (top && pop.outcome() == PopOutcome::Popped)
                    .then(|| page_log.on_leave.take())
                    .flatten();
                if let Some(left) = left {
                    left();
                }
            })
    }
}

/// The app under test in its one window.
struct App {
    t: Tester,
}

impl App {
    fn back(&mut self) -> bool {
        self.t.platform().system_back()
    }
}

fn router(stack: Vec<AppRoute>, page_log: &Rc<PageLog>) -> Router<AppRoute> {
    let pages = Rc::clone(page_log);
    Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            *pages.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            if matches!(route, AppRoute::Home | AppRoute::More { .. }) {
                return SizedBox::new(10.0, 10.0).boxed();
            }
            if let AppRoute::Note { id } = *route {
                return Bar {
                    page_log: Rc::clone(&pages),
                    page: match id {
                        0 => |page_log| &page_log.index,
                        1 => |page_log| &page_log.privacy,
                        _ => |page_log| &page_log.note,
                    },
                }
                .boxed();
            }
            let bar = Bar {
                page_log: Rc::clone(&pages),
                page: |page_log| &page_log.shell,
            };
            let mut children = vec![bar.boxed()];
            if !pages.no_outlet.get() {
                let page_log = Rc::clone(&pages);
                let outlet = Outlet::new(move |pane: &PaneRoute, _ctx: &dyn BuildContext| {
                    Bar {
                        page_log: Rc::clone(&page_log),
                        page: match pane {
                            PaneRoute::Index => |page_log| &page_log.index,
                            PaneRoute::Privacy => |page_log| &page_log.privacy,
                        },
                    }
                    .boxed()
                });
                let outlet = if pages.own_transitions.get() {
                    outlet.transitions(|_ctx, _animation, _secondary, child| child)
                } else {
                    outlet
                };
                let outlet = Offstage::new()
                    .offstage(pages.hidden_outlet.get())
                    .child(outlet);
                children.push(Expanded::new(outlet).boxed());
            }
            let asked = Rc::clone(&pages);
            PopScope::new(Column::new(children))
                .can_pop(!pages.refuses.get())
                .on_pop_invoked(move |_ctx, _| asked.asked.set(asked.asked.get() + 1))
                .boxed()
        },
    )
    .restore(Restore::new(stack))
}

fn open(stack: Vec<AppRoute>, page_log: &Rc<PageLog>) -> App {
    let router = router(stack, page_log);
    let window = TestWindow::new(WindowSpec::new(200, 200));
    let t = Tester::mount_in(router, window);
    let mut app = App { t };
    settle(&mut app);
    app
}

fn settle(app: &mut App) {
    for _ in 0..10 {
        app.t.pump_for(FRAME);
    }
}

#[test]
fn the_runs_bottom_page_can_pop_when_back_would_pop_the_shell() {
    let page_log = Rc::new(PageLog::default());
    let _app = open(vec![AppRoute::Home, index(), privacy()], &page_log);
    assert!(button(&page_log.shell) && button(&page_log.index) && button(&page_log.privacy));

    // The run alone: its bottom page and its shell have nothing below them,
    // until an entry joins the run.
    let page_log = Rc::new(PageLog::default());
    let mut app = open(vec![index()], &page_log);
    assert!(!button(&page_log.shell) && !button(&page_log.index));
    assert_eq!(
        page(&page_log.index).pop(),
        Ok(false),
        "the last page stays"
    );
    assert!(!page(&page_log.shell).maybe_pop());
    assert_eq!(page_log.router().push(privacy()), Ok(()));
    settle(&mut app);
    assert!(button(&page_log.shell), "the shell goes back to Index");
    assert!(button(&page_log.privacy) && !page(&page_log.index).can_pop());
    assert!(
        !page(&page_log.index).maybe_pop(),
        "another page is above it"
    );
    assert_eq!(page(&page_log.shell).pop(), Ok(true));
    settle(&mut app);
    assert_eq!(page_log.stack(), [index()]);
    assert!(!button(&page_log.shell), "nothing is left to go back to");
}

/// A way to go back from the page `page` names, taking one entry.
type Back = fn(&PageLog, &PageCell, &mut App) -> bool;

#[test]
fn each_way_back_takes_one_entry_and_the_shell_with_the_last() {
    let ways: [(&str, Back); 5] = [
        ("the page pops", |_, top, _| page(top).pop() == Ok(true)),
        ("its back button", |_, top, _| page(top).maybe_pop()),
        ("the shell pops", |page_log, _, _| {
            page(&page_log.shell).pop() == Ok(true)
        }),
        ("the shell's back button", |page_log, _, _| {
            page(&page_log.shell).maybe_pop()
        }),
        ("a system Back", |_, _, app| app.back()),
    ];
    for (name, back) in ways {
        let page_log = Rc::new(PageLog::default());
        let mut app = open(vec![AppRoute::Home, index(), privacy()], &page_log);
        let shell = page(&page_log.shell);
        assert!(back(&page_log, &page_log.privacy, &mut app), "{name}");
        settle(&mut app);
        assert_eq!(page_log.stack(), [AppRoute::Home, index()], "{name}");
        assert_eq!(page(&page_log.shell), shell, "{name}: the shell stays");
        assert!(shell.is_current(), "{name}");
        assert_eq!(page_log.asked.get(), 0, "{name}: the shell's scope");
        assert!(back(&page_log, &page_log.index, &mut app), "{name}");
        settle(&mut app);
        assert_eq!(page_log.stack(), [AppRoute::Home], "{name}");
        assert_eq!(page_log.asked.get(), 1, "{name}: the shell's scope");
    }
}

#[test]
fn a_scope_of_the_shell_refuses_the_back_that_would_take_the_shell() {
    let page_log = Rc::new(PageLog::default());
    page_log.refuses.set(true);
    let mut app = open(vec![AppRoute::Home, index(), privacy()], &page_log);
    assert!(page(&page_log.privacy).maybe_pop());
    settle(&mut app);
    assert_eq!(page_log.stack(), [AppRoute::Home, index()]);
    assert!(page(&page_log.index).maybe_pop(), "refused, so handled");
    settle(&mut app);
    assert_eq!(page_log.stack(), [AppRoute::Home, index()]);
    assert_eq!(page_log.asked.get(), 1);
}

#[test]
fn a_result_of_the_run_is_delivered_by_a_pop_of_its_page_and_of_its_shell() {
    let page_log = Rc::new(PageLog::default());
    let mut app = open(vec![AppRoute::Home], &page_log);
    let router = page_log.router();
    let first = router.push_for_result::<u8>(index()).expect("a push");
    settle(&mut app);
    let second = router.push_for_result::<i32>(privacy()).expect("a push");
    settle(&mut app);
    assert_eq!(page(&page_log.shell).pop_with(1), Ok(true));
    assert_eq!(page(&page_log.index).pop_with(2_u8), Ok(true));
    settle(&mut app);
    assert_eq!(second.try_take(), Some(Some(1)));
    assert_eq!(first.try_take(), Some(Some(2)));
    assert_eq!(page_log.stack(), [AppRoute::Home]);
}

#[test]
fn an_entry_no_outlet_placed_goes_back_alone() {
    let ways: [(&str, Back); 3] = [
        ("the shell pops", |page_log, _, _| {
            page(&page_log.shell).pop() == Ok(true)
        }),
        ("its back button", |page_log, _, _| {
            page(&page_log.shell).maybe_pop()
        }),
        ("a system Back", |_, _, app| app.back()),
    ];
    for (name, back) in ways {
        let page_log = Rc::new(PageLog::default());
        page_log.no_outlet.set(true);
        let mut app = open(vec![AppRoute::Home, index(), privacy()], &page_log);
        assert!(back(&page_log, &page_log.shell, &mut app), "{name}");
        settle(&mut app);
        assert_eq!(page_log.stack(), [AppRoute::Home, index()], "{name}");
        assert!(back(&page_log, &page_log.shell, &mut app), "{name}");
        settle(&mut app);
        assert_eq!(page_log.stack(), [AppRoute::Home], "{name}");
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
        let page_log = Rc::new(PageLog::default());
        page_log.own_transitions.set(own);
        let app = PageTransitions::new(router(vec![AppRoute::Home, index(), privacy()], &page_log))
            .page(Rc::new(ParallaxPageTransition::new()));
        let mut t = Tester::mount(app);
        let settle = |t: &mut Tester| {
            for _ in 0..20 {
                t.pump_for(FRAME);
            }
        };
        settle(&mut t);
        let shell = page(&page_log.shell);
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
        assert_eq!(page_log.stack(), after_first, "own transitions: {own}");
        assert!(shell.is_current(), "own transitions: {own}");
        if own {
            assert_eq!(page(&page_log.privacy).pop(), Ok(true));
            settle(&mut t);
        }
        t.perform(&swipe);
        settle(&mut t);
        assert_eq!(page_log.stack(), [AppRoute::Home], "own transitions: {own}");
    }
}

#[test]
fn a_page_pops_from_the_scope_of_the_page_that_leaves_above_it() {
    for stack in [
        vec![
            AppRoute::Home,
            AppRoute::Note { id: 0 },
            AppRoute::Note { id: 1 },
        ],
        vec![AppRoute::Home, index(), privacy()],
    ] {
        for asks in [false, true] {
            let page_log = Rc::new(PageLog::default());
            let mut app = open(stack.clone(), &page_log);
            let below = page(&page_log.index);
            let popped = Rc::new(Cell::new(false));
            *page_log.on_leave.borrow_mut() = Some(Box::new({
                let popped = Rc::clone(&popped);
                move || {
                    popped.set(if asks {
                        below.maybe_pop()
                    } else {
                        below.pop() == Ok(true)
                    });
                }
            }));
            assert_eq!(page(&page_log.privacy).pop(), Ok(true));
            settle(&mut app);
            assert!(popped.get(), "{stack:?}, asks: {asks}");
            assert_eq!(
                page_log.stack(),
                [AppRoute::Home],
                "{stack:?}, asks: {asks}"
            );
        }
    }
}

/// A pop made from a page's scope: whether it was handled.
type SeenPop = fn(&PageLog) -> bool;

/// `[Home, Index, Privacy]`, both pages of the run awaited, and `below` run
/// from the scope of `Privacy` as it pops with 1: what `Index` and `Privacy`
/// resolve to, and what `below` answered.
fn popped_below_a_page_that_leaves(below: fn(&PageLog) -> bool) -> (Option<u8>, Option<i32>, bool) {
    let page_log = Rc::new(PageLog::default());
    let mut app = open(vec![AppRoute::Home], &page_log);
    let router = page_log.router();
    let first = router.push_for_result::<u8>(index()).expect("a push");
    settle(&mut app);
    let second = router.push_for_result::<i32>(privacy()).expect("a push");
    settle(&mut app);
    let popped = Rc::new(Cell::new(false));
    *page_log.on_leave.borrow_mut() = Some(Box::new({
        let (page_log, popped) = (Rc::clone(&page_log), Rc::clone(&popped));
        move || popped.set(below(&page_log))
    }));
    assert_eq!(router.pop_with(1), Ok(true));
    settle(&mut app);
    assert_eq!(page_log.stack(), [AppRoute::Home]);
    let first = first.try_take().expect("Index has left");
    let second = second.try_take().expect("Privacy has left");
    (first, second, popped.get())
}

#[test]
fn a_scope_that_pops_again_does_not_lose_the_result() {
    let resolved = popped_below_a_page_that_leaves(|page_log| page_log.router().pop() == Ok(true));
    assert_eq!(resolved, (None, Some(1), true));
}

#[test]
fn a_shell_pops_with_a_value_of_the_entry_below_the_one_that_leaves() {
    let ways: [SeenPop; 3] = [
        |page_log| page(&page_log.shell).pop_with(5_u8) == Ok(true),
        |page_log| page(&page_log.index).pop_with(5_u8) == Ok(true),
        |page_log| page_log.router().pop_with(5_u8) == Ok(true),
    ];
    for way in ways {
        let resolved = popped_below_a_page_that_leaves(way);
        assert_eq!(resolved, (Some(5), Some(1), true));
    }
}

#[test]
fn a_run_pops_one_entry_from_the_scope_of_the_page_that_leaves_above_it() {
    let ways: [(&str, SeenPop); 4] = [
        ("its top page pops", |page_log| {
            page(&page_log.privacy).pop() == Ok(true)
        }),
        ("that page's back button", |page_log| {
            page(&page_log.privacy).maybe_pop()
        }),
        ("its shell pops", |page_log| {
            page(&page_log.shell).pop() == Ok(true)
        }),
        ("the Router pops", |page_log| {
            page_log.router().pop() == Ok(true)
        }),
    ];
    for (name, way) in ways {
        let page_log = Rc::new(PageLog::default());
        let note = AppRoute::Note { id: 2 };
        let mut app = open(vec![AppRoute::Home, index(), privacy(), note], &page_log);
        let popped = Rc::new(Cell::new(false));
        *page_log.on_leave.borrow_mut() = Some(Box::new({
            let (page_log, popped) = (Rc::clone(&page_log), Rc::clone(&popped));
            move || popped.set(way(&page_log))
        }));
        assert_eq!(page(&page_log.note).pop(), Ok(true));
        settle(&mut app);
        assert!(popped.get(), "{name}");
        assert_eq!(page_log.stack(), [AppRoute::Home, index()], "{name}");
    }
}

#[test]
fn a_back_asks_the_scope_of_a_page_whose_outlet_is_hidden() {
    for below in [vec![AppRoute::Home], vec![]] {
        let page_log = Rc::new(PageLog::default());
        page_log.hidden_outlet.set(true);
        page_log.index_refuses.set(true);
        let stack = [below, vec![index()]].concat();
        let mut app = open(stack.clone(), &page_log);
        assert!(app.t.platform().handles_back());
        assert!(app.back(), "refused, so handled");
        settle(&mut app);
        assert_eq!(page_log.stack(), stack);
    }
}

#[test]
fn a_run_whose_outlet_is_hidden_goes_back_one_entry_at_a_time() {
    let page_log = Rc::new(PageLog::default());
    page_log.hidden_outlet.set(true);
    let mut app = open(vec![AppRoute::Home, index(), privacy()], &page_log);
    assert!(app.back());
    settle(&mut app);
    assert_eq!(page_log.stack(), [AppRoute::Home, index()]);
    assert!(app.t.platform().handles_back());
    assert!(app.back());
    settle(&mut app);
    assert_eq!(page_log.stack(), [AppRoute::Home]);
}

#[test]
fn the_window_handles_a_back_while_a_run_that_is_the_whole_stack_has_two_entries() {
    for hidden in [false, true] {
        let page_log = Rc::new(PageLog::default());
        page_log.no_outlet.set(!hidden);
        page_log.hidden_outlet.set(hidden);
        let mut app = open(vec![index(), privacy()], &page_log);
        let handles = |app: &mut App| app.t.platform().handles_back();
        assert!(handles(&mut app), "hidden: {hidden}");
        assert!(app.back(), "hidden: {hidden}");
        settle(&mut app);
        assert_eq!(page_log.stack(), [index()], "hidden: {hidden}");
        assert!(!handles(&mut app), "hidden: {hidden}");
        assert!(!app.back(), "hidden: {hidden}: the last entry stays");
    }
}

/// `stack` under transitions whose pages a swipe takes back, the `Outlet`'s
/// own pages apart, so a swipe reaches the shell.
fn open_swiped(stack: Vec<AppRoute>, page_log: &Rc<PageLog>) -> Tester {
    page_log.own_transitions.set(true);
    let app =
        PageTransitions::new(router(stack, page_log)).page(Rc::new(ParallaxPageTransition::new()));
    let mut t = Tester::mount(app);
    settle_tester(&mut t);
    t
}

fn settle_tester(t: &mut Tester) {
    for _ in 0..20 {
        t.pump_for(FRAME);
    }
}

#[test]
fn a_swipe_over_a_shell_whose_last_page_refuses_takes_nothing() {
    for (refuses, left) in [
        (true, vec![AppRoute::Home, index()]),
        (false, vec![AppRoute::Home]),
    ] {
        let page_log = Rc::new(PageLog::default());
        page_log.index_refuses.set(refuses);
        let mut t = open_swiped(vec![AppRoute::Home, index()], &page_log);
        let finger = HeldPointer::touch();
        finger.press(&mut t, LogicalPoint::new(4.0, 200.0));
        for step in 1..=7 {
            finger.move_to(&mut t, LogicalPoint::new(f64::from(step) * 100.0, 200.0));
        }
        finger.release(&mut t);
        settle_tester(&mut t);
        assert_eq!(page_log.stack(), left, "refuses: {refuses}");
    }
}

#[test]
fn a_swipe_whose_shell_gains_an_entry_settles_back() {
    let at = |step: u32| LogicalPoint::new(f64::from(step) * 100.0 + 4.0, 200.0);
    for flung in [false, true] {
        let page_log = Rc::new(PageLog::default());
        let mut t = open_swiped(vec![AppRoute::Home, index()], &page_log);
        let finger = HeldPointer::touch();
        finger.press(&mut t, at(0));
        finger.sweep(&mut t, &[at(1), at(2), at(3)]);
        assert_eq!(page_log.router().push(privacy()), Ok(()));
        t.pump_for(FRAME);
        if flung {
            finger.flick(&mut t, &[at(4), at(5), at(6), at(7)]);
        } else {
            finger.move_to(&mut t, at(6));
            t.pump_for(FRAME * 4);
            finger.release(&mut t);
        }
        settle_tester(&mut t);
        let stack = [AppRoute::Home, index(), privacy()];
        assert_eq!(page_log.stack(), stack, "flung: {flung}");
        assert_eq!(page(&page_log.privacy).pop(), Ok(true), "flung: {flung}");
        settle_tester(&mut t);
        // A swipe starts only on a page that is fully back in place.
        finger.press(&mut t, at(0));
        finger.flick(&mut t, &[at(2), at(4), at(6), at(7)]);
        settle_tester(&mut t);
        assert_eq!(page_log.stack(), [AppRoute::Home], "flung: {flung}");
    }
}

#[test]
fn a_pop_of_the_runs_bottom_page_takes_an_entry_of_its_own_history_first() {
    let local = Rc::new(RefCell::new(None));
    let below = Rc::new(RefCell::new(None));
    let router = {
        let (local, below) = (Rc::clone(&local), Rc::clone(&below));
        Router::new(
            AppRoute::Home,
            move |route: &AppRoute, _ctx: &dyn BuildContext| {
                if *route == AppRoute::Home {
                    return SizedBox::new(10.0, 10.0).boxed();
                }
                let (local, below) = (Rc::clone(&local), Rc::clone(&below));
                Outlet::new(move |_pane: &PaneRoute, ctx: &dyn BuildContext| {
                    *below.borrow_mut() = PageHandle::of(ctx);
                    HandleProbe {
                        sink: Rc::clone(&local),
                    }
                    .into_view()
                    .boxed()
                })
                .boxed()
            },
        )
        .restore(Restore::new(vec![AppRoute::Home, index()]))
    };
    let mut t = Tester::mount(router);
    settle_tester(&mut t);
    let local = local.borrow().clone().expect("the page has a history");
    let below = below.borrow().clone().expect("the page was built");
    let removed = Rc::new(Cell::new(false));
    let _entry = local.add(LocalHistoryEntry::new().on_remove({
        let removed = Rc::clone(&removed);
        move || removed.set(true)
    }));
    assert_eq!(below.pop(), Ok(true));
    settle_tester(&mut t);
    assert!(removed.get(), "the entry went");
    assert!(below.is_current(), "the page stays");
    assert_eq!(below.pop(), Ok(true));
    assert!(!below.is_current(), "then the page goes");
}

#[test]
fn an_entry_of_the_shells_own_history_waits_for_the_runs_last_page() {
    let local = Rc::new(RefCell::new(None));
    let shell = Rc::new(RefCell::new(None));
    let router = {
        let (local, shell) = (Rc::clone(&local), Rc::clone(&shell));
        Router::new(
            AppRoute::Home,
            move |route: &AppRoute, ctx: &dyn BuildContext| {
                if *route == AppRoute::Home {
                    return SizedBox::new(10.0, 10.0).boxed();
                }
                *shell.borrow_mut() = Router::<AppRoute>::of(ctx).ok().zip(PageHandle::of(ctx));
                let probe = HandleProbe {
                    sink: Rc::clone(&local),
                };
                let outlet = Outlet::new(|_pane: &PaneRoute, _ctx: &dyn BuildContext| {
                    SizedBox::new(10.0, 10.0).boxed()
                });
                Column::new(vec![
                    probe.into_view().boxed(),
                    Expanded::new(outlet).boxed(),
                ])
                .boxed()
            },
        )
        .restore(Restore::new(vec![AppRoute::Home, index(), privacy()]))
    };
    let mut t = Tester::mount(router);
    settle_tester(&mut t);
    let local = local.borrow().clone().expect("the shell has a history");
    let (router, shell) = shell.borrow().clone().expect("the shell was built");
    let removed = Rc::new(Cell::new(false));
    let _entry = local.add(LocalHistoryEntry::new().on_remove({
        let removed = Rc::clone(&removed);
        move || removed.set(true)
    }));
    assert_eq!(shell.pop(), Ok(true));
    settle_tester(&mut t);
    assert_eq!(router.stack(), [AppRoute::Home, index()]);
    assert!(
        !removed.get(),
        "the run's entry goes before the shell's own"
    );
    assert_eq!(shell.pop(), Ok(true));
    settle_tester(&mut t);
    assert!(removed.get(), "then the shell's own");
    assert_eq!(router.stack(), [AppRoute::Home, index()]);
}

#[test]
fn an_edit_ends_the_go_a_panic_cut_short_on_the_outer_pages() {
    let edits: [(&str, Back); 4] = [
        ("pop", |page_log, _, _| page_log.router().pop() == Ok(false)),
        // It takes the pages the user still sees.
        ("a system Back", |_, _, app| app.back()),
        ("the same go", |page_log, _, _| {
            page_log.router().go("/") == Ok(())
        }),
        ("push", |page_log, _, app| {
            assert_eq!(page_log.router().push(AppRoute::Note { id: 0 }), Ok(()));
            settle(app);
            assert!(page(&page_log.index).is_current());
            assert_eq!(page(&page_log.privacy).pop(), Err(PageError::Gone));
            page_log.router().pop() == Ok(true)
        }),
    ];
    for (name, edit) in edits {
        let page_log = Rc::new(PageLog::default());
        let notes = [1, 2].map(|id| AppRoute::Note { id });
        let mut stack = vec![AppRoute::Home];
        stack.extend(notes);
        let mut app = open(stack, &page_log);
        *page_log.on_leave.borrow_mut() = Some(Box::new(|| panic!("the page fails")));
        let router = page_log.router();
        let gone = flui_foundation::panic::catch(|| router.go("/"));
        assert!(gone.is_err(), "{name}: the page's panic reaches the caller");
        assert_eq!(page_log.stack(), [AppRoute::Home], "{name}");
        assert!(edit(&page_log, &page_log.index, &mut app), "{name}");
        settle(&mut app);
        assert_eq!(page_log.stack(), [AppRoute::Home], "{name}");
        for cell in [&page_log.privacy, &page_log.note] {
            assert_eq!(
                page(cell).pop(),
                Err(PageError::Gone),
                "{name}: the notes have left"
            );
        }
    }
}

/// An edit a page's scope makes as the page leaves.
type OnLeave = fn(&RouterHandle<AppRoute>);

/// A name, the stack, the location gone to, the edit of the scope, and the
/// stack after both.
type EditedGo = (
    &'static str,
    Vec<AppRoute>,
    &'static str,
    OnLeave,
    Vec<AppRoute>,
);

#[test]
fn an_edit_from_the_scope_of_a_page_a_go_takes_off_is_kept() {
    let [first, second, third] = [0, 1, 2].map(|id| AppRoute::Note { id });
    let more = AppRoute::More { id: 0 };
    let cases: [EditedGo; 3] = [
        (
            "a push",
            vec![AppRoute::Home, second.clone(), third.clone()],
            "/",
            |router| assert_eq!(router.push(AppRoute::Note { id: 0 }), Ok(())),
            vec![AppRoute::Home, first.clone()],
        ),
        (
            "a push, one page leaving",
            vec![AppRoute::Home, third.clone()],
            "/",
            |router| assert_eq!(router.push(AppRoute::Note { id: 0 }), Ok(())),
            vec![AppRoute::Home, first.clone()],
        ),
        (
            "a pop",
            vec![AppRoute::Home, first.clone(), more, second, third],
            "/note/0/more",
            |router| assert_eq!(router.pop(), Ok(true)),
            vec![AppRoute::Home, first],
        ),
    ];
    for (name, stack, location, edit, after) in cases {
        let page_log = Rc::new(PageLog::default());
        let mut app = open(stack, &page_log);
        let router = page_log.router();
        *page_log.on_leave.borrow_mut() = Some(Box::new({
            let router = router.clone();
            move || edit(&router)
        }));
        assert_eq!(router.go(location), Ok(()), "{name}");
        assert!(
            page_log.on_leave.borrow().is_none(),
            "{name}: the scope ran"
        );
        settle(&mut app);
        assert_eq!(page_log.stack(), after, "{name}");
        assert!(
            page(&page_log.index).is_current(),
            "{name}: the last edit shows"
        );
    }
}

#[test]
fn a_back_on_a_page_a_panic_left_takes_that_page_alone() {
    let ways: [(&str, Back); 2] = [
        ("a system Back", |_, _, app| app.back()),
        ("its back button", |_, top, _| page(top).maybe_pop()),
    ];
    for (name, back) in ways {
        let page_log = Rc::new(PageLog::default());
        let mut stack = vec![AppRoute::Home];
        stack.extend([0, 1, 2].map(|id| AppRoute::Note { id }));
        let mut app = open(stack, &page_log);
        *page_log.on_leave.borrow_mut() = Some(Box::new(|| panic!("the page fails")));
        let router = page_log.router();
        let gone = flui_foundation::panic::catch(|| router.go("/note/0"));
        assert!(gone.is_err(), "{name}: the page's panic reaches the caller");
        assert!(
            back(&page_log, &page_log.privacy, &mut app),
            "{name}: handled"
        );
        settle(&mut app);
        assert_eq!(
            page(&page_log.privacy).pop(),
            Err(PageError::Gone),
            "{name}"
        );
        assert!(page(&page_log.index).is_current(), "{name}");
        assert_eq!(
            page_log.stack(),
            [AppRoute::Home, AppRoute::Note { id: 0 }],
            "{name}"
        );
    }
}
