//! Who may refuse an edit of a `Router`'s stack: a [`PopScope`] a pop asked of
//! its page, a [`NavigationBlocker`] every edit made while its page is shown, the
//! guard of the Router every entry an edit adds.
//!
//! # Scenarios
//!
//! One page has a scope and a blocker, under a guard. Each edit asks those that
//! speak for it, in one order: the scope, the blocker, the guard. The first
//! that refuses ends it, and the ones after it hear nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_testing::scenario::matcher::{exists, gone};
use flui_testing::scenario::{Tester, find};
use flui_widgets::prelude::*;
use flui_widgets::{
    BlockerCause, BlockerDecision, Guard, NavigationBlocker, PageHandle, PopOutcome, PopScope,
    Restore, RouterError,
};

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/draft")]
    Draft,
    #[route("/sent")]
    Sent,
}

/// An edit made on `/draft`, by the handle of the Router or of the page.
type Edit = fn(&RouterHandle<AppRoute>, &PageHandle);

/// The parts that refuse, and what was asked of them.
#[derive(Default)]
struct Page {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    page: RefCell<Option<PageHandle>>,
    refuses: Cell<Refuses>,
    asked: RefCell<Vec<&'static str>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Refuses {
    scope: bool,
    blocker: bool,
    guard: bool,
}

/// Whether `edit` moved the stack `/`, `/draft`, whose parts refuse as `refuses`
/// says, and who heard of it.
fn edited(refuses: Refuses, edit: Edit) -> (bool, Vec<&'static str>) {
    let page = Rc::new(Page::default());
    page.refuses.set(refuses);
    let (shown, guarded) = (Rc::clone(&page), Rc::clone(&page));
    let router = Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            if *route != AppRoute::Draft {
                return SizedBox::shrink().boxed();
            }
            *shown.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            *shown.page.borrow_mut() = PageHandle::of(ctx);
            let (scope, blocker) = (Rc::clone(&shown), Rc::clone(&shown));
            let content =
                NavigationBlocker::<AppRoute>::new(SizedBox::shrink()).when_fn(move |_| {
                    blocker.asked.borrow_mut().push("blocker");
                    if blocker.refuses.get().blocker {
                        BlockerDecision::Block
                    } else {
                        BlockerDecision::Allow
                    }
                });
            PopScope::new(content)
                .can_pop(!refuses.scope)
                .on_pop_invoked(move |_, pop| {
                    scope.asked.borrow_mut().push(match pop.outcome() {
                        PopOutcome::Refused => "scope refused",
                        _ => "scope popped",
                    });
                })
                .boxed()
        },
    )
    .restore(Restore::new(vec![AppRoute::Home, AppRoute::Draft]))
    .guard(move |_| {
        guarded.asked.borrow_mut().push("guard");
        // It admits what the Router opens with.
        if guarded.page.borrow().is_some() && guarded.refuses.get().guard {
            Guard::Refuse
        } else {
            Guard::Allow
        }
    });
    let mut t = Tester::mount(router);
    t.settle();
    page.asked.take();
    let (router, own) = (page.router.take(), page.page.borrow().clone());
    let (router, own) = (router.expect("the page"), own.expect("the page"));
    edit(&router, &own);
    t.settle();
    let moved = router.stack() != [AppRoute::Home, AppRoute::Draft];
    let asked = page.asked.take();
    t.finish();
    (moved, asked)
}

#[test]
fn a_scope_a_blocker_and_the_guard_refuse_in_that_order() {
    let back: Edit = |_, page| {
        page.maybe_pop();
    };
    let pop: Edit = |router, _| drop(router.pop());
    let push: Edit = |router, _| drop(router.push(AppRoute::Sent));
    let go: Edit = |router, _| drop(router.go("/"));
    let none = Refuses::default();
    let scope = Refuses {
        scope: true,
        ..none
    };
    let blocker = Refuses {
        blocker: true,
        ..none
    };
    let guard = Refuses {
        guard: true,
        ..none
    };
    let both = Refuses {
        blocker: true,
        ..scope
    };
    type Row = (&'static str, Refuses, Edit, bool, &'static [&'static str]);
    let rows: [Row; 13] = [
        // A scope holds a pop asked of its page, and no edit of the Router.
        ("back, scope", scope, back, false, &["scope refused"]),
        ("pop, scope", scope, pop, true, &["blocker", "scope popped"]),
        ("push, scope", scope, push, true, &["blocker", "guard"]),
        ("go, scope", scope, go, true, &["blocker", "scope popped"]),
        // A blocker holds each of them, before the guard is asked.
        ("back, blocker", blocker, back, false, &["blocker"]),
        ("pop, blocker", blocker, pop, false, &["blocker"]),
        ("push, blocker", blocker, push, false, &["blocker"]),
        ("go, blocker", blocker, go, false, &["blocker"]),
        // The guard is asked of what an edit adds, and a pop adds nothing.
        (
            "back, guard",
            guard,
            back,
            true,
            &["blocker", "scope popped"],
        ),
        ("push, guard", guard, push, false, &["blocker", "guard"]),
        // Together, the scope answers a Back and the blocker the rest.
        ("back, both", both, back, false, &["scope refused"]),
        ("pop, both", both, pop, false, &["blocker"]),
        ("go, both", both, go, false, &["blocker"]),
    ];
    for (row, refuses, edit, moves, asks) in rows {
        assert_eq!(edited(refuses, edit), (moves, asks.to_vec()), "{row}");
    }
}

/// A blocker is asked of the edit alone, so one that lets a `go` through and
/// blocks each pop does not keep on the screen a page the stack has left.
#[test]
fn a_page_leaves_with_the_go_its_blocker_let_through() {
    let held: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let shown = Rc::clone(&held);
    let router = Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            if *route != AppRoute::Draft {
                return Text::new("Home").boxed();
            }
            *shown.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            NavigationBlocker::<AppRoute>::new(Text::new("Draft"))
                .when_fn(|edit| match edit.cause() {
                    BlockerCause::Pop => BlockerDecision::Block,
                    _ => BlockerDecision::Allow,
                })
                .boxed()
        },
    )
    .restore(Restore::new(vec![AppRoute::Home, AppRoute::Draft]));
    let mut t = Tester::mount(router);
    t.settle();
    let router = held.take().expect("the page read its router");
    assert_eq!(router.pop(), Err(RouterError::Blocked));

    assert_eq!(router.go("/"), Ok(()));
    t.settle();

    assert_eq!(router.stack(), [AppRoute::Home]);
    t.expect(&find::text("Draft"), gone());
    t.expect(&find::text("Home"), exists());
    t.finish();
}
