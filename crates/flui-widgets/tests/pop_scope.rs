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
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    Nested, Outlet, PageHandle, PopOutcome, PopScope, PopupRoute, RouteResult, SizedBox,
};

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
}

/// What a scope heard: the outcome, the value, and whether the page's result
/// had completed by then.
type Heard = (PopOutcome, Option<u32>, bool);

/// The application under test, and what its scopes heard.
#[derive(Default)]
struct App {
    router: RefCell<Option<RouterHandle<Site>>>,
    page: RefCell<Option<PageHandle>>,
    navigator: RefCell<Option<NavigatorHandle>>,
    result: RefCell<Option<RouteResult<u32>>>,
    heard: RefCell<Vec<Heard>>,
    /// Runs once, in the first scope that hears a pop.
    on_pop: RefCell<Option<Box<dyn FnOnce()>>>,
    vetoes: Cell<bool>,
}

impl App {
    fn hears(self: &Rc<Self>, child: impl IntoView) -> PopScope<u32> {
        let app = Rc::clone(self);
        PopScope::returning(child)
            .can_pop(!self.vetoes.get())
            .on_pop_invoked(move |_ctx, pop| {
                let done = app
                    .result
                    .borrow()
                    .as_ref()
                    .is_some_and(RouteResult::is_completed);
                let heard = (pop.outcome(), pop.result().copied(), done);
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

/// `[Home]`, whose other pages each hold `app`'s scopes: one around the page
/// and one inside it, or, for the shop, one around the shell and one inside it.
fn open(app: &Rc<App>) -> Tester {
    let pages = Rc::clone(app);
    let router = Router::new(Home, move |route: &Site, ctx: &dyn BuildContext| {
        *pages.router.borrow_mut() = Router::<Site>::of(ctx).ok();
        *pages.page.borrow_mut() = PageHandle::of(ctx);
        *pages.navigator.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        let square = SizedBox::new(10.0, 10.0);
        match route {
            Home => square.boxed(),
            Login | Picker => pages.hears(pages.hears(square)).boxed(),
            Site::Shop(_) => {
                let inner = Rc::clone(&pages);
                pages
                    .hears(Outlet::new(move |_: &Shop, _: &dyn BuildContext| {
                        inner.hears(SizedBox::new(10.0, 10.0)).boxed()
                    }))
                    .boxed()
            }
        }
    });
    let mut t = Tester::mount(router);
    settle(&mut t);
    t
}

/// [`open`] with `route` pushed over it for a result.
fn open_over(route: Site) -> (Tester, Rc<App>) {
    let app = Rc::new(App::default());
    let mut t = open(&app);
    push(&mut t, &app, route);
    (t, app)
}

fn push(t: &mut Tester, app: &App, route: Site) {
    let result = app.router().push_for_result(route).expect("the push");
    *app.result.borrow_mut() = Some(result);
    settle(t);
}

/// Pushes a popup with `app`'s scopes over the page built last.
fn push_popup(t: &mut Tester, app: &Rc<App>) {
    let scopes = Rc::clone(app);
    let popup = PopupRoute::<u32>::new(move |_, _, _| {
        scopes
            .hears(scopes.hears(SizedBox::new(10.0, 10.0)))
            .boxed()
    });
    let page = app.page.borrow().clone().expect("a page was built");
    *app.result.borrow_mut() = Some(page.push_popup(popup).expect("the page is current"));
    settle(t);
}

#[test]
fn a_pop_scope_hears_the_value_the_page_pops_with() {
    let shop = Site::Shop(Nested::new(Shop::Colours));
    for route in [Picker, shop] {
        let (mut t, app) = open_over(route.clone());
        assert_eq!(app.router().pop_with(7_u32), Ok(true));
        assert_eq!(
            app.take_heard(),
            [(PopOutcome::Popped, Some(7), false); 2],
            "{route:?}: each scope of what leaves, before the result"
        );
        assert_eq!(app.value(), Poll::Ready(Some(7)), "{route:?}");

        push(&mut t, &app, route);
        assert_eq!(app.router().pop(), Ok(true));
        assert_eq!(app.take_heard(), [(PopOutcome::Popped, None, false); 2]);
        assert_eq!(app.value(), Poll::Ready(None));
    }
}

#[test]
fn a_pop_scope_hears_the_value_its_popup_pops_with() {
    let app = Rc::new(App::default());
    let mut t = open(&app);
    push_popup(&mut t, &app);
    assert_eq!(app.router().pop_with(7_u32), Ok(true));
    assert_eq!(app.take_heard(), [(PopOutcome::Popped, Some(7), false); 2]);
    assert_eq!(app.value(), Poll::Ready(Some(7)));
}

#[test]
fn a_scope_that_navigates_keeps_the_value_of_the_page_it_is_on() {
    let (mut t, app) = open_over(Picker);
    let router = app.router();
    *app.on_pop.borrow_mut() = Some(Box::new(move || {
        router.go("/login").expect("a scope may navigate");
    }));
    assert_eq!(app.router().pop_with(7_u32), Ok(true));
    settle(&mut t);
    assert_eq!(app.value(), Poll::Ready(Some(7)));
    assert_eq!(app.router().stack(), [Home, Login]);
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
            [(PopOutcome::Popped, Some(7), false); 2],
            "the scope after it still hears the pop"
        );
        assert_eq!(app.value(), Poll::Ready(Some(7)));
        settle(&mut t);
        let left: &[Site] = if over_popup { &[Home, Picker] } else { &[Home] };
        assert_eq!(app.router().stack(), left);
    }
}

#[test]
fn a_pop_scope_of_another_result_type_is_reported_and_still_vetoes() {
    let app = Rc::new(App::default());
    app.vetoes.set(true);
    let mut t = open(&app);
    let router = app.router();
    let ((), log) = log_capture::capture(|| {
        router.push(Login).expect("the push");
        settle(&mut t);
    });
    assert_eq!(
        log.count_containing("the page returns `()`, not `u32`"),
        2,
        "once for each scope: {log}"
    );
    let ((), log) = log_capture::capture(|| {
        let navigator = app.navigator.borrow().clone().expect("a page was built");
        assert!(navigator.maybe_pop(), "the veto handles the Back");
        settle(&mut t);
    });
    assert_eq!(router.stack(), [Home, Login]);
    assert_eq!(app.take_heard(), [(PopOutcome::Refused, None, false); 2]);
    assert_eq!(log.count_containing("the page returns"), 0, "{log}");
    assert_eq!(router.pop(), Ok(true));
    assert_eq!(app.take_heard(), [(PopOutcome::Popped, None, false); 2]);

    let ((), log) = log_capture::capture(|| push(&mut t, &app, Picker));
    assert_eq!(log.count_containing("the page returns"), 0, "{log}");
}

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
    let app = Rc::new(App::default());
    let mut t = open(&app);
    push_popup(&mut t, &app);
    ROUTER.set(Some(app.router()));
    let result = app.result.take().expect("awaited");
    let mut result = std::pin::pin!(result);
    let waker = Waker::from(Arc::new(GoesToLogin));
    let mut context = Context::from_waker(&waker);
    assert!(result.as_mut().poll(&mut context).is_pending());
    assert_eq!(app.router().pop_with(7_u32), Ok(true));
    assert_eq!(
        result.as_mut().poll(&mut context),
        Poll::Ready(Some(7)),
        "completed by the pop"
    );
    settle(&mut t);
    assert_eq!(app.router().stack(), [Home, Login]);
}
