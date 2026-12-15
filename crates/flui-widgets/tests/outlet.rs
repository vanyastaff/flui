//! A run of a Router's stack shown by an `Outlet` (ADR-0443 §2), through a
//! headless host: the outer navigator holds one shell per run, the run's
//! `Outlet` one page per entry, and the Router's stack stays the one flat
//! list of values.
//!
//! # Scenarios
//!
//! A stack with a run opens with one shell on the outer navigator and the
//! run's pages in the `Outlet`, in the first frame for a deep link. A push
//! that continues the top run adds an inner page and keeps the shell; one of
//! another variant adds an outer page. A pop of an inner page and a system
//! Back each take the run's top entry off the stack. An `Outlet` of another
//! child type shows nothing.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{Nested, Outlet, PageHandle, SizedBox};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/login")]
    Login,
    #[nest("/settings")]
    Settings(Nested<SettingsRoute>),
    #[nest("/other")]
    Other(Nested<OtherRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum OtherRoute {
    #[route("/")]
    Start,
}

/// What the pages of the app under test saw when they built.
#[derive(Default)]
struct Seen {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    /// The navigator the outer pages and shells are on.
    outer: RefCell<Option<NavigatorHandle>>,
    /// The navigator of the `Outlet` built last.
    inner: RefCell<Option<NavigatorHandle>>,
    /// Each inner page built, with its handle, in build order.
    inner_pages: RefCell<Vec<(SettingsRoute, PageHandle)>>,
}

impl Seen {
    fn router(&self) -> RouterHandle<AppRoute> {
        self.router
            .borrow()
            .clone()
            .expect("the Router built a page")
    }

    fn stack(&self) -> Vec<AppRoute> {
        self.router().stack()
    }

    fn outer_pages(&self) -> usize {
        self.outer
            .borrow()
            .as_ref()
            .expect("an outer page was built")
            .route_ids()
            .len()
    }

    fn inner_pages(&self) -> usize {
        self.inner
            .borrow()
            .as_ref()
            .expect("an inner page was built")
            .route_ids()
            .len()
    }

    /// The handle of the page last built for `route` in an `Outlet`.
    fn inner_page(&self, route: &SettingsRoute) -> PageHandle {
        self.inner_pages
            .borrow()
            .iter()
            .rev()
            .find(|(built, _)| built == route)
            .map(|(_, page)| page.clone())
            .expect("the page was built")
    }

    fn built(&self, route: &SettingsRoute) -> bool {
        self.inner_pages
            .borrow()
            .iter()
            .any(|(built, _)| built == route)
    }
}

/// The page function of the app under test: `Settings` shells place an
/// `Outlet<SettingsRoute>`, and `Other` shells one of the same type, which
/// is not their child type.
fn pages(seen: &Rc<Seen>) -> impl Fn(&AppRoute, &dyn BuildContext) -> BoxedView + 'static {
    let seen = Rc::clone(seen);
    move |route: &AppRoute, ctx: &dyn BuildContext| {
        *seen.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        *seen.outer.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        match route {
            AppRoute::Home | AppRoute::Login => SizedBox::new(10.0, 10.0).boxed(),
            AppRoute::Settings(_) | AppRoute::Other(_) => {
                let seen = Rc::clone(&seen);
                Outlet::new(move |page: &SettingsRoute, ctx: &dyn BuildContext| {
                    *seen.inner.borrow_mut() = NavigatorHandle::maybe_of(ctx);
                    let handle = PageHandle::of(ctx).expect("an inner page is a page");
                    seen.inner_pages.borrow_mut().push((page.clone(), handle));
                    SizedBox::new(10.0, 10.0).boxed()
                })
                .boxed()
            }
        }
    }
}

fn settle(host: &mut HeadlessHost) {
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
}

fn settings(route: SettingsRoute) -> AppRoute {
    AppRoute::Settings(Nested::new(route))
}

/// A host showing a Router opened on `stack`.
fn open(stack: Vec<AppRoute>) -> (HeadlessHost, Rc<Seen>) {
    let seen = Rc::new(Seen::default());
    let router = Router::from_stack(stack, pages(&seen)).expect("a stack that is not empty");
    let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200));
    host.attach(&router).expect("a fresh window");
    settle(&mut host);
    (host, seen)
}

#[test]
fn a_run_shows_one_shell_on_the_outer_navigator_and_its_entries_in_the_outlet() {
    let stack = vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ];
    let (_host, seen) = open(stack.clone());
    assert_eq!(seen.outer_pages(), 2, "Home and the Settings shell");
    assert_eq!(seen.inner_pages(), 2, "Index and Privacy");
    assert_eq!(seen.stack(), stack, "the Router's stack is the flat list");
}

#[test]
fn pushing_a_value_that_continues_the_top_run_adds_an_inner_page() {
    let (mut host, seen) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    assert_eq!(seen.inner_pages(), 1);
    seen.router()
        .push(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut host);
    assert_eq!(seen.outer_pages(), 2, "the shell stays");
    assert_eq!(seen.inner_pages(), 2);
    assert!(seen.built(&SettingsRoute::Privacy));
    assert_eq!(
        seen.stack(),
        [
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Privacy)
        ]
    );
}

#[test]
fn pushing_another_variant_starts_a_new_outer_page() {
    let (mut host, seen) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    seen.router()
        .push(AppRoute::Login)
        .expect("the Router takes the push");
    settle(&mut host);
    assert_eq!(seen.outer_pages(), 3, "Login is a page of its own");
    // A Settings value above Login is not next to the first run: it starts
    // a second one, with a shell of its own.
    seen.router()
        .push(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut host);
    assert_eq!(seen.outer_pages(), 4, "a second shell");
    assert_eq!(seen.inner_pages(), 1, "the second run holds one entry");
}

#[test]
fn a_deep_link_opens_the_shell_and_the_inner_pages_in_one_frame() {
    let seen = Rc::new(Seen::default());
    let router =
        Router::from_location("/settings/privacy", pages(&seen)).expect("a location that parses");
    let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200));
    host.attach(&router).expect("a fresh window");
    let _ = host.pump(FRAME);
    assert_eq!(seen.outer_pages(), 2);
    assert_eq!(seen.inner_pages(), 2);
    assert!(seen.built(&SettingsRoute::Index));
    assert!(seen.built(&SettingsRoute::Privacy));
    assert_eq!(
        seen.stack(),
        [
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Privacy)
        ]
    );
}

#[test]
fn popping_an_inner_page_forgets_its_entry() {
    let (mut host, seen) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let privacy = seen.inner_page(&SettingsRoute::Privacy);
    assert_eq!(privacy.pop(), Ok(true));
    settle(&mut host);
    assert_eq!(
        seen.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(seen.inner_pages(), 1);
    assert_eq!(seen.outer_pages(), 2, "the shell stays");
}

#[test]
fn back_pops_the_run_top_entry() {
    let (mut host, seen) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let window = host.primary_window();
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(
        seen.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(seen.outer_pages(), 2, "the shell stays");
    assert_eq!(seen.inner_pages(), 1);
    // The run's last entry leaves with its shell.
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(seen.stack(), [AppRoute::Home]);
    assert_eq!(seen.outer_pages(), 1);
}

#[test]
fn an_outlet_of_another_child_type_shows_nothing() {
    let (_host, seen) = open(vec![
        AppRoute::Home,
        AppRoute::Other(Nested::new(OtherRoute::Start)),
    ]);
    assert!(
        seen.inner_pages.borrow().is_empty(),
        "an `Outlet<SettingsRoute>` under a run of `OtherRoute` places no page"
    );
    assert_eq!(seen.outer_pages(), 2, "the shell is shown");
    assert_eq!(
        seen.stack(),
        [
            AppRoute::Home,
            AppRoute::Other(Nested::new(OtherRoute::Start))
        ]
    );
}
