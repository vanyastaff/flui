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

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::str::FromStr;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flui_foundation::{Listenable, ValueListenable, ValueNotifier};

use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    BlockerDecision, Branches, Guard, Listener, MaybePopped, NavigationBlocker, NavigationCause,
    Nested, Outlet, PageError, PageHandle, PopOutcome, PopScope, PopupRoute, Recheck, Restore,
    RouteResult, RouterError, SizedBox, TickerMode,
};

#[path = "branches/focus.rs"]
mod focus;
#[path = "branches/kept.rs"]
mod kept;
#[path = "branches/left.rs"]
mod left;
#[path = "branches/prefix.rs"]
mod prefix;
#[path = "branches/restored.rs"]
mod restored;
#[path = "branches/run_starts.rs"]
mod run_starts;
#[path = "branches/under.rs"]
mod under;

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/about")]
    About,
    #[nest("/", branches)]
    Tabs(Nested<TabRoute>),
    #[nest("/settings")]
    Settings(Nested<PageRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TabRoute {
    #[nest("/")]
    Feed(Nested<PageRoute>),
    #[nest("/search")]
    Search(Nested<PageRoute>),
    #[nest("/user/:user")]
    User {
        user: Hooked,
        route: Nested<PageRoute>,
    },
    #[nest("/shop", branches)]
    Shop(Nested<SectionRoute>),
    #[nest("/find")]
    Find(Nested<FindRoute>),
    #[nest("/library")]
    Library(Nested<LibraryRoute>),
    #[nest("/team/:team", branches)]
    Team {
        team: u32,
        route: Nested<SectionRoute>,
    },
}

/// A front page that a query edits in place.
#[derive(Routable, Debug, Clone, PartialEq)]
enum FindRoute {
    #[route("/")]
    Index {
        #[query]
        text: String,
    },
}

/// A branch with a page beside a branched nest.
#[derive(Routable, Debug, Clone, PartialEq)]
enum LibraryRoute {
    #[route("/detail")]
    Detail,
    #[nest("/", branches)]
    Shelves(Nested<SectionRoute>),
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

/// How many comparisons and printings run first, and what the one after them does.
type Hook = (u32, Box<dyn FnOnce()>);

thread_local! {
    /// What a comparison or a printing of a [`Hooked`] runs: a prefix that navigates.
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    /// Whether [`App::open`] shows the branches with `Branches`.
    static KEEPS: Cell<bool> = const { Cell::new(false) };
}

/// A prefix parameter that runs [`HOOK`] when it is compared or printed.
#[derive(Debug, Clone)]
struct Hooked(u32);

impl Hooked {
    fn run_hook() {
        match HOOK.take() {
            Some((0, hook)) => hook(),
            Some((left, hook)) => HOOK.set(Some((left - 1, hook))),
            None => {}
        }
    }
}

impl PartialEq for Hooked {
    fn eq(&self, other: &Self) -> bool {
        Self::run_hook();
        self.0 == other.0
    }
}

impl Eq for Hooked {}

impl FromStr for Hooked {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

impl fmt::Display for Hooked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Self::run_hook();
        write!(f, "{}", self.0)
    }
}

fn at(location: &str) -> AppRoute {
    AppRoute::parse(location).expect("a location of the application")
}

/// What the pages and the guard saw.
#[derive(Default)]
struct PageLog {
    app: RefCell<Option<RouterHandle<AppRoute>>>,
    tabs: RefCell<Option<RouterHandle<TabRoute>>>,
    library: RefCell<Option<RouterHandle<LibraryRoute>>>,
    /// The handle of the run each page is in, by the prefix of its branch.
    runs: RefCell<BTreeMap<String, RouterHandle<PageRoute>>>,
    /// Each page built, by its branch and its own location.
    pages: RefCell<BTreeMap<String, Vec<PageHandle>>>,
    /// The navigator the tabs' shell is on.
    outer: RefCell<Option<NavigatorHandle>>,
    tabs_page: RefCell<Option<PageHandle>>,
    /// The page of `/about`, or of `/library/detail`: it stands between two runs.
    between: RefCell<Option<PageHandle>>,
    /// The location the tabs' shell was last built from.
    shell: RefCell<Option<String>>,
    /// The locations the guard refuses.
    refuses: RefCell<Vec<&'static str>>,
    /// Whether it fails on an entry of the item 13.
    fails: Cell<bool>,
    /// Whether it sends those to `/about` instead.
    redirects: Cell<bool>,
    /// The pages that refuse to leave, by the name they are built under, and the
    /// shells that do, by their branch.
    vetoes: RefCell<Vec<&'static str>>,
    /// What the scope of each page heard of its pops.
    told: RefCell<Vec<(String, PopOutcome, Option<u32>)>>,
    /// What the scope in the shell of each branch heard.
    shells_told: RefCell<Vec<(String, PopOutcome, Option<u32>)>>,
    /// What each page answered for itself as it was last built.
    answers: RefCell<BTreeMap<String, Answers>>,
    /// The pages a pointer went down on.
    pressed: RefCell<Vec<String>>,
    /// How often a blocker of a page refused an edit.
    blocked: Rc<Cell<u32>>,
    /// Builds the tabs' shell again, with a new page function.
    rebuild: OnceCell<Rc<ValueNotifier<u32>>>,
    /// Run by the next scope that hears its page left.
    leaves: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Whether every page blocks each edit.
    blocks: Rc<Cell<bool>>,
    /// The state of each page mounted now, by name: which mount of it this is.
    mounted: RefCell<BTreeMap<String, u32>>,
    mounts: Cell<u32>,
    /// How often the shell of each branch was built.
    shells: RefCell<BTreeMap<String, u32>>,
    /// Whether `Branches` shows the branches, and not an `Outlet`.
    keeps: Cell<bool>,
    /// Those it was asked about as the application opened, and why.
    opened: RefCell<Vec<(String, NavigationCause)>>,
    /// The locations the guard was asked about.
    asked: RefCell<Vec<String>>,
    causes: RefCell<Vec<(String, NavigationCause)>>,
}

impl PageLog {
    fn rebuild(&self) -> Rc<ValueNotifier<u32>> {
        let rebuild = self.rebuild.get_or_init(|| Rc::new(ValueNotifier::new(0)));
        Rc::clone(rebuild)
    }
}

/// A page's content, whose state says while it is mounted.
#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
struct Mounted {
    name: String,
    page_log: Rc<PageLog>,
}

/// What a page reads of itself and of what is around it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Answers {
    is_current: bool,
    can_pop: bool,
    ticks: bool,
}

struct MountedState {
    name: String,
    page_log: Rc<PageLog>,
}

impl StatefulView for Mounted {
    type State = MountedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> MountedState {
        let mount = self.page_log.mounts.get() + 1;
        self.page_log.mounts.set(mount);
        let mut mounted = self.page_log.mounted.borrow_mut();
        mounted.insert(self.name.clone(), mount);
        MountedState {
            name: self.name.clone(),
            page_log: Rc::clone(&self.page_log),
        }
    }
}

impl ViewState<Mounted> for MountedState {
    fn build(&self, _view: &Mounted, ctx: &dyn BuildContext) -> impl IntoView {
        let page = PageHandle::of(ctx).expect("a page of a Router");
        let answers = Answers {
            is_current: page.is_current(),
            can_pop: page.can_pop(),
            ticks: TickerMode::is_enabled(ctx),
        };
        let name = &self.name;
        self.page_log
            .answers
            .borrow_mut()
            .insert(name.clone(), answers);
        let (page_log, name) = (Rc::clone(&self.page_log), name.clone());
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(move |_, _| page_log.pressed.borrow_mut().push(name.clone()))
            .child(SizedBox::new(10.0, 10.0))
    }

    fn dispose(&mut self) {
        self.page_log.mounted.borrow_mut().remove(&self.name);
    }
}

fn pages(page_log: &Rc<PageLog>, branch: impl Into<String>) -> BoxedView {
    let branch = branch.into();
    let vetoed = page_log.vetoes.borrow().contains(&branch.as_str());
    let (heard, told) = (branch.clone(), Rc::clone(page_log));
    let page_log = Rc::clone(page_log);
    let outlet = Outlet::new(move |route: &PageRoute, ctx: &dyn BuildContext| {
        let run = Router::<PageRoute>::of(ctx).expect("a run's handle");
        page_log.runs.borrow_mut().insert(branch.clone(), run);
        let page = PageHandle::of(ctx).expect("a page of a Router");
        let name = format!("{branch}{}", route.to_path());
        page_log
            .pages
            .borrow_mut()
            .entry(name.clone())
            .or_default()
            .push(page);
        let vetoed = page_log.vetoes.borrow().contains(&name.as_str());
        let (told, blocks) = (Rc::clone(&page_log), Rc::clone(&page_log.blocks));
        let blocked = Rc::clone(&page_log.blocked);
        let heard = name.clone();
        let content = NavigationBlocker::<AppRoute>::new(Mounted {
            name,
            page_log: Rc::clone(&page_log),
        })
        .on_blocked(move |_, _| blocked.set(blocked.get() + 1))
        .when_fn(move |_| {
            if blocks.get() {
                BlockerDecision::Block
            } else {
                BlockerDecision::Allow
            }
        });
        PopScope::<u32>::returning(content)
            .can_pop(!vetoed)
            .on_pop_invoked(move |_, pop| {
                let heard = (heard.clone(), pop.outcome(), pop.result().copied());
                told.told.borrow_mut().push(heard);
                let leaves = told.leaves.take();
                if let Some(leaves) = leaves {
                    leaves();
                }
            })
            .boxed()
    });
    PopScope::<u32>::returning(outlet)
        .can_pop(!vetoed)
        .on_pop_invoked(move |_, pop| {
            let heard = (heard.clone(), pop.outcome(), pop.result().copied());
            told.shells_told.borrow_mut().push(heard);
        })
        .boxed()
}

/// What shows the branches of a run: `Branches`, or an `Outlet`.
fn branches<C: flui_widgets::__derive::BranchedRoute>(
    page_log: &Rc<PageLog>,
    page: impl Fn(&C, &dyn BuildContext) -> BoxedView + 'static,
) -> BoxedView {
    if page_log.keeps.get() {
        Branches::new(page).boxed()
    } else {
        Outlet::new(page).boxed()
    }
}

fn sections(page_log: &Rc<PageLog>, under: &str) -> BoxedView {
    let under = under.to_owned();
    let inner = Rc::clone(page_log);
    branches(
        page_log,
        move |route: &SectionRoute, _: &dyn BuildContext| match route {
            SectionRoute::New(_) => pages(&inner, format!("{under}new")),
            SectionRoute::Sale(_) => pages(&inner, format!("{under}sale")),
        },
    )
}

fn tabs(page_log: &Rc<PageLog>) -> BoxedView {
    let inner = Rc::clone(page_log);
    branches(page_log, move |route: &TabRoute, ctx: &dyn BuildContext| {
        let page_log = &inner;
        *page_log.tabs.borrow_mut() = Router::<TabRoute>::of(ctx).ok();
        let shell = route.to_path().to_string();
        *page_log.shells.borrow_mut().entry(shell).or_default() += 1;
        match route {
            TabRoute::Feed(_) => pages(page_log, "feed"),
            TabRoute::Search(_) => pages(page_log, "search"),
            TabRoute::User { user, .. } => pages(page_log, format!("user/{}", user.0)),
            TabRoute::Team { team, .. } => sections(page_log, &format!("team/{team}/")),
            TabRoute::Shop(_) => sections(page_log, ""),
            TabRoute::Find(_) => {
                Outlet::new(|_: &FindRoute, _| SizedBox::new(10.0, 10.0).boxed()).boxed()
            }
            TabRoute::Library(_) => {
                let page_log = Rc::clone(page_log);
                Outlet::new(move |route: &LibraryRoute, ctx: &dyn BuildContext| {
                    *page_log.library.borrow_mut() = Router::<LibraryRoute>::of(ctx).ok();
                    match route {
                        LibraryRoute::Detail => {
                            *page_log.between.borrow_mut() = PageHandle::of(ctx);
                            SizedBox::new(10.0, 10.0).boxed()
                        }
                        LibraryRoute::Shelves(_) => sections(&page_log, ""),
                    }
                })
                .boxed()
            }
        }
    })
}

struct App {
    t: Tester,
    page_log: Rc<PageLog>,
}

impl App {
    /// The application on `stack`, over the feed's front page as its floor.
    fn open(stack: &[&str]) -> Self {
        Self::restoring(Restore::new(stack.iter().map(|it| at(it)).collect()))
    }

    /// [`open`](Self::open) with what `restore` holds.
    fn restoring(restore: Restore<AppRoute>) -> Self {
        Self::opening(restore, PageLog::default())
    }

    /// [`restoring`](Self::restoring), with a guard that answers as `page_log` says
    /// from the start.
    fn opening(restore: Restore<AppRoute>, page_log: PageLog) -> Self {
        let page_log = Rc::new(page_log);
        page_log.keeps.set(KEEPS.get());
        let (built, asked) = (Rc::clone(&page_log), Rc::clone(&page_log));
        let router = Router::new(at("/"), move |route: &AppRoute, ctx: &dyn BuildContext| {
            *built.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::About => {
                    *built.between.borrow_mut() = PageHandle::of(ctx);
                    SizedBox::new(10.0, 10.0).boxed()
                }
                AppRoute::Settings(_) => pages(&built, "settings"),
                AppRoute::Tabs(_) => {
                    *built.outer.borrow_mut() = NavigatorHandle::maybe_of(ctx);
                    *built.tabs_page.borrow_mut() = PageHandle::of(ctx);
                    *built.shell.borrow_mut() = Some(route.to_path().to_string());
                    let page_log = Rc::clone(&built);
                    let rebuild = built.rebuild() as Rc<dyn ValueListenable<u32>>;
                    ValueListenableBuilder::new(rebuild, move |_, _, _| tabs(&page_log)).boxed()
                }
            }
        })
        .restore(restore)
        .guard(move |navigation| {
            let to = navigation.to().to_path().to_string();
            asked.asked.borrow_mut().push(to.clone());
            let cause = navigation.cause();
            asked.causes.borrow_mut().push((to.clone(), cause));
            assert!(
                !to.ends_with("/item/13") || !asked.fails.get(),
                "the guard fails"
            );
            if !asked.refuses.borrow().contains(&to.as_str()) {
                Guard::Allow
            } else if asked.redirects.get() {
                Guard::Redirect(AppRoute::About)
            } else {
                Guard::Refuse
            }
        });
        let window = TestWindow::new(WindowSpec::new(200, 200));
        let t = Tester::mount_in(router, window);
        let mut app = Self { t, page_log };
        app.settle();
        app.page_log.asked.take();
        app.page_log.opened.replace(app.page_log.causes.take());
        app
    }

    fn settle(&mut self) {
        for _ in 0..10 {
            self.t.pump_for(FRAME);
        }
    }

    fn router(&self) -> RouterHandle<AppRoute> {
        self.page_log
            .app
            .borrow()
            .clone()
            .expect("a page was built")
    }

    fn run(&self, branch: &str) -> RouterHandle<PageRoute> {
        self.page_log.runs.borrow()[branch].clone()
    }

    fn go(&mut self, location: &str) {
        self.router().go(location).expect("an edit");
        self.settle();
    }

    fn push(&mut self, location: &str) {
        self.router().push(at(location)).expect("an edit");
        self.settle();
    }

    fn replace(&mut self, location: &str) {
        self.router().replace(at(location)).expect("an edit");
        self.settle();
    }

    /// Push a page that waits for a value.
    fn push_for_result(&mut self, location: &str) -> RouteResult<u32> {
        let result = self.router().push_for_result(at(location));
        self.settle();
        result.expect("a push")
    }

    /// Open a popup over the page `name` whose scope runs `leaves` as it goes.
    fn popup(&mut self, name: &str, leaves: impl Fn() + 'static) {
        let leaves = Rc::new(leaves);
        let popup = PopupRoute::<()>::new(move |_, _, _| {
            let leaves = Rc::clone(&leaves);
            PopScope::new(SizedBox::new(5.0, 5.0))
                .on_pop_invoked(move |_, _| leaves())
                .boxed()
        });
        let page = self.page_log.pages.borrow()[name].last().cloned();
        let shown = page.expect("the page").push_popup(popup);
        drop(shown.expect("a popup"));
        self.settle();
    }

    /// Every entry, those of the branches not shown included, as a `recheck`
    /// asks about them.
    fn all(&self) -> Vec<String> {
        self.page_log.asked.take();
        assert_eq!(self.router().recheck(), Ok(Recheck::Unchanged));
        self.page_log.asked.take()
    }

    fn back(&mut self) -> bool {
        let handled = self.t.platform().system_back();
        self.settle();
        handled
    }

    fn stack(&self) -> Vec<String> {
        let stack = self.router().stack();
        stack.iter().map(|it| it.to_path().to_string()).collect()
    }

    /// The pages of branches that are current.
    fn current(&self) -> Vec<String> {
        let pages = self.page_log.pages.borrow();
        let current = pages
            .iter()
            .filter(|(_, built)| built.iter().any(PageHandle::is_current));
        current.map(|(name, _)| name.clone()).collect()
    }

    /// The routes on the outer navigator.
    fn outer(&self) -> Vec<flui_widgets::RouteId> {
        let outer = self.page_log.outer.borrow();
        outer.as_ref().expect("the shell was built").route_ids()
    }
}

/// What `result` resolved to, if it has.
fn resolved<T: 'static>(mut result: RouteResult<T>) -> Poll<Option<T>> {
    Pin::new(&mut result).poll(&mut Context::from_waker(Waker::noop()))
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
        let shell = app.page_log.shell.borrow().clone();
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
    assert_eq!(resolved(waits), Poll::Ready(Some(9)));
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
}

/// The handle of the branched run switches its branches as the Router's does.
#[test]
fn the_branched_runs_handle_switches_its_branches() {
    let mut app = App::open(&["/about", "/"]);
    app.push("/item/1");
    let tabs = app
        .page_log
        .tabs
        .borrow()
        .clone()
        .expect("the shell was built");
    tabs.go("/search").expect("a switch");
    app.settle();
    assert_eq!(app.stack(), ["/about", "/search"]);
    tabs.push(TabRoute::Feed(Nested::new(PageRoute::Index)))
        .expect("a switch");
    app.settle();
    assert_eq!(app.stack(), ["/about", "/", "/item/1"]);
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
    app.page_log.asked.take();
    assert_eq!(router.recheck(), Ok(Recheck::Unchanged));
    let asked = app.page_log.asked.take();
    assert_eq!(asked[0], "/", "the stack is asked about first");
    let place = |location: &str| {
        let place = asked.iter().position(|it| it == location);
        place.unwrap_or_else(|| panic!("{location} was not asked about: {asked:?}"))
    };
    assert!(
        place("/shop/sale") < place("/shop"),
        "an outer branch before the one parked in it"
    );

    app.page_log.refuses.borrow_mut().push("/shop/item/1");
    app.page_log.redirects.set(true);
    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    app.settle();
    assert_eq!(
        app.stack(),
        ["/"],
        "a parked entry sends the Router nowhere"
    );
    assert_eq!(resolved(waits), Poll::Ready(None));
    assert_eq!(app.run("new").stack(), [PageRoute::Index]);
    assert_eq!(app.run("sale").stack().len(), 2);

    app.page_log.refuses.borrow_mut().push("/shop/sale");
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
    app.page_log.refuses.borrow_mut().push("/search/item/2");
    app.page_log.asked.take();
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
    let asked = app.page_log.asked.take();
    assert_eq!(asked, ["/search", "/search/item/2"].repeat(3));

    app.page_log.redirects.set(true);
    router.push(at("/search")).expect("a redirect");
    app.settle();
    assert_eq!(app.stack(), ["/", "/item/1", "/about"]);
    assert!(app.back());
    app.page_log.refuses.take();
    app.go("/search");
    assert_eq!(
        app.stack(),
        ["/search", "/search/item/2"],
        "a refusal left it parked"
    );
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

/// A branched run is of one value of its prefix: an edit to another value of it
/// starts a run of its own, and does not bring back what the first parked.
#[test]
fn a_branched_run_is_taken_over_by_its_own_value_alone() {
    let mut app = App::open(&["/team/7"]);
    app.push("/team/7/item/1");
    app.go("/team/7/sale");
    app.go("/team/3");
    assert_eq!(app.stack(), ["/team/3"]);
    app.go("/team/3/sale");
    app.go("/team/3");
    assert_eq!(app.stack(), ["/team/3"], "its own branch");

    let mut app = App::open(&["/team/7"]);
    app.push("/team/7/item/1");
    app.go("/team/7/sale");
    app.go("/team/7");
    assert_eq!(app.stack(), ["/team/7", "/team/7/item/1"]);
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
    let page = app.page_log.pages.borrow()["feed/"].last().cloned();
    let popup = PopupRoute::<()>::new(|_, _, _| SizedBox::new(5.0, 5.0).boxed());
    let shown = page
        .expect("the front page")
        .push_popup(popup)
        .expect("a popup");
    app.settle();
    let router = app.router();
    router.push(at("/search")).expect("a switch");
    app.settle();
    assert_eq!(resolved(shown), Poll::Ready(None));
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
            app.t.pump_for(FRAME);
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

#[test]
fn a_link_into_a_parked_branch_replaces_its_run() {
    let mut app = App::open(&[]);
    let waits = app.push_for_result("/item/1");
    app.go("/search");
    assert_eq!(app.all(), ["/search", "/", "/item/1"]);
    app.go("/item/5");
    assert_eq!(app.stack(), ["/", "/item/5"]);
    assert_eq!(
        resolved(waits),
        Poll::Ready(None),
        "the entry it replaced is gone"
    );
    assert_eq!(app.current(), ["feed/item/5"]);
}

/// A page that is waited for is one of its own, so what is parked for its
/// branch gives way to it.
#[test]
fn a_push_for_result_of_a_branch_root_adds_its_own_page() {
    let mut app = App::open(&["/about", "/"]);
    app.go("/search");
    app.push("/search/item/2");
    app.go("/");
    let waits = app.push_for_result("/search");
    assert_eq!(app.stack(), ["/search"]);
    app.go("/");
    assert_eq!(app.all(), ["/", "/search"], "what was parked is replaced");
    app.go("/search");
    app.replace("/about");
    assert_eq!(resolved(waits), Poll::Ready(None));
}

#[test]
fn a_page_that_switches_the_branch_answers_with_its_value() {
    let mut app = App::open(&[]);
    app.push("/about");
    app.push("/");
    let waits = app.push_for_result("/search");
    assert_eq!(app.stack(), ["/", "/about", "/search"]);
    assert_eq!(app.router().pop_with(7_u32), Ok(true));
    app.settle();
    assert_eq!(resolved(waits), Poll::Ready(Some(7)));
    assert_eq!(app.stack(), ["/", "/about"], "the shell goes with it");
}

/// The run of the tabs is of the tabs alone: an entry of another nest that a
/// `go` adds over the page at `/` starts a run of its own.
#[test]
fn a_go_from_a_branch_to_another_nest_starts_its_run() {
    let mut app = App::open(&[]);
    app.go("/search");
    let search = app.run("search");
    app.go("/settings");
    assert_eq!(app.stack(), ["/", "/settings"]);
    assert_eq!(app.current(), ["settings/"]);
    assert_eq!(app.outer().len(), 2);
    assert!(app.back());
    assert_eq!(app.current(), ["feed/"]);
    app.go("/search");
    assert_eq!(search.stack(), [PageRoute::Index], "the tabs' run stayed");
}

#[test]
fn a_replace_of_a_page_over_the_shell_brings_a_branch_back() {
    let mut app = App::open(&[]);
    app.go("/search");
    let waits = app.push_for_result("/search/item/2");
    app.go("/");
    app.push("/item/1");
    app.push("/about");
    app.replace("/search");
    assert_eq!(app.stack(), ["/search", "/search/item/2"]);
    assert_eq!(resolved(waits), Poll::Pending);
    app.go("/");
    assert_eq!(app.stack(), ["/", "/item/1"]);
}

#[test]
fn a_go_takes_the_branches_from_over_a_page() {
    let mut app = App::open(&["/about", "/"]);
    let waits = app.push_for_result("/item/1");
    app.go("/search");
    assert_eq!(app.stack(), ["/search"], "the page under the tabs has left");
    assert_eq!(app.current(), ["search/"]);
    app.go("/");
    assert_eq!(app.stack(), ["/", "/item/1"]);
    assert_eq!(app.current(), ["feed/item/1"]);
    assert_eq!(resolved(waits), Poll::Pending);
}

#[test]
fn a_run_under_a_page_keeps_its_branch() {
    let mut app = App::open(&[]);
    app.push("/item/1");
    app.push("/about");
    app.push("/search");
    assert_eq!(app.stack(), ["/", "/item/1", "/about", "/search"]);
    app.push("/search/item/2");
    app.go("/");
    assert_eq!(app.stack(), ["/"], "the lower tabs' own front page");
    app.push("/about");
    app.push("/user/7");
    app.replace("/item/9");
    assert_eq!(app.stack(), ["/", "/about", "/item/9"]);
    assert_eq!(app.outer().len(), 3);
}

#[test]
fn parked_runs_leave_with_their_shell() {
    let mut app = App::open(&["/about", "/"]);
    let waits = app.push_for_result("/item/1");
    app.go("/search");
    assert_eq!(app.all(), ["/search", "/", "/item/1"]);
    let feed = app.run("feed");
    app.replace("/about");
    assert_eq!(resolved(waits), Poll::Ready(None));
    assert_eq!(feed.push(PageRoute::Index), Err(RouterError::Disposed));
    app.go("/");
    assert_eq!(app.stack(), ["/"], "a new shell has nothing parked");
}

#[test]
fn a_guard_that_fails_as_a_branch_returns_changes_nothing() {
    let mut app = App::open(&[]);
    app.push("/item/13");
    app.go("/search");
    app.page_log.fails.set(true);
    let router = app.router();
    for edit in [RouterHandle::go, |router: &RouterHandle<_>, to: &str| {
        router.push(at(to))
    }] {
        let failed = flui_foundation::panic::catch(|| edit(&router, "/"));
        assert!(failed.is_err(), "the guard is asked about what comes back");
        assert_eq!(app.stack(), ["/search"]);
    }
    app.page_log.fails.set(false);
    app.go("/");
    assert_eq!(app.stack(), ["/", "/item/13"]);
}

/// The scope of a popup that an edit dismisses switches to the branch the edit
/// goes to: its entries come back once.
#[test]
fn a_branch_that_a_popup_brings_back_comes_back_once() {
    for (edit, stack) in [
        ("push", &["/search", "/search/item/2", "/search"][..]),
        ("replace", &["/search", "/search"][..]),
        ("go", &["/search"][..]),
    ] {
        let mut app = App::open(&[]);
        app.go("/search");
        app.push("/search/item/2");
        app.go("/");
        let router = app.router();
        let leaves = router.clone();
        app.popup("feed/", move || leaves.go("/search").expect("a switch"));
        match edit {
            "push" => router.push(at("/search")),
            "replace" => router.replace(at("/search")),
            _ => router.go("/search"),
        }
        .expect("an edit");
        app.settle();
        assert_eq!(app.stack(), stack, "{edit}");
        for left in (0..stack.len() - 1).rev() {
            assert!(app.back());
            assert_eq!(app.stack(), stack[..=left], "{edit}: one Back, one entry");
        }
    }
}

/// The scope parks the branch the push goes to: it comes back with its stack.
#[test]
fn a_branch_that_a_popup_parks_comes_back_whole() {
    let mut app = App::open(&[]);
    app.go("/search");
    let waits = app.push_for_result("/search/item/2");
    let router = app.router();
    let leaves = router.clone();
    app.popup("search/item/2", move || leaves.go("/").expect("a switch"));
    router.push(at("/search")).expect("a push");
    app.settle();
    assert_eq!(app.stack(), ["/search", "/search/item/2"]);
    assert_eq!(resolved(waits), Poll::Pending);
}

/// Edits whose routes navigate as they are compared or printed, at any point: each
/// branch is parked once, and the run shown is of one.
#[test]
fn a_prefix_that_navigates_leaves_each_branch_once() {
    let detours: [fn(&RouterHandle<AppRoute>); 5] = [
        |router| drop(router.go("/search")),
        |router| {
            drop(router.go("/"));
            drop(router.go("/search"));
        },
        |router| drop(router.replace(AppRoute::About)),
        |router| drop(router.push(at("/user/7/item/4"))),
        |router| drop(router.go("/user/7")),
    ];
    let edits: [fn(&RouterHandle<AppRoute>); 7] = [
        |router| drop(router.push(at("/user/3"))),
        |router| drop(router.replace(at("/user/3"))),
        |router| drop(router.go("/user/3")),
        |router| drop(router.push(at("/user/7"))),
        |router| drop(router.replace(at("/user/7"))),
        |router| drop(router.go("/user/7")),
        |router| drop(router.go("/user/7/item/5")),
    ];
    let mut ran = 0;
    for case in 0..70 {
        let (edit, detour, parked) = (case / 10, case / 2 % 5, case % 2 == 1);
        for point in 0.. {
            let mut app = App::open(&[]);
            app.push("/item/1");
            app.go("/user/7");
            app.push("/user/7/item/2");
            if parked {
                app.go("/");
            }
            let router = app.router();
            let fired = Rc::new(Cell::new(false));
            let (hooked, fires) = (router.clone(), Rc::clone(&fired));
            HOOK.set(Some((
                point,
                Box::new(move || {
                    fires.set(true);
                    detours[detour](&hooked);
                }),
            )));
            edits[edit](&router);
            drop(HOOK.take());
            if !fired.get() {
                break;
            }
            ran += 1;
            app.settle();
            let case = format!("edit {edit}, detour {detour}, {parked}, point {point}");
            check_branches(&mut app, &case);
        }
    }
    assert!(ran > 100, "{ran}");
}

/// Consecutive entries are of one branch, each branch not shown is parked once
/// with its stack from the root, and one Back takes one entry.
fn check_branches(app: &mut App, case: &str) {
    fn branch(location: &str) -> &str {
        match location.split('/').nth(1).expect("an absolute path") {
            "item" => "",
            first => first,
        }
    }
    let all = app.all();
    let stack = app.stack();
    for pair in stack.windows(2) {
        let [under, over] = [branch(&pair[0]), branch(&pair[1])];
        let one_run = under != "about" && over != "about";
        assert!(!one_run || under == over, "{case}: {stack:?} mixes two");
    }
    let parked: Vec<_> = all[stack.len()..].iter().map(|it| branch(it)).collect();
    let mut runs = parked.clone();
    runs.dedup();
    let once = |run: &&str| runs.iter().filter(|it| **it == *run).count() == 1;
    assert!(runs.iter().all(once), "{case}: {all:?}");
    if stack.len() == 1 || !stack.iter().any(|it| it == "/about") {
        assert!(!parked.contains(&branch(&stack[0])), "{case}: {all:?}");
    }
    let mut locations = all[stack.len()..].to_vec();
    locations.sort();
    locations.dedup();
    assert_eq!(locations.len(), parked.len(), "{case}: {all:?}");
    let covered = stack.last().is_some_and(|top| top == "/about");
    assert_eq!(app.current().len(), usize::from(!covered), "{case}");
    for left in (1..stack.len()).rev() {
        assert!(app.back(), "{case}");
        assert_eq!(app.stack(), stack[..left], "{case}");
    }
}

#[test]
fn a_recheck_that_cuts_a_parked_branch_tells_its_handle() {
    let mut app = App::open(&[]);
    app.push("/item/1");
    let feed = app.run("feed");
    app.go("/search");
    let told = Rc::new(Cell::new(0));
    let tells = Rc::clone(&told);
    let _listens = feed.listen(Rc::new(move || tells.set(tells.get() + 1)));
    app.page_log.refuses.borrow_mut().push("/item/1");
    assert_eq!(app.router().recheck(), Ok(Recheck::Cut));
    app.settle();
    assert_eq!(feed.stack(), [PageRoute::Index]);
    assert_eq!(told.get(), 1);
}

/// A branch left before the frame that would show it: its shell mounts as it
/// goes, with its page.
#[test]
fn a_branch_left_before_its_first_frame_shows_no_error() {
    let mut app = App::open(&[]);
    app.router().push(at("/user/7")).expect("a push");
    app.router().push(at("/search")).expect("a push");
    let ((), log) = flui_testing::log_capture::capture(|| app.settle());
    assert_eq!(log.count_containing("no routes"), 0, "{log}");
    assert_eq!(app.current(), ["search/"]);
    app.go("/user/7");
    assert_eq!(app.current(), ["user/7/"]);
}

#[test]
fn runs_parked_inside_a_parked_run_leave_with_the_outer_shell() {
    let mut app = App::open(&["/shop"]);
    let waits = app.push_for_result("/shop/item/1");
    app.go("/shop/sale");
    app.go("/search");
    assert_eq!(resolved(waits), Poll::Pending);
    assert_eq!(
        app.all(),
        ["/search", "/shop/sale", "/shop", "/shop/item/1"]
    );
    let inside = app.run("new");
    app.replace("/about");
    assert_eq!(app.all(), ["/about"]);
    assert_eq!(inside.push(PageRoute::Index), Err(RouterError::Disposed));
}

#[test]
fn a_go_after_a_popup_cut_what_was_parked_brings_back_what_is_left() {
    let mut app = App::open(&[]);
    app.go("/search");
    app.push("/search/item/2");
    app.go("/");
    let router = app.router();
    let (page_log, leaves) = (Rc::clone(&app.page_log), router.clone());
    app.popup("feed/", move || {
        page_log.refuses.borrow_mut().push("/search/item/2");
        assert_eq!(leaves.recheck(), Ok(Recheck::Cut));
    });
    router.go("/search").expect("an edit");
    app.settle();
    assert_eq!(app.stack(), ["/search"], "the guard refused the other");
}

#[test]
fn a_go_after_a_popup_parked_a_newer_stack_brings_back_that_one() {
    let mut app = App::open(&[]);
    app.go("/search");
    app.push("/search/item/2");
    app.go("/");
    let router = app.router();
    let leaves = router.clone();
    app.popup("feed/", move || {
        leaves.go("/search/item/9").expect("an edit");
        leaves.go("/").expect("an edit");
    });
    router.go("/search").expect("an edit");
    app.settle();
    assert_eq!(app.stack(), ["/search", "/search/item/9"]);
}

#[test]
fn a_tab_tap_asks_the_guard_once_for_each_entry() {
    let mut app = App::open(&[]);
    app.go("/search");
    app.go("/");
    app.page_log.asked.take();
    app.go("/search");
    assert_eq!(app.page_log.asked.take(), ["/search"]);
}

#[test]
fn a_replace_beside_a_branched_nest_inside_a_branch_brings_its_branch_back() {
    let mut app = App::open(&["/library/sale", "/library/sale/item/1"]);
    app.go("/library");
    app.push("/library/detail");
    app.replace("/library/sale");
    assert_eq!(app.stack(), ["/library/sale", "/library/sale/item/1"]);
}

#[test]
fn a_go_keeps_the_topmost_tabs() {
    let mut app = App::open(&["/", "/about", "/search", "/search/item/2"]);
    app.push("/user/7");
    assert_eq!(app.stack(), ["/", "/about", "/user/7"]);
    app.go("/search");
    assert_eq!(app.stack(), ["/search", "/search/item/2"]);
    assert_eq!(app.outer().len(), 1);
}
