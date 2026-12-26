//! A `#[nest("/", branches)]` variant (ADR-0443 §4): one stack per branch of
//! its child, one of them shown.
//!
//! # Scenarios
//!
//! An edit to another branch keeps the shell and parks the stack it leaves; an
//! edit to a branch's root brings back what is parked for it, and one to a
//! location inside it replaces that. A branch parked with a branched run of its
//! own keeps what is parked in there. Parked entries keep their results, leave
//! with the shell, are asked about again as they come back and by a `recheck`,
//! and are out of reach of their handles until then.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_testing::host::{HeadlessHost, HeadlessWindow, HeadlessWindowId};
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    Guard, Nested, Outlet, PageHandle, PopupRoute, Recheck, Restore, RouteResult, RouterError,
    SizedBox,
};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/about")]
    About,
    #[nest("/", branches)]
    Tabs(Nested<TabRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TabRoute {
    #[nest("/")]
    Feed(Nested<PageRoute>),
    #[nest("/search")]
    Search(Nested<PageRoute>),
    #[nest("/user/:user")]
    User { user: u32, route: Nested<PageRoute> },
    #[nest("/shop", branches)]
    Shop(Nested<SectionRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SectionRoute {
    #[nest("/")]
    New(Nested<PageRoute>),
    #[nest("/sale")]
    Sale(Nested<PageRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PageRoute {
    #[route("/", returns = u32)]
    Index,
    #[route("/item/:id", returns = u32)]
    Item { id: u32 },
}

fn at(location: &str) -> AppRoute {
    AppRoute::parse(location).expect("a location of the application")
}

/// What the pages and the guard saw.
#[derive(Default)]
struct Seen {
    app: RefCell<Option<RouterHandle<AppRoute>>>,
    tabs: RefCell<Option<RouterHandle<TabRoute>>>,
    /// The handle of the run each page is in, by the prefix of its branch.
    runs: RefCell<BTreeMap<&'static str, RouterHandle<PageRoute>>>,
    /// Each page built, by its branch and its own location.
    pages: RefCell<BTreeMap<String, Vec<PageHandle>>>,
    /// The navigator the tabs' shell is on.
    outer: RefCell<Option<NavigatorHandle>>,
    /// The location the tabs' shell was last built from.
    shell: RefCell<Option<String>>,
    /// The locations the guard refuses.
    refuses: RefCell<Vec<&'static str>>,
    /// Whether it sends those to `/about` instead.
    redirects: Cell<bool>,
    /// The locations the guard was asked about.
    asked: RefCell<Vec<String>>,
}

fn pages(seen: &Rc<Seen>, branch: &'static str) -> BoxedView {
    let seen = Rc::clone(seen);
    Outlet::new(move |route: &PageRoute, ctx: &dyn BuildContext| {
        let run = Router::<PageRoute>::of(ctx).expect("a run's handle");
        seen.runs.borrow_mut().insert(branch, run);
        let page = PageHandle::of(ctx).expect("a page of a Router");
        let name = format!("{branch}{}", route.to_path());
        seen.pages.borrow_mut().entry(name).or_default().push(page);
        SizedBox::new(10.0, 10.0).boxed()
    })
    .boxed()
}

fn tabs(seen: &Rc<Seen>) -> BoxedView {
    let seen = Rc::clone(seen);
    Outlet::new(move |route: &TabRoute, ctx: &dyn BuildContext| {
        *seen.tabs.borrow_mut() = Router::<TabRoute>::of(ctx).ok();
        match route {
            TabRoute::Feed(_) => pages(&seen, "feed"),
            TabRoute::Search(_) => pages(&seen, "search"),
            TabRoute::User { .. } => pages(&seen, "user"),
            TabRoute::Shop(_) => {
                let seen = Rc::clone(&seen);
                Outlet::new(
                    move |route: &SectionRoute, _: &dyn BuildContext| match route {
                        SectionRoute::New(_) => pages(&seen, "new"),
                        SectionRoute::Sale(_) => pages(&seen, "sale"),
                    },
                )
                .boxed()
            }
        }
    })
    .boxed()
}

struct App {
    host: HeadlessHost,
    window: HeadlessWindowId,
    seen: Rc<Seen>,
}

impl App {
    /// The application on `stack`, over the feed's front page as its floor.
    fn open(stack: &[&str]) -> Self {
        let seen = Rc::new(Seen::default());
        let (built, asked) = (Rc::clone(&seen), Rc::clone(&seen));
        let router = Router::new(at("/"), move |route: &AppRoute, ctx: &dyn BuildContext| {
            *built.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::About => SizedBox::new(10.0, 10.0).boxed(),
                AppRoute::Tabs(_) => {
                    *built.outer.borrow_mut() = NavigatorHandle::maybe_of(ctx);
                    *built.shell.borrow_mut() = Some(route.to_path().to_string());
                    tabs(&built)
                }
            }
        })
        .restore(Restore::new(stack.iter().map(|it| at(it)).collect()))
        .guard(move |navigation| {
            let to = navigation.to().to_path().to_string();
            asked.asked.borrow_mut().push(to.clone());
            assert!(to != "/item/13", "the guard fails");
            if !asked.refuses.borrow().contains(&to.as_str()) {
                Guard::Allow
            } else if asked.redirects.get() {
                Guard::Redirect(AppRoute::About)
            } else {
                Guard::Refuse
            }
        });
        let host = HeadlessHost::new(HeadlessWindow::new(200, 200));
        host.attach(&router).expect("a fresh window");
        let window = host.primary_window();
        let mut app = Self { host, window, seen };
        app.settle();
        app.seen.asked.take();
        app
    }

    fn settle(&mut self) {
        for _ in 0..10 {
            let _ = self.host.pump(FRAME);
        }
    }

    fn router(&self) -> RouterHandle<AppRoute> {
        self.seen.app.borrow().clone().expect("a page was built")
    }

    fn run(&self, branch: &str) -> RouterHandle<PageRoute> {
        self.seen.runs.borrow()[branch].clone()
    }

    fn go(&mut self, location: &str) {
        self.router().go(location).expect("an edit");
        self.settle();
    }

    fn push(&mut self, location: &str) {
        self.router().push(at(location)).expect("an edit");
        self.settle();
    }

    fn back(&mut self) -> bool {
        let handled = self.host.simulate_system_back(self.window);
        self.settle();
        handled
    }

    fn stack(&self) -> Vec<String> {
        let stack = self.router().stack();
        stack.iter().map(|it| it.to_path().to_string()).collect()
    }

    /// The pages of branches that are current.
    fn current(&self) -> Vec<String> {
        let pages = self.seen.pages.borrow();
        let current = pages
            .iter()
            .filter(|(_, built)| built.iter().any(PageHandle::is_current));
        current.map(|(name, _)| name.clone()).collect()
    }

    /// The routes on the outer navigator.
    fn outer(&self) -> Vec<flui_widgets::RouteId> {
        let outer = self.seen.outer.borrow();
        outer.as_ref().expect("the shell was built").route_ids()
    }
}

/// What `result` resolved to: `None` while it waits.
fn resolved<T: 'static>(mut result: RouteResult<T>) -> Option<Option<T>> {
    use std::future::Future;
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::Pin::new(&mut result).poll(&mut context) {
        std::task::Poll::Ready(value) => Some(value),
        std::task::Poll::Pending => None,
    }
}

#[test]
fn a_branch_switch_parks_the_leaving_run_and_restores_it() {
    type Edit = fn(&RouterHandle<AppRoute>, &str) -> Result<(), RouterError>;
    let edits: [(&str, Edit); 2] = [
        ("go", |router, location| router.go(location)),
        ("push", |router, location| router.push(at(location))),
    ];
    for (name, edit) in edits {
        let mut app = App::open(&[]);
        app.push("/item/1");
        let (outer, router) = (app.outer(), app.router());

        edit(&router, "/search").expect("a switch");
        app.settle();
        assert_eq!(app.stack(), ["/search"], "{name}");
        assert_eq!(app.current(), ["search/"], "{name}");
        assert_eq!(app.outer(), outer, "{name}: the tabs' shell stays");
        let shell = app.seen.shell.borrow().clone();
        assert_eq!(shell.as_deref(), Some("/search"), "{name}: and hears it");

        app.push("/search/item/2");
        edit(&router, "/").expect("a switch back");
        app.settle();
        assert_eq!(app.stack(), ["/", "/item/1"], "{name}");
        assert_eq!(app.current(), ["feed/item/1"], "{name}");

        edit(&router, "/search").expect("a switch");
        app.settle();
        assert_eq!(app.stack(), ["/search", "/search/item/2"], "{name}");
        assert!(app.back(), "{name}: a Back stays in the branch");
        assert_eq!(app.stack(), ["/search"], "{name}");
        assert_eq!(app.outer(), outer, "{name}");
    }
}

/// A tab tapped while it is shown goes to its root, and leaves the others
/// parked.
#[test]
fn a_go_to_the_root_of_the_branch_shown_pops_to_it() {
    let mut app = App::open(&[]);
    app.push("/item/1");
    app.go("/search");
    app.push("/search/item/2");
    app.go("/search");
    assert_eq!(app.stack(), ["/search"]);
    app.go("/search/item/3");
    app.go("/search/item/4");
    app.go("/");
    assert_eq!(app.stack(), ["/", "/item/1"]);
}

#[test]
fn a_link_into_a_parked_branch_replaces_its_run() {
    let mut app = App::open(&[]);
    let waits = app
        .router()
        .push_for_result::<u32>(at("/item/1"))
        .expect("a push");
    app.go("/search");
    app.go("/item/5");
    assert_eq!(app.stack(), ["/", "/item/5"]);
    assert_eq!(resolved(waits), Some(None), "the entry it replaced is gone");
    assert_eq!(app.current(), ["feed/item/5"]);
}

#[test]
fn a_parked_entry_keeps_its_result() {
    let mut app = App::open(&[]);
    let mut waits = app
        .router()
        .push_for_result::<u32>(at("/item/1"))
        .expect("a push");
    app.go("/search");
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(
        std::future::Future::poll(std::pin::Pin::new(&mut waits), &mut context).is_pending(),
        "parked, it still waits"
    );
    app.go("/");
    assert_eq!(app.router().pop_with(9_u32), Ok(true));
    app.settle();
    assert_eq!(resolved(waits), Some(Some(9)));
}

/// A page that is waited for is one of its own, so what is parked for its
/// branch gives way to it.
#[test]
fn a_push_for_result_of_a_branch_root_adds_its_own_page() {
    let mut app = App::open(&[]);
    app.go("/search");
    app.push("/search/item/2");
    app.go("/");
    let waits = app
        .router()
        .push_for_result::<u32>(at("/search"))
        .expect("a push");
    app.settle();
    assert_eq!(app.stack(), ["/search"]);
    app.push("/about");
    assert!(app.back());
    app.go("/");
    assert_eq!(app.stack(), ["/"], "the feed was parked by the push");
    app.go("/search/item/3");
    assert_eq!(resolved(waits), Some(None));
}

#[test]
fn a_replace_that_switches_parks_what_is_below_the_entry_it_replaces() {
    let mut app = App::open(&[]);
    app.push("/item/1");
    app.push("/item/2");
    let outer = app.outer();
    let router = app.router();
    router.replace(at("/search")).expect("a replacement");
    app.settle();
    assert_eq!(app.stack(), ["/search"]);
    router.replace(at("/")).expect("a replacement");
    app.settle();
    assert_eq!(app.stack(), ["/", "/item/1"], "the search page is replaced");
    app.go("/search");
    assert_eq!(app.stack(), ["/search"]);
    assert_eq!(
        app.outer(),
        outer,
        "the shell stays with its only entry replaced"
    );
}

#[test]
fn a_parked_runs_handle_is_not_current() {
    let mut app = App::open(&[]);
    app.push("/item/1");
    app.go("/search");
    let feed = app.run("feed");
    let item = PageRoute::Item { id: 4 };
    assert_eq!(feed.push(item.clone()), Err(RouterError::NotCurrent));
    assert_eq!(feed.replace(item.clone()), Err(RouterError::NotCurrent));
    assert_eq!(feed.pop(), Err(RouterError::NotCurrent));
    assert_eq!(feed.go("/"), Err(RouterError::NotCurrent));
    assert!(!feed.can_pop());
    assert_eq!(
        feed.stack(),
        [PageRoute::Index, PageRoute::Item { id: 1 }],
        "it reads what is parked"
    );
    app.go("/");
    assert_eq!(feed.push(item), Ok(()), "and edits it once it is back");
    assert_eq!(app.stack(), ["/", "/item/1", "/item/4"]);
    app.router().go("/about").expect("an edit");
}

/// The handle of the branched run switches its branches as the Router's does.
#[test]
fn the_branched_runs_handle_switches_its_branches() {
    let mut app = App::open(&["/about", "/"]);
    app.push("/item/1");
    let tabs = app.seen.tabs.borrow().clone().expect("the shell was built");
    tabs.go("/search").expect("a switch");
    app.settle();
    assert_eq!(app.stack(), ["/about", "/search"]);
    tabs.push(TabRoute::Feed(Nested::new(PageRoute::Index)))
        .expect("a switch");
    app.settle();
    assert_eq!(app.stack(), ["/about", "/", "/item/1"]);
}

#[test]
fn parked_runs_leave_with_their_shell() {
    let mut app = App::open(&["/about", "/"]);
    let waits = app
        .router()
        .push_for_result::<u32>(at("/item/1"))
        .expect("a push");
    app.go("/search");
    assert_eq!(
        app.stack(),
        ["/search"],
        "a location of the tabs is over nothing"
    );
    let feed = app.run("feed");
    app.router().replace(AppRoute::About).expect("an edit");
    app.settle();
    assert_eq!(resolved(waits), Some(None));
    assert_eq!(feed.push(PageRoute::Index), Err(RouterError::Disposed));
    app.go("/");
    assert_eq!(app.stack(), ["/"], "a new shell has nothing parked");
}

#[test]
fn a_parked_branch_keeps_the_runs_parked_inside_it() {
    let mut app = App::open(&["/shop"]);
    app.push("/shop/item/1");
    app.go("/shop/sale");
    app.push("/shop/sale/item/2");
    app.go("/");
    assert_eq!(app.stack(), ["/"]);
    let new = app.run("new");
    assert_eq!(new.stack().len(), 2, "parked inside the parked shop");
    assert_eq!(app.run("sale").stack().len(), 2);

    app.go("/shop");
    assert_eq!(
        app.stack(),
        ["/shop/sale", "/shop/sale/item/2"],
        "the shop comes back as it was"
    );
    assert_eq!(app.current(), ["sale/item/2"]);
    app.go("/shop");
    assert_eq!(
        app.stack(),
        ["/shop", "/shop/item/1"],
        "with what was parked inside it"
    );

    app.go("/");
    app.push("/shop/sale/item/3");
    assert_eq!(
        app.stack(),
        ["/shop/sale/item/3"],
        "a location inside the shop replaces it"
    );
    assert_eq!(
        new.push(PageRoute::Index),
        Err(RouterError::Disposed),
        "with what was parked inside it"
    );
}

#[test]
fn a_recheck_cuts_what_is_parked() {
    let mut app = App::open(&["/shop"]);
    app.push("/shop/item/1");
    let waits = app
        .router()
        .push_for_result::<u32>(at("/shop/item/2"))
        .expect("a push");
    app.go("/shop/sale");
    app.push("/shop/sale/item/3");
    app.go("/search");
    app.go("/");
    let router = app.router();
    app.seen.asked.take();
    assert_eq!(router.recheck(), Ok(Recheck::Unchanged));
    let asked = app.seen.asked.take();
    assert_eq!(asked[0], "/", "the stack is asked about first");
    let place = |location: &str| {
        let place = asked.iter().position(|it| it == location);
        place.unwrap_or_else(|| panic!("{location} was not asked about: {asked:?}"))
    };
    assert!(
        place("/shop/sale") < place("/shop"),
        "an outer branch before the one parked in it"
    );

    app.seen.refuses.borrow_mut().push("/shop/item/1");
    app.seen.redirects.set(true);
    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    app.settle();
    assert_eq!(
        app.stack(),
        ["/"],
        "a parked entry sends the Router nowhere"
    );
    assert_eq!(resolved(waits), Some(None));
    assert_eq!(app.run("new").stack(), [PageRoute::Index]);
    assert_eq!(app.run("sale").stack().len(), 2);

    app.seen.refuses.borrow_mut().push("/shop/sale");
    let (new, sale) = (app.run("new"), app.run("sale"));
    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    for run in [new, sale] {
        assert_eq!(run.push(PageRoute::Index), Err(RouterError::Disposed));
    }
}

/// The entries that come back are entries the edit adds (ADR-0443 §4).
#[test]
fn a_returning_branch_is_guarded_entry_by_entry() {
    let mut app = App::open(&[]);
    app.go("/search");
    app.push("/search/item/2");
    app.go("/");
    app.push("/item/1");
    app.seen.refuses.borrow_mut().push("/search/item/2");
    app.seen.asked.take();
    let refused = |location| {
        let to = flui_view::navigation::RoutePath::parse(location).expect("a location");
        Err(RouterError::Refused { to })
    };
    let router = app.router();
    for edit in [
        router.go("/search"),
        router.push(at("/search")),
        router.replace(at("/search")),
    ] {
        assert_eq!(edit, refused("/search/item/2"));
    }
    assert_eq!(app.stack(), ["/", "/item/1"]);
    let asked = app.seen.asked.take();
    assert_eq!(asked, ["/search", "/search/item/2"].repeat(3));

    app.seen.redirects.set(true);
    router.push(at("/search")).expect("a redirect");
    app.settle();
    assert_eq!(app.stack(), ["/", "/item/1", "/about"]);
    assert!(app.back());
    app.seen.refuses.take();
    app.go("/search");
    assert_eq!(
        app.stack(),
        ["/search", "/search/item/2"],
        "a refusal left it parked"
    );
}

#[test]
fn a_guard_that_fails_as_a_branch_returns_changes_nothing() {
    let mut app = App::open(&[]);
    app.go("/search");
    let router = app.router();
    let failed = catch_unwind(AssertUnwindSafe(|| router.go("/item/13")));
    assert!(failed.is_err());
    assert_eq!(app.stack(), ["/search"]);
    app.go("/");
    assert_eq!(app.stack(), ["/"]);
}

/// The branch is the variant; two values of its prefix are two runs of it, so
/// the root of one does not bring back the other.
#[test]
fn a_branch_with_a_prefix_parameter_comes_back_for_its_own_value() {
    let mut app = App::open(&[]);
    app.push("/user/3");
    app.push("/user/3/item/1");
    app.go("/");
    app.go("/user/7");
    assert_eq!(app.stack(), ["/user/7"]);
    app.push("/user/3");
    assert_eq!(
        app.stack(),
        ["/user/7", "/user/3"],
        "two runs of one branch"
    );
    app.go("/");
    app.go("/user/3");
    assert_eq!(app.stack(), ["/user/7", "/user/3"]);
}

/// A stack to open on shows one branch of a branched run, its top one.
#[test]
fn a_router_opens_on_one_branch() {
    let rows: [(&[&str], &[&str]); 4] = [
        (
            &["/", "/search", "/search/item/1"],
            &["/search", "/search/item/1"],
        ),
        (&["/about", "/", "/search"], &["/about", "/search"]),
        (&["/", "/about", "/search"], &["/", "/about", "/search"]),
        (&["/shop", "/shop/sale"], &["/shop/sale"]),
    ];
    for (stack, opens) in rows {
        let mut app = App::open(stack);
        assert_eq!(app.stack(), opens);
        app.go("/");
        assert!(!app.stack().contains(&"/search".to_owned()));
    }
}

#[test]
fn a_switch_dismisses_the_popups_of_the_page_it_leaves() {
    let mut app = App::open(&[]);
    let page = app.seen.pages.borrow()["feed/"].last().cloned();
    let popup = PopupRoute::<()>::new(|_, _, _| SizedBox::new(5.0, 5.0).boxed());
    let shown = page
        .expect("the front page")
        .push_popup(popup)
        .expect("a popup");
    app.settle();
    let router = app.router();
    router.push(at("/search")).expect("a switch");
    app.settle();
    assert_eq!(resolved(shown), Some(None));
    assert_eq!(app.stack(), ["/search"]);
    assert_eq!(app.outer().len(), 1);
}

/// The page of a branch that returns before its old one has run its exit.
#[test]
fn a_branch_that_returns_at_once_shows_its_top_page() {
    let mut app = App::open(&[]);
    app.push("/item/1");
    for frames in 0..4 {
        app.router().go("/search").expect("a switch");
        for _ in 0..frames {
            let _ = app.host.pump(FRAME);
        }
        app.router().go("/").expect("a switch back");
        app.settle();
        assert_eq!(app.stack(), ["/", "/item/1"], "after {frames} frames");
        assert_eq!(app.current(), ["feed/item/1"], "after {frames} frames");
        assert_eq!(app.run("feed").stack().len(), 2);
    }
    assert!(app.back());
    assert_eq!(app.current(), ["feed/"]);
}
