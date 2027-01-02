//! The handle of a run (ADR-0443 §2): under a shell, `Router::<C>::of` reads
//! the run's child values and moves the run's entries and no other.
//!
//! # Scenarios
//!
//! A push, a pop, a replacement and a `go` through a run's handle stay in the
//! run, one of two that nest one child type included, and keep the run's
//! prefix parameters. A replaced bottom entry keeps the shell page, which is
//! built again from the new one. The pop of the run's last entry takes the
//! shell with it, and the pop of the Router's last page does nothing. Under
//! another entry the handle refuses every edit; once its run has left it is
//! disposed and still reads. Its listeners hear of its own run alone. An
//! edit whose route or popup code covers the run moves nothing more. An edit
//! that moves an entry dismisses the popups above the shell first, and one
//! made while the tree builds is refused. A run its own route code drops and
//! brings back is followed by the shell that shows it.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;

use flui_foundation::Listenable;
use flui_testing::scenario::matcher::gone;
use flui_testing::scenario::{Tester, find};
use flui_view::navigation::RouteParseError;
use flui_widgets::__test_access::{LocalHistoryEntry, LocalHistoryHandle, NavigatorHandle};
use flui_widgets::prelude::*;
use flui_widgets::{
    BlockerCause, BlockerDecision, NavigationBlocker, Nested, Outlet, PageError, PageHandle,
    PopScope, PopupRoute, Restore, ResultType, RouterError, SizedBox,
};

use crate::navigator::local_history::HandleProbe;

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/login")]
    Login,
    #[nest("/settings")]
    Settings(Nested<PaneRoute>),
    #[nest("/org/:org")]
    Org { org: u32, pane: Nested<PaneRoute> },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PaneRoute {
    #[route("/", returns = bool)]
    Index,
    #[route("/privacy", returns = u32)]
    Privacy,
    #[route("/privacy/log")]
    Log,
    #[route("/detour/:by")]
    Detour { by: Detour },
}

thread_local! {
    /// What the next `Detour` printed does: it navigates.
    static DETOUR: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// A route parameter that navigates when it is printed, while [`DETOUR`] is
/// set.
#[derive(Debug, Clone, PartialEq)]
struct Detour;

impl FromStr for Detour {
    type Err = std::convert::Infallible;

    fn from_str(_: &str) -> Result<Self, Self::Err> {
        Ok(Self)
    }
}

impl fmt::Display for Detour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let detour = DETOUR.take();
        if let Some(detour) = detour {
            detour();
        }
        f.write_str("by")
    }
}

/// What the app under test saw when its pages built.
#[derive(Default)]
struct PageLog {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    outer: RefCell<Option<NavigatorHandle>>,
    /// The navigator of the `Outlet` that built a page last.
    inner: RefCell<Option<NavigatorHandle>>,
    /// Each shell built, in build order: the route it was built from, and the
    /// handle its own controls would capture.
    shells: RefCell<Vec<(AppRoute, RouterHandle<PaneRoute>)>>,
    /// Each page of a run built, with the handle it resolved.
    panes: RefCell<Vec<(PaneRoute, RouterHandle<PaneRoute>, PageHandle)>>,
}

impl PageLog {
    fn router(&self) -> RouterHandle<AppRoute> {
        self.router.borrow().clone().expect("a page was built")
    }

    fn stack(&self) -> Vec<AppRoute> {
        self.router().stack()
    }

    /// The handle of the shell last built from a route `is` accepts.
    fn handle(&self, is: impl Fn(&AppRoute) -> bool) -> RouterHandle<PaneRoute> {
        self.shells
            .borrow()
            .iter()
            .rev()
            .find(|(route, _)| is(route))
            .map(|(_, handle)| handle.clone())
            .expect("the shell was built")
    }

    fn settings(&self) -> RouterHandle<PaneRoute> {
        self.handle(|route| matches!(route, AppRoute::Settings(_)))
    }

    /// The ids of the pages on the outer navigator.
    fn outer_ids(&self) -> Vec<impl PartialEq + fmt::Debug + use<>> {
        self.outer
            .borrow()
            .as_ref()
            .expect("a page was built")
            .route_ids()
    }
}

fn pages(page_log: &Rc<PageLog>) -> impl Fn(&AppRoute, &dyn BuildContext) -> BoxedView + 'static {
    let page_log = Rc::clone(page_log);
    move |route: &AppRoute, ctx: &dyn BuildContext| {
        *page_log.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        *page_log.outer.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        match route {
            AppRoute::Home | AppRoute::Login => {
                assert_eq!(
                    Router::<PaneRoute>::of(ctx).err(),
                    Some(RouterError::NoRouter {
                        route_type: std::any::type_name::<PaneRoute>()
                    }),
                    "a page in no run has no handle of one"
                );
                SizedBox::new(10.0, 10.0).boxed()
            }
            AppRoute::Settings(_) | AppRoute::Org { .. } => Shell {
                route: route.clone(),
                page_log: Rc::clone(&page_log),
            }
            .boxed(),
        }
    }
}

/// The view a shell page is: it resolves the run's handle, as a sidebar does.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct Shell {
    route: AppRoute,
    page_log: Rc<PageLog>,
}

impl StatelessView for Shell {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let handle = Router::<PaneRoute>::of(ctx).expect("a shell is in its run's scope");
        self.page_log
            .shells
            .borrow_mut()
            .push((self.route.clone(), handle));
        let page_log = Rc::clone(&self.page_log);
        Outlet::new(move |pane: &PaneRoute, ctx: &dyn BuildContext| {
            let handle = Router::<PaneRoute>::of(ctx).expect("a page of a run is in its scope");
            let page = PageHandle::of(ctx).expect("a page of a run is a page");
            page_log
                .panes
                .borrow_mut()
                .push((pane.clone(), handle, page));
            *page_log.inner.borrow_mut() = NavigatorHandle::maybe_of(ctx);
            SizedBox::new(10.0, 10.0).boxed()
        })
    }
}

fn settings(pane: PaneRoute) -> AppRoute {
    AppRoute::Settings(Nested::new(pane))
}

fn org(org: u32, pane: PaneRoute) -> AppRoute {
    AppRoute::Org {
        org,
        pane: Nested::new(pane),
    }
}

fn settle(t: &mut Tester) {
    t.pump_for(FRAME * 10);
}

fn open(stack: Vec<AppRoute>) -> (Tester, Rc<PageLog>) {
    let page_log = Rc::new(PageLog::default());
    let router = Router::new(AppRoute::Home, pages(&page_log)).restore(Restore::new(stack));
    let mut t = Tester::mount(router);
    settle(&mut t);
    (t, page_log)
}

#[test]
fn a_nested_handle_edits_its_own_run() {
    let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = page_log.settings();
    let outer = page_log.outer_ids();
    assert_eq!(run.stack(), [PaneRoute::Index]);

    assert_eq!(run.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index, PaneRoute::Privacy]);
    assert_eq!(run.current(), Some(PaneRoute::Privacy));
    assert_eq!(
        run.location().expect("an entry").as_str(),
        "/privacy",
        "the child's own path"
    );
    assert_eq!(
        page_log.stack(),
        [
            AppRoute::Home,
            settings(PaneRoute::Index),
            settings(PaneRoute::Privacy)
        ]
    );

    assert_eq!(run.replace(PaneRoute::Log), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index, PaneRoute::Log]);

    assert_eq!(run.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index]);
    assert_eq!(
        page_log.outer_ids(),
        outer,
        "the shell page stayed through every edit"
    );
    let (_, handle, _) = page_log
        .panes
        .borrow()
        .last()
        .expect("a page was built")
        .clone();
    assert_eq!(
        handle.stack(),
        run.stack(),
        "a page of the run resolves the same run"
    );
}

#[test]
fn a_nested_push_delivers_its_pages_result() {
    let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = page_log.settings();
    let result = run
        .push_for_result::<u32>(PaneRoute::Privacy)
        .expect("the run takes the push");
    settle(&mut t);
    assert_eq!(run.pop_with(7_u32), Ok(true));
    assert_eq!(result.try_take(), Some(Some(7)));
}

#[test]
fn a_replaced_bottom_entry_takes_its_result_with_it() {
    let (mut t, page_log) = open(vec![AppRoute::Home]);
    let first = page_log
        .router()
        .push_for_result::<bool>(settings(PaneRoute::Index))
        .expect("the Router takes the push");
    settle(&mut t);
    let shell = page_log.outer_ids();
    let run = page_log.settings();
    assert_eq!(run.replace(PaneRoute::Privacy), Ok(()));
    assert_eq!(first.try_take(), Some(None), "its entry has left");
    settle(&mut t);
    assert_eq!(page_log.outer_ids(), shell, "the shell stays");
    // The shell now shows an entry that returns another type.
    assert_eq!(
        run.pop_with(true),
        Err(RouterError::ResultType {
            declared: ResultType::of::<u32>(),
            asked: ResultType::of::<bool>(),
        })
    );
    assert_eq!(run.pop_with(7_u32), Ok(true));
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home]);
}

#[test]
fn a_nested_handle_under_another_entry_is_not_current() {
    let (mut t, page_log) = open(vec![
        AppRoute::Home,
        settings(PaneRoute::Index),
        AppRoute::Login,
    ]);
    let run = page_log.settings();
    let stack = page_log.stack();
    assert_eq!(run.push(PaneRoute::Privacy), Err(RouterError::NotCurrent));
    assert_eq!(
        run.replace(PaneRoute::Privacy),
        Err(RouterError::NotCurrent)
    );
    assert_eq!(run.pop(), Err(RouterError::NotCurrent));
    assert_eq!(run.pop_with(1_u32), Err(RouterError::NotCurrent));
    assert_eq!(run.go("/privacy"), Err(RouterError::NotCurrent));
    assert!(!run.can_pop(), "it has nothing it may pop");
    settle(&mut t);
    assert_eq!(page_log.stack(), stack, "no entry moved");
    assert_eq!(run.stack(), [PaneRoute::Index], "a covered run still reads");

    // Uncovered, it acts again.
    assert_eq!(page_log.router().pop(), Ok(true));
    settle(&mut t);
    assert_eq!(run.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index, PaneRoute::Privacy]);
}

#[test]
fn two_nests_of_one_child_type_edit_their_own_runs() {
    let (mut t, page_log) = open(vec![settings(PaneRoute::Index), org(7, PaneRoute::Index)]);
    let first = page_log.settings();
    let second = page_log.handle(|route| matches!(route, AppRoute::Org { .. }));
    assert_eq!(first.push(PaneRoute::Privacy), Err(RouterError::NotCurrent));
    assert_eq!(second.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [
            settings(PaneRoute::Index),
            org(7, PaneRoute::Index),
            org(7, PaneRoute::Privacy)
        ],
        "the push kept its run's variant and its prefix parameter"
    );
    assert_eq!(first.stack(), [PaneRoute::Index]);
    assert_eq!(second.stack(), [PaneRoute::Index, PaneRoute::Privacy]);
}

#[test]
fn a_replaced_bottom_entry_keeps_its_shell_which_follows_it() {
    let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = page_log.settings();
    let outer = page_log.outer_ids();
    assert_eq!(run.replace(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Privacy], "the same run");
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(PaneRoute::Privacy)]
    );
    assert_eq!(page_log.outer_ids(), outer, "the shell page stayed");
    let (built_from, _) = page_log
        .shells
        .borrow()
        .last()
        .expect("a shell built")
        .clone();
    assert_eq!(
        built_from,
        settings(PaneRoute::Privacy),
        "the shell is built from the run's bottom entry"
    );
    // The replaced page builds too while it runs its exit; the page on top
    // is the new one.
    let current: Vec<PaneRoute> = page_log
        .panes
        .borrow()
        .iter()
        .filter(|(_, _, page)| page.is_current())
        .map(|(pane, _, _)| pane.clone())
        .collect();
    assert!(!current.is_empty(), "a page of the run is on top");
    assert!(current.iter().all(|pane| *pane == PaneRoute::Privacy));
}

#[test]
fn a_nested_go_reconciles_its_run_alone() {
    let (mut t, page_log) = open(vec![
        AppRoute::Home,
        org(7, PaneRoute::Index),
        org(7, PaneRoute::Privacy),
    ]);
    let run = page_log.handle(|route| matches!(route, AppRoute::Org { .. }));
    let outer = page_log.outer_ids();
    let index_page = page_log.panes.borrow()[0].2.clone();
    // `/` and `/privacy` match; only the log is added.
    assert_eq!(run.go("/privacy/log"), Ok(()));
    settle(&mut t);
    let deep = [PaneRoute::Index, PaneRoute::Privacy, PaneRoute::Log];
    assert_eq!(run.stack(), deep);
    assert_eq!(
        page_log.stack()[0],
        AppRoute::Home,
        "the entries below the run stay"
    );
    assert_eq!(page_log.stack().len(), 4);
    assert_eq!(page_log.outer_ids(), outer, "the shell page stayed");

    assert!(matches!(run.go("/nowhere"), Err(RouterError::Parse(_))));
    assert_eq!(run.stack(), deep, "a location that parses to nothing");
    assert_eq!(run.go("/privacy/log"), Ok(()));
    assert_eq!(run.stack(), deep, "the location it is at");

    assert_eq!(run.go("/"), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index]);
    assert!(index_page.is_current(), "the shared page stayed mounted");
    assert_eq!(page_log.stack(), [AppRoute::Home, org(7, PaneRoute::Index)]);
}

#[test]
fn popping_a_runs_last_entry_takes_its_shell() {
    let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = page_log.settings();
    assert!(run.can_pop(), "Home is below the shell");
    assert_eq!(run.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home]);
    assert_eq!(page_log.outer_ids().len(), 1);

    // The run is gone: its handle edits nothing and still reads.
    assert_eq!(run.push(PaneRoute::Privacy), Err(RouterError::Disposed));
    assert_eq!(run.go("/privacy"), Err(RouterError::Disposed));
    assert_eq!(run.pop(), Err(RouterError::Disposed));
    assert!(!run.can_pop());
    assert_eq!(run.stack(), [PaneRoute::Index]);
    assert_eq!(run.location().expect("an entry").as_str(), "/");
    assert_eq!(page_log.stack(), [AppRoute::Home]);

    // At the Router's last page there is nothing to pop.
    let (_t, page_log) = open(vec![settings(PaneRoute::Index)]);
    let run = page_log.settings();
    assert!(!run.can_pop());
    assert_eq!(run.pop(), Ok(false));
    assert_eq!(run.stack(), [PaneRoute::Index]);
}

#[test]
fn a_run_opened_again_is_not_the_one_a_handle_names() {
    let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = page_log.settings();
    assert_eq!(run.pop(), Ok(true));
    settle(&mut t);
    page_log
        .router()
        .push(settings(PaneRoute::Index))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(run.push(PaneRoute::Privacy), Err(RouterError::Disposed));
    assert_eq!(page_log.settings().push(PaneRoute::Privacy), Ok(()));
}

/// Each edit of a run's handle that moves an entry of `[Index, Privacy]`,
/// with the run it leaves.
fn edits() -> [(&'static str, Edit, Vec<PaneRoute>); 4] {
    use PaneRoute::{Index, Log, Privacy};
    [
        ("push", |run| run.push(Log), vec![Index, Privacy, Log]),
        ("replace", |run| run.replace(Log), vec![Index, Log]),
        (
            "go deeper",
            |run| run.go("/privacy/log"),
            vec![Index, Privacy, Log],
        ),
        ("go back", |run| run.go("/"), vec![Index]),
    ]
}

type Edit = fn(&RouterHandle<PaneRoute>) -> Result<(), RouterError>;

/// A run of two panes over Home.
fn open_two_panes() -> (Tester, Rc<PageLog>) {
    open(vec![
        AppRoute::Home,
        settings(PaneRoute::Index),
        settings(PaneRoute::Privacy),
    ])
}

/// Push a popup on the outer navigator, which runs `popped` as it pops.
fn push_popup(page_log: &PageLog, popped: impl Fn() + 'static) {
    let popped = Rc::new(popped);
    let outer = page_log.outer.borrow().clone().expect("a page was built");
    drop(outer.push(PopupRoute::<()>::new(
        move |_ctx, _animation, _secondary| {
            let popped = Rc::clone(&popped);
            PopScope::new(SizedBox::new(10.0, 10.0))
                .on_pop_invoked(move |_ctx, _| popped())
                .boxed()
        },
    )));
}

#[test]
fn a_nested_edit_dismisses_the_popup_above_its_shell() {
    for (name, edit, left) in edits() {
        let (mut t, page_log) = open_two_panes();
        let run = page_log.settings();
        push_popup(&page_log, || {});
        settle(&mut t);
        assert_eq!(
            page_log.outer_ids().len(),
            3,
            "Home, the shell and the popup"
        );
        assert_eq!(edit(&run), Ok(()), "{name}");
        settle(&mut t);
        assert_eq!(
            page_log.outer_ids().len(),
            2,
            "{name}: the popup went first"
        );
        assert_eq!(run.stack(), left, "{name}");
    }
}

#[test]
fn a_nested_edit_whose_popup_covers_the_run_moves_nothing_more() {
    for (name, edit, _) in edits() {
        let (mut t, page_log) = open_two_panes();
        let run = page_log.settings();
        let router = page_log.router();
        push_popup(&page_log, move || {
            assert_eq!(router.push(AppRoute::Login), Ok(()));
        });
        settle(&mut t);
        assert_eq!(edit(&run), Err(RouterError::NotCurrent), "{name}");
        settle(&mut t);
        assert_eq!(
            run.stack(),
            [PaneRoute::Index, PaneRoute::Privacy],
            "{name}"
        );
        assert_eq!(page_log.stack().last(), Some(&AppRoute::Login), "{name}");
    }
}

#[test]
fn a_nested_go_that_leaves_the_bottom_entry_keeps_its_shell_which_follows_it() {
    let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Privacy)]);
    let run = page_log.settings();
    let outer = page_log.outer_ids();
    assert_eq!(run.go("/"), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index]);
    assert_eq!(page_log.outer_ids(), outer, "the shell page stayed");
    let (built_from, _) = page_log
        .shells
        .borrow()
        .last()
        .expect("a shell built")
        .clone();
    assert_eq!(built_from, settings(PaneRoute::Index));
}

#[test]
fn a_run_brought_back_under_a_new_shell_is_followed_by_that_shell() {
    let (mut t, page_log) = open(vec![
        AppRoute::Home,
        settings(PaneRoute::Index),
        settings(PaneRoute::Privacy),
    ]);
    let run = page_log.settings();
    // The value's own code drops the run, and the replacement, whose entries
    // were read before, brings it back.
    let router = page_log.router();
    DETOUR.set(Some(Box::new(move || assert_eq!(router.go("/"), Ok(())))));
    assert_eq!(
        page_log
            .router()
            .replace(settings(PaneRoute::Detour { by: Detour })),
        Ok(())
    );
    settle(&mut t);
    assert_eq!(run.go("/privacy/log"), Ok(()));
    assert_eq!(run.pop(), Ok(true));
    assert_eq!(run.pop(), Ok(true));
    assert_eq!(run.replace(PaneRoute::Log), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Log]);
    let (built_from, _) = page_log
        .shells
        .borrow()
        .last()
        .expect("a shell built")
        .clone();
    assert_eq!(
        built_from,
        settings(PaneRoute::Log),
        "the shell shown follows"
    );
}

#[test]
fn a_shell_follows_the_bottom_an_edit_made_across_another_leaves() {
    use PaneRoute::{Index, Log, Privacy};
    let detour = || settings(PaneRoute::Detour { by: Detour });
    let open = || open(vec![AppRoute::Home, settings(Privacy), settings(Log)]);
    let shell = |page_log: &PageLog| {
        page_log
            .shells
            .borrow()
            .last()
            .map(|(route, _)| route.clone())
    };

    // The run's own edit replaces its bottom entry while an outer edit builds
    // its page, and the outer edit, whose entries were read before, wins.
    let (mut t, page_log) = open();
    let run = page_log.settings();
    let across = run;
    DETOUR.set(Some(Box::new(move || assert_eq!(across.go("/"), Ok(())))));
    assert_eq!(page_log.router().replace(detour()), Ok(()));
    settle(&mut t);
    assert_eq!(
        page_log.stack(),
        [AppRoute::Home, settings(Privacy), detour()]
    );
    assert_eq!(shell(&page_log), Some(settings(Privacy)));

    // The run is dropped and brought back, and its bottom entry replaced
    // before the new shell has built.
    let (mut t, page_log) = open();
    let run = page_log.settings();
    let router = page_log.router();
    DETOUR.set(Some(Box::new(move || assert_eq!(router.go("/"), Ok(())))));
    assert_eq!(page_log.router().replace(detour()), Ok(()));
    assert_eq!(run.go("/"), Ok(()));
    settle(&mut t);
    assert_eq!(page_log.stack(), [AppRoute::Home, settings(Index)]);
    assert_eq!(shell(&page_log), Some(settings(Index)));
}

/// A popup's own code that panics.
fn fails() {
    panic!("the popup's own code fails");
}

#[test]
fn a_pop_whose_catch_up_covers_the_run_moves_nothing_more() {
    let detour = || settings(PaneRoute::Detour { by: Detour });
    let stack = || {
        vec![
            AppRoute::Home,
            settings(PaneRoute::Index),
            settings(PaneRoute::Privacy),
        ]
    };
    for nested in [true, false] {
        let (mut t, page_log) = open(stack());
        let (run, router) = (page_log.settings(), page_log.router());
        let inner = page_log.inner.borrow().clone().expect("a pane was built");
        drop(
            inner.push(PopupRoute::<()>::new(|_ctx, _animation, _secondary| {
                PopScope::new(SizedBox::new(10.0, 10.0))
                    .on_pop_invoked(|_ctx, _| fails())
                    .boxed()
            })),
        );
        settle(&mut t);
        let gone = flui_foundation::panic::catch(|| router.replace(detour()));
        assert!(gone.is_err(), "the replacement's sync is cut short");
        // The pop ends that sync, which builds the page whose route opens
        // another above the run.
        let covers = router.clone();
        DETOUR.set(Some(Box::new(move || {
            assert_eq!(covers.push(AppRoute::Login), Ok(()));
        })));
        let popped = if nested { run.pop() } else { router.pop() };
        settle(&mut t);
        let mut left = vec![AppRoute::Home, settings(PaneRoute::Index), detour()];
        if nested {
            assert_eq!(popped, Err(RouterError::NotCurrent));
            left.push(AppRoute::Login);
        } else {
            assert_eq!(popped, Ok(true), "the page on top goes");
        }
        assert_eq!(page_log.stack(), left);
    }
}
#[test]
fn a_nested_edit_from_build_is_refused() {
    let outcome = Rc::new(RefCell::new(None));
    let refused = Rc::clone(&outcome);
    let router = Router::new(
        settings(PaneRoute::Index),
        move |_route: &AppRoute, ctx: &dyn BuildContext| {
            // The page function itself runs in its run's scope.
            let run = Router::<PaneRoute>::of(ctx).expect("a shell is in its run's scope");
            *refused.borrow_mut() = Some((run.stack(), run.push(PaneRoute::Privacy)));
            Outlet::new(|_pane: &PaneRoute, _ctx: &dyn BuildContext| {
                SizedBox::new(10.0, 10.0).boxed()
            })
            .boxed()
        },
    );

    let mut t = Tester::mount(router);
    settle(&mut t);
    assert_eq!(
        outcome.take(),
        Some((vec![PaneRoute::Index], Err(RouterError::DuringBuild)))
    );
}

#[test]
fn an_edit_whose_route_covers_the_run_moves_nothing_more() {
    let detour = || PaneRoute::Detour { by: Detour };
    for edit in ["push", "replace", "go"] {
        let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
        let run = page_log.settings();
        let router = page_log.router();
        DETOUR.set(Some(Box::new(move || {
            assert_eq!(router.push(AppRoute::Login), Ok(()));
        })));
        // The new page's name is its printed path, which navigates.
        let outcome = match edit {
            "push" => run.push(detour()),
            "replace" => run.replace(detour()),
            _ => run.go("/detour/by"),
        };
        assert_eq!(outcome, Err(RouterError::NotCurrent), "{edit}");
        settle(&mut t);
        assert_eq!(
            page_log.stack(),
            [AppRoute::Home, settings(PaneRoute::Index), AppRoute::Login],
            "{edit}: the detour stands and the refused edit left nothing"
        );
        assert_eq!(page_log.outer_ids().len(), 3, "{edit}");
    }
}

#[test]
fn a_nested_handles_listener_hears_of_its_run_alone() {
    let (mut t, page_log) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = page_log.settings();
    let told = Rc::new(Cell::new(0));
    let _subscription = {
        let told = Rc::clone(&told);
        run.listen(Rc::new(move || told.set(told.get() + 1)))
    };
    let relayed = Rc::new(Cell::new(0));
    let _relay = {
        let relayed = Rc::clone(&relayed);
        run.listen_with_recovery(Rc::new(move |_scope| relayed.set(relayed.get() + 1)))
    };
    page_log
        .router()
        .push(AppRoute::Login)
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(
        told.get(),
        0,
        "an entry above the run is not a change of it"
    );
    assert_eq!(page_log.router().pop(), Ok(true));
    settle(&mut t);
    assert_eq!(told.get(), 0);

    assert_eq!(run.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(told.get(), 1);
    assert_eq!(run.go("/"), Ok(()));
    settle(&mut t);
    assert_eq!(told.get(), 2);
    assert_eq!(run.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(told.get(), 3, "the run left the stack");
    assert_eq!(relayed.get(), 3, "a relay hears the same changes");

    let capture = Rc::new(());
    let _inert = {
        let capture = Rc::clone(&capture);
        run.listen(Rc::new(move || drop(Rc::clone(&capture))))
    };
    assert_eq!(
        Rc::strong_count(&capture),
        1,
        "a run that left tells nobody, so it keeps no listener"
    );
}

#[test]
fn a_handle_whose_router_unmounted_refuses_every_edit() {
    let (mut t, page_log) = open_two_panes();
    let (run, router) = (page_log.settings(), page_log.router());
    assert!(format!("{run:?}").contains("mounted: true"), "{run:?}");
    assert!(format!("{run:?}").contains("/privacy"), "{run:?}");
    assert!(format!("{router:?}").contains("mounted: true"));
    t.replace_root(SizedBox::new(10.0, 10.0));
    settle(&mut t);
    for (name, edit, _) in edits() {
        assert_eq!(edit(&run), Err(RouterError::Disposed), "{name}");
    }
    assert_eq!(run.pop(), Err(RouterError::Disposed));
    assert_eq!(router.push(AppRoute::Login), Err(RouterError::Disposed));
    assert_eq!(router.replace(AppRoute::Login), Err(RouterError::Disposed));
    assert_eq!(router.go("/login"), Err(RouterError::Disposed));
    assert_eq!(router.pop(), Err(RouterError::Disposed));
    assert!(format!("{run:?}").contains("mounted: false"), "{run:?}");
    assert!(format!("{router:?}").contains("mounted: false"));
}

#[test]
fn a_location_that_names_no_route_moves_nothing() {
    let (mut t, page_log) = open_two_panes();
    let (run, router) = (page_log.settings(), page_log.router());
    let before = page_log.stack();
    for location in ["no slash", "/nowhere"] {
        assert!(
            matches!(run.go(location), Err(RouterError::Parse(_))),
            "{location}"
        );
        assert!(
            matches!(router.go(location), Err(RouterError::Parse(_))),
            "{location}"
        );
    }
    settle(&mut t);
    assert_eq!(page_log.stack(), before);
}

#[test]
fn an_edit_of_the_router_from_build_is_refused() {
    let outcome = Rc::new(RefCell::new(None));
    let refused = Rc::clone(&outcome);
    let mut t = Tester::mount(Router::new(
        AppRoute::Home,
        move |_route: &AppRoute, ctx: &dyn BuildContext| {
            let router = Router::<AppRoute>::of(ctx).expect("a page of a Router");
            *refused.borrow_mut() = Some([
                router.push(AppRoute::Login),
                router.replace(AppRoute::Login),
                router.go("/login"),
                router.pop().map(drop),
            ]);
            SizedBox::new(10.0, 10.0).boxed()
        },
    ));
    settle(&mut t);
    let refusal = || Err(RouterError::DuringBuild);
    assert_eq!(
        outcome.take(),
        Some([refusal(), refusal(), refusal(), refusal()])
    );
}

/// A hand-written route type whose `First` navigates, while [`DETOUR`] is set,
/// when it is asked what its page returns.
#[derive(Debug, Clone, PartialEq)]
enum DetourRoute {
    Home,
    First,
    Second,
}

impl Routable for DetourRoute {
    fn to_path(&self) -> RoutePath {
        let path = match self {
            Self::Home => "/",
            Self::First => "/first",
            Self::Second => "/second",
        };
        RoutePath::parse(path).expect("a literal path")
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        [Self::Home, Self::First, Self::Second]
            .into_iter()
            .find(|route| route.to_path() == *path)
            .ok_or_else(|| RouteParseError::NoMatch { path: path.clone() })
    }

    fn result_type(&self) -> ResultType {
        if *self == Self::First {
            let detour = DETOUR.take();
            if let Some(detour) = detour {
                detour();
            }
            return ResultType::of::<u32>();
        }
        ResultType::of::<bool>()
    }
}

/// `[Home, First]` mounted: the handles of the Router and of `First`'s page,
/// and that page's own history.
fn open_asked() -> (
    Tester,
    RouterHandle<DetourRoute>,
    PageHandle,
    LocalHistoryHandle,
) {
    let handles = Rc::new(RefCell::new(None));
    let local = Rc::new(RefCell::new(None));
    let router = Router::new(DetourRoute::Home, {
        let (handles, local) = (Rc::clone(&handles), Rc::clone(&local));
        move |route: &DetourRoute, ctx: &dyn BuildContext| {
            if *route != DetourRoute::First {
                return SizedBox::new(10.0, 10.0).boxed();
            }
            *handles.borrow_mut() = Router::<DetourRoute>::of(ctx).ok().zip(PageHandle::of(ctx));
            HandleProbe {
                sink: Rc::clone(&local),
            }
            .boxed()
        }
    })
    .restore(Restore::new(vec![DetourRoute::Home, DetourRoute::First]));
    let mut t = Tester::mount(router);
    settle(&mut t);
    let (router, page) = handles.borrow().clone().expect("the page was built");
    let local = local.borrow().clone().expect("the page has a history");
    (t, router, page, local)
}

/// Pops with 7 through the Router or through the page: whether it popped.
type PopsSeven = fn(&RouterHandle<DetourRoute>, &PageHandle) -> bool;

#[test]
fn a_pop_whose_route_navigates_as_it_is_asked_its_type_pops_nothing() {
    let ways: [PopsSeven; 2] = [
        |router, _| router.pop_with(7_u32).expect("the type is declared"),
        |_, page| page.pop_with(7_u32).expect("the type is declared"),
    ];
    for pops in ways {
        let (mut t, router, page, _) = open_asked();
        DETOUR.set(Some(Box::new({
            let router = router.clone();
            move || router.push(DetourRoute::Second).expect("a push")
        })));
        assert!(!pops(&router, &page));
        settle(&mut t);
        assert_eq!(
            router.stack(),
            [DetourRoute::Home, DetourRoute::First, DetourRoute::Second]
        );
        assert_eq!(router.pop(), Ok(true));
        assert!(pops(&router, &page));
        assert_eq!(router.stack(), [DetourRoute::Home]);
    }
}

/// What the route does as it is asked its type.
type Navigates = fn(&RouterHandle<DetourRoute>, &PageHandle);

#[test]
fn a_page_asked_its_type_over_its_own_history_keeps_what_its_route_moved() {
    // The route leaves things as they are, takes the history's entry itself,
    // or covers the page with another or with a popup. The outcome of the pop,
    // the entries of the stack and whether the history's entry went.
    let detours: [(Navigates, bool, usize, bool); 4] = [
        (|_, _| {}, true, 2, true),
        (|_, page| assert_eq!(page.pop(), Ok(true)), false, 2, true),
        (
            |router, _| router.push(DetourRoute::Second).expect("a push"),
            false,
            3,
            false,
        ),
        (
            |_, page| {
                let popup = PopupRoute::<()>::new(|_, _, _| SizedBox::new(10.0, 10.0).boxed());
                drop(page.push_popup(popup).expect("a popup"));
            },
            false,
            2,
            false,
        ),
    ];
    for (detour, popped, entries, taken) in detours {
        let (mut t, router, page, local) = open_asked();
        let removed = Rc::new(Cell::new(0));
        let _entry = local.add(LocalHistoryEntry::new().on_remove({
            let removed = Rc::clone(&removed);
            move || removed.set(removed.get() + 1)
        }));
        assert!(matches!(
            page.pop_with(true),
            Err(PageError::ResultType { .. })
        ));
        assert_eq!(removed.get(), 0, "a refused value takes nothing");
        DETOUR.set(Some(Box::new({
            let (router, page) = (router.clone(), page.clone());
            move || detour(&router, &page)
        })));
        assert_eq!(page.pop_with(7_u32), Ok(popped));
        settle(&mut t);
        assert_eq!(router.stack().len(), entries);
        assert_eq!(removed.get(), usize::from(taken));
    }
    let (_t, router, page, _) = open_asked();
    assert!(matches!(
        page.pop_with(true),
        Err(PageError::ResultType { .. })
    ));
    assert_eq!(router.stack().len(), 2, "with no history, the page stays");
}

#[test]
fn a_go_takes_a_page_off_however_long_its_own_history() {
    // 64 entries are popped one by one and the page after them; a page with
    // more is removed, which its scope does not hear as a pop.
    for (entries, heard) in [(64, 1), (65, 0), (100, 0)] {
        let pops = Rc::new(Cell::new(0));
        let sink = Rc::new(RefCell::new(None));
        let handles = Rc::new(RefCell::new(None));
        let router = Router::new(DetourRoute::Home, {
            let (pops, sink) = (Rc::clone(&pops), Rc::clone(&sink));
            let handles = Rc::clone(&handles);
            move |route: &DetourRoute, ctx: &dyn BuildContext| {
                if *route == DetourRoute::Home {
                    *handles.borrow_mut() = Router::<DetourRoute>::of(ctx).ok();
                    return SizedBox::new(10.0, 10.0).boxed();
                }
                let pops = Rc::clone(&pops);
                PopScope::new(
                    NavigationBlocker::<DetourRoute>::new(Column::new(vec![
                        Text::new("A page with a history").boxed(),
                        HandleProbe {
                            sink: Rc::clone(&sink),
                        }
                        .boxed(),
                    ]))
                    // It lets the `go` through, and is asked of no pop it makes.
                    .when_fn(|edit| match edit.cause() {
                        BlockerCause::Pop => BlockerDecision::Block,
                        _ => BlockerDecision::Allow,
                    }),
                )
                .on_pop_invoked(move |_ctx, _| pops.set(pops.get() + 1))
                .boxed()
            }
        });
        let mut t = Tester::mount(router);
        settle(&mut t);
        let handle = handles.borrow().clone().expect("the root was built");
        // Two of them, one over the other: each has the whole bound.
        let mut added = Vec::new();
        for page in [DetourRoute::First, DetourRoute::Second] {
            assert_eq!(handle.push(page), Ok(()));
            settle(&mut t);
            let local = sink.borrow().clone().expect("the page has a history");
            added.extend((0..entries).map(|_| local.add(LocalHistoryEntry::new())));
        }
        assert_eq!(handle.go("/"), Ok(()));
        settle(&mut t);
        assert_eq!(handle.stack(), [DetourRoute::Home], "{entries} entries");
        t.expect(&find::text("A page with a history"), gone());
        assert_eq!(pops.get(), 2 * heard, "{entries} entries");
        drop(added);
    }
}
