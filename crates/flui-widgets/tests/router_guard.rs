//! The guard of a `Router` (ADR-0443 §5): one function decides each entry an
//! edit adds, before the edit moves the stack.
//!
//! # Scenarios
//!
//! A push, a replacement and a `go` are admitted, redirected with the same
//! kind of edit, or refused with the stack unchanged. A link to a deep
//! location is decided page by page. A chain of redirects ends at a repeat or
//! after five. A Router that opens on a link, a restored stack or its floor
//! asks its guard first, cuts what it refuses, falls back to the floor once,
//! and shows a blank page when that is refused too, until a navigation is
//! admitted. The guard's own edits are refused, and its panic leaves the
//! Router usable.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::{ValueListenable, ValueNotifier};
use flui_testing::heap::{CountingAllocator, HeapCounts};
use flui_testing::log_capture;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::navigation::{
    NavigationIntent, NavigationOp, NavigationRefused, OpenDeclarations, OpenUrlRefused,
};
use flui_widgets::__test_access::{NavigatorHandle, NavigatorObserver};
use flui_widgets::prelude::*;
use flui_widgets::{
    Guard, Navigation, NavigationCause, Nested, Outlet, PageHandle, PageTransitionBuilder,
    PageTransitions, PopupRoute, Restore, RouteAnimation, RouteId, RouterError, SizedBox,
    ValueListenableBuilder,
};

use crate::outlet::OnDrop;

mod recheck;

const FRAME: Duration = Duration::from_millis(50);

/// What a Router reports whose floor its guard does not admit.
const VACANT: &str = "does not admit its floor";

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/login", returns = u32)]
    Login,
    #[route("/admin", returns = u32)]
    Admin,
    #[route("/admin/users", returns = u32)]
    Users,
    #[route("/page/:n", returns = u32)]
    Page { n: u32 },
    #[nest("/shop")]
    Shop(Nested<ShopRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum ShopRoute {
    #[route("/", returns = bool)]
    Front,
    #[route("/vip")]
    Vip,
    #[route("/gift", returns = OnDrop)]
    Gift,
    #[route("/closed")]
    Closed,
}

use AppRoute::{Admin, Home, Login, Page, Users};

fn shop(route: ShopRoute) -> AppRoute {
    AppRoute::Shop(Nested::new(route))
}

fn path(location: &str) -> RoutePath {
    RoutePath::parse(location).expect("a valid location")
}

fn refused(location: &str) -> RouterError {
    RouterError::Refused { to: path(location) }
}

fn looped<const N: usize>(chain: [&str; N]) -> RouterError {
    RouterError::RedirectLoop {
        chain: chain.map(path).to_vec(),
    }
}

/// What the pages and the guard saw.
#[derive(Default)]
struct PageLog {
    app: RefCell<Option<RouterHandle<AppRoute>>>,
    shop: RefCell<Option<RouterHandle<ShopRoute>>>,
    /// Each page built in the shop's `Outlet`, by its route.
    shop_pages: RefCell<Vec<(ShopRoute, PageHandle)>>,
    /// Each entry whose page was built.
    built: RefCell<Vec<AppRoute>>,
    /// Each question the guard was asked: from, to and cause.
    asked: RefCell<Vec<(Option<AppRoute>, AppRoute, NavigationCause)>>,
}

impl PageLog {
    fn router(&self) -> RouterHandle<AppRoute> {
        self.app.borrow().clone().expect("a page was built")
    }

    fn stack(&self) -> Vec<AppRoute> {
        self.router().stack()
    }

    /// The entries the guard was asked about since the last call.
    fn asked(&self) -> Vec<AppRoute> {
        let asked = self.asked.take();
        asked.into_iter().map(|(_, to, _)| to).collect()
    }
}

/// A Router over `floor` whose pages are empty boxes, asking `guard`.
fn router(
    floor: AppRoute,
    page_log: &Rc<PageLog>,
    guard: impl Fn(&Navigation<'_, AppRoute>) -> Guard<AppRoute> + 'static,
) -> Router<AppRoute> {
    let (pages, asked) = (Rc::clone(page_log), Rc::clone(page_log));
    Router::new(floor, move |route: &AppRoute, ctx: &dyn BuildContext| {
        *pages.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        pages.built.borrow_mut().push(route.clone());
        if !matches!(route, AppRoute::Shop(_)) {
            return SizedBox::new(10.0, 10.0).boxed();
        }
        let pages = Rc::clone(&pages);
        Outlet::new(move |route: &ShopRoute, ctx: &dyn BuildContext| {
            let page = PageHandle::of(ctx).map(|page| (route.clone(), page));
            pages.shop_pages.borrow_mut().extend(page);
            *pages.shop.borrow_mut() = Router::<ShopRoute>::of(ctx).ok();
            SizedBox::new(10.0, 10.0).boxed()
        })
        .boxed()
    })
    .guard(move |navigation| {
        asked.asked.borrow_mut().push((
            navigation.from().cloned(),
            navigation.to().clone(),
            navigation.cause(),
        ));
        guard(navigation)
    })
}

/// A window whose Router opens on what the host was given.
struct App {
    t: Tester,
}

impl App {
    /// Open `router`, after the platform opened `url` for the window.
    fn open(url: Option<&str>, router: &(impl View + Clone)) -> Self {
        let mut window = TestWindow::new(WindowSpec::new(400, 400))
            .opens(OpenDeclarations::new().url_schemes(&["myapp"]));
        if let Some(url) = url {
            window = window.launched_with(url);
        }
        let t = Tester::mount_in(router.clone(), window);
        let mut app = Self { t };
        app.settle();
        app
    }

    fn settle(&mut self) {
        for _ in 0..10 {
            self.t.pump_for(FRAME);
        }
    }

    fn navigate(&mut self, op: NavigationOp) -> Result<(), NavigationRefused> {
        let applied = self.t.platform().navigate(NavigationIntent::new(op));
        self.settle();
        applied
    }
}

/// An application on `stack` whose guard is `guard`, asked nothing yet.
fn running(
    stack: Vec<AppRoute>,
    guard: impl Fn(&Navigation<'_, AppRoute>) -> Guard<AppRoute> + 'static,
) -> (App, Rc<PageLog>) {
    let page_log = Rc::new(PageLog::default());
    let guarded = move |navigation: &Navigation<'_, AppRoute>| {
        if navigation.cause() == NavigationCause::Restore {
            return Guard::Allow;
        }
        guard(navigation)
    };
    let app = App::open(
        None,
        &router(Home, &page_log, guarded).restore(Restore::new(stack)),
    );
    page_log.asked.take();
    (app, page_log)
}

/// Sends `Admin` and what is below it to the sign-in page.
fn signed_out(navigation: &Navigation<'_, AppRoute>) -> Guard<AppRoute> {
    match navigation.to() {
        Admin | Users => Guard::Redirect(Login),
        _ => Guard::Allow,
    }
}

// ============================================================================
// Edits
// ============================================================================

#[test]
fn a_guard_redirect_keeps_the_edits_kind() {
    let page = Page { n: 1 };
    let (mut app, page_log) = running(vec![Home, page.clone()], signed_out);
    let router = page_log.router();

    assert_eq!(router.push(Admin), Ok(()));
    app.settle();
    assert_eq!(
        page_log.stack(),
        [Home, page.clone(), Login],
        "Back returns"
    );
    assert_eq!(
        page_log.asked.take(),
        [
            (Some(page.clone()), Admin, NavigationCause::Push),
            (Some(page.clone()), Login, NavigationCause::Push),
        ]
    );

    assert_eq!(router.pop(), Ok(true));
    assert_eq!(page_log.asked(), [], "a pop adds nothing");
    assert_eq!(router.replace(Admin), Ok(()));
    app.settle();
    assert_eq!(page_log.stack(), [Home, Login], "the top alone is replaced");
    assert_eq!(
        page_log.asked.take(),
        [
            (Some(page.clone()), Admin, NavigationCause::Replace),
            (Some(page), Login, NavigationCause::Replace),
        ]
    );

    assert_eq!(router.go("/page/2"), Ok(()));
    assert_eq!(
        page_log.asked(),
        [Page { n: 2 }],
        "`Home` stays, and is not asked"
    );
    assert_eq!(router.go("/admin/users"), Ok(()));
    app.settle();
    assert_eq!(page_log.stack(), [Home, Login], "the redirect's own stack");
    assert!(
        !page_log.built.borrow().contains(&Admin),
        "nothing refused builds"
    );
}

#[test]
fn a_refused_push_leaves_the_stack_and_answers_refused() {
    let (mut app, page_log) = running(vec![Home, Page { n: 1 }], |navigation| {
        match navigation.to() {
            Admin => Guard::Refuse,
            _ => Guard::Allow,
        }
    });
    let router = page_log.router();
    let told = Rc::new(RefCell::new(0));
    let listening = {
        let told = Rc::clone(&told);
        flui_foundation::Listenable::listen(&router, Rc::new(move || *told.borrow_mut() += 1))
    };
    assert_eq!(router.push(Admin), Err(refused("/admin")));
    assert_eq!(
        router.push_for_result::<u32>(Admin).map(drop),
        Err(refused("/admin"))
    );
    assert_eq!(router.replace(Admin), Err(refused("/admin")));
    // The page below the location is the one refused.
    assert_eq!(router.go("/admin/users"), Err(refused("/admin")));
    app.settle();
    assert_eq!(page_log.stack(), [Home, Page { n: 1 }]);
    assert_eq!(*told.borrow(), 0, "a refused edit is not a change");
    assert!(!page_log.built.borrow().contains(&Admin));
    assert_eq!(
        refused("/admin").to_string(),
        "the Router's guard refuses /admin"
    );
    drop(listening);
}

#[test]
fn a_deep_link_is_guarded_entry_by_entry() {
    let (mut app, page_log) = running(vec![Home], |_| Guard::Allow);
    assert_eq!(app.navigate(NavigationOp::Go(path("/admin/users"))), Ok(()));
    let link = NavigationCause::Link;
    assert_eq!(
        page_log.asked.take(),
        [(Some(Home), Admin, link), (Some(Home), Users, link)]
    );
    assert_eq!(app.navigate(NavigationOp::Go(path("/admin"))), Ok(()));
    assert_eq!(page_log.asked(), [], "an edit that only takes entries off");
    assert_eq!(page_log.stack(), [Home, Admin]);
}

#[test]
fn a_refused_go_names_the_entry_and_one_that_stands_keeps_the_popup() {
    let page: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let (page_log, pages) = (Rc::new(PageLog::default()), Rc::clone(&page));
    let sees = Rc::clone(&page_log);
    let printed: Rc<RefCell<String>> = Rc::default();
    let prints = Rc::clone(&printed);
    let guarded = Router::new(Home, move |_: &AppRoute, ctx: &dyn BuildContext| {
        *sees.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        *pages.borrow_mut() = PageHandle::of(ctx);
        SizedBox::new(10.0, 10.0).boxed()
    })
    .guard(move |navigation| {
        *prints.borrow_mut() = format!("{navigation:?}");
        refusing(&[Users])(navigation)
    });
    let mut app = App::open(None, &guarded);
    let router = page_log.router();
    let home = page.borrow().clone().expect("the page was built");
    let popup = PopupRoute::<()>::new(|_, _, _| SizedBox::new(5.0, 5.0).boxed());
    let popup = home.push_popup(popup).expect("the page is current");
    app.settle();

    assert_eq!(router.go("/"), Ok(()));
    // `Home` stays, `Admin` is admitted, and `Users` is the one refused.
    assert_eq!(router.go("/admin/users"), Err(refused("/admin/users")));
    let expected = r#"Navigation { from: Some("/"), to: "/admin/users", cause: Go }"#;
    assert_eq!(*printed.borrow(), expected);
    app.settle();
    let mut popup = std::pin::pin!(popup);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(popup.as_mut().poll(&mut context).is_pending(), "it stays");
}

#[test]
fn a_go_redirect_guards_each_entry_its_target_adds() {
    let (mut app, page_log) = running(vec![Home], |navigation| match navigation.to() {
        Page { .. } => Guard::Redirect(Users),
        _ => Guard::Allow,
    });
    assert_eq!(page_log.router().go("/page/1"), Ok(()));
    app.settle();
    assert_eq!(page_log.asked(), [Page { n: 1 }, Admin, Users]);
    assert_eq!(page_log.stack(), [Home, Admin, Users]);
}

/// Sends each page to the next one, up to `last`.
fn to_the_next(last: u32) -> impl Fn(&Navigation<'_, AppRoute>) -> Guard<AppRoute> {
    move |navigation| match navigation.to() {
        Page { n } if *n < last => Guard::Redirect(Page { n: n + 1 }),
        _ => Guard::Allow,
    }
}

#[test]
fn a_redirect_chain_past_five_hops_is_a_loop() {
    let chain = looped([
        "/page/0", "/page/1", "/page/2", "/page/3", "/page/4", "/page/5", "/page/6",
    ]);
    for (last, answer, asked) in [(5, Ok(()), 6), (6, Err(chain), 6)] {
        let (mut app, page_log) = running(vec![Home], to_the_next(last));
        assert_eq!(
            page_log.router().push(Page { n: 0 }),
            answer,
            "a push, {last}"
        );
        assert_eq!(page_log.asked().len(), asked, "a push, {last}");
        app.settle();
        let grown = if answer.is_ok() { 2 } else { 1 };
        assert_eq!(page_log.stack().len(), grown, "a push, {last}");

        let (mut app, page_log) = running(vec![Home], to_the_next(last));
        assert_eq!(page_log.router().go("/page/0"), answer, "a go, {last}");
        assert_eq!(page_log.asked().len(), asked, "a go, {last}");
        app.settle();
        assert_eq!(page_log.stack().len(), grown, "a go, {last}");
    }
}

#[test]
fn a_redirect_back_to_a_visited_location_is_a_loop_at_once() {
    let (mut app, page_log) = running(vec![Home], |navigation| match navigation.to() {
        Admin => Guard::Redirect(Login),
        Login => Guard::Redirect(Admin),
        Page { .. } => Guard::Redirect(Page { n: 1 }),
        _ => Guard::Allow,
    });
    let router = page_log.router();
    let chain = looped(["/admin", "/login", "/admin"]);
    assert_eq!(
        chain.to_string(),
        "the Router's guard redirects in a loop: /admin -> /login -> /admin"
    );
    assert_eq!(router.push(Admin), Err(chain.clone()));
    assert_eq!(page_log.asked(), [Admin, Login]);
    assert_eq!(router.go("/admin"), Err(chain));
    assert_eq!(
        router.push(Page { n: 1 }),
        Err(looped(["/page/1", "/page/1"])),
        "a redirect to itself"
    );
    app.settle();
    assert_eq!(page_log.stack(), [Home]);
}

#[test]
fn an_edit_from_inside_the_guard_is_refused() {
    let edits = Rc::new(RefCell::new(Vec::new()));
    let page_log = Rc::new(PageLog::default());
    let guard = {
        let (edits, page_log) = (Rc::clone(&edits), Rc::clone(&page_log));
        move |navigation: &Navigation<'_, AppRoute>| {
            if navigation.cause() == NavigationCause::Push {
                let router = page_log.router();
                edits.borrow_mut().extend([
                    router.push(Login),
                    router.replace(Login),
                    router.go("/login"),
                    router.pop().map(drop),
                ]);
                assert_eq!(router.stack(), [Home, Admin], "its reads answer");
            }
            Guard::Allow
        }
    };
    let mut app = App::open(
        None,
        &router(Home, &page_log, guard).restore(Restore::new(vec![Home, Admin])),
    );
    assert_eq!(page_log.router().push(Users), Ok(()));
    app.settle();
    assert_eq!(page_log.stack(), [Home, Admin, Users]);
    let edits = edits.borrow();
    assert_eq!(edits.len(), 4);
    assert!(
        edits.iter().all(|edit| *edit == Err(RouterError::InGuard)),
        "{edits:?}"
    );
}

#[test]
fn a_guard_panic_leaves_the_stack_and_the_router_usable() {
    let (mut app, page_log) = running(vec![Home, Page { n: 1 }], |navigation| {
        assert!(*navigation.to() != Admin, "the guard fails");
        Guard::Allow
    });
    let router = page_log.router();
    let edits: [&dyn Fn(); 3] = [
        &|| drop(router.push(Admin)),
        &|| drop(router.replace(Admin)),
        &|| drop(router.go("/admin")),
    ];
    for edit in edits {
        assert!(flui_foundation::panic::catch(edit).is_err());
        assert_eq!(page_log.stack(), [Home, Page { n: 1 }]);
    }
    assert_eq!(router.push(Login), Ok(()), "the next edit is not `InGuard`");
    app.settle();
    assert_eq!(page_log.stack(), [Home, Page { n: 1 }, Login]);
    assert_eq!(app.navigate(NavigationOp::Pop), Ok(()), "nor busy");
}

#[test]
fn a_redirected_push_for_result_resolves_with_the_targets_value() {
    let (mut app, page_log) = running(vec![Home], signed_out);
    let router = page_log.router();
    let result = router
        .push_for_result::<u32>(Admin)
        .expect("the redirect is admitted");
    app.settle();
    assert_eq!(router.pop_with(7_u32), Ok(true));
    let mut result = std::pin::pin!(result);
    let mut poll = std::task::Context::from_waker(std::task::Waker::noop());
    assert_eq!(
        result.as_mut().poll(&mut poll),
        std::task::Poll::Ready(Some(7))
    );
}

#[test]
fn a_redirected_push_for_result_of_another_type_resolves_to_none() {
    let (mut app, page_log) = running(vec![Home], |navigation| match navigation.to() {
        Admin => Guard::Redirect(shop(ShopRoute::Front)),
        _ => Guard::Allow,
    });
    let router = page_log.router();
    let result = router
        .push_for_result::<u32>(Admin)
        .expect("the redirect is admitted");
    app.settle();
    assert_eq!(page_log.stack(), [Home, shop(ShopRoute::Front)]);
    assert!(
        matches!(router.pop_with(7_u32), Err(RouterError::ResultType { .. })),
        "the page there returns a bool"
    );
    assert_eq!(result.try_take(), None);
    assert_eq!(router.pop_with(true), Ok(true));
    app.settle();
    assert_eq!(page_log.stack(), [Home]);
    assert_eq!(result.try_take(), Some(None));
}

#[test]
fn a_value_a_redirected_push_does_not_await_may_navigate_as_it_drops() {
    let (mut app, page_log) = running(vec![Home], |navigation| match navigation.to() {
        Admin => Guard::Redirect(shop(ShopRoute::Gift)),
        _ => Guard::Allow,
    });
    let router = page_log.router();
    let result = router
        .push_for_result::<u32>(Admin)
        .expect("the redirect is admitted");
    app.settle();
    let value = OnDrop(Some(Box::new({
        let router = router.clone();
        move || router.push(Login).expect("a value that drops may navigate")
    })));
    let (popped, log) = log_capture::capture(|| router.pop_with(value));
    assert_eq!(popped, Ok(true));
    assert_eq!(
        log.count_containing("wrong type"),
        0,
        "the page returns that type: {log}"
    );
    app.settle();
    assert_eq!(page_log.stack(), [Home, Login]);
    assert_eq!(result.try_take(), Some(None));
}

#[test]
fn guard_map_wraps_a_child_redirect() {
    fn shop_guard(route: &ShopRoute) -> Guard<ShopRoute> {
        match route {
            ShopRoute::Vip => Guard::Redirect(ShopRoute::Front),
            ShopRoute::Closed => Guard::Refuse,
            ShopRoute::Front | ShopRoute::Gift => Guard::Allow,
        }
    }
    let (mut app, page_log) = running(vec![Home], |navigation| match navigation.to() {
        AppRoute::Shop(route) => shop_guard(route).map(shop),
        _ => Guard::Allow,
    });
    let router = page_log.router();
    assert_eq!(router.push(shop(ShopRoute::Vip)), Ok(()));
    app.settle();
    assert_eq!(page_log.stack(), [Home, shop(ShopRoute::Front)]);
    assert_eq!(
        router.push(shop(ShopRoute::Closed)),
        Err(refused("/shop/closed"))
    );
    // The handle of the run asks the Router's guard too.
    let run = page_log.shop.borrow().clone().expect("the shop was built");
    assert_eq!(run.push(ShopRoute::Closed), Err(refused("/shop/closed")));
    assert_eq!(run.replace(ShopRoute::Closed), Err(refused("/shop/closed")));
    assert_eq!(run.go("/closed"), Err(refused("/shop/closed")));
    assert_eq!(page_log.stack(), [Home, shop(ShopRoute::Front)]);
}

#[test]
fn a_redirect_out_of_a_run_leaves_the_run() {
    type Edit = fn(&RouterHandle<ShopRoute>) -> Result<(), RouterError>;
    let front = || shop(ShopRoute::Front);
    let cases: [(&str, Edit, Vec<AppRoute>); 3] = [
        (
            "push",
            |run| run.push(ShopRoute::Vip),
            vec![Home, front(), Login],
        ),
        (
            "replace",
            |run| run.replace(ShopRoute::Vip),
            vec![Home, Login],
        ),
        ("go", |run| run.go("/vip"), vec![Home, Login]),
    ];
    for (name, edit, expected) in cases {
        let (mut app, page_log) =
            running(vec![Home, front()], |navigation| match navigation.to() {
                AppRoute::Shop(route) if **route == ShopRoute::Vip => Guard::Redirect(Login),
                _ => Guard::Allow,
            });
        let run = page_log.shop.borrow().clone().expect("the shop was built");
        assert_eq!(edit(&run), Ok(()), "{name}");
        app.settle();
        assert_eq!(page_log.stack(), expected, "{name}");
    }
}

/// Runs its action on the first pop it hears of.
struct Leaves(RefCell<Option<Box<dyn FnOnce()>>>);

impl NavigatorObserver for Leaves {
    fn did_pop(&self, _route: RouteId, _previous: Option<RouteId>) {
        let leave = self.0.take();
        if let Some(leave) = leave {
            leave();
        }
    }
}

#[test]
fn a_go_puts_back_an_entry_its_guard_popped() {
    let page_1 = Page { n: 1 };
    let page_log = Rc::new(PageLog::default());
    let page: Rc<RefCell<Option<(PageHandle, NavigatorHandle)>>> = Rc::default();
    let pops: Rc<RefCell<Option<NavigatorHandle>>> = Rc::default();
    let (pages, sees, guard_pops) = (Rc::clone(&page), Rc::clone(&page_log), Rc::clone(&pops));
    let guarded = Router::new(Home, move |route: &AppRoute, ctx: &dyn BuildContext| {
        *sees.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        if matches!(route, Page { .. }) {
            *pages.borrow_mut() = PageHandle::of(ctx).zip(NavigatorHandle::maybe_of(ctx));
        }
        SizedBox::new(10.0, 10.0).boxed()
    })
    .restore(Restore::new(vec![Home, Admin, Users, page_1]))
    .guard(move |navigation| {
        let navigator = (*navigation.to() == Users).then(|| guard_pops.take());
        if let Some(navigator) = navigator.flatten() {
            assert!(navigator.pop(), "`Admin` leaves");
        }
        Guard::Allow
    });
    let mut app = App::open(None, &guarded);
    let router = page_log.router();
    let (top, navigator) = page.borrow().clone().expect("the page was built");
    let popup = PopupRoute::<()>::new(|_, _, _| SizedBox::new(5.0, 5.0).boxed());
    let popup = top.push_popup(popup).expect("the page is current");
    app.settle();
    // `Users` leaves as the popup is dismissed, so the edit asks about it, and
    // the guard then pops the page below it.
    let leaving = router.clone();
    let popped = navigator.clone();
    navigator.add_observer(Rc::new(Leaves(RefCell::new(Some(Box::new(move || {
        assert_eq!(leaving.go("/admin"), Ok(()));
        pops.replace(Some(popped));
    }))))));
    assert_eq!(router.go("/admin/users"), Ok(()));
    app.settle();
    assert_eq!(page_log.stack(), [Home, Admin, Users]);
    drop(popup);
}

#[test]
fn an_entry_a_popups_observer_took_out_is_guarded_when_the_go_adds_it_again() {
    let page_1 = Page { n: 1 };
    for (sign_out, location, answer, asked, stack) in [
        (false, "/admin", Err(refused("/admin")), vec![Admin], Home),
        // The page is admitted before the popup goes, and not asked about
        // again when the root it stood on is left out.
        (
            true,
            "/page/1",
            Ok(()),
            vec![page_1.clone(), Login, Home],
            page_1,
        ),
    ] {
        let page_log = Rc::new(PageLog::default());
        let page: Rc<RefCell<Option<(PageHandle, NavigatorHandle)>>> = Rc::default();
        let (pages, sees, asks) = (Rc::clone(&page), Rc::clone(&page_log), Rc::clone(&page_log));
        let guarded = Router::new(Home, move |route: &AppRoute, ctx: &dyn BuildContext| {
            *sees.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            if *route == Users {
                *pages.borrow_mut() = PageHandle::of(ctx).zip(NavigatorHandle::maybe_of(ctx));
            }
            SizedBox::new(10.0, 10.0).boxed()
        })
        .restore(Restore::new(vec![Home, Admin, Users]))
        .guard(move |navigation| {
            if navigation.cause() == NavigationCause::Restore {
                return Guard::Allow;
            }
            let to = navigation.to().clone();
            let refuse = [Home, Admin].contains(&to);
            let ask = (navigation.from().cloned(), to, navigation.cause());
            asks.asked.borrow_mut().push(ask);
            if refuse { Guard::Refuse } else { Guard::Allow }
        });
        let mut app = App::open(None, &guarded);
        let router = page_log.router();
        let (users, navigator) = page.borrow().clone().expect("the page was built");
        let popup = users
            .push_popup(PopupRoute::<()>::new(|_, _, _| {
                SizedBox::new(5.0, 5.0).boxed()
            }))
            .expect("the page is current");
        app.settle();
        // The entries the edit begins over stay until dismissing the popup
        // takes them out.
        let leaving = router.clone();
        navigator.add_observer(Rc::new(Leaves(RefCell::new(Some(Box::new(move || {
            assert_eq!(leaving.go("/"), Ok(()));
            if sign_out {
                assert_eq!(leaving.replace(Login), Ok(()));
            }
        }))))));

        assert_eq!(router.go(location), answer);
        assert_eq!(page_log.asked(), asked, "{location}");
        app.settle();
        assert_eq!(page_log.stack(), [stack], "{location}");
        drop(popup);
    }
}

/// Allocations of a push on `Home`, with `guard` or none.
fn push_allocations(guarded: bool) -> u64 {
    let page_log = Rc::new(PageLog::default());
    let pages = Rc::clone(&page_log);
    let router = Router::new(Home, move |_: &AppRoute, ctx: &dyn BuildContext| {
        *pages.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        SizedBox::new(10.0, 10.0).boxed()
    });
    let router = if guarded {
        router.guard(|navigation| match navigation.to() {
            Admin => Guard::Refuse,
            _ => Guard::Allow,
        })
    } else {
        router
    };
    let mut app = App::open(None, &router);
    let handle = page_log.router();
    let (counts, pushed) = HeapCounts::during(|| handle.push(Login));
    assert_eq!(pushed, Ok(()));
    app.settle();
    counts.allocations
}

#[test]
fn perf_a_guarded_push_allocates_what_an_unguarded_one_does() {
    assert!(CountingAllocator::is_installed());
    assert_eq!(push_allocations(true), push_allocations(false));
}

// ============================================================================
// Opening
// ============================================================================

/// Refuses each of `routes`.
fn refusing(
    routes: &'static [AppRoute],
) -> impl Fn(&Navigation<'_, AppRoute>) -> Guard<AppRoute> + 'static {
    move |navigation| {
        if routes.contains(navigation.to()) {
            Guard::Refuse
        } else {
            Guard::Allow
        }
    }
}

#[test]
fn a_cold_link_and_a_restored_stack_are_guarded() {
    let restored = || Restore::new(vec![Home, Admin, Users]);
    for (url, restore, cause, asked) in [
        (
            Some("myapp:///admin"),
            None,
            NavigationCause::Link,
            vec![Home, Admin],
        ),
        (
            None,
            Some(restored()),
            NavigationCause::Restore,
            vec![Home, Admin],
        ),
        (None, None, NavigationCause::Floor, vec![Home, Admin]),
    ] {
        let page_log = Rc::new(PageLog::default());
        let mut guarded = router(Admin, &page_log, signed_out);
        if let Some(restore) = restore {
            guarded = guarded.restore(restore);
        }
        let _app = App::open(url, &guarded);
        assert_eq!(page_log.stack(), [Home, Login], "{cause:?}");
        // The page that redirects, then the target's own stack.
        let expected: Vec<_> = [asked, vec![Home, Login]]
            .concat()
            .into_iter()
            .map(|to| (None, to, cause))
            .collect();
        assert_eq!(page_log.asked.take(), expected, "{cause:?}");
        assert!(!page_log.built.borrow().contains(&Admin), "{cause:?}");
    }
}

#[test]
fn a_refused_entry_of_a_cold_link_cuts_it_below() {
    let page_log = Rc::new(PageLog::default());
    let guarded = router(Page { n: 1 }, &page_log, refusing(&[Admin]));
    let _app = App::open(Some("myapp:///admin/users"), &guarded);
    assert_eq!(page_log.stack(), [Home]);
    assert_eq!(
        page_log.asked(),
        [Home, Admin],
        "nor is the page above asked"
    );
    assert!(page_log.built.borrow().iter().all(|route| *route == Home));
}

#[test]
fn a_refused_cold_link_opens_the_floor() {
    // Its bottom page is refused, or its redirects loop.
    for looping in [false, true] {
        let page_log = Rc::new(PageLog::default());
        let guarded = router(
            Page { n: 1 },
            &page_log,
            move |navigation| match navigation.cause() {
                NavigationCause::Link if looping => Guard::Redirect(Home),
                NavigationCause::Link => Guard::Refuse,
                _ => Guard::Allow,
            },
        );
        let (app, log) = log_capture::capture(|| App::open(Some("myapp:///"), &guarded));
        assert_eq!(
            page_log.stack(),
            [Home, Page { n: 1 }],
            "looping: {looping}"
        );
        assert_eq!(page_log.asked(), [Home, Home, Page { n: 1 }]);
        let warned = log.count_containing("redirects the location it opens at in a loop");
        assert_eq!(warned, usize::from(looping), "{log}");
        assert_eq!(log.count_containing(VACANT), 0, "{log}");
        drop(app);
    }
}

#[test]
fn a_refused_restored_bottom_opens_the_floor() {
    let page_log = Rc::new(PageLog::default());
    let guarded =
        router(Home, &page_log, refusing(&[Admin])).restore(Restore::new(vec![Admin, Users]));
    let _app = App::open(None, &guarded);
    assert_eq!(page_log.stack(), [Home]);
    assert_eq!(page_log.asked(), [Admin, Home]);
}

#[test]
fn a_refused_floor_leaves_no_entry_and_is_reported() {
    for url in [None, Some("myapp:///admin")] {
        let page_log = Rc::new(PageLog::default());
        let guarded = router(Home, &page_log, refusing(&[Home, Admin]));
        let (mut app, log) = log_capture::capture(|| App::open(url, &guarded));
        assert_eq!(log.count_containing(VACANT), 1, "{log}");
        if url.is_none() {
            assert_eq!(log.count_containing("refuses /"), 1, "{log}");
        }
        // The floor is asked about once, whatever opened first.
        let link: &[AppRoute] = if url.is_some() { &[Home, Admin] } else { &[] };
        assert_eq!(page_log.asked(), [link, &[Home]].concat());
        assert!(
            page_log.built.borrow().is_empty(),
            "no entry's page is built"
        );
        assert_eq!(
            app.navigate(NavigationOp::Pop),
            Err(NavigationRefused::NothingToPop)
        );
        assert_eq!(
            app.navigate(NavigationOp::Push(path("/admin"))),
            Err(NavigationRefused::Refused(path("/admin")))
        );
        assert!(page_log.built.borrow().is_empty());
    }
}

#[test]
fn a_floor_whose_guard_loops_leaves_the_router_vacant() {
    let page_log = Rc::new(PageLog::default());
    let guarded = router(Home, &page_log, |_| Guard::Redirect(Home));
    let (_app, log) = log_capture::capture(|| App::open(None, &guarded));
    assert_eq!(page_log.asked(), [Home], "one call");
    assert_eq!(log.count_containing(VACANT), 1, "{log}");
    assert_eq!(log.count_containing("in a loop: / -> /"), 1, "{log}");
    assert!(page_log.built.borrow().is_empty());
}

#[test]
fn an_admitted_push_replaces_the_blank_page() {
    let users = path("/admin/users");
    for (op, expected) in [
        (NavigationOp::Push(users.clone()), vec![Users]),
        (NavigationOp::Replace(users), vec![Users]),
        (
            NavigationOp::Go(path("/shop")),
            vec![shop(ShopRoute::Front)],
        ),
        (
            NavigationOp::Push(path("/shop/vip")),
            vec![shop(ShopRoute::Vip)],
        ),
    ] {
        let page_log = Rc::new(PageLog::default());
        let guarded = router(Home, &page_log, |navigation| match navigation.to() {
            Home if navigation.cause() == NavigationCause::Floor => Guard::Refuse,
            _ => Guard::Allow,
        });
        let mut app = App::open(None, &guarded);
        page_log.asked.take();
        assert_eq!(app.navigate(op.clone()), Ok(()), "{op:?}");
        let asked = page_log.asked.take();
        assert!(asked.iter().all(|(from, _, _)| from.is_none()), "{asked:?}");
        let mut expected = expected;
        if matches!(op, NavigationOp::Go(_)) {
            expected.insert(0, Home);
        }
        assert_eq!(page_log.stack(), expected, "{op:?}");
        let router = page_log.router();
        assert_eq!(router.can_pop(), expected.len() > 1, "{op:?}");
        assert_eq!(router.push(Login), Ok(()));
        app.settle();
        assert_eq!(app.navigate(NavigationOp::Pop), Ok(()), "{op:?}");
        while router.can_pop() {
            assert_eq!(app.navigate(NavigationOp::Pop), Ok(()), "{op:?}");
        }
        assert_eq!(
            app.navigate(NavigationOp::Pop),
            Err(NavigationRefused::NothingToPop),
            "{op:?}: the blank page is gone"
        );
        assert_eq!(router.location(), expected.first().map(Routable::to_path));
    }
}

#[test]
fn a_refused_nest_floor_reports_no_missing_outlet() {
    let page_log = Rc::new(PageLog::default());
    let guarded = router(shop(ShopRoute::Front), &page_log, |_| Guard::Refuse);
    let (_app, log) = log_capture::capture(|| App::open(None, &guarded));
    assert_eq!(log.count_containing(VACANT), 1, "{log}");
    assert_eq!(log.count_containing("mounted no `Outlet<"), 0, "{log}");
}

#[test]
fn a_rebuilt_router_asks_its_new_guard() {
    let page_log = Rc::new(PageLog::default());
    let rebuild = Rc::new(ValueNotifier::new(()));
    let rebuilt = Rc::new(Cell::new(false));
    let changed = Rc::clone(&rebuilt);
    let routers = Rc::clone(&page_log);
    let view = ValueListenableBuilder::new(
        Rc::clone(&rebuild) as Rc<dyn ValueListenable<()>>,
        move |_ctx, (), _child| {
            let refused: &[AppRoute] = if changed.get() { &[Login] } else { &[Admin] };
            router(Home, &routers, refusing(refused)).boxed()
        },
    );
    let mut app = App::open(None, &view);
    let handle = page_log.router();
    assert_eq!(handle.push(Admin), Err(refused("/admin")));
    rebuilt.set(true);
    rebuild.notify();
    app.settle();
    assert_eq!(handle.push(Admin), Ok(()));
    assert_eq!(handle.push(Login), Err(refused("/login")));
    app.settle();
    assert_eq!(page_log.stack(), [Home, Admin]);
}

#[test]
fn an_intent_the_guard_refuses_is_refused() {
    let (mut app, page_log) = running(vec![Home], |navigation| match navigation.to() {
        Admin => Guard::Refuse,
        Login => Guard::Redirect(Login),
        _ => Guard::Allow,
    });
    let refused = NavigationRefused::Refused(path("/admin"));
    for op in [
        NavigationOp::Push(path("/admin")),
        NavigationOp::Replace(path("/admin")),
        NavigationOp::Go(path("/admin/users")),
    ] {
        assert_eq!(app.navigate(op.clone()), Err(refused.clone()), "{op:?}");
    }
    assert_eq!(
        app.t.platform().open_url("myapp:///admin"),
        Err(OpenUrlRefused::Navigation(refused))
    );
    assert_eq!(
        app.navigate(NavigationOp::Push(path("/login"))),
        Err(NavigationRefused::RedirectLoop(vec![
            path("/login"),
            path("/login")
        ]))
    );
    assert_eq!(page_log.stack(), [Home]);
}

/// Sends every page but the sign-in to it, the root included.
fn only_login(navigation: &Navigation<'_, AppRoute>) -> Guard<AppRoute> {
    match navigation.to() {
        Login => Guard::Allow,
        _ => Guard::Redirect(Login),
    }
}

#[test]
fn a_guard_that_protects_the_root_opens_the_page_it_redirects_to_alone() {
    for (floor, url, restore) in [
        (Home, None, None),
        (Home, Some("myapp:///"), None),
        (Home, Some("myapp:///admin/users"), None),
        (Home, Some("myapp:///login"), None),
        (Home, None, Some(vec![Home, Admin])),
        (Login, None, None),
    ] {
        let page_log = Rc::new(PageLog::default());
        let mut guarded = router(floor.clone(), &page_log, only_login);
        if let Some(stack) = &restore {
            guarded = guarded.restore(Restore::new(stack.clone()));
        }
        let (mut app, log) = log_capture::capture(|| App::open(url, &guarded));
        let case = format!("{floor:?} {url:?} {restore:?}");
        assert_eq!(page_log.stack(), [Login], "{case}");
        assert_eq!(log.count_containing("loop"), 0, "{case}: {log}");
        assert_eq!(log.count_containing(VACANT), 0, "{case}: {log}");
        assert!(!page_log.built.borrow().contains(&Home), "{case}");

        // The same of a navigation once it runs.
        for op in ["/", "/admin/users", "/login"] {
            let applied = app.navigate(NavigationOp::Go(path(op)));
            assert_eq!(applied, Ok(()), "{case}, then {op}");
            assert_eq!(page_log.stack(), [Login], "{case}, then {op}");
        }
    }
}

#[test]
fn a_root_that_is_refused_leaves_the_pages_above_it_to_the_guard() {
    let page_log = Rc::new(PageLog::default());
    let guarded = router(Page { n: 1 }, &page_log, refusing(&[Home, Admin]));
    let mut app = App::open(None, &guarded);
    assert_eq!(page_log.stack(), [Page { n: 1 }]);
    // `Admin` is no root: what is above it is not opened without it.
    let go = NavigationOp::Go(path("/admin/users"));
    let refused = NavigationRefused::Refused(path("/admin"));
    assert_eq!(app.navigate(go), Err(refused));
    assert_eq!(page_log.stack(), [Page { n: 1 }]);
    let root = NavigationRefused::Refused(path("/"));
    assert_eq!(app.navigate(NavigationOp::Go(path("/"))), Err(root));
    assert_eq!(app.navigate(NavigationOp::Go(path("/login"))), Ok(()));
    assert_eq!(page_log.stack(), [Login]);
}

#[test]
fn a_root_with_a_query_is_the_root() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Tabbed {
        #[route("/")]
        Home {
            #[query]
            tab: Option<u32>,
        },
        #[route("/list")]
        List,
    }
    let app: Rc<RefCell<Option<RouterHandle<Tabbed>>>> = Rc::default();
    let handle = Rc::clone(&app);
    let router = Router::new(
        Tabbed::Home { tab: None },
        move |_: &Tabbed, ctx: &dyn BuildContext| {
            *handle.borrow_mut() = Router::<Tabbed>::of(ctx).ok();
            SizedBox::new(10.0, 10.0).boxed()
        },
    )
    .restore(Restore::new(vec![
        Tabbed::Home { tab: Some(2) },
        Tabbed::List,
    ]))
    .guard(|navigation| match navigation.to() {
        Tabbed::Home { .. } => Guard::Refuse,
        Tabbed::List => Guard::Allow,
    });
    let _app = App::open(None, &router);
    let handle = app.borrow().clone().expect("a page was built");
    assert_eq!(handle.stack(), [Tabbed::List]);
}

#[test]
fn a_redirect_from_a_run_leaves_the_root_out() {
    let (mut app, page_log) = running(vec![shop(ShopRoute::Front)], |navigation| match navigation
        .to()
    {
        Login => Guard::Allow,
        _ => Guard::Redirect(Login),
    });
    let shop = page_log
        .shop
        .borrow()
        .clone()
        .expect("the outlet built a page");
    assert_eq!(shop.go("/vip"), Ok(()));
    app.settle();
    assert_eq!(page_log.stack(), [Login]);
}

#[test]
fn a_vacant_router_answers_no_location_and_takes_a_handles_push() {
    /// Keeps the handle of the Router whose pages it wraps.
    struct Finds(Rc<PageLog>);
    impl PageTransitionBuilder for Finds {
        fn duration(&self) -> Duration {
            Duration::from_millis(100)
        }

        fn build(
            &self,
            ctx: &dyn BuildContext,
            _primary: &RouteAnimation,
            _secondary: &RouteAnimation,
            child: BoxedView,
        ) -> BoxedView {
            *self.0.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            child
        }
    }
    let page_log = Rc::new(PageLog::default());
    let guarded = router(Home, &page_log, refusing(&[Home]));
    let view = PageTransitions::new(guarded).page(Rc::new(Finds(Rc::clone(&page_log))));
    let mut app = App::open(None, &view);
    let router = page_log.router();
    assert_eq!(router.stack(), []);
    assert_eq!(router.location(), None);
    assert_eq!(router.current(), None);
    assert!(!router.can_pop());
    assert_eq!(router.pop(), Ok(false));
    assert_eq!(router.push(Home), Err(refused("/")));
    assert_eq!(router.location(), None);

    let result = router.push_for_result::<u32>(Login).expect("admitted");
    app.settle();
    assert_eq!(router.location(), Some(path("/login")));
    assert_eq!(router.current(), Some(Login));
    assert_eq!(router.pop(), Ok(false), "it is the last page");
    assert_eq!(router.replace(Admin), Ok(()));
    app.settle();
    let mut result = std::pin::pin!(result);
    let mut poll = std::task::Context::from_waker(std::task::Waker::noop());
    assert_eq!(
        result.as_mut().poll(&mut poll),
        std::task::Poll::Ready(None),
        "the push has a result of its own"
    );
}

#[test]
fn an_unmounted_router_lets_go_of_what_its_application_gave_it() {
    let given: [Rc<()>; 4] = std::array::from_fn(|_| Rc::new(()));
    let released = given.each_ref().map(Rc::downgrade);
    let [in_page, in_transitions, in_hook, in_guard] = given;
    let handle = Rc::new(RefCell::new(None));
    let keeps = Rc::clone(&handle);
    let router = Router::new(Home, move |_: &AppRoute, ctx: &dyn BuildContext| {
        assert_eq!(*in_page, (), "captured");
        *keeps.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        SizedBox::new(10.0, 10.0).boxed()
    })
    .transitions(move |_, _, _, page| {
        assert_eq!(*in_transitions, (), "captured");
        page
    })
    .on_unknown(move |_| assert_eq!(*in_hook, (), "captured"))
    .guard(move |_| {
        assert_eq!(*in_guard, (), "captured");
        Guard::Allow
    });
    let shown = Rc::new(Cell::new(true));
    let rebuild = Rc::new(ValueNotifier::new(()));
    let mounted = RefCell::new(Some(router));
    let shows = Rc::clone(&shown);
    let view = ValueListenableBuilder::new(
        Rc::clone(&rebuild) as Rc<dyn ValueListenable<()>>,
        move |_ctx, (), _child| {
            if shows.get() {
                mounted.borrow().clone().expect("the Router").boxed()
            } else {
                drop(mounted.take());
                SizedBox::new(1.0, 1.0).boxed()
            }
        },
    );
    let mut app = App::open(None, &view);
    let handle = handle.borrow().clone().expect("the page was built");
    shown.set(false);
    rebuild.notify();
    app.settle();
    assert_eq!(handle.push(Login), Err(RouterError::Disposed));
    assert_eq!(
        released.map(|given| given.strong_count()),
        [0; 4],
        "the handle keeps the page function, the transitions, the hook or the guard"
    );
}
