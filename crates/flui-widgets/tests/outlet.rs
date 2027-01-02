//! A run of a Router's stack shown by an `Outlet` (ADR-0443 §2): the outer
//! navigator holds one shell per run, the run's `Outlet` one page per entry,
//! and the Router's stack stays the one flat list of values.
//!
//! # Scenarios
//!
//! A stack with a run opens with one shell on the outer navigator and the
//! run's pages in the `Outlet`, in the first frame for a deep link. A push
//! that continues the top run adds an inner page and keeps the shell; one of
//! another variant, or of other prefix parameters, adds an outer page. A pop
//! of an inner page, a Router pop and a system Back each take the run's top
//! entry off the stack, and a Router pop takes a popup on the `Outlet`'s
//! navigator first. A replacement continues the run below the replaced
//! entry, and a replaced bottom entry takes its shell with it. A `go` whose
//! page fails to build changes nothing. A page of a covered run does not
//! pop itself. A remounted `Outlet` takes its run over; a second `Outlet`
//! for one run, one of another child type and one under no shell show
//! nothing.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;

use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{ChangeNotifier, Listenable, ValueListenable, ValueNotifier};
use flui_testing::log_capture;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::GlobalKey;
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    AnimatedBuilder, Column, Expanded, LayoutBuilder, Nested, Outlet, PageError, PageHandle,
    PopScope, PopupRoute, Restore, SizedBox, ValueListenableBuilder,
};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/login")]
    Login,
    #[route("/boom/:fuse")]
    Boom { fuse: Fuse },
    #[nest("/settings")]
    Settings(Nested<SettingsRoute>),
    #[nest("/other")]
    Other(Nested<OtherRoute>),
    #[nest("/org/:org")]
    Org {
        org: u32,
        route: Nested<SettingsRoute>,
    },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/", returns = i32)]
    Index,
    #[route("/privacy", returns = i32)]
    Privacy,
    #[route("/security", returns = i32)]
    Security,
    #[route("/gate", returns = OnDrop)]
    Gate,
    #[route("/note/:fuse")]
    Note { fuse: Fuse },
}

/// A value that runs code of its own as it drops.
pub(crate) struct OnDrop(pub(crate) Option<Box<dyn FnOnce()>>);

impl Drop for OnDrop {
    fn drop(&mut self) {
        if let Some(run) = self.0.take() {
            run();
        }
    }
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum OtherRoute {
    #[route("/")]
    Start,
}

thread_local! {
    /// Whether a `Fuse` panics when it is printed.
    static LIT: Cell<bool> = const { Cell::new(false) };
    /// Whether the next `Fuse` dropped panics.
    static BURNS_ON_DROP: Cell<bool> = const { Cell::new(false) };
    /// What the next `Fuse` printed does: it navigates.
    static DETOUR: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// A route parameter whose printing panics while [`LIT`] is set: a route
/// whose `to_path` fails, or navigates while [`DETOUR`] is set.
#[derive(Debug, Clone, PartialEq)]
struct Fuse(u32);

impl FromStr for Fuse {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

impl Drop for Fuse {
    fn drop(&mut self) {
        assert!(!BURNS_ON_DROP.take(), "a route panics as it is dropped");
    }
}

impl fmt::Display for Fuse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        assert!(!LIT.get(), "a route's `to_path` panics");
        let detour = DETOUR.take();
        if let Some(detour) = detour {
            detour();
        }
        write!(f, "{}", self.0)
    }
}

/// The layout of a shell that places no `Outlet`.
const NO_OUTLET: u8 = 6;

/// The layout of a shell that places its `Outlet` once it knows its size.
const ADAPTIVE: u8 = 7;

/// A detour that sends `router` to `/login`.
fn to_login(router: &RouterHandle<AppRoute>) -> Box<dyn FnOnce()> {
    let router = router.clone();
    Box::new(move || router.go("/login").expect("the Router takes the detour"))
}

/// What the pages of the app under test saw when they built, and what the
/// next build of a shell does.
#[derive(Default)]
struct PageLog {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    /// The navigator the outer pages and shells are on.
    outer: RefCell<Option<NavigatorHandle>>,
    /// Each inner page built, with the navigator it is on, in build order.
    inner: RefCell<Vec<(PageHandle, NavigatorHandle)>>,
    /// Each inner page built, with its handle and the generation of the
    /// `Outlet` that built it, in build order.
    inner_pages: RefCell<Vec<(SettingsRoute, PageHandle, u32)>>,
    /// The route of each shell built, in build order, with its page.
    shells: RefCell<Vec<(AppRoute, PageHandle)>>,
    /// Pages a second `Outlet` built.
    second_outlet_pages: Cell<usize>,
    /// Pages an `Outlet` under no shell built.
    stray_outlet_pages: Cell<usize>,
    /// The generation the next shell build gives its `Outlet`.
    generation: Cell<u32>,
    /// The layout of the next shell build: 0 places its `Outlet`, 1 a
    /// second one after it, 2 the second alone, 3 it under a new parent, 4
    /// two with a `Leaving` on each side of the first, 5 three, each shown
    /// while `PageLog::shown` holds its index, `NO_OUTLET` none,
    /// `ADAPTIVE` one under a `LayoutBuilder`.
    shell_layout: Cell<u8>,
    /// Which `Outlet`s of layout 5 are shown, read by a builder of its own
    /// around each, so hiding one builds no other.
    shown: RefCell<Vec<usize>>,
    /// Notified once `shown` changed.
    shown_changed: Rc<ChangeNotifier>,
    /// Whether the `Index` page places a second `Outlet` for its run.
    second_outlet: Cell<bool>,
    /// What runs as the first `Outlet` of layout 4 leaves, once that
    /// `Outlet` is disposed.
    on_outlet_gone: RefCell<Option<Box<dyn FnOnce()>>>,
    /// How many of the two views around that `Outlet` were disposed.
    gone: Cell<u8>,
    /// Whether the `Home` page places an `Outlet`, under no shell.
    stray_outlet: Cell<bool>,
}

impl PageLog {
    fn router(&self) -> RouterHandle<AppRoute> {
        self.router
            .borrow()
            .clone()
            .expect("the Router built a page")
    }

    fn stack(&self) -> Vec<AppRoute> {
        self.router().stack()
    }

    fn outer(&self) -> NavigatorHandle {
        self.outer
            .borrow()
            .clone()
            .expect("an outer page was built")
    }

    /// The navigator of the `Outlet` that shows the current page, else of
    /// the one that built a page last.
    fn inner(&self) -> NavigatorHandle {
        let builds = self.inner.borrow();
        builds
            .iter()
            .rev()
            .find(|(page, _)| page.is_current())
            .or_else(|| builds.last())
            .map(|(_, navigator)| navigator.clone())
            .expect("an inner page was built")
    }

    fn outer_pages(&self) -> usize {
        self.outer().route_ids().len()
    }

    fn inner_pages(&self) -> usize {
        self.inner().route_ids().len()
    }

    /// The handle of the page last built for `route` in an `Outlet`.
    fn inner_page(&self, route: &SettingsRoute) -> PageHandle {
        self.inner_pages
            .borrow()
            .iter()
            .rev()
            .find(|(built, _, _)| built == route)
            .map(|(_, page, _)| page.clone())
            .expect("the page was built")
    }

    fn built(&self, route: &SettingsRoute) -> bool {
        self.inner_pages
            .borrow()
            .iter()
            .any(|(built, _, _)| built == route)
    }

    /// The route the shell on top was built from, with its page; else the
    /// last shell built.
    fn top_shell(&self) -> (AppRoute, PageHandle) {
        let shells = self.shells.borrow();
        shells
            .iter()
            .rev()
            .find(|(_, page)| page.is_current())
            .or_else(|| shells.last())
            .cloned()
            .expect("a shell was built")
    }
}

/// The `Outlet<SettingsRoute>` a shell places, of the generation `PageLog`
/// names when the shell builds.
fn settings_outlet(page_log: &Rc<PageLog>) -> Outlet<SettingsRoute> {
    let page_log = Rc::clone(page_log);
    let generation = page_log.generation.get();
    Outlet::new(move |page: &SettingsRoute, ctx: &dyn BuildContext| {
        let handle = PageHandle::of(ctx).expect("an inner page is a page");
        let navigator = NavigatorHandle::maybe_of(ctx).expect("an inner page is on a navigator");
        page_log
            .inner
            .borrow_mut()
            .push((handle.clone(), navigator));
        page_log
            .inner_pages
            .borrow_mut()
            .push((page.clone(), handle, generation));
        if *page == SettingsRoute::Index && page_log.second_outlet.get() {
            let counted = Rc::clone(&page_log);
            return Outlet::new(move |_page: &SettingsRoute, _ctx: &dyn BuildContext| {
                counted
                    .second_outlet_pages
                    .set(counted.second_outlet_pages.get() + 1);
                SizedBox::new(10.0, 10.0).boxed()
            })
            .boxed();
        }
        SizedBox::new(10.0, 10.0).boxed()
    })
}

/// The `Outlet` at `index` of layout 5, while [`PageLog::shown`] holds it.
fn one_of_three(page_log: &Rc<PageLog>, index: usize) -> BoxedView {
    let outlet = settings_outlet(page_log);
    let shown = Rc::clone(page_log);
    Expanded::new(AnimatedBuilder::new(
        Rc::clone(&page_log.shown_changed) as Rc<dyn Listenable>,
        move || {
            if shown.shown.borrow().contains(&index) {
                outlet.clone().boxed()
            } else {
                SizedBox::new(10.0, 10.0).boxed()
            }
        },
    ))
    .boxed()
}

/// The page function of the app under test: `Settings` and `Org` shells
/// place an `Outlet<SettingsRoute>`, and `Other` shells one of the same
/// type, which is not their child type.
fn pages(page_log: &Rc<PageLog>) -> impl Fn(&AppRoute, &dyn BuildContext) -> BoxedView + 'static {
    let page_log = Rc::clone(page_log);
    move |route: &AppRoute, ctx: &dyn BuildContext| {
        *page_log.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        *page_log.outer.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        match route {
            AppRoute::Home if page_log.stray_outlet.get() => {
                let counted = Rc::clone(&page_log);
                Outlet::new(move |_page: &SettingsRoute, _ctx: &dyn BuildContext| {
                    counted
                        .stray_outlet_pages
                        .set(counted.stray_outlet_pages.get() + 1);
                    SizedBox::new(10.0, 10.0).boxed()
                })
                .boxed()
            }
            AppRoute::Home | AppRoute::Login | AppRoute::Boom { .. } => {
                SizedBox::new(10.0, 10.0).boxed()
            }
            AppRoute::Settings(_) | AppRoute::Other(_) | AppRoute::Org { .. } => {
                let page = PageHandle::of(ctx).expect("a shell is a page");
                page_log.shells.borrow_mut().push((route.clone(), page));
                // The shell's layouts, by `PageLog::shell_layout`: its `Outlet`;
                // a second `Outlet` after it, which waits; the first gone; the
                // `Outlet` under a new parent.
                let outlet = || Expanded::new(settings_outlet(&page_log)).boxed();
                let sibling = || SizedBox::new(10.0, 10.0).boxed();
                match page_log.shell_layout.get() {
                    0 => Column::new(vec![sibling(), outlet()]).boxed(),
                    1 => Column::new(vec![sibling(), outlet(), outlet()]).boxed(),
                    4 => {
                        let leaving = || Leaving(Rc::clone(&page_log)).boxed();
                        let first = Column::new(vec![leaving(), outlet(), leaving()]);
                        Column::new(vec![sibling(), Expanded::new(first).boxed(), outlet()]).boxed()
                    }
                    2 => Column::new(vec![sibling(), sibling(), outlet()]).boxed(),
                    NO_OUTLET => sibling(),
                    ADAPTIVE => {
                        let page_log = Rc::clone(&page_log);
                        LayoutBuilder::new(move |_ctx, _constraints| {
                            settings_outlet(&page_log).boxed()
                        })
                        .boxed()
                    }
                    5 => Column::new(
                        (0..3)
                            .map(|index| one_of_three(&page_log, index))
                            .collect::<Vec<_>>(),
                    )
                    .boxed(),
                    _ => settings_outlet(&page_log).boxed(),
                }
            }
        }
    }
}

/// One of two views around an `Outlet`: the second of them to be disposed
/// runs `PageLog::on_outlet_gone`, so whichever order a subtree leaves in, the
/// `Outlet` between them has gone.
#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
struct Leaving(Rc<PageLog>);

struct LeavingState(Rc<PageLog>);

impl StatefulView for Leaving {
    type State = LeavingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> LeavingState {
        LeavingState(Rc::clone(&self.0))
    }
}

impl ViewState<Leaving> for LeavingState {
    fn build(&self, _view: &Leaving, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(1.0, 1.0)
    }

    fn dispose(&mut self) {
        self.0.gone.set(self.0.gone.get() + 1);
        if self.0.gone.get() == 2 {
            let edit = self.0.on_outlet_gone.take();
            if let Some(edit) = edit {
                edit();
            }
        }
    }
}

/// Its child, under a global key.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct Keyed {
    #[view(key)]
    key: GlobalKey<()>,
    child: BoxedView,
}

impl StatelessView for Keyed {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

fn settings(route: SettingsRoute) -> AppRoute {
    AppRoute::Settings(Nested::new(route))
}

fn org(org: u32, route: SettingsRoute) -> AppRoute {
    AppRoute::Org {
        org,
        route: Nested::new(route),
    }
}

fn other() -> AppRoute {
    AppRoute::Other(Nested::new(OtherRoute::Start))
}

/// Let every transition end.
fn settle(t: &mut Tester) {
    t.pump_for(FRAME * 10);
}

/// A tester showing a Router opened on `stack`, under a builder that builds
/// the Router again each time the returned notifier notifies.
fn open(stack: Vec<AppRoute>) -> (Tester, Rc<PageLog>, Rc<ValueNotifier<u32>>) {
    open_laid_out(stack, 0)
}

/// [`open`], the shells having the layout `layout` from the first frame.
fn open_laid_out(
    stack: Vec<AppRoute>,
    layout: u8,
) -> (Tester, Rc<PageLog>, Rc<ValueNotifier<u32>>) {
    let page_log = Rc::new(PageLog::default());
    page_log.shell_layout.set(layout);
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let app = {
        let page_log = Rc::clone(&page_log);
        ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
            move |_ctx, _, _child| {
                Router::new(AppRoute::Home, pages(&page_log))
                    .restore(Restore::new(stack.clone()))
                    .boxed()
            },
        )
    };
    let mut t = Tester::mount(app);
    settle(&mut t);
    (t, page_log, rebuild)
}

/// A popup that shows a square.
fn popup() -> PopupRoute<()> {
    PopupRoute::new(|_ctx, _animation, _secondary| SizedBox::new(10.0, 10.0).boxed())
}

#[test]
fn a_run_shows_one_shell_on_the_outer_navigator_and_its_entries_in_the_outlet() {
    let stack = vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ];
    let (_t, page_log, _) = open(stack.clone());
    assert_eq!(page_log.outer_pages(), 2, "Home and the Settings shell");
    assert_eq!(page_log.inner_pages(), 2, "Index and Privacy");
    assert_eq!(
        page_log.stack(),
        stack,
        "the Router's stack is the flat list"
    );
}

#[test]
fn pushing_a_value_that_continues_the_top_run_adds_an_inner_page() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    assert_eq!(page_log.inner_pages(), 1);
    let inner = page_log.inner();
    page_log
        .router()
        .push(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 2, "the shell stays");
    assert!(
        page_log.inner().is_same(&inner),
        "the shell kept its Outlet"
    );
    assert_eq!(page_log.inner_pages(), 2);
    assert!(page_log.built(&SettingsRoute::Privacy));
    assert_eq!(
        page_log.stack(),
        [
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Privacy)
        ]
    );
}

#[test]
fn pushing_another_variant_starts_a_new_outer_page() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    page_log
        .router()
        .push(AppRoute::Login)
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 3, "Login is a page of its own");
    // A Settings value above Login is not next to the first run: it starts
    // a second one, with a shell of its own.
    page_log
        .router()
        .push(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 4, "a second shell");
    assert_eq!(page_log.inner_pages(), 1, "the second run holds one entry");
}

#[test]
fn two_runs_with_equal_bottoms_are_two_runs() {
    // Two runs of one variant apart: equal bottoms, two shells.
    let (_t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        AppRoute::Login,
        settings(SettingsRoute::Index),
    ]);
    assert_eq!(page_log.outer_pages(), 4);
    assert_eq!(page_log.inner_pages(), 1);
    // Adjacent entries of one variant whose prefix parameters differ.
    let (_t, page_log, _) = open(vec![
        AppRoute::Home,
        org(1, SettingsRoute::Index),
        org(2, SettingsRoute::Index),
    ]);
    assert_eq!(
        page_log.outer_pages(),
        3,
        "`/org/1` and `/org/2` are two runs"
    );
    assert_eq!(page_log.inner_pages(), 1);
    // The same prefix continues the run.
    let (mut t, page_log, _) = open(vec![AppRoute::Home, org(1, SettingsRoute::Index)]);
    page_log
        .router()
        .push(org(1, SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 2, "`/org/1` continues its run");
    assert_eq!(page_log.inner_pages(), 2);
    page_log
        .router()
        .push(org(2, SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 3, "`/org/2` starts a run");
    assert_eq!(page_log.inner_pages(), 1);
}

#[test]
fn a_deep_link_opens_the_shell_and_the_inner_pages_in_one_frame() {
    let page_log = Rc::new(PageLog::default());
    let router = Router::from_location("/settings/privacy", pages(&page_log))
        .expect("a location that parses");
    let window = TestWindow::new(WindowSpec::new(200, 200));
    // One frame: the window has no agent, which would take a second.
    let t = Tester::mount_unobserved(router, window);
    assert_eq!(page_log.outer_pages(), 2);
    assert_eq!(page_log.inner_pages(), 2);
    assert!(page_log.built(&SettingsRoute::Index));
    assert!(page_log.built(&SettingsRoute::Privacy));
    assert_eq!(
        page_log.stack(),
        [
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Privacy)
        ]
    );
    t.finish();
}

#[test]
fn popping_an_inner_page_forgets_its_entry() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let privacy = page_log.inner_page(&SettingsRoute::Privacy);
    assert_eq!(privacy.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(page_log.inner_pages(), 1);
    assert_eq!(page_log.outer_pages(), 2, "the shell stays");
}

#[test]
fn a_page_pushed_into_a_run_forgets_its_entry_when_it_pops() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let router = page_log.router();
    assert_eq!(router.push(settings(SettingsRoute::Privacy)), Ok(()));
    settle(&mut t);
    assert!(page_log.inner().pop(), "the page pops on its own navigator");
    settle(&mut t);
    assert_eq!(
        router.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(page_log.inner_pages(), 1);
}
#[test]
fn a_router_pop_takes_the_runs_top_entry_and_keeps_the_shell() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let inner = page_log.inner();
    assert_eq!(page_log.router().pop(), Ok(true));
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(page_log.outer_pages(), 2, "the shell stays");
    assert_eq!(inner.route_ids().len(), 1, "the Outlet's top page left");
    // The run's last entry leaves with its shell.
    assert_eq!(page_log.router().pop(), Ok(true));
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home]);
    assert_eq!(page_log.outer_pages(), 1);
}

#[test]
fn a_router_pop_takes_a_popup_on_the_outlets_navigator_first() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let inner = page_log.inner();
    drop(inner.push(popup()));
    settle(&mut t);
    assert_eq!(
        inner.route_ids().len(),
        2,
        "the popup is on the Outlet's navigator"
    );
    assert_eq!(page_log.router().pop(), Ok(true));
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)],
        "the shell stays under a popup's pop"
    );
    assert_eq!(page_log.outer_pages(), 2);
    assert_eq!(inner.route_ids().len(), 1, "the popup left");
}

#[test]
fn back_pops_the_run_top_entry() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(page_log.outer_pages(), 2, "the shell stays");
    assert_eq!(page_log.inner_pages(), 1);
    // The run's last entry leaves with its shell.
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home]);
    assert_eq!(page_log.outer_pages(), 1);
}

#[test]
fn a_page_of_a_covered_run_does_not_pop_itself() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
        AppRoute::Login,
    ]);
    let privacy = page_log.inner_page(&SettingsRoute::Privacy);
    assert!(!privacy.is_current(), "Login covers the run's shell");
    assert_eq!(privacy.pop(), Ok(false));
    assert!(!privacy.maybe_pop());
    settle(&mut t);
    assert_eq!(page_log.stack().len(), 4, "nothing popped");
    assert_eq!(page_log.inner_pages(), 2);
    // Once Login leaves, the page is current again.
    assert_eq!(page_log.router().pop(), Ok(true));
    settle(&mut t);
    assert!(privacy.is_current());
    assert_eq!(privacy.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
}

#[test]
fn a_push_into_a_run_dismisses_the_popups_above_its_shell() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let (_, shell) = page_log.top_shell();
    let dialog = shell.push_popup(popup()).expect("the shell is current");
    settle(&mut t);
    assert_eq!(
        page_log.outer_pages(),
        3,
        "the popup is on the outer navigator"
    );
    page_log
        .router()
        .push(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 2, "the popup above the shell left");
    assert!(dialog.is_completed());
    assert_eq!(page_log.inner_pages(), 2);
    assert!(page_log.inner_page(&SettingsRoute::Privacy).is_current());
}

#[test]
fn replacing_an_inner_entry_keeps_the_shell() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let inner = page_log.inner();
    let (_, shell) = page_log.top_shell();
    page_log
        .router()
        .replace(settings(SettingsRoute::Security))
        .expect("the Router takes the replacement");
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Security)
        ]
    );
    assert_eq!(page_log.outer_pages(), 2);
    assert!(
        page_log.inner().is_same(&inner),
        "the shell kept its Outlet"
    );
    assert_eq!(page_log.inner_pages(), 2);
    assert!(page_log.built(&SettingsRoute::Security));
    assert_eq!(page_log.top_shell().1, shell, "the shell page stays");
}

#[test]
fn replacing_the_top_run_with_a_value_of_the_run_below_joins_it() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        other(),
    ]);
    let (settings_shell, _) = page_log.shells.borrow()[0].clone();
    assert_eq!(settings_shell, settings(SettingsRoute::Index));
    assert_eq!(page_log.outer_pages(), 3);
    let inner = page_log.inner();
    page_log
        .router()
        .replace(settings(SettingsRoute::Privacy))
        .expect("the Router takes the replacement");
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Privacy)
        ]
    );
    assert_eq!(page_log.outer_pages(), 2, "the upper shell left");
    assert!(
        page_log.inner().is_same(&inner),
        "the lower shell kept its Outlet"
    );
    assert_eq!(page_log.inner_pages(), 2);
}

#[test]
fn replacing_a_runs_bottom_entry_replaces_its_shell() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let (_, old_shell) = page_log.top_shell();
    let inner = page_log.inner();
    page_log
        .router()
        .replace(settings(SettingsRoute::Privacy))
        .expect("the Router takes the replacement");
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(SettingsRoute::Privacy)]
    );
    let (route, shell) = page_log.top_shell();
    assert_eq!(
        route,
        settings(SettingsRoute::Privacy),
        "the shell is built from the run's new bottom entry"
    );
    assert_ne!(shell, old_shell, "a new shell page");
    assert!(!page_log.inner().is_same(&inner), "the new shell's Outlet");
    assert_eq!(page_log.outer_pages(), 2);
    assert_eq!(page_log.inner_pages(), 1);
}

#[test]
fn a_go_that_leaves_a_run_moves_both_navigators() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let inner = page_log.inner();
    page_log
        .router()
        .go("/settings")
        .expect("the location parses");
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(page_log.outer_pages(), 2, "the shell stays");
    assert_eq!(inner.route_ids().len(), 1);
    page_log.router().go("/login").expect("the location parses");
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home, AppRoute::Login]);
    assert_eq!(page_log.outer_pages(), 2, "the shell left with its run");
}

#[test]
fn a_go_whose_page_fails_to_build_changes_nothing() {
    let stack = vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ];
    let (mut t, page_log, _) = open(stack.clone());
    let router = page_log.router();
    LIT.set(true);
    let failed = flui_foundation::panic::catch(|| router.go("/boom/1"));
    LIT.set(false);
    assert!(failed.is_err(), "the page's `to_path` panics");
    assert_eq!(router.stack(), stack, "the stack is as it was");
    assert_eq!(
        router.location().expect("an entry").as_str(),
        "/settings/privacy"
    );
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 2);
    assert_eq!(page_log.inner_pages(), 2);
    assert_eq!(router.pop(), Ok(true), "the next pop works");
    settle(&mut t);
    assert_eq!(
        router.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(page_log.inner_pages(), 1);
}

#[test]
fn a_push_into_a_run_no_outlet_placed_yet_resolves_to_its_value() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home]);
    let router = page_log.router();
    router
        .push(settings(SettingsRoute::Index))
        .expect("the Router takes the push");
    // The shell has not built, so no `Outlet` has registered for the run.
    let privacy = router
        .push_for_result::<i32>(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    assert_eq!(router.pop_with(42), Ok(true));
    assert_eq!(
        router.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)]
    );
    assert_eq!(
        privacy.try_take(),
        Some(Some(42)),
        "the entry owns the result, whether a page showed it or not"
    );
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 2, "the shell stays");
    assert_eq!(page_log.inner_pages(), 1, "Index alone is placed");
    // The run's last entry leaves with its shell.
    assert_eq!(router.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(router.stack(), [AppRoute::Home]);
    assert_eq!(page_log.outer_pages(), 1);
}

#[test]
fn a_run_left_while_its_outlet_is_mounted_starts_again_with_a_new_one() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let old = page_log.inner();
    page_log.router().go("/login").expect("the location parses");
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home, AppRoute::Login]);
    assert_eq!(page_log.outer_pages(), 2);
    page_log
        .router()
        .push(settings(SettingsRoute::Security))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 3);
    assert!(!page_log.inner().is_same(&old), "the new run's Outlet");
    assert_eq!(page_log.inner_pages(), 1);
}

#[test]
fn an_outlet_takes_a_new_page_function_to_its_pages() {
    let (mut t, page_log, rebuild) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let inner = page_log.inner();
    page_log.inner_pages.borrow_mut().clear();
    page_log.generation.set(1);
    rebuild.notify();
    settle(&mut t);
    assert!(
        page_log.inner().is_same(&inner),
        "the Outlet kept its state"
    );
    let pages = page_log.inner_pages.borrow();
    for route in [SettingsRoute::Index, SettingsRoute::Privacy] {
        assert!(
            pages
                .iter()
                .any(|(built, _, generation)| *built == route && *generation == 1),
            "{route:?} built again by the new page function"
        );
    }
}

#[test]
fn an_outlet_remounted_places_its_run() {
    let (mut t, page_log, rebuild) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let old = page_log.inner();
    // A second `Outlet` mounts while the first shows the run: it waits.
    page_log.shell_layout.set(1);
    rebuild.notify();
    settle(&mut t);
    assert!(
        page_log.inner().is_same(&old),
        "the first Outlet keeps the run"
    );
    assert_eq!(page_log.inner_pages(), 2);
    page_log.inner_pages.borrow_mut().clear();
    page_log.inner.borrow_mut().clear();
    // The first leaves: the run passes to the one that waits.
    page_log.shell_layout.set(2);
    rebuild.notify();
    settle(&mut t);
    assert!(page_log.built(&SettingsRoute::Index));
    assert!(page_log.built(&SettingsRoute::Privacy));
    assert!(!page_log.inner().is_same(&old), "the second Outlet");
    assert_eq!(page_log.inner_pages(), 2, "the second Outlet shows the run");
    page_log
        .router()
        .push(settings(SettingsRoute::Security))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(
        page_log.inner_pages(),
        3,
        "a push lands on the second Outlet"
    );
    assert_eq!(page_log.outer_pages(), 2);
}

#[test]
fn an_outlet_replaced_in_one_build_keeps_its_run_shown() {
    let (mut t, page_log, rebuild) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let old = page_log.inner();
    page_log.inner.borrow_mut().clear();
    page_log.shell_layout.set(3);
    rebuild.notify();
    settle(&mut t);
    assert!(!page_log.inner().is_same(&old), "the new Outlet");
    assert_eq!(page_log.inner_pages(), 2, "the new Outlet shows the run");
}

#[test]
fn a_result_outlives_the_outlet_that_showed_its_page() {
    let (mut t, page_log, rebuild) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let result = page_log
        .router()
        .push_for_result::<i32>(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    let old = page_log.inner();
    page_log.inner.borrow_mut().clear();
    page_log.shell_layout.set(3);
    rebuild.notify();
    settle(&mut t);
    assert!(!page_log.inner().is_same(&old), "the new Outlet");
    assert_eq!(result.try_take(), None, "its entry is on the stack");
    assert_eq!(page_log.router().pop_with(42_i32), Ok(true));
    settle(&mut t);
    assert_eq!(result.try_take(), Some(Some(42)));
}

#[test]
fn a_waker_of_a_pages_result_may_navigate() {
    use std::future::Future as _;

    thread_local! {
        static ROUTER: RefCell<Option<RouterHandle<AppRoute>>> = const { RefCell::new(None) };
    }
    struct GoesToSecurity;
    impl std::task::Wake for GoesToSecurity {
        fn wake(self: std::sync::Arc<Self>) {
            let router = ROUTER.take().expect("woken once");
            router
                .push(settings(SettingsRoute::Security))
                .expect("a waker may navigate");
        }
    }
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let router = page_log.router();
    let result = router
        .push_for_result::<i32>(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    ROUTER.set(Some(router.clone()));
    let mut result = std::pin::pin!(result);
    let waker = std::task::Waker::from(std::sync::Arc::new(GoesToSecurity));
    let mut context = std::task::Context::from_waker(&waker);
    assert!(result.as_mut().poll(&mut context).is_pending());

    assert_eq!(router.pop_with(42_i32), Ok(true));
    assert_eq!(
        result.as_mut().poll(&mut context),
        std::task::Poll::Ready(Some(42))
    );
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Security)
        ]
    );
    assert_eq!(
        page_log.inner_pages(),
        2,
        "the page the waker pushed is shown"
    );
}

#[test]
fn a_value_nobody_awaits_drops_once_its_page_has_left() {
    let gate = || settings(SettingsRoute::Gate);
    let (index, security) = (
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Security),
    );
    // What is pushed, whether its pages are placed before the pop, and what is
    // left once the value has pushed `Security`.
    let cases = [
        (vec![gate()], true, vec![AppRoute::Home, security.clone()]),
        (
            vec![index.clone(), gate()],
            true,
            vec![AppRoute::Home, index.clone(), security.clone()],
        ),
        (
            vec![index.clone(), gate()],
            false,
            vec![AppRoute::Home, index, security.clone()],
        ),
    ];
    for (pushed, placed, left) in cases {
        let (mut t, page_log, _) = open(vec![AppRoute::Home]);
        let router = page_log.router();
        for route in &pushed {
            router.push(route.clone()).expect("the Router takes it");
            if placed {
                settle(&mut t);
            }
        }
        let value = OnDrop(Some(Box::new({
            let (router, security) = (router.clone(), security.clone());
            move || {
                router
                    .push(security)
                    .expect("a value that drops may navigate");
            }
        })));
        assert_eq!(router.pop_with(value), Ok(true));
        assert_eq!(router.stack(), left, "{pushed:?}, placed: {placed}");
        settle(&mut t);
        assert_eq!(router.stack(), left, "{pushed:?}, placed: {placed}");
    }
}

#[test]
fn a_run_handed_over_while_a_page_fails_to_build_is_whole_after_the_next_edit() {
    let (mut t, page_log, rebuild) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Note { fuse: Fuse(1) }),
    ]);
    page_log.shell_layout.set(1);
    rebuild.notify();
    settle(&mut t);
    page_log.inner.borrow_mut().clear();
    page_log.shell_layout.set(2);
    rebuild.notify();
    LIT.set(true);
    let _handed = flui_foundation::panic::catch(|| t.pump());
    LIT.set(false);
    settle(&mut t);
    page_log
        .router()
        .push(settings(SettingsRoute::Security))
        .expect("the Router takes the push");
    settle(&mut t);
    assert!(page_log.built(&SettingsRoute::Security));
    assert_eq!(page_log.inner_pages(), 3, "the second Outlet shows the run");
}

#[test]
fn a_go_whose_route_navigates_while_its_page_is_built_keeps_its_run_shown() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let router = page_log.router();
    DETOUR.set(Some(to_login(&router)));
    router
        .go("/settings/note/1")
        .expect("the location is a route");
    assert!(DETOUR.take().is_none(), "the page's code navigated");
    settle(&mut t);
    let note = settings(SettingsRoute::Note { fuse: Fuse(1) });
    assert_eq!(router.stack().last(), Some(&note));
    let entries = router.stack().len();
    router
        .push(settings(SettingsRoute::Security))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(router.stack().len(), entries + 1);
    assert!(
        page_log.inner_page(&SettingsRoute::Security).is_current(),
        "the run's Outlet shows the push"
    );
}

#[test]
fn a_push_whose_route_leaves_the_run_while_its_page_is_built_starts_a_run() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let router = page_log.router();
    let note = SettingsRoute::Note { fuse: Fuse(1) };
    DETOUR.set(Some(to_login(&router)));
    router
        .push(settings(note.clone()))
        .expect("the Router takes the push");
    assert!(DETOUR.take().is_none(), "the page's code navigated");
    settle(&mut t);
    assert_eq!(router.stack().last(), Some(&settings(note.clone())));
    assert_eq!(
        page_log.outer_pages(),
        router.stack().len(),
        "the detour's pages and a shell of the value's own"
    );
    assert!(page_log.inner_page(&note).is_current());
}

#[test]
fn a_push_whose_route_opens_an_equal_run_while_its_page_is_built_joins_it() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let router = page_log.router();
    let note = SettingsRoute::Note { fuse: Fuse(1) };
    let detour = router.clone();
    DETOUR.set(Some(Box::new(move || {
        detour.go("/login").expect("the Router takes the detour");
        detour
            .push(settings(SettingsRoute::Privacy))
            .expect("the Router takes the detour");
    })));
    router
        .push(settings(note.clone()))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(
        router.stack(),
        [
            AppRoute::Home,
            AppRoute::Login,
            settings(SettingsRoute::Privacy),
            settings(note),
        ]
    );
    assert_eq!(page_log.outer_pages(), 3, "one shell shows both values");
    assert_eq!(page_log.inner_pages(), 2);
}

/// An edit of the Router.
type Edit = fn(&RouterHandle<AppRoute>);

#[test]
fn an_edit_before_a_waiting_outlet_mounts_moves_the_runs_entries() {
    let edits: [(&str, Edit); 4] = [
        ("pop", |router| assert_eq!(router.pop(), Ok(true))),
        ("go", |router| assert_eq!(router.go("/settings"), Ok(()))),
        ("replace", |router| {
            assert_eq!(router.replace(settings(SettingsRoute::Security)), Ok(()));
        }),
        ("push", |router| {
            assert_eq!(router.push(settings(SettingsRoute::Security)), Ok(()));
        }),
    ];
    for (name, edit) in edits {
        let (mut t, page_log, rebuild) = open_laid_out(
            vec![
                AppRoute::Home,
                settings(SettingsRoute::Index),
                settings(SettingsRoute::Privacy),
            ],
            4,
        );
        page_log.inner.borrow_mut().clear();
        // The first `Outlet` leaves in the frame that rebuilds the shell, and
        // the edit comes as it does, before the waiting one has built.
        page_log.shell_layout.set(2);
        let router = page_log.router();
        *page_log.on_outlet_gone.borrow_mut() = Some(Box::new(move || edit(&router)));
        rebuild.notify();
        settle(&mut t);
        assert!(
            page_log.on_outlet_gone.borrow().is_none(),
            "{name}: the edit ran"
        );
        assert_eq!(page_log.outer_pages(), 2, "{name}: the shell stays");
        let entries = page_log.stack().len() - 1;
        assert_eq!(
            entries,
            match name {
                "pop" | "go" => 1,
                "replace" => 2,
                _ => 3,
            },
            "{name}"
        );
        assert_eq!(
            page_log.inner_pages(),
            entries,
            "{name}: the waiting Outlet shows the run as it is now"
        );
    }
}

#[test]
fn an_outlet_whose_page_fails_to_build_hands_its_run_back() {
    let (mut t, page_log, rebuild) = open(vec![AppRoute::Home]);
    let router = page_log.router();
    router
        .go("/settings/note/1")
        .expect("the location is a route");
    LIT.set(true);
    let _mounted = flui_foundation::panic::catch(|| t.pump());
    LIT.set(false);
    // Another `Outlet` in its place finds the run free.
    page_log.shell_layout.set(3);
    rebuild.notify();
    settle(&mut t);
    assert_eq!(router.stack().len(), 3);
    assert_eq!(page_log.inner_pages(), 2, "the new Outlet shows the run");
}

#[test]
fn a_popup_that_navigates_as_an_edit_dismisses_it_is_followed() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    let router = page_log.router();
    let navigates = {
        let router = router.clone();
        Rc::new(move || assert_eq!(router.go("/settings"), Ok(())))
    };
    drop(page_log.inner().push(PopupRoute::<()>::new(
        move |_ctx, _animation, _secondary| {
            let navigates = Rc::clone(&navigates);
            PopScope::new(SizedBox::new(10.0, 10.0))
                .on_pop_invoked(move |_ctx, _| navigates())
                .boxed()
        },
    )));
    settle(&mut t);
    // Replacing Privacy dismisses its popup, whose scope goes elsewhere.
    assert_eq!(router.go("/settings/security"), Ok(()));
    settle(&mut t);
    assert_eq!(
        router.stack(),
        [AppRoute::Home, settings(SettingsRoute::Index)],
        "the navigation made last stands"
    );
    assert_eq!(page_log.inner_pages(), 1, "the Outlet shows it");
}

#[test]
fn an_outlet_moved_to_another_shell_shows_that_run_alone() {
    let on_second = Rc::new(Cell::new(false));
    let navigator: Rc<RefCell<Option<NavigatorHandle>>> = Rc::default();
    let key = GlobalKey::<()>::new();
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let app = {
        let (on_second, navigator) = (Rc::clone(&on_second), Rc::clone(&navigator));
        let pages = Rc::new(move |route: &AppRoute, _ctx: &dyn BuildContext| {
            let shows = matches!(route, AppRoute::Org { org: 2, .. }) == on_second.get();
            if !shows || !matches!(route, AppRoute::Org { .. }) {
                return SizedBox::new(10.0, 10.0).boxed();
            }
            let navigator = Rc::clone(&navigator);
            let outlet = Outlet::new(move |_page: &SettingsRoute, ctx: &dyn BuildContext| {
                *navigator.borrow_mut() = NavigatorHandle::maybe_of(ctx);
                SizedBox::new(10.0, 10.0).boxed()
            });
            Keyed {
                key: key.clone(),
                child: outlet.boxed(),
            }
            .boxed()
        });
        ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
            move |_ctx, _, _child| {
                let pages = Rc::clone(&pages);
                Router::new(
                    org(1, SettingsRoute::Index),
                    move |route: &AppRoute, ctx: &dyn BuildContext| pages(route, ctx),
                )
                .restore(Restore::new(vec![
                    org(1, SettingsRoute::Index),
                    org(1, SettingsRoute::Privacy),
                    org(2, SettingsRoute::Index),
                ]))
                .boxed()
            },
        )
    };
    let mut t = Tester::mount(app);
    settle(&mut t);
    let inner = navigator.borrow().clone().expect("the first run is shown");
    assert_eq!(inner.route_ids().len(), 2);
    on_second.set(true);
    rebuild.notify();
    settle(&mut t);
    let moved = navigator.borrow().clone().expect("the second run is shown");
    assert!(moved.is_same(&inner), "the Outlet moved with its navigator");
    assert_eq!(moved.route_ids().len(), 1, "no page of the run it left");
}

#[test]
fn an_outlet_moved_out_of_its_shell_hands_its_run_back() {
    let moved = Rc::new(Cell::new(false));
    let shown: Rc<RefCell<Vec<(SettingsRoute, u8)>>> = Rc::default();
    let key = GlobalKey::<()>::new();
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let app = {
        let (moved, shown) = (Rc::clone(&moved), Rc::clone(&shown));
        let outlet = move |which: u8| {
            let shown = Rc::clone(&shown);
            Outlet::new(move |page: &SettingsRoute, _ctx: &dyn BuildContext| {
                shown.borrow_mut().push((page.clone(), which));
                SizedBox::new(10.0, 10.0).boxed()
            })
            .boxed()
        };
        let pages = Rc::new(move |route: &AppRoute, _ctx: &dyn BuildContext| {
            let first = || {
                Keyed {
                    key: key.clone(),
                    child: outlet(1),
                }
                .boxed()
            };
            match (route, moved.get()) {
                (AppRoute::Settings(_), false) | (AppRoute::Home, true) => first(),
                (AppRoute::Settings(_), true) => outlet(2),
                _ => SizedBox::new(10.0, 10.0).boxed(),
            }
        });
        ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
            move |_ctx, _, _child| {
                let pages = Rc::clone(&pages);
                Router::new(
                    AppRoute::Home,
                    move |route: &AppRoute, ctx: &dyn BuildContext| pages(route, ctx),
                )
                .restore(Restore::new(vec![
                    AppRoute::Home,
                    settings(SettingsRoute::Index),
                ]))
                .boxed()
            },
        )
    };
    let mut t = Tester::mount(app);
    settle(&mut t);
    assert!(shown.borrow().contains(&(SettingsRoute::Index, 1)));
    shown.borrow_mut().clear();
    moved.set(true);
    rebuild.notify();
    settle(&mut t);
    // Home's `Outlet` is under no shell now, and the shell's own shows the run.
    assert_eq!(shown.borrow().last(), Some(&(SettingsRoute::Index, 2)));
}

#[test]
fn waiting_outlets_take_the_run_over_newest_first() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home]);
    page_log.shell_layout.set(5);
    *page_log.shown.borrow_mut() = vec![0, 1, 2];
    page_log
        .router()
        .push(settings(SettingsRoute::Index))
        .expect("the Router takes the push");
    settle(&mut t);
    let mut shown_by = vec![page_log.inner()];
    // Each leaves alone: nothing but the hand-over builds the ones that wait.
    for left in [vec![1, 2], vec![1]] {
        page_log.inner.borrow_mut().clear();
        *page_log.shown.borrow_mut() = left;
        page_log.shown_changed.notify_listeners();
        settle(&mut t);
        assert_eq!(page_log.inner_pages(), 1, "the next Outlet shows the run");
        shown_by.push(page_log.inner());
    }
    assert!(!shown_by[1].is_same(&shown_by[0]) && !shown_by[2].is_same(&shown_by[1]));
    page_log
        .router()
        .push(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    assert!(page_log.inner().is_same(&shown_by[2]), "the last one left");
    assert_eq!(page_log.inner_pages(), 2);
}

#[test]
fn an_outlet_mounted_in_a_shell_that_leaves_shows_nothing() {
    let (mut t, page_log, rebuild) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    assert_eq!(page_log.router().pop(), Ok(true));
    // The shell is still running its exit when it gets a new `Outlet`.
    t.pump_for(FRAME);
    page_log.inner_pages.borrow_mut().clear();
    page_log.shells.borrow_mut().clear();
    page_log.shell_layout.set(3);
    rebuild.notify();
    t.pump_for(FRAME);
    assert_eq!(page_log.shells.borrow().len(), 1, "the leaving shell built");
    assert!(page_log.inner_pages.borrow().is_empty(), "its run has left");
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 1);
}

#[test]
fn replacing_the_page_above_a_run_of_several_entries_keeps_the_run() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
        AppRoute::Login,
    ]);
    // A popup of the covered run belongs to it, and stays.
    let inner = page_log.inner();
    drop(inner.push(popup()));
    settle(&mut t);
    assert_eq!(inner.route_ids().len(), 3);
    page_log
        .router()
        .replace(org(1, SettingsRoute::Index))
        .expect("the Router takes the replacement");
    settle(&mut t);
    assert_eq!(page_log.stack().len(), 4);
    assert_eq!(page_log.outer_pages(), 3, "Home and a shell for each run");
    assert_eq!(
        inner.route_ids().len(),
        3,
        "the covered run keeps its popup"
    );
}

/// A popup's own code that panics.
fn fails() {
    panic!("the popup's own code fails");
}

/// Go from Privacy to a note while a popup above Privacy panics as it is
/// dismissed: the entries have moved and the `Outlet`'s pages have not.
fn go_cut_short(page_log: &Rc<PageLog>, t: &mut Tester) {
    drop(
        page_log
            .inner()
            .push(PopupRoute::<()>::new(|_ctx, _animation, _secondary| {
                PopScope::new(SizedBox::new(10.0, 10.0))
                    .on_pop_invoked(|_ctx, _| fails())
                    .boxed()
            })),
    );
    settle(t);
    let router = page_log.router();
    let gone = flui_foundation::panic::catch(|| router.go("/settings/note/1"));
    assert!(gone.is_err(), "the popup's panic reaches the caller");
    let note = SettingsRoute::Note { fuse: Fuse(1) };
    assert_eq!(router.stack().last(), Some(&settings(note.clone())));
    assert!(!page_log.built(&note));
}

/// A popup whose code panics with `failure`, if there is one, as it is
/// dismissed.
fn popup_that(failure: Option<&'static str>) -> PopupRoute<()> {
    PopupRoute::new(move |_ctx, _animation, _secondary| {
        PopScope::new(SizedBox::new(10.0, 10.0))
            .on_pop_invoked(move |_ctx, _| {
                if let Some(failure) = failure {
                    std::panic::panic_any(failure);
                }
            })
            .boxed()
    })
}

#[test]
fn a_popup_that_fails_as_an_edit_dismisses_it_keeps_none_of_the_others() {
    // The failure of each popup, the lowest first: those above the page inside
    // the run, and those above its shell.
    type Popups = &'static [Option<&'static str>];
    const TOP_FAILS: Popups = &[None, Some("first")];
    const TWO_FAIL: Popups = &[None, Some("second"), Some("first")];
    let edits: [(&str, Popups, Popups, usize, Edit); 6] = [
        ("go", TOP_FAILS, &[], 2, |router| {
            let _ = router.go("/settings/security");
        }),
        ("go, two fail", TWO_FAIL, &[], 2, |router| {
            let _ = router.go("/settings/security");
        }),
        // The page the entry left stays until the next edit ends this one.
        ("go to a page below", TWO_FAIL, &[], 2, |router| {
            let _ = router.go("/settings");
        }),
        ("replace", TOP_FAILS, &[], 2, |router| {
            let _ = router.replace(settings(SettingsRoute::Security));
        }),
        ("push", &[], TWO_FAIL, 2, |router| {
            let _ = router.push(settings(SettingsRoute::Security));
        }),
        ("go, outside", &[], TOP_FAILS, 2, |router| {
            let _ = router.go("/login");
        }),
    ];
    for (name, inside, above, left, edit) in edits {
        let (mut t, page_log, _) = open(vec![
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Privacy),
        ]);
        let (outer, inner) = (page_log.outer(), page_log.inner());
        for &failure in inside {
            drop(inner.push(popup_that(failure)));
        }
        for &failure in above {
            drop(outer.push(popup_that(failure)));
        }
        settle(&mut t);
        let router = page_log.router();
        let gone = flui_foundation::panic::catch(|| edit(&router));
        let failure = gone.expect_err("the panic reaches the caller");
        assert_eq!(failure.payload().downcast_ref(), Some(&"first"), "{name}");
        settle(&mut t);
        assert_eq!(outer.route_ids().len(), 2, "{name}: home and the shell");
        assert_eq!(inner.route_ids().len(), left, "{name}: the pages alone");
    }
}

#[test]
fn a_go_takes_the_popups_under_a_page_that_leaves_though_they_fail() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let (inner, router) = (page_log.inner(), page_log.router());
    // The upper one shows another before it fails.
    drop(inner.push(popup_that(None)));
    let shows = inner.clone();
    drop(inner.push(PopupRoute::<()>::new(
        move |_ctx, _animation, _secondary| {
            let shows = shows.clone();
            PopScope::new(SizedBox::new(10.0, 10.0))
                .on_pop_invoked(move |_ctx, _| {
                    drop(shows.push(popup_that(None)));
                    fails();
                })
                .boxed()
        },
    )));
    settle(&mut t);
    assert_eq!(router.push(settings(SettingsRoute::Privacy)), Ok(()));
    settle(&mut t);
    assert_eq!(
        inner.route_ids().len(),
        4,
        "a push keeps its level's popups"
    );
    let gone = flui_foundation::panic::catch(|| router.go("/settings"));
    assert!(gone.is_err(), "the panic reaches the caller");
    settle(&mut t);
    assert_eq!(inner.route_ids().len(), 1, "the page the entry shows");
}

#[test]
fn an_edit_ends_the_go_a_panic_cut_short_first() {
    let note = SettingsRoute::Note { fuse: Fuse(1) };
    let edits: [(&str, Edit); 2] = [
        ("push", |router| {
            assert_eq!(router.push(settings(SettingsRoute::Security)), Ok(()));
        }),
        ("pop", |router| assert_eq!(router.pop(), Ok(true))),
    ];
    for (name, edit) in edits {
        let (mut t, page_log, _) = open(vec![
            AppRoute::Home,
            settings(SettingsRoute::Index),
            settings(SettingsRoute::Privacy),
        ]);
        go_cut_short(&page_log, &mut t);
        edit(&page_log.router());
        settle(&mut t);
        let entries = page_log.stack().len() - 1;
        assert_eq!(page_log.outer_pages(), 2, "{name}");
        assert_eq!(
            page_log.inner_pages(),
            entries,
            "{name}: a page for each entry"
        );
        if name == "push" {
            assert_eq!(entries, 3);
            // Uncovered, the entry the cut `go` made shows its page.
            assert_eq!(page_log.router().pop(), Ok(true));
            settle(&mut t);
            assert!(page_log.inner_page(&note).is_current());
        } else {
            assert_eq!(entries, 1);
            assert!(page_log.inner_page(&SettingsRoute::Index).is_current());
        }
    }
}

#[test]
fn a_page_built_late_whose_route_navigates_shows_the_last_navigation() {
    let (mut t, page_log, _) = open(vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ]);
    go_cut_short(&page_log, &mut t);
    let router = page_log.router();
    // The next edit builds the note's page first, whose route replaces it.
    let detour = router.clone();
    DETOUR.set(Some(Box::new(move || {
        assert_eq!(detour.replace(settings(SettingsRoute::Security)), Ok(()));
    })));
    let _ = router.pop();
    assert!(DETOUR.take().is_none(), "the page's code navigated");
    settle(&mut t);
    let stack = router.stack();
    assert_eq!(page_log.inner_pages(), stack.len() - 1, "{stack:?}");
    let AppRoute::Settings(top) = stack.last().expect("the stack holds a page") else {
        panic!("the run stays on top: {stack:?}");
    };
    assert!(page_log.inner_page(top).is_current(), "{stack:?}");
}

#[test]
fn a_result_of_an_entry_no_outlet_placed_waits_for_that_entry_to_leave() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home]);
    let router = page_log.router();
    let push = |route| {
        router
            .push_for_result::<i32>(settings(route))
            .expect("the Router takes the push")
    };
    drop(push(SettingsRoute::Index));
    let privacy = push(SettingsRoute::Privacy);
    let security = push(SettingsRoute::Security);
    assert_eq!(router.pop(), Ok(true));
    assert_eq!(security.try_take(), Some(None));
    assert_eq!(privacy.try_take(), None, "Privacy is still on the stack");
    settle(&mut t);
    assert_eq!(privacy.try_take(), None);
    assert_eq!(router.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(privacy.try_take(), Some(None));

    // A shell popped by its navigator takes the entries it never placed.
    drop(push(SettingsRoute::Index));
    let other = router
        .push_for_result::<i32>(org(1, SettingsRoute::Index))
        .expect("the Router takes the push");
    let unplaced = router
        .push_for_result::<i32>(org(1, SettingsRoute::Privacy))
        .expect("the Router takes the push");
    assert!(page_log.outer().pop());
    assert_eq!(unplaced.try_take(), Some(None), "its run has left");
    drop(other);
}

#[test]
fn a_result_of_an_entry_no_outlet_placed_ends_when_the_router_unmounts() {
    let (t, page_log, _) = open(vec![AppRoute::Home]);
    let router = page_log.router();
    assert_eq!(router.push(settings(SettingsRoute::Index)), Ok(()));
    let privacy = router
        .push_for_result::<i32>(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    assert_eq!(privacy.try_take(), None);
    drop(t);
    // The handle is still held, and keeps the entries to read.
    assert_eq!(router.stack().len(), 3);
    assert_eq!(privacy.try_take(), Some(None));
}
#[test]
fn a_go_to_the_stack_shown_tells_nobody() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home, settings(SettingsRoute::Index)]);
    let router = page_log.router();
    let told = Rc::new(Cell::new(0));
    let _listening = {
        let told = Rc::clone(&told);
        router.listen(Rc::new(move || told.set(told.get() + 1)))
    };
    router.go("/settings").expect("the location is a route");
    settle(&mut t);
    assert_eq!(told.get(), 0, "the stack it opened on is no change");
    router
        .go("/settings/privacy")
        .expect("the location is a route");
    settle(&mut t);
    assert_eq!(told.get(), 1);
}

#[test]
fn a_push_whose_route_moves_the_stack_at_every_build_is_placed() {
    /// Uncover the run below the one the value was to join, the first two
    /// times the value is printed.
    fn uncovers(router: RouterHandle<AppRoute>, printed: Rc<Cell<u32>>) -> Box<dyn FnOnce()> {
        Box::new(move || {
            printed.set(printed.get() + 1);
            if printed.get() > 2 {
                return;
            }
            assert_eq!(router.pop(), Ok(true));
            assert_eq!(router.pop(), Ok(true));
            DETOUR.set(Some(uncovers(router.clone(), printed)));
        })
    }
    let run = || settings(SettingsRoute::Index);
    let stack = vec![run(), AppRoute::Login, run(), AppRoute::Login, run()];
    let (mut t, page_log, _) = open(stack);
    let router = page_log.router();
    let printed = Rc::new(Cell::new(0));
    DETOUR.set(Some(uncovers(router.clone(), Rc::clone(&printed))));
    let note = settings(SettingsRoute::Note { fuse: Fuse(1) });
    assert_eq!(router.push(note.clone()), Ok(()));
    DETOUR.take();
    assert!(printed.get() > 2, "each run on top was tried");
    settle(&mut t);
    assert_eq!(router.stack(), [run(), note]);
    assert_eq!(
        page_log.outer_pages(),
        2,
        "given back twice, the value has a shell of its own"
    );
}
#[test]
fn a_page_of_a_run_builds_again_when_its_shell_is_uncovered() {
    let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
    let router: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    // The shell reads nothing of its page, so only the inner page's own
    // dependency can build it again.
    let pages = {
        let (seen, router) = (Rc::clone(&seen), Rc::clone(&router));
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            if !matches!(route, AppRoute::Settings(_)) {
                *router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
                return SizedBox::new(10.0, 10.0).boxed();
            }
            let seen = Rc::clone(&seen);
            Outlet::new(move |_page: &SettingsRoute, ctx: &dyn BuildContext| {
                let page = PageHandle::of(ctx).expect("an inner page is a page");
                seen.borrow_mut().push(page.is_current());
                SizedBox::new(10.0, 10.0).boxed()
            })
            .boxed()
        }
    };
    let stack = vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        AppRoute::Login,
    ];
    let mut t = Tester::mount(Router::new(AppRoute::Home, pages).restore(Restore::new(stack)));
    settle(&mut t);
    let last = || seen.borrow().last().copied();
    assert_eq!(last(), Some(false), "opened under Login");
    let handle = router.borrow().clone().expect("a page was built");
    assert_eq!(handle.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(last(), Some(true), "built again once uncovered");
}

#[test]
fn a_second_outlet_for_one_run_shows_nothing() {
    let (mut t, page_log, _) = open(vec![AppRoute::Home]);
    page_log.second_outlet.set(true);
    page_log
        .router()
        .push(settings(SettingsRoute::Index))
        .expect("the Router takes the push");
    settle(&mut t);
    assert!(
        page_log.built(&SettingsRoute::Index),
        "the first Outlet shows the run"
    );
    assert_eq!(page_log.inner_pages(), 1);
    assert_eq!(
        page_log.second_outlet_pages.get(),
        0,
        "the Outlet inside the run's page places no page"
    );
    page_log
        .router()
        .push(settings(SettingsRoute::Privacy))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(page_log.inner_pages(), 2);
    assert_eq!(page_log.second_outlet_pages.get(), 0);
}

#[test]
fn an_outlet_under_no_shell_shows_nothing() {
    let page_log = Rc::new(PageLog::default());
    page_log.stray_outlet.set(true);
    let router = Router::new(AppRoute::Home, pages(&page_log));
    let (t, log) = log_capture::capture(|| {
        let mut t = Tester::mount(router);
        settle(&mut t);
        t
    });
    assert_eq!(page_log.stray_outlet_pages.get(), 0);
    assert_eq!(log.count_containing("under no shell"), 1, "{log}");
    drop(t);
}

#[test]
fn an_outlet_of_another_child_type_shows_nothing() {
    let stack = vec![AppRoute::Home, settings(SettingsRoute::Index), other()];
    let ((t, page_log, _rebuild), log) = log_capture::capture(|| open(stack.clone()));
    assert!(
        page_log.built(&SettingsRoute::Index),
        "the `Outlet<SettingsRoute>` of the covered Settings run places its page"
    );
    assert_eq!(
        page_log.inner_pages.borrow().len(),
        1,
        "the `Outlet<SettingsRoute>` under the run of `OtherRoute` places none"
    );
    assert_eq!(page_log.outer_pages(), 3, "the shells are shown");
    assert_eq!(page_log.stack(), stack);
    let reports: Vec<_> = log
        .records()
        .iter()
        .filter(|record| record.contains("is mounted under a run of"))
        .collect();
    assert_eq!(reports.len(), 1, "one report: {log}");
    assert!(
        reports[0].contains("SettingsRoute") && reports[0].contains("OtherRoute"),
        "the report names both types: {log}"
    );
    drop(t);
}

#[test]
fn an_outlet_reports_the_line_that_made_it() {
    let (line, outlet) = (
        line!(),
        Outlet::new(|_page: &SettingsRoute, _ctx: &dyn BuildContext| {
            SizedBox::new(10.0, 10.0).boxed()
        }),
    );
    let site = flui_view::View::creation_site(&outlet);
    if flui_foundation::CreationSite::KEPT {
        assert_eq!(site.line(), Some(line + 1));
        assert!(site.file().is_some_and(|file| file.ends_with("outlet.rs")));
    } else {
        assert_eq!(site.line(), None);
    }
}

/// What `push(route)` asks of the heap, the edit alone, over a Router
/// opened on `stack` whose pages have settled; the frame that builds the
/// page is not counted.
fn push_allocations(stack: Vec<AppRoute>, route: AppRoute) -> u64 {
    let (mut t, page_log, _) = open(stack);
    let router = page_log.router();
    let (counts, pushed) = HeapCounts::during(|| router.push(route));
    pushed.expect("the Router takes the push");
    settle(&mut t);
    counts.allocations
}

#[test]
fn perf_a_nested_push_allocates_no_more_than_a_flat_push() {
    assert!(CountingAllocator::is_installed());
    let nested = push_allocations(
        vec![AppRoute::Home, settings(SettingsRoute::Index)],
        settings(SettingsRoute::Privacy),
    );
    let flat = push_allocations(vec![AppRoute::Home], AppRoute::Login);
    assert!(
        nested <= flat,
        "a push into a run: {nested}, a flat push: {flat}"
    );
}

/// A waker whose wake panics.
struct Fails;

impl std::task::Wake for Fails {
    fn wake(self: std::sync::Arc<Self>) {
        panic!("the waker fails");
    }
}

#[test]
fn a_go_moves_the_pages_though_a_result_it_ends_wakes_a_panic() {
    // Layout 5 shows no `Outlet` here.
    let (mut t, page_log, _) = open_laid_out(vec![AppRoute::Home], 5);
    let router = page_log.router();
    assert_eq!(router.push(settings(SettingsRoute::Index)), Ok(()));
    let mut privacy = std::pin::pin!(
        router
            .push_for_result::<i32>(settings(SettingsRoute::Privacy))
            .expect("the Router takes the push"),
    );
    settle(&mut t);
    let waker = std::task::Waker::from(std::sync::Arc::new(Fails));
    let mut poll = std::task::Context::from_waker(&waker);
    assert!(privacy.as_mut().poll(&mut poll).is_pending());
    let shell = page_log.shells.borrow().last().expect("a shell").1.clone();
    let gone = flui_foundation::panic::catch(|| router.go("/"));
    assert!(gone.is_err(), "the waker's panic reaches the caller");
    settle(&mut t);
    assert_eq!(router.stack(), [AppRoute::Home]);
    assert_eq!(shell.pop(), Err(PageError::Gone), "the shell has left");
}

#[test]
fn a_pop_is_told_though_the_result_it_ends_wakes_a_panic() {
    // Layout 5 shows no `Outlet` here.
    let (mut t, page_log, _) = open_laid_out(vec![AppRoute::Home], 5);
    let router = page_log.router();
    assert_eq!(router.push(settings(SettingsRoute::Index)), Ok(()));
    let mut privacy = std::pin::pin!(
        router
            .push_for_result::<i32>(settings(SettingsRoute::Privacy))
            .expect("the Router takes the push"),
    );
    settle(&mut t);
    let told = Rc::new(Cell::new(0));
    let _listening = {
        let told = Rc::clone(&told);
        router.listen(Rc::new(move || told.set(told.get() + 1)))
    };
    let waker = std::task::Waker::from(std::sync::Arc::new(Fails));
    let mut poll = std::task::Context::from_waker(&waker);
    assert!(privacy.as_mut().poll(&mut poll).is_pending());
    let popped = flui_foundation::panic::catch(|| router.pop());
    assert!(popped.is_err(), "the waker's panic reaches the caller");
    settle(&mut t);
    assert_eq!(router.stack().len(), 2);
    assert_eq!(told.get(), 1);
}

#[test]
fn an_outlet_moved_to_a_shell_of_another_router_shows_that_routers_run() {
    let on_second = Rc::new(Cell::new(false));
    let shown: Rc<RefCell<Vec<SettingsRoute>>> = Rc::default();
    let key = GlobalKey::<()>::new();
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let app = {
        let (on_second, shown) = (Rc::clone(&on_second), Rc::clone(&shown));
        // Each Router's first run: their keys are equal.
        let router = move |second: bool, route: SettingsRoute| {
            let (on_second, shown, key) = (Rc::clone(&on_second), Rc::clone(&shown), key.clone());
            Router::new(
                settings(route),
                move |_route: &AppRoute, _ctx: &dyn BuildContext| {
                    if on_second.get() != second {
                        return SizedBox::new(10.0, 10.0).boxed();
                    }
                    let shown = Rc::clone(&shown);
                    let outlet =
                        Outlet::new(move |page: &SettingsRoute, _ctx: &dyn BuildContext| {
                            shown.borrow_mut().push(page.clone());
                            SizedBox::new(10.0, 10.0).boxed()
                        });
                    Keyed {
                        key: key.clone(),
                        child: outlet.boxed(),
                    }
                    .boxed()
                },
            )
        };
        ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
            move |_ctx, _, _child| {
                Column::new(vec![
                    Expanded::new(router(false, SettingsRoute::Index)).boxed(),
                    Expanded::new(router(true, SettingsRoute::Privacy)).boxed(),
                ])
                .boxed()
            },
        )
    };
    let mut t = Tester::mount(app);
    settle(&mut t);
    assert_eq!(shown.take().last(), Some(&SettingsRoute::Index));
    on_second.set(true);
    rebuild.notify();
    settle(&mut t);
    let shown = shown.take();
    assert!(shown.contains(&SettingsRoute::Privacy), "shown: {shown:?}");
}

#[test]
fn a_shell_that_mounts_no_outlet_is_reported_once() {
    let reports = |log: &log_capture::CapturedLog| log.count_containing("mounted no `Outlet<");
    let stack = vec![
        AppRoute::Home,
        settings(SettingsRoute::Index),
        settings(SettingsRoute::Privacy),
    ];
    for (layout, expected) in [(NO_OUTLET, 1), (0, 0), (1, 0), (ADAPTIVE, 0)] {
        let ((mut t, page_log, rebuild), log) =
            log_capture::capture(|| open_laid_out(stack.clone(), layout));
        assert_eq!(reports(&log), expected, "layout {layout}: {log}");
        assert_eq!(page_log.stack(), stack, "layout {layout}: the entries stay");
        // Building the shell again, and pushing into the run, say no more.
        let ((), log) = log_capture::capture(|| {
            rebuild.notify();
            settle(&mut t);
            page_log
                .router()
                .push(settings(SettingsRoute::Security))
                .expect("the Router takes the push");
            settle(&mut t);
        });
        assert_eq!(reports(&log), 0, "layout {layout}: {log}");
    }
    // An `Outlet` of another child type reports itself, and that alone.
    let (app, log) = log_capture::capture(|| open(vec![AppRoute::Home, other()]));
    assert_eq!(reports(&log), 0, "{log}");
    assert_eq!(log.count_containing("is mounted under a run of"), 1);
    drop(app);
}

#[test]
fn a_covered_shell_is_asked_for_its_outlet_once_uncovered() {
    for (layout, expected) in [(NO_OUTLET, 1), (ADAPTIVE, 0)] {
        let stack = vec![
            AppRoute::Home,
            settings(SettingsRoute::Index),
            AppRoute::Login,
        ];
        let ((mut t, page_log, _), log) = log_capture::capture(|| open_laid_out(stack, layout));
        assert_eq!(
            log.count_containing("mounted no `Outlet<"),
            0,
            "layout {layout}, covered: {log}"
        );
        let ((), log) = log_capture::capture(|| {
            assert_eq!(page_log.router().pop(), Ok(true));
            settle(&mut t);
        });
        assert_eq!(
            log.count_containing("mounted no `Outlet<"),
            expected,
            "layout {layout}, uncovered: {log}"
        );
    }
}

#[test]
fn an_uncovered_shell_that_does_not_build_again_is_still_asked_for_its_outlet() {
    let router = Rc::new(RefCell::new(None::<RouterHandle<AppRoute>>));
    let builds = Rc::new(Cell::new(0));
    let pages = {
        let (router, builds) = (Rc::clone(&router), Rc::clone(&builds));
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            if *route == AppRoute::Login {
                *router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            } else {
                // Reads nothing of the Router, so uncovering it builds nothing.
                builds.set(builds.get() + 1);
            }
            SizedBox::new(10.0, 10.0).boxed()
        }
    };
    let stack = vec![settings(SettingsRoute::Index), AppRoute::Login];
    let (mut t, log) = log_capture::capture(|| {
        let mut t = Tester::mount(Router::new(AppRoute::Home, pages).restore(Restore::new(stack)));
        settle(&mut t);
        t
    });
    assert_eq!(log.count_containing("mounted no `Outlet<"), 0, "{log}");
    let built = builds.get();
    let handle = router.borrow().clone().expect("Login was built");
    let ((), log) = log_capture::capture(|| {
        assert_eq!(handle.pop(), Ok(true));
        settle(&mut t);
    });
    assert_eq!(builds.get(), built, "the shell was not built again");
    assert_eq!(log.count_containing("mounted no `Outlet<"), 1, "{log}");
}

#[test]
fn a_shell_uncovered_with_the_page_that_holds_its_router_is_asked_for_its_outlet() {
    let host = Rc::new(RefCell::new(None::<RouterHandle<AppRoute>>));
    let builds = Rc::new(Cell::new(0));
    let pages = {
        let (host, builds) = (Rc::clone(&host), Rc::clone(&builds));
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            if *route == AppRoute::Login {
                *host.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
                return SizedBox::new(10.0, 10.0).boxed();
            }
            let builds = Rc::clone(&builds);
            let shell = move |_route: &AppRoute, _ctx: &dyn BuildContext| {
                builds.set(builds.get() + 1);
                SizedBox::new(10.0, 10.0).boxed()
            };
            Router::new(AppRoute::Home, shell)
                .restore(Restore::new(vec![settings(SettingsRoute::Index)]))
                .boxed()
        }
    };
    let stack = vec![AppRoute::Home, AppRoute::Login];
    let (mut t, log) = log_capture::capture(|| {
        let mut t = Tester::mount(Router::new(AppRoute::Home, pages).restore(Restore::new(stack)));
        settle(&mut t);
        t
    });
    assert!(builds.get() > 0, "the covered shell was built");
    assert_eq!(log.count_containing("mounted no `Outlet<"), 0, "{log}");
    let handle = host.borrow().clone().expect("Login was built");
    let ((), log) = log_capture::capture(|| {
        assert_eq!(handle.pop(), Ok(true));
        settle(&mut t);
    });
    assert_eq!(log.count_containing("mounted no `Outlet<"), 1, "{log}");
}

/// A page that counts itself while it is mounted.
#[derive(Clone, StatefulView)]
struct CountedPage(Rc<Cell<usize>>);

struct CountedPageState(Rc<Cell<usize>>);

impl StatefulView for CountedPage {
    type State = CountedPageState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> CountedPageState {
        self.0.set(self.0.get() + 1);
        CountedPageState(Rc::clone(&self.0))
    }
}

impl ViewState<CountedPage> for CountedPageState {
    fn build(&self, _view: &CountedPage, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }

    fn dispose(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// Where the keyed `Outlet` of [`Moving`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// Alone in the shell.
    Shell,
    /// Under no shell.
    Outside,
    /// In the shell below another `Outlet`, which shows the run.
    Waiting,
}

/// A Router whose shell's `Outlet` moves by its key.
struct Moving {
    t: Tester,
    place: Rc<Cell<Place>>,
    rebuild: Rc<ValueNotifier<u32>>,
    router: RouterHandle<AppRoute>,
    /// How many pages of the keyed `Outlet` are mounted.
    pages: Rc<Cell<usize>>,
    /// The handle of each page it built.
    built: Rc<RefCell<Vec<PageHandle>>>,
}

impl Moving {
    fn open() -> Self {
        let place = Rc::new(Cell::new(Place::Shell));
        let rebuild = Rc::new(ValueNotifier::new(0_u32));
        let handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
        let pages = Rc::new(Cell::new(0));
        let built: Rc<RefCell<Vec<PageHandle>>> = Rc::default();
        let key = GlobalKey::<()>::new();
        let keyed = {
            let (pages, built) = (Rc::clone(&pages), Rc::clone(&built));
            move || {
                let (pages, built) = (Rc::clone(&pages), Rc::clone(&built));
                let page = move |_page: &SettingsRoute, ctx: &dyn BuildContext| {
                    let handle = PageHandle::of(ctx).expect("a page");
                    built.borrow_mut().push(handle);
                    CountedPage(Rc::clone(&pages)).boxed()
                };
                Keyed {
                    key: key.clone(),
                    child: Outlet::new(page).boxed(),
                }
                .boxed()
            }
        };
        let app = {
            let (place, handle) = (Rc::clone(&place), Rc::clone(&handle));
            let rebuild = Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>;
            ValueListenableBuilder::new(rebuild, move |_ctx, _, _child| {
                let at = place.get();
                let (handle, shown) = (Rc::clone(&handle), keyed.clone());
                let page = move |route: &AppRoute, ctx: &dyn BuildContext| {
                    *handle.borrow_mut() = Some(Router::<AppRoute>::of(ctx).expect("a Router"));
                    let in_shell = matches!(route, AppRoute::Settings(_));
                    let mut placed = vec![SizedBox::new(10.0, 10.0).boxed()];
                    if in_shell && at == Place::Waiting {
                        let holder = |_page: &SettingsRoute, _ctx: &dyn BuildContext| {
                            SizedBox::new(10.0, 10.0).boxed()
                        };
                        placed.push(Expanded::new(Outlet::new(holder)).boxed());
                    }
                    if in_shell && at != Place::Outside {
                        placed.push(Expanded::new(shown()).boxed());
                    }
                    Column::new(placed).boxed()
                };
                let mut placed = vec![
                    Expanded::new(Router::new(settings(SettingsRoute::Privacy), page)).boxed(),
                ];
                if at == Place::Outside {
                    placed.push(Expanded::new(keyed()).boxed());
                }
                Column::new(placed).boxed()
            })
        };
        let mut t = Tester::mount(app);
        settle(&mut t);
        let router = handle.borrow().clone().expect("a page was built");
        Self {
            t,
            place,
            rebuild,
            router,
            pages,
            built,
        }
    }

    /// Pops the page on top through its own handle.
    fn pop_page(&mut self) {
        let built = self.built.take();
        let top = built.iter().rfind(|page| page.is_current());
        assert_eq!(top.expect("a page is on top").pop(), Ok(true));
        settle(&mut self.t);
    }

    /// Moves the `Outlet` and answers how many of its pages are mounted then.
    fn go(&mut self, place: Place) -> usize {
        self.place.set(place);
        self.rebuild.notify();
        settle(&mut self.t);
        self.pages.get()
    }
}

/// An `Outlet` that spends a while where it shows nothing, outside every shell or waiting for the
/// one that shows its run, shows the run's pages once each after: those it had before are gone.
#[test]
fn an_outlet_back_in_its_shell_keeps_no_page_from_before_it_left() {
    let mut app = Moving::open();
    let opened = app.pages.get();
    assert_eq!(opened, app.router.stack().len() - 1, "the run's pages show");
    for _ in 0..2 {
        assert_eq!(app.go(Place::Outside), 0);
        assert_eq!(app.go(Place::Shell), opened, "from outside");
        assert_eq!(app.go(Place::Outside), 0);
        assert_eq!(app.go(Place::Waiting), 0);
        assert_eq!(app.go(Place::Shell), opened, "after the wait");
    }

    let before = app.router.stack().len();
    app.pop_page();
    settle(&mut app.t);
    assert_eq!(app.router.stack().len(), before - 1);
    assert_eq!(app.pages.get(), opened - 1);
}

/// A page from before the `Outlet` left, whose route panics as it is dropped, leaves an `Outlet`
/// that took the run over from another all the same: a pop of its page reaches the Router.
#[test]
fn an_outlet_takes_its_run_over_though_an_earlier_page_panics_as_it_goes() {
    let mut app = Moving::open();
    app.router.go("/settings/note/1").expect("a route");
    settle(&mut app.t);
    assert_eq!(app.go(Place::Outside), 0);
    app.router.go("/settings/privacy").expect("a route");
    assert_eq!(app.go(Place::Waiting), 0);
    BURNS_ON_DROP.set(true);
    app.place.set(Place::Shell);
    app.rebuild.notify();
    let frame = flui_foundation::panic::catch(|| settle(&mut app.t));
    assert!(
        !BURNS_ON_DROP.get(),
        "the earlier page was dropped: {frame:?}"
    );
    settle(&mut app.t);
    assert_eq!(app.pages.get(), app.router.stack().len() - 1);

    let before = app.router.stack().len();
    app.pop_page();
    settle(&mut app.t);
    assert_eq!(app.router.stack().len(), before - 1);
}

/// A page dismissed under another takes the popups over it, and the last page of a run those over
/// the shell. A page below it in the run is under none.
#[test]
fn a_dismissed_page_takes_its_popups_with_it() {
    let (index, privacy) = (SettingsRoute::Index, SettingsRoute::Privacy);
    let stack = vec![
        AppRoute::Home,
        settings(index.clone()),
        settings(privacy.clone()),
    ];
    let opened = |stack: &[AppRoute]| {
        let (mut t, page_log, _) = open(stack.to_vec());
        let popup = page_log.inner_page(&privacy).push_popup(popup());
        assert!(popup.is_ok(), "the page is on the stack");
        settle(&mut t);
        assert_eq!(page_log.outer_pages(), 3, "home, the shell and the popup");
        (t, page_log)
    };

    let (mut t, page_log) = opened(&stack);
    let (_, shell) = page_log.top_shell();
    assert_eq!(page_log.router().push(AppRoute::Login), Ok(()));
    settle(&mut t);
    assert_eq!(shell.dismiss(), Ok(true));
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home, AppRoute::Login]);
    assert_eq!(page_log.outer_pages(), 2, "no popup is left of the shell");

    let (mut t, page_log) = opened(&stack);
    assert_eq!(page_log.inner_page(&privacy).dismiss(), Ok(true));
    settle(&mut t);
    assert_eq!(page_log.stack(), stack[..2]);
    assert_eq!(page_log.outer_pages(), 2, "no popup is left over the shell");

    let (mut t, page_log) = opened(&stack);
    // A covered page builds once it is shown, so the handle is taken after a page below it is.
    let covered = page_log.inner_page(&index);
    assert_eq!(covered.dismiss(), Ok(true));
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(privacy.clone())]
    );
    assert_eq!(page_log.outer_pages(), 3, "the popup is of the page shown");
}

/// A `go` takes the popups under the pages it takes off, however many it adds. A `replace` is of
/// one page and leaves those below it.
#[test]
fn a_go_leaves_no_popup_under_the_page_it_puts_in_place_of_another() {
    let covered = || {
        let (mut t, page_log, _) = open(vec![AppRoute::Home]);
        drop(page_log.outer().push(popup()));
        settle(&mut t);
        assert_eq!(page_log.router().push(AppRoute::Login), Ok(()));
        settle(&mut t);
        assert_eq!(page_log.outer_pages(), 3, "a push keeps the popup of home");
        (t, page_log)
    };

    for location in ["/settings", "/settings/privacy", "/"] {
        let (mut t, page_log) = covered();
        assert_eq!(page_log.router().go(location), Ok(()));
        settle(&mut t);
        let shown = if location == "/" { 1 } else { 2 };
        assert_eq!(page_log.outer_pages(), shown, "{location}");
    }

    let (mut t, page_log) = covered();
    assert_eq!(page_log.router().replace(other()), Ok(()));
    settle(&mut t);
    assert_eq!(page_log.outer_pages(), 3, "a replacement keeps it");
}

/// A popup whose result wakes a panic as its page is dismissed, or as a `go` takes it from under
/// one, leaves with the others there.
#[test]
fn a_popup_that_fails_as_its_page_leaves_keeps_none_of_the_others() {
    for dismissed in [true, false] {
        let run = dismissed.then(|| settings(SettingsRoute::Index));
        let (mut t, page_log, _) = open([AppRoute::Home].into_iter().chain(run).collect());
        drop(page_log.outer().push(popup()));
        let mut upper = std::pin::pin!(page_log.outer().push(popup()));
        let waker = std::task::Waker::from(std::sync::Arc::new(Fails));
        let mut poll = std::task::Context::from_waker(&waker);
        assert!(upper.as_mut().poll(&mut poll).is_pending());
        settle(&mut t);
        let shell = dismissed.then(|| page_log.top_shell().1);
        assert_eq!(page_log.router().push(AppRoute::Login), Ok(()));
        settle(&mut t);
        let edit = || match &shell {
            Some(shell) => shell.dismiss().is_ok(),
            None => page_log.router().go("/other").is_ok(),
        };
        let gone = flui_foundation::panic::catch(edit);
        assert!(gone.is_err(), "the waker's panic reaches the caller");
        settle(&mut t);
        assert_eq!(page_log.outer_pages(), 2, "home and the login page");
    }
}
