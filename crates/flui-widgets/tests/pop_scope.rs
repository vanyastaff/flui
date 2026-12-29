//! What a `PopScope<T>` hears of the page it is on (ADR-0443 §6): the value
//! the page leaves with, before whoever awaits the page's result.

use std::cell::{Cell, RefCell};
use std::future::Future as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use flui_foundation::panic::payload_text;
use flui_testing::log_capture;
use flui_testing::scenario::Tester;
use flui_widgets::__test_access::{LocalHistoryHandle, NavigatorHandle};
use flui_widgets::prelude::*;
use flui_widgets::{
    Nested, Outlet, PageHandle, PopOutcome, PopScope, PopupRoute, Restore, RouteResult,
    RouterError, SizedBox,
};

#[path = "pop_scope/maybe_pop_with.rs"]
mod maybe_pop_with;

use Site::{Home, Login, Picker};

#[derive(Routable, Debug, Clone, PartialEq)]
enum Site {
    #[route("/")]
    Home,
    #[route("/login")]
    Login,
    #[route("/picker", returns = u32)]
    Picker,
    #[nest("/shop")]
    Shop(Nested<Shop>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Shop {
    #[route("/", returns = u32)]
    Colours,
    #[route("/sold", returns = bool)]
    Sold,
    #[nest("/shelf")]
    Shelf(Nested<Shelf>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Shelf {
    #[route("/", returns = u32)]
    Top,
}

/// The page of the shop's first entry, alone in its run.
fn shop() -> Site {
    Site::Shop(Nested::new(Shop::Colours))
}

/// A page in a run inside the shop's: two shells over it.
fn shelf() -> Site {
    Site::Shop(Nested::new(Shop::Shelf(Nested::new(Shelf::Top))))
}

/// What a scope heard: which scope it is, the outcome, the value, and whether
/// the page's result had completed by then.
type Heard = (&'static str, PopOutcome, Option<u32>, bool);

const fn popped(scope: &'static str, value: Option<u32>) -> Heard {
    (scope, PopOutcome::Popped, value, false)
}

const fn refused(scope: &'static str) -> Heard {
    (scope, PopOutcome::Refused, None, false)
}

/// The application under test, and what its scopes heard.
#[derive(Default)]
struct App {
    router: RefCell<Option<RouterHandle<Site>>>,
    /// The page built last on the outer navigator, `Home` only when alone.
    page: RefCell<Option<PageHandle>>,
    navigator: RefCell<Option<NavigatorHandle>>,
    result: RefCell<Option<RouteResult<u32>>>,
    /// The page an `Outlet` built last, and the popup built last.
    inner: RefCell<Option<PageHandle>>,
    popup: RefCell<Option<PageHandle>>,
    /// The history of `page`.
    own: RefCell<Option<LocalHistoryHandle>>,
    heard: RefCell<Vec<Heard>>,
    /// Runs once, in the first scope that hears a pop.
    on_pop: RefCell<Option<Box<dyn FnOnce()>>>,
    /// The scope that vetoes.
    vetoes: Cell<Option<&'static str>>,
}

impl App {
    /// A scope named `name` around `child`.
    fn hears(self: &Rc<Self>, name: &'static str, child: impl IntoView) -> PopScope<u32> {
        let app = Rc::clone(self);
        PopScope::returning(child)
            .can_pop(self.vetoes.get() != Some(name))
            .on_pop_invoked(move |_ctx, pop| {
                let done = app
                    .result
                    .borrow()
                    .as_ref()
                    .is_some_and(RouteResult::is_completed);
                let heard = (name, pop.outcome(), pop.result().copied(), done);
                app.heard.borrow_mut().push(heard);
                let on_pop = app.on_pop.take();
                if let Some(on_pop) = on_pop {
                    on_pop();
                }
            })
    }

    fn router(&self) -> RouterHandle<Site> {
        self.router.borrow().clone().expect("a page was built")
    }

    /// The navigator of the page built last on the outer one.
    fn navigator(&self) -> NavigatorHandle {
        self.navigator.borrow().clone().expect("a page was built")
    }

    fn take_heard(&self) -> Vec<Heard> {
        self.heard.take()
    }

    fn value(&self) -> Poll<Option<u32>> {
        match self.result.borrow().as_ref().expect("awaited").try_take() {
            Some(value) => Poll::Ready(value),
            None => Poll::Pending,
        }
    }
}

fn settle(t: &mut Tester) {
    t.pump_for(Duration::from_millis(500));
}

/// `stack`, whose pages but `Home` hold `app`'s scopes: "outer" around the page
/// and "inner" inside it, or one around each shell and one around the page.
fn open(app: &Rc<App>, stack: Vec<Site>) -> Tester {
    let pages = Rc::clone(app);
    let router = Router::new(Home, move |route: &Site, ctx: &dyn BuildContext| {
        *pages.router.borrow_mut() = Router::<Site>::of(ctx).ok();
        // `Home` builds again when it is covered.
        if *route != Home || pages.page.borrow().is_none() {
            *pages.page.borrow_mut() = PageHandle::of(ctx);
            *pages.own.borrow_mut() = LocalHistoryHandle::maybe_of(ctx);
        }
        *pages.navigator.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        let square = SizedBox::new(10.0, 10.0);
        match route {
            Home => square.boxed(),
            Login | Picker => pages.hears("outer", pages.hears("inner", square)).boxed(),
            Site::Shop(_) => {
                let shelves = Rc::clone(&pages);
                let run = Outlet::new(move |route: &Shop, ctx: &dyn BuildContext| {
                    *shelves.inner.borrow_mut() = PageHandle::of(ctx);
                    let square = SizedBox::new(10.0, 10.0);
                    if !matches!(route, Shop::Shelf(_)) {
                        return shelves.hears("inner", square).boxed();
                    }
                    let page = Rc::clone(&shelves);
                    let run = Outlet::new(move |_: &Shelf, ctx: &dyn BuildContext| {
                        *page.inner.borrow_mut() = PageHandle::of(ctx);
                        page.hears("inner", SizedBox::new(10.0, 10.0)).boxed()
                    });
                    shelves.hears("shelf", run).boxed()
                });
                pages.hears("outer", run).boxed()
            }
        }
    })
    .restore(Restore::new(stack));
    let mut t = Tester::mount(router);
    settle(&mut t);
    t
}

/// `[Home]` with `route` pushed over it for a result.
fn open_over(route: Site) -> (Tester, Rc<App>) {
    let app = Rc::new(App::default());
    let mut t = open(&app, vec![Home]);
    push(&mut t, &app, route);
    (t, app)
}

fn push(t: &mut Tester, app: &App, route: Site) {
    let result = app.router().push_for_result(route).expect("the push");
    *app.result.borrow_mut() = Some(result);
    settle(t);
}

/// `[Home]` with a popup over it that holds `app`'s two scopes.
fn open_popup() -> (Tester, Rc<App>) {
    let app = Rc::new(App::default());
    let mut t = open(&app, vec![Home]);
    push_popup(&mut t, &app);
    (t, app)
}

fn push_popup(t: &mut Tester, app: &Rc<App>) {
    let scopes = Rc::clone(app);
    let popup = PopupRoute::<u32>::new(move |ctx, _, _| {
        *scopes.popup.borrow_mut() = PageHandle::of(ctx);
        scopes
            .hears("outer", scopes.hears("inner", SizedBox::new(10.0, 10.0)))
            .boxed()
    });
    let page = app.page.borrow().clone().expect("a page was built");
    *app.result.borrow_mut() = Some(page.push_popup(popup).expect("the page is current"));
    settle(t);
}

/// What the scopes of `route` hear of a pop with `value`: a page's in the order
/// they mount, a shell's after those of the page inside it.
fn scopes_of(route: &Site, value: Option<u32>) -> Vec<Heard> {
    let names: &[&str] = match route {
        _ if *route == shelf() => &["inner", "shelf", "outer"],
        Site::Shop(_) => &["inner", "outer"],
        _ => &["outer", "inner"],
    };
    names.iter().map(|name| popped(name, value)).collect()
}

#[test]
fn a_pop_scope_hears_the_value_the_page_pops_with() {
    for route in [Picker, shop(), shelf()] {
        let (mut t, app) = open_over(route.clone());
        assert_eq!(app.router().pop_with(7_u32), Ok(true));
        assert_eq!(app.take_heard(), scopes_of(&route, Some(7)), "{route:?}");
        assert_eq!(app.value(), Poll::Ready(Some(7)), "{route:?}");
        settle(&mut t);

        push(&mut t, &app, route.clone());
        assert_eq!(app.router().pop(), Ok(true));
        assert_eq!(app.take_heard(), scopes_of(&route, None), "{route:?}");
        assert_eq!(app.value(), Poll::Ready(None));
    }
}

#[test]
fn a_pop_scope_hears_the_value_its_popup_pops_with() {
    let (_t, app) = open_popup();
    assert_eq!(app.router().pop_with(7_u32), Ok(true));
    let heard = [popped("outer", Some(7)), popped("inner", Some(7))];
    assert_eq!(app.take_heard(), heard);
    assert_eq!(app.value(), Poll::Ready(Some(7)));
}

#[test]
fn a_shells_veto_is_heard_by_the_page_inside_it() {
    let app = Rc::new(App::default());
    app.vetoes.set(Some("outer"));
    let _t = open(&app, vec![Home, shop()]);
    assert!(app.navigator().maybe_pop(), "the veto handles the Back");
    assert_eq!(app.take_heard(), [refused("inner"), refused("outer")]);
    assert_eq!(app.router().stack(), [Home, shop()]);
}

/// The scopes that hear a pop with no value, in order.
fn left(names: &[&'static str]) -> Vec<Heard> {
    names.iter().map(|name| popped(name, None)).collect()
}

/// Red-check: the shell that leaves is told alone.
/// ```diff
/// src/router/placement.rs
/// -         let slots = self.keep_pages_inside(old, &released);
/// +         let slots = self.keep_pages_inside(&[], &released);
/// ```
#[test]
fn a_go_that_takes_a_whole_run_off_tells_the_scopes_of_its_pages() {
    let sold = Site::Shop(Nested::new(Shop::Sold));
    let cases: [(&str, Vec<Site>, &str, &[&'static str]); 5] = [
        (
            "pages of no run",
            vec![Home, Login, Picker],
            "/",
            &["outer", "inner", "outer", "inner"],
        ),
        (
            "a run of two pages",
            vec![Home, shop(), sold.clone()],
            "/",
            &["inner", "inner", "outer"],
        ),
        (
            "a run between two pages of another",
            vec![Home, shop(), shelf(), sold],
            "/",
            // The page above, the shelf's, its shell, the page below, the shop's
            // shell.
            &["inner", "inner", "shelf", "inner", "outer"],
        ),
        (
            "a run inside one that stays",
            vec![Home, shop(), shelf(), shelf()],
            "/shop",
            &["inner", "inner", "shelf"],
        ),
        (
            "a page above a run",
            vec![Home, shop(), shelf(), Login],
            "/",
            &["outer", "inner", "inner", "shelf", "inner", "outer"],
        ),
    ];
    for (name, stack, location, heard) in cases {
        let app = Rc::new(App::default());
        let mut t = open(&app, stack);
        assert_eq!(app.router().go(location), Ok(()), "{name}");
        assert_eq!(app.take_heard(), left(heard), "{name}");
        settle(&mut t);
        assert_eq!(app.take_heard(), [], "{name}: once");
        t.finish();
    }
}

#[test]
fn a_scope_of_a_run_a_go_takes_off_may_navigate() {
    let app = Rc::new(App::default());
    let mut t = open(&app, vec![Home, shop(), shelf()]);
    let router = app.router();
    *app.on_pop.borrow_mut() = Some(Box::new(move || {
        assert_eq!(router.push(shop()), Ok(()));
    }));
    assert_eq!(app.router().go("/"), Ok(()));
    settle(&mut t);
    assert_eq!(app.router().stack(), [Home, shop()], "the push is kept");
    let whole = left(&["inner", "shelf", "inner", "outer"]);
    assert_eq!(
        app.take_heard(),
        whole,
        "each scope hears its own page leave"
    );
    // The run opened again is told of its own pages alone.
    assert_eq!(app.router().go("/"), Ok(()));
    assert_eq!(app.take_heard(), left(&["inner", "outer"]));
    t.finish();
}

#[test]
fn a_page_a_panic_kept_in_a_run_hears_the_go_that_takes_the_run_off() {
    let sold = Site::Shop(Nested::new(Shop::Sold));
    let app = Rc::new(App::default());
    let mut t = open(&app, vec![Home, shop(), sold, Login]);
    *app.on_pop.borrow_mut() = Some(Box::new(|| panic!("a scope fails")));
    let router = app.router();
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: the test observes the panic a page's scope raises in an edit"
    )]
    let cut = catch_unwind(AssertUnwindSafe(|| router.go("/shop")));
    assert!(cut.is_err(), "the panic reaches the caller");
    assert_eq!(app.take_heard(), left(&["outer", "inner"]), "of the login");
    assert_eq!(router.stack(), [Home, shop()]);
    // The page above the shop's first one is on the screen still.
    assert_eq!(router.go("/"), Ok(()));
    assert_eq!(app.take_heard(), left(&["inner", "inner", "outer"]));
    settle(&mut t);
    assert_eq!(app.take_heard(), []);
    t.finish();
}

/// How a scope navigates to the route its page is of.
type Goes = fn(&RouterHandle<Site>, Site) -> Result<(), RouterError>;

#[test]
fn a_scope_that_navigates_keeps_the_value_of_the_page_it_is_on() {
    // Whether the way also builds the pages the route's path is under.
    let ways: [(Goes, bool); 3] = [
        (|router, route| router.push(route), false),
        (|router, route| router.replace(route), false),
        (|router, route| router.go(route.to_path().as_str()), true),
    ];
    for route in [Picker, shop(), shelf()] {
        for (goes, builds_below) in ways {
            // Back to a route equal to the one that leaves, or to another.
            for target in [route.clone(), Login] {
                let (mut t, app) = open_over(route.clone());
                let (router, to) = (app.router(), target.clone());
                *app.on_pop.borrow_mut() = Some(Box::new(move || {
                    goes(&router, to).expect("a scope may navigate");
                }));
                assert_eq!(app.router().pop_with(7_u32), Ok(true));
                settle(&mut t);
                assert_eq!(app.value(), Poll::Ready(Some(7)));
                let mut stack = vec![Home, target.clone()];
                let mut heard = scopes_of(&target, None);
                if builds_below && target == shelf() {
                    // The shop's shell stays with its first page.
                    stack.insert(1, shop());
                    heard.pop();
                }
                assert_eq!(app.router().stack(), stack, "{route:?}");

                app.take_heard();
                *app.result.borrow_mut() = None;
                assert_eq!(app.router().pop(), Ok(true));
                assert_eq!(app.take_heard(), heard, "it is shown");
            }
        }
    }
}

#[test]
fn a_panicking_pop_scope_does_not_lose_the_result() {
    for over_popup in [false, true] {
        let (mut t, app) = open_over(Picker);
        if over_popup {
            push_popup(&mut t, &app);
        }
        *app.on_pop.borrow_mut() = Some(Box::new(|| panic!("the first scope")));
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: the test reads the panic the pop resumes"
        )]
        let panic = catch_unwind(AssertUnwindSafe(|| app.router().pop_with(7_u32)))
            .expect_err("the scope's panic resumes");
        assert_eq!(payload_text(panic.as_ref()), Some("the first scope"));
        assert_eq!(
            app.take_heard(),
            scopes_of(&Picker, Some(7)),
            "the scope after it still hears the pop"
        );
        assert_eq!(app.value(), Poll::Ready(Some(7)));
        settle(&mut t);
        let left: &[Site] = if over_popup { &[Home, Picker] } else { &[Home] };
        assert_eq!(app.router().stack(), left);
    }
}

const MISMATCH: &str = "a PopScope hears no value of its page";

#[test]
fn a_pop_scope_of_another_result_type_is_reported_and_still_vetoes() {
    let app = Rc::new(App::default());
    app.vetoes.set(Some("inner"));
    let mut t = open(&app, vec![Home]);
    let router = app.router();
    let ((), log) = log_capture::capture(|| {
        router.push(Login).expect("the push");
        settle(&mut t);
    });
    assert_eq!(log.count_containing(MISMATCH), 2, "one a scope: {log}");
    assert_eq!(
        log.count_containing("the page returns `()`, not `u32`"),
        2,
        "{log}"
    );
    let ((), log) = log_capture::capture(|| {
        assert!(app.navigator().maybe_pop(), "the veto handles the Back");
        settle(&mut t);
    });
    assert_eq!(router.stack(), [Home, Login]);
    assert_eq!(app.take_heard(), [refused("outer"), refused("inner")]);
    assert_eq!(log.count_containing(MISMATCH), 0, "told at mount: {log}");
    assert_eq!(router.pop(), Ok(true));
    assert_eq!(app.take_heard(), scopes_of(&Login, None));
}

#[test]
fn a_pop_scope_that_fits_its_page_reports_nothing() {
    // The shell's scope is of the type of the entry it leaves with, the bottom
    // one, whatever the run opens with on top.
    let sold = Site::Shop(Nested::new(Shop::Sold));
    let app = Rc::new(App::default());
    let (_t, log) = log_capture::capture(|| open(&app, vec![Home, Picker, shop(), sold]));
    assert_eq!(
        log.count_containing(MISMATCH),
        1,
        "the scope of the page that returns a bool alone: {log}"
    );
    // A scope that reads no value fits every page.
    let (_t, log) = log_capture::capture(|| {
        let router = Router::new(Home, |_: &Site, _: &dyn BuildContext| {
            PopScope::new(SizedBox::new(10.0, 10.0)).boxed()
        })
        .restore(Restore::new(vec![Home, Picker]));
        let mut t = Tester::mount(router);
        settle(&mut t);
        t
    });
    assert_eq!(log.count_containing(MISMATCH), 0, "{log}");
}

/// Takes the popup on top off, by a pop or without one.
type Takes = fn(&App) -> Option<u32>;

#[test]
fn a_waker_of_a_popups_result_may_navigate() {
    thread_local! {
        static ROUTER: RefCell<Option<RouterHandle<Site>>> = const { RefCell::new(None) };
    }
    struct GoesToLogin;
    impl Wake for GoesToLogin {
        fn wake(self: Arc<Self>) {
            let router = ROUTER.take().expect("woken once");
            router.push(Login).expect("a waker may navigate");
        }
    }
    let ways: [Takes; 2] = [
        |app| {
            assert_eq!(app.router().pop_with(7_u32), Ok(true));
            Some(7)
        },
        |app| {
            let navigator = app.navigator();
            let popup = navigator.current().expect("the popup");
            assert!(navigator.remove_route(popup));
            None
        },
    ];
    for takes in ways {
        let (mut t, app) = open_popup();
        ROUTER.set(Some(app.router()));
        let result = app.result.take().expect("awaited");
        let mut result = std::pin::pin!(result);
        let waker = Waker::from(Arc::new(GoesToLogin));
        let mut context = Context::from_waker(&waker);
        assert!(result.as_mut().poll(&mut context).is_pending());
        let value = takes(&app);
        assert_eq!(result.as_mut().poll(&mut context), Poll::Ready(value));
        settle(&mut t);
        assert_eq!(app.router().stack(), [Home, Login]);
    }
}
