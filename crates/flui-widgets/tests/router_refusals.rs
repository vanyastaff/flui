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

use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::matcher::{exists, gone};
use flui_testing::scenario::{HeldPointer, Tester, find};
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    BlockerCause, BlockerDecision, Guard, NavigationBlocker, Nested, Outlet, PageHandle,
    PageTransitions, ParallaxPageTransition, PopOutcome, PopScope, PopupRoute, Recheck, Restore,
    RouterError,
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
    handle: RefCell<Option<PageHandle>>,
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
            *shown.handle.borrow_mut() = PageHandle::of(ctx);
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
        if guarded.handle.borrow().is_some() && guarded.refuses.get().guard {
            Guard::Refuse
        } else {
            Guard::Allow
        }
    });
    let mut t = Tester::mount(router);
    t.settle();
    page.asked.take();
    let (router, own) = (page.router.take(), page.handle.borrow().clone());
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

/// `/`, `/draft`, whose blocker blocks every edit, and what it was asked about.
fn unsaved(guard: impl Fn() -> bool + 'static) -> (Tester, Rc<Page>) {
    unsaved_in(vec![AppRoute::Home, AppRoute::Draft], move |to| {
        if *to == AppRoute::Draft && !guard() {
            Guard::Refuse
        } else {
            Guard::Allow
        }
    })
}

/// [`unsaved`] with `/draft` somewhere in `stack`.
fn unsaved_in(
    stack: Vec<AppRoute>,
    guard: impl Fn(&AppRoute) -> Guard<AppRoute> + 'static,
) -> (Tester, Rc<Page>) {
    let page = Rc::new(Page::default());
    let shown = Rc::clone(&page);
    let router = Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            if *route != AppRoute::Draft {
                return Text::new("Home").boxed();
            }
            *shown.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            *shown.handle.borrow_mut() = PageHandle::of(ctx);
            let asked = Rc::clone(&shown);
            NavigationBlocker::<AppRoute>::new(Text::new("Draft"))
                .when_fn(move |_| {
                    asked.asked.borrow_mut().push("blocker");
                    BlockerDecision::Block
                })
                .boxed()
        },
    )
    .restore(Restore::new(stack))
    .guard(move |change| guard(change.to()));
    let transitions = PageTransitions::new(router).page(Rc::new(ParallaxPageTransition::new()));
    let mut t = Tester::mount(transitions);
    t.settle();
    (t, page)
}

/// A dialog belongs to the page under it, so an edit made while it is open
/// would lose the page's work as well.
#[test]
fn a_blocker_holds_an_edit_made_under_an_open_dialog() {
    let (mut t, page) = unsaved(|| true);
    let router = page.router.take().expect("the page read its router");
    let own = page.handle.take().expect("the page has a handle");
    let dialog = PopupRoute::<()>::new(|_, _, _| Text::new("Dialog").boxed());
    let _closed = own.push_popup(dialog).expect("the page is mounted");
    t.settle();
    t.expect(&find::text("Dialog"), exists());

    assert_eq!(router.go("/"), Err(RouterError::Blocked));
    assert_eq!(router.push(AppRoute::Sent), Err(RouterError::Blocked));
    assert_eq!(router.replace(AppRoute::Sent), Err(RouterError::Blocked));
    t.settle();

    assert_eq!(router.stack(), [AppRoute::Home, AppRoute::Draft]);
    t.expect(&find::text("Dialog"), exists());
    t.finish();
}

/// A `recheck` takes off what the guard no longer admits, whoever is signed out
/// of it: the blocker is not asked, and the page leaves the screen.
#[test]
fn a_recheck_takes_a_page_its_blocker_would_hold() {
    let signed_in = Rc::new(Cell::new(true));
    let session = Rc::clone(&signed_in);
    let (mut t, page) = unsaved(move || session.get());
    let router = page.router.take().expect("the page read its router");
    signed_in.set(false);

    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    t.settle();

    assert_eq!(router.stack(), [AppRoute::Home]);
    assert!(page.asked.borrow().is_empty());
    t.expect(&find::text("Draft"), gone());
    t.finish();
}

/// Where the guard sends the Router from what a `recheck` took off, no blocker
/// is asked either: a page with unsaved work that comes on top would hold the
/// Router back from the page to sign in on.
#[test]
fn a_rechecks_redirect_asks_no_blocker() {
    let signed_in = Rc::new(Cell::new(true));
    let session = Rc::clone(&signed_in);
    let stack = vec![AppRoute::Home, AppRoute::Draft, AppRoute::Sent];
    let (mut t, page) = unsaved_in(stack, move |to| match to {
        AppRoute::Sent if !session.get() => Guard::Redirect(AppRoute::Home),
        _ => Guard::Allow,
    });
    t.settle();
    let router = page.router.take().expect("the page read its router");
    signed_in.set(false);

    assert_eq!(router.recheck(), Ok(Recheck::Redirected));
    t.settle();

    assert_eq!(router.stack(), [AppRoute::Home]);
    assert!(page.asked.borrow().is_empty());
    t.finish();
}

/// The last page of a Router stays whatever is asked of it, so its blocker does
/// not hear of an edit that takes nothing.
#[test]
fn the_blocker_of_the_last_page_hears_of_no_edit() {
    let (mut t, page) = unsaved_in(vec![AppRoute::Draft], |_| Guard::Allow);
    let own = page.handle.take().expect("the page has a handle");
    let router = page.router.take().expect("the page read its router");

    assert_eq!(own.dismiss(), Ok(false));
    assert_eq!(router.pop(), Ok(false));
    let finger = HeldPointer::touch();
    let at = |x| LogicalPoint::new(x, 150.0);
    finger.press(&mut t, at(4.0));
    finger.sweep(&mut t, &[at(120.0), at(260.0), at(520.0)]);
    finger.release(&mut t);
    t.settle();

    assert!(page.asked.borrow().is_empty());
    assert_eq!(router.stack(), [AppRoute::Draft]);
    t.finish();
}

/// A form in a dialog leaves with it when an edit takes the page below off, so
/// its blocker is asked, under a second dialog too.
#[test]
fn a_blocker_in_a_dialog_holds_it_under_another() {
    let page = Rc::new(Page::default());
    let shown = Rc::clone(&page);
    let router = Router::new(
        AppRoute::Home,
        move |_: &AppRoute, ctx: &dyn BuildContext| {
            *shown.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            *shown.handle.borrow_mut() = PageHandle::of(ctx);
            Text::new("Page").boxed()
        },
    );
    let mut t = Tester::mount(router);
    t.settle();
    let router = page.router.take().expect("the page read its router");
    let own = page.handle.take().expect("the page has a handle");
    let form = PopupRoute::<()>::new(|_, _, _| {
        let form = NavigationBlocker::<AppRoute>::new(Text::new("Form"));
        form.when(true).boxed()
    });
    let _form = own.push_popup(form).expect("the page is mounted");
    t.settle();
    let picker = PopupRoute::<()>::new(|_, _, _| Text::new("Picker").boxed());
    let _picker = own.push_popup(picker).expect("the page is mounted");
    t.settle();

    assert_eq!(router.replace(AppRoute::Sent), Err(RouterError::Blocked));
    assert_eq!(router.stack(), [AppRoute::Home]);
    t.expect(&find::text("Picker"), exists());
    t.finish();
}

/// A pop is for the menu open over a page, wherever the menu's navigator is,
/// and its blocker holds the page alone.
#[test]
fn a_pop_closes_a_menu_over_a_page_its_blocker_holds() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellRoute {
        #[nest("/")]
        Pages(Nested<AppRoute>),
    }
    type Held = (RouterHandle<ShellRoute>, NavigatorHandle);
    let held: Rc<RefCell<Option<Held>>> = Rc::default();
    let sink = Rc::clone(&held);
    let bottom = ShellRoute::Pages(Nested::new(AppRoute::Home));
    let router = Router::new(bottom, move |_: &ShellRoute, ctx: &dyn BuildContext| {
        let router = Router::<ShellRoute>::of(ctx).expect("a page of the router");
        let sink = Rc::clone(&sink);
        Outlet::new(move |_: &AppRoute, ctx: &dyn BuildContext| {
            let inner = NavigatorHandle::maybe_of(ctx).expect("the outlet's");
            *sink.borrow_mut() = Some((router.clone(), inner));
            let page = NavigationBlocker::<ShellRoute>::new(Text::new("Page"));
            page.when(true).boxed()
        })
        .boxed()
    });
    let mut t = Tester::mount(router);
    t.settle();
    let (router, inner) = held.take().expect("the page was built");
    let draft = ShellRoute::Pages(Nested::new(AppRoute::Draft));
    assert_eq!(router.push(draft), Err(RouterError::Blocked));
    drop(inner.push(PopupRoute::<()>::new(|_, _, _| Text::new("Menu").boxed())));
    t.settle();
    t.expect(&find::text("Menu"), exists());

    assert_eq!(router.pop(), Ok(true));
    t.settle();
    t.expect(&find::text("Menu"), gone());
    t.expect(&find::text("Page"), exists());
    t.finish();
}
