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
//! edit whose route code covers the run moves nothing more.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;

use flui_foundation::Listenable;
use flui_testing::scenario::Tester;
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{Nested, Outlet, PageHandle, PopupRoute, RouterError, SizedBox};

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
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
    #[route("/privacy/log")]
    Log,
    #[route("/detour/:by")]
    Detour { by: Detour },
}

thread_local! {
    /// The Router the next `Detour` printed sends to `/login`.
    static DETOUR: RefCell<Option<RouterHandle<AppRoute>>> = const { RefCell::new(None) };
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
        let router = DETOUR.take();
        if let Some(router) = router {
            router
                .push(AppRoute::Login)
                .expect("the Router takes the detour");
        }
        f.write_str("by")
    }
}

/// What the app under test saw when its pages built.
#[derive(Default)]
struct Seen {
    router: RefCell<Option<RouterHandle<AppRoute>>>,
    outer: RefCell<Option<NavigatorHandle>>,
    /// Each shell built, in build order: the route it was built from, and the
    /// handle its own controls would capture.
    shells: RefCell<Vec<(AppRoute, RouterHandle<PaneRoute>)>>,
    /// Each page of a run built, with the handle it resolved.
    panes: RefCell<Vec<(PaneRoute, RouterHandle<PaneRoute>, PageHandle)>>,
}

impl Seen {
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

fn pages(seen: &Rc<Seen>) -> impl Fn(&AppRoute, &dyn BuildContext) -> BoxedView + 'static {
    let seen = Rc::clone(seen);
    move |route: &AppRoute, ctx: &dyn BuildContext| {
        *seen.router.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        *seen.outer.borrow_mut() = NavigatorHandle::maybe_of(ctx);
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
                seen: Rc::clone(&seen),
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
    seen: Rc<Seen>,
}

impl StatelessView for Shell {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let handle = Router::<PaneRoute>::of(ctx).expect("a shell is in its run's scope");
        self.seen
            .shells
            .borrow_mut()
            .push((self.route.clone(), handle));
        let seen = Rc::clone(&self.seen);
        Outlet::new(move |pane: &PaneRoute, ctx: &dyn BuildContext| {
            let handle = Router::<PaneRoute>::of(ctx).expect("a page of a run is in its scope");
            let page = PageHandle::of(ctx).expect("a page of a run is a page");
            seen.panes.borrow_mut().push((pane.clone(), handle, page));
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

fn open(stack: Vec<AppRoute>) -> (Tester, Rc<Seen>) {
    let seen = Rc::new(Seen::default());
    let router = Router::from_stack(stack, pages(&seen)).expect("a stack that is not empty");
    let mut t = Tester::mount(router);
    settle(&mut t);
    (t, seen)
}

#[test]
fn a_nested_handle_edits_its_own_run() {
    let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = seen.settings();
    let outer = seen.outer_ids();
    assert_eq!(run.stack(), [PaneRoute::Index]);

    assert_eq!(run.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index, PaneRoute::Privacy]);
    assert_eq!(run.current(), PaneRoute::Privacy);
    assert_eq!(run.location().as_str(), "/privacy", "the child's own path");
    assert_eq!(
        seen.stack(),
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
        seen.outer_ids(),
        outer,
        "the shell page stayed through every edit"
    );
    let (_, handle, _) = seen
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
    let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = seen.settings();
    let result = run
        .push_for_result::<u32>(PaneRoute::Privacy)
        .expect("the run takes the push");
    settle(&mut t);
    assert_eq!(run.pop_with(7_u32), Ok(true));
    assert_eq!(result.try_take(), Some(Ok(Some(7))));
}

#[test]
fn a_nested_handle_under_another_entry_is_not_current() {
    let (mut t, seen) = open(vec![
        AppRoute::Home,
        settings(PaneRoute::Index),
        AppRoute::Login,
    ]);
    let run = seen.settings();
    let stack = seen.stack();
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
    assert_eq!(seen.stack(), stack, "no entry moved");
    assert_eq!(run.stack(), [PaneRoute::Index], "a covered run still reads");

    // Uncovered, it acts again.
    assert_eq!(seen.router().pop(), Ok(true));
    settle(&mut t);
    assert_eq!(run.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index, PaneRoute::Privacy]);
}

#[test]
fn two_nests_of_one_child_type_edit_their_own_runs() {
    let (mut t, seen) = open(vec![settings(PaneRoute::Index), org(7, PaneRoute::Index)]);
    let first = seen.settings();
    let second = seen.handle(|route| matches!(route, AppRoute::Org { .. }));
    assert_eq!(first.push(PaneRoute::Privacy), Err(RouterError::NotCurrent));
    assert_eq!(second.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(
        seen.stack(),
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
    let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = seen.settings();
    let outer = seen.outer_ids();
    assert_eq!(run.replace(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Privacy], "the same run");
    assert_eq!(seen.stack(), [AppRoute::Home, settings(PaneRoute::Privacy)]);
    assert_eq!(seen.outer_ids(), outer, "the shell page stayed");
    let (built_from, _) = seen.shells.borrow().last().expect("a shell built").clone();
    assert_eq!(
        built_from,
        settings(PaneRoute::Privacy),
        "the shell is built from the run's bottom entry"
    );
    // The replaced page builds too while it runs its exit; the page on top
    // is the new one.
    let current: Vec<PaneRoute> = seen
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
    let (mut t, seen) = open(vec![
        AppRoute::Home,
        org(7, PaneRoute::Index),
        org(7, PaneRoute::Privacy),
    ]);
    let run = seen.handle(|route| matches!(route, AppRoute::Org { .. }));
    let outer = seen.outer_ids();
    let index_page = seen.panes.borrow()[0].2.clone();
    // `/` and `/privacy` match; only the log is added.
    assert_eq!(run.go("/privacy/log"), Ok(()));
    settle(&mut t);
    let deep = [PaneRoute::Index, PaneRoute::Privacy, PaneRoute::Log];
    assert_eq!(run.stack(), deep);
    assert_eq!(
        seen.stack()[0],
        AppRoute::Home,
        "the entries below the run stay"
    );
    assert_eq!(seen.stack().len(), 4);
    assert_eq!(seen.outer_ids(), outer, "the shell page stayed");

    assert!(matches!(run.go("/nowhere"), Err(RouterError::Parse(_))));
    assert_eq!(run.stack(), deep, "a location that parses to nothing");
    assert_eq!(run.go("/privacy/log"), Ok(()));
    assert_eq!(run.stack(), deep, "the location it is at");

    assert_eq!(run.go("/"), Ok(()));
    settle(&mut t);
    assert_eq!(run.stack(), [PaneRoute::Index]);
    assert!(index_page.is_current(), "the shared page stayed mounted");
    assert_eq!(seen.stack(), [AppRoute::Home, org(7, PaneRoute::Index)]);
}

#[test]
fn popping_a_runs_last_entry_takes_its_shell() {
    let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = seen.settings();
    assert!(run.can_pop(), "Home is below the shell");
    assert_eq!(run.pop(), Ok(true));
    settle(&mut t);
    assert_eq!(seen.stack(), [AppRoute::Home]);
    assert_eq!(seen.outer_ids().len(), 1);

    // The run is gone: its handle edits nothing and still reads.
    assert_eq!(run.push(PaneRoute::Privacy), Err(RouterError::Disposed));
    assert_eq!(run.go("/privacy"), Err(RouterError::Disposed));
    assert_eq!(run.pop(), Err(RouterError::Disposed));
    assert!(!run.can_pop());
    assert_eq!(run.stack(), [PaneRoute::Index]);
    assert_eq!(run.location().as_str(), "/");
    assert_eq!(seen.stack(), [AppRoute::Home]);

    // At the Router's last page there is nothing to pop.
    let (_t, seen) = open(vec![settings(PaneRoute::Index)]);
    let run = seen.settings();
    assert!(!run.can_pop());
    assert_eq!(run.pop(), Ok(false));
    assert_eq!(run.stack(), [PaneRoute::Index]);
}

#[test]
fn a_run_opened_again_is_not_the_one_a_handle_names() {
    let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = seen.settings();
    assert_eq!(run.pop(), Ok(true));
    settle(&mut t);
    seen.router()
        .push(settings(PaneRoute::Index))
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(run.push(PaneRoute::Privacy), Err(RouterError::Disposed));
    assert_eq!(seen.settings().push(PaneRoute::Privacy), Ok(()));
}

#[test]
fn a_nested_edit_dismisses_the_popup_above_its_shell() {
    let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = seen.settings();
    let outer = seen.outer.borrow().clone().expect("a page was built");
    drop(
        outer.push(PopupRoute::<()>::new(|_ctx, _animation, _secondary| {
            SizedBox::new(10.0, 10.0).boxed()
        })),
    );
    settle(&mut t);
    assert_eq!(seen.outer_ids().len(), 3, "Home, the shell and the popup");
    assert_eq!(run.push(PaneRoute::Privacy), Ok(()));
    settle(&mut t);
    assert_eq!(seen.outer_ids().len(), 2, "the popup went first");
    assert_eq!(run.stack(), [PaneRoute::Index, PaneRoute::Privacy]);
}

#[test]
fn an_edit_whose_route_covers_the_run_moves_nothing_more() {
    let detour = || PaneRoute::Detour { by: Detour };
    for edit in ["push", "replace", "go"] {
        let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
        let run = seen.settings();
        DETOUR.set(Some(seen.router()));
        // The new page's name is its printed path, which navigates.
        let outcome = match edit {
            "push" => run.push(detour()),
            "replace" => run.replace(detour()),
            _ => run.go("/detour/by"),
        };
        assert_eq!(outcome, Err(RouterError::NotCurrent), "{edit}");
        settle(&mut t);
        assert_eq!(
            seen.stack(),
            [AppRoute::Home, settings(PaneRoute::Index), AppRoute::Login],
            "{edit}: the detour stands and the refused edit left nothing"
        );
        assert_eq!(seen.outer_ids().len(), 3, "{edit}");
    }
}

#[test]
fn a_nested_handles_listener_hears_of_its_run_alone() {
    let (mut t, seen) = open(vec![AppRoute::Home, settings(PaneRoute::Index)]);
    let run = seen.settings();
    let told = Rc::new(Cell::new(0));
    let _subscription = {
        let told = Rc::clone(&told);
        run.listen(Rc::new(move || told.set(told.get() + 1)))
    };
    seen.router()
        .push(AppRoute::Login)
        .expect("the Router takes the push");
    settle(&mut t);
    assert_eq!(
        told.get(),
        0,
        "an entry above the run is not a change of it"
    );
    assert_eq!(seen.router().pop(), Ok(true));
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
