//! Routing ergonomics and platform next-gen contracts:
//! - `/:..catchall` multi-segment wildcard and `#[redirect("...")]` in `#[derive(Routable)]`
//! - In-place `#[query]` updates across flat and nested `#[nest]` shells and atomic mixed `go`
//! - Typed `RouteLink<R>` (`on_refused` with `&mut EventContext`, agent trail recording, keyboard)
//! - Multi-instance `NavigationBlocker<R>` (`BlockedNavigation`, `&mut EventContext`, `HiddenScope`, popups)
//! - Adaptive `SceneStrategy<R>` (`SinglePaneStrategy`, `ListDetailStrategy`, `AdaptiveRouterScene`, `pane_flex`, live resize)

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ChangeNotifier;
use flui_foundation::trail::TRAIL_TARGET;
use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};
use flui_protocol::wire::Role;
use flui_testing::log_capture::{capture, disarm_interest_cache};
use flui_testing::scenario::matcher::{exists, focused, gone, name};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_view::Signal;
use flui_view::navigation::RoutePath;
use flui_widgets::prelude::*;
use flui_widgets::{
    Action, ActionOutcome, Actions, ActivateIntent, AdaptiveRouterScene, AnimatedBuilder,
    BlockerCause, BlockerDecision, DefaultFocusTraversal, Guard, InheritedTheme,
    InheritedThemeCapture, LinkMode, ListDetailStrategy, NavigationBlocker, Nested, Offstage,
    Outlet, PageError, PageHandle, PopupRoute, Restore, RouteLink, RouterError, Scene,
    SceneStrategy, Shortcuts, SingleActivator, SinglePaneStrategy, Text,
};

const FRAME: Duration = Duration::from_millis(50);

fn mount_window(view: impl IntoView, width: u32, height: u32) -> Tester {
    let mut t = Tester::mount_in(view, TestWindow::new(WindowSpec::new(width, height)));
    t.wait_settled();
    t
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/articles/:id")]
    #[redirect("/posts/:id")]
    #[redirect("/legacy/article/:id")]
    Article { id: u32 },
    #[route("/search")]
    Search {
        #[query]
        q: String,
    },
    #[route("/docs/:..path")]
    Docs { path: Vec<String> },
    #[route("/help")]
    Help,
    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}

/// `/:..catchall` and `#[redirect("...")]` parse, print canonical URLs, and
/// obey specificity ordering inside a live `Router`.
#[test]
pub(crate) fn catchall_and_declarative_redirect_work_end_to_end() {
    let handle_cell: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let hc = Rc::clone(&handle_cell);

    let router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *hc.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => Text::new("Home").boxed(),
            AppRoute::Article { id } => Text::new(format!("Article {id}")).boxed(),
            AppRoute::Search { q } => Text::new(format!("Search {q}")).boxed(),
            AppRoute::Docs { path } => Text::new(format!("Docs {}", path.join("/"))).boxed(),
            AppRoute::Help => Text::new("Help").boxed(),
            AppRoute::NotFound { segments } => {
                Text::new(format!("404 {}", segments.join("/"))).boxed()
            }
        }
    });
    let mut t = mount_window(router, 400, 400);
    let r = handle_cell.borrow().clone().expect("router handle");

    // Redirect `/posts/42` lands on canonical `/articles/42`.
    r.go("/posts/42").expect("go via redirect");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Article { id: 42 }));
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/articles/42").expect("valid route path"))
    );
    t.expect(&find::text("Article 42"), exists());

    // Second redirect `/legacy/article/9` also lands on canonical `/articles/9`.
    r.go("/legacy/article/9").expect("go via legacy redirect");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Article { id: 9 }));
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/articles/9").expect("valid route path"))
    );

    // Prefixed catch-all `/docs/:..path` matches 0 and N segments.
    r.go("/docs").expect("go to empty docs catch-all");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Docs { path: vec![] }));
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/docs").expect("valid route path"))
    );

    r.go("/docs/guides/routing/v4")
        .expect("go to nested docs catch-all");
    t.wait_settled();
    assert_eq!(
        r.current(),
        Some(AppRoute::Docs {
            path: vec!["guides".into(), "routing".into(), "v4".into()]
        })
    );
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/docs/guides/routing/v4").expect("valid route path"))
    );

    // Global catch-all `/:..segments` handles unknown paths without shadowing `/`.
    r.go("/does/not/exist").expect("go to global catch-all");
    t.wait_settled();
    assert_eq!(
        r.current(),
        Some(AppRoute::NotFound {
            segments: vec!["does".into(), "not".into(), "exist".into()]
        })
    );
    r.go("/").expect("go home");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Home));
    t.finish();
}

/// Updating only `#[query]` fields via `go` refreshes the page in place
/// without remounting stateful widgets, rebuilds enclosing `#[nest]` shell
/// pages that inspect the outer route, and keeps mixed `go` edits atomic when
/// `prepare` fails or `__same_page` re-enters.
#[test]
pub(crate) fn query_only_go_updates_page_in_place_without_remounting() {
    use flui_foundation::Listenable;

    #[derive(Clone, StatefulView)]
    struct StatefulSearchPage {
        query: String,
        mounts: Rc<Cell<u32>>,
    }

    struct StatefulSearchState;

    impl StatefulView for StatefulSearchPage {
        type State = StatefulSearchState;

        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            self.mounts.set(self.mounts.get() + 1);
            StatefulSearchState
        }
    }

    impl ViewState<StatefulSearchPage> for StatefulSearchState {
        fn build(&self, view: &StatefulSearchPage, _ctx: &dyn BuildContext) -> impl IntoView {
            Text::new(format!("Inner Query: {}", view.query))
        }
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellChild {
        #[route("/")]
        Index {
            #[query]
            q: Option<String>,
        },
        #[route("/item/:id")]
        Item { id: u32 },
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellOuter {
        #[route("/")]
        Home,
        #[nest("/app")]
        App(Nested<ShellChild>),
    }

    let handle_cell: Rc<RefCell<Option<RouterHandle<ShellOuter>>>> = Rc::default();
    let hc = Rc::clone(&handle_cell);
    let mounts = Rc::new(Cell::new(0_u32));
    let m = Rc::clone(&mounts);

    let router = Router::new(ShellOuter::Home, move |route: &ShellOuter, ctx| {
        *hc.borrow_mut() = Router::<ShellOuter>::of(ctx).ok();
        match route {
            ShellOuter::Home => Text::new("Home").boxed(),
            ShellOuter::App(nested) => {
                let m = Rc::clone(&m);
                let shell_header = match &**nested {
                    ShellChild::Index { q } => {
                        format!("Shell Header: {}", q.as_deref().unwrap_or("none"))
                    }
                    ShellChild::Item { id } => format!("Shell Header Item: {id}"),
                };
                Column::new((
                    Text::new(shell_header),
                    Outlet::<ShellChild>::new(move |sub: &ShellChild, _ctx| match sub {
                        ShellChild::Index { q } => StatefulSearchPage {
                            query: q.clone().unwrap_or_default(),
                            mounts: Rc::clone(&m),
                        }
                        .boxed(),
                        ShellChild::Item { id } => Text::new(format!("Item {id}")).boxed(),
                    }),
                ))
                .boxed()
            }
        }
    });

    let mut t = mount_window(router, 400, 400);
    let r = handle_cell.borrow().clone().expect("router handle");

    let listener_hits = Rc::new(Cell::new(0_u32));
    let hits = Rc::clone(&listener_hits);
    let _sub = r.listen(Rc::new(move || {
        hits.set(hits.get() + 1);
    }));

    r.go("/app?q=alpha").expect("go index alpha");
    t.wait_settled();
    assert_eq!(mounts.get(), 1);
    t.expect(&find::text("Inner Query: alpha"), exists());
    t.expect(&find::text("Shell Header: alpha"), exists());

    let hits_before = listener_hits.get();
    r.go("/app?q=beta").expect("go index beta in place");
    t.wait_settled();
    assert_eq!(
        mounts.get(),
        1,
        "query-only go inside #[nest] must update the page in place without remounting state"
    );
    t.expect(&find::text("Inner Query: beta"), exists());
    t.expect(
        &find::text("Shell Header: beta"),
        exists(),
        // Enclosing shell page reading `&ShellOuter` (`bottom_of(run)`) must rebuild too.
    );
    assert!(
        listener_hits.get() > hits_before,
        "in-place query update must notify RouterHandle listeners"
    );

    // Mixed `go` that updates the bottom entry's `#[query]` (`Some("beta") -> None`)
    // AND pushes a new child page updates the kept entry and adds the new leaf atomically.
    r.go("/app/item/7").expect("mixed go");
    t.wait_settled();
    t.expect(&find::text("Shell Header: none"), exists());
    assert_eq!(
        r.stack(),
        vec![
            ShellOuter::Home,
            ShellOuter::App(Nested::new(ShellChild::Index { q: None })),
            ShellOuter::App(Nested::new(ShellChild::Item { id: 7 })),
        ]
    );
    t.finish();

    // Re-entrant `__same_page` (via custom path-parameter `PartialEq`) and panicking mixed-`go`
    // `prepare` keep the committed stack atomic without resurrecting removed entries or leaking
    // half-applied `#[query]` edits.
    thread_local! {
        static REENTER_ACTION: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
        static PANIC_ON_EXPLODE_FMT: Cell<bool> = const { Cell::new(false) };
    }

    #[derive(Debug, Clone)]
    struct HookId(u32);

    impl std::fmt::Display for HookId {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            if self.0 == 999 {
                PANIC_ON_EXPLODE_FMT.with(|arm| {
                    assert!(!arm.get(), "simulated prepare panic formatting route path");
                });
            }
            write!(f, "{}", self.0)
        }
    }

    impl std::str::FromStr for HookId {
        type Err = std::num::ParseIntError;

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            s.parse::<u32>().map(Self)
        }
    }

    impl PartialEq for HookId {
        fn eq(&self, other: &Self) -> bool {
            let action = REENTER_ACTION.with(|slot| slot.borrow_mut().take());
            if let Some(run) = action {
                run();
            }
            self.0 == other.0
        }
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum AtomicRoute {
        #[route("/")]
        Home {
            #[query]
            q: Option<String>,
        },
        #[route("/item")]
        Mid,
        #[route("/item/:id")]
        Item {
            id: HookId,
            #[query]
            q: Option<String>,
        },
    }

    let atomic_handle: Rc<RefCell<Option<RouterHandle<AtomicRoute>>>> = Rc::default();
    let ah = Rc::clone(&atomic_handle);
    let atomic_router = Router::new(
        AtomicRoute::Home {
            q: Some("init".into()),
        },
        move |r: &AtomicRoute, ctx| {
            *ah.borrow_mut() = Router::<AtomicRoute>::of(ctx).ok();
            Text::new(format!("{r:?}")).boxed()
        },
    );
    let mut at = mount_window(atomic_router, 400, 400);
    let ar = atomic_handle.borrow().clone().expect("atomic router");

    // 1. Mixed `go` where `Home`'s `#[query]` changes (`Some("init") -> None`) AND `prepare`
    // panics while formatting `Item { id: HookId(999) }`'s route name: `Home` must remain `Some("init")`!
    PANIC_ON_EXPLODE_FMT.with(|arm| arm.set(true));
    let prep_unwind = flui_foundation::panic::catch(|| {
        let _ = ar.go("/item/999");
    });
    PANIC_ON_EXPLODE_FMT.with(|arm| arm.set(false));
    assert!(prep_unwind.is_err());
    assert_eq!(
        ar.stack(),
        vec![AtomicRoute::Home {
            q: Some("init".into()),
        }],
        "failed page preparation during mixed go must not leak eager in-place query mutations"
    );

    // 2. Re-entrant `__same_page` returning `false` after mutating the stack (`pop` of `Item(1)`
    // and `Mid` down to `[Home]`): `go("/item/2?q=two")` must refresh its snapshot instead of
    // committing stale removed `EntryKey`s.
    ar.go("/item/1?q=one").expect("seed item 1");
    at.wait_settled();
    let ar_reenter = ar.clone();
    REENTER_ACTION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            let _ = ar_reenter.pop();
            let _ = ar_reenter.pop();
        }));
    });
    ar.go("/item/2?q=two").expect("go diverging with re-entry");
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![
            AtomicRoute::Home { q: None },
            AtomicRoute::Mid,
            AtomicRoute::Item {
                id: HookId(2),
                q: Some("two".into()),
            },
        ]
    );
    assert_eq!(ar.pop(), Ok(true));
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![AtomicRoute::Home { q: None }, AtomicRoute::Mid],
        "Mid must have a fresh valid page on the navigator rather than a resurrected stale EntryKey"
    );

    // 3. Re-entrant `__same_page` returning `true` (`HookId(2) == HookId(2)`) after
    // mutating the stack inside `PartialEq::eq`: `go("/item/2?q=three")` refreshes
    // its snapshot instead of updating a removed `EntryKey` in place.
    ar.go("/item/2?q=two").expect("re-seed item 2");
    at.wait_settled();
    let ar_reenter_same = ar.clone();
    REENTER_ACTION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            let _ = ar_reenter_same.pop();
        }));
    });
    ar.go("/item/2?q=three")
        .expect("go same-page with re-entry");
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![
            AtomicRoute::Home { q: None },
            AtomicRoute::Mid,
            AtomicRoute::Item {
                id: HookId(2),
                q: Some("three".into()),
            },
        ]
    );
    assert_eq!(ar.pop(), Ok(true));
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![AtomicRoute::Home { q: None }, AtomicRoute::Mid]
    );
    at.finish();
}

/// Typed `RouteLink<R>` reports active state, navigates on tap in Push / Go /
/// Replace modes, passes `&mut EventContext` to `on_refused` so signal writes
/// work directly, and records an application handler in the window's trail.
#[test]
pub(crate) fn route_link_navigates_typed_routes_reports_active_and_refused() {
    #[derive(Clone, StatefulView)]
    struct HomeLinks {
        refused_seen: Rc<RefCell<Option<RouterError>>>,
    }

    struct HomeLinksState {
        refused_banner: Signal<String>,
    }

    impl StatefulView for HomeLinks {
        type State = HomeLinksState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            HomeLinksState {
                refused_banner: ctx.signal(String::from("No refusal")),
            }
        }
    }

    impl ViewState<HomeLinks> for HomeLinksState {
        fn build(&self, view: &HomeLinks, ctx: &dyn BuildContext) -> impl IntoView {
            let banner = self.refused_banner.get(ctx);
            let sig = self.refused_banner;
            let rs = Rc::clone(&view.refused_seen);
            Column::new((
                Text::new(banner),
                RouteLink::new(AppRoute::Article { id: 5 }, Text::new("Go Article 5")),
                RouteLink::new(AppRoute::Article { id: 99 }, Text::new("Blocked Article"))
                    .on_refused(move |event_ctx, err| {
                        *rs.borrow_mut() = Some(err.clone());
                        sig.set(event_ctx, format!("Refused: {err}"))
                    }),
            ))
        }
    }

    let handle_cell: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let home_active = Rc::new(Cell::new(false));
    let article_active = Rc::new(Cell::new(false));
    let refused_seen = Rc::new(RefCell::new(None::<RouterError>));

    let hc = Rc::clone(&handle_cell);
    let ha = Rc::clone(&home_active);
    let aa = Rc::clone(&article_active);
    let rs = Rc::clone(&refused_seen);

    let router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *hc.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        ha.set(RouteLink::is_active(ctx, &AppRoute::Home));
        aa.set(RouteLink::is_active(ctx, &AppRoute::Article { id: 5 }));
        match route {
            AppRoute::Home => HomeLinks {
                refused_seen: Rc::clone(&rs),
            }
            .boxed(),
            AppRoute::Article { id } => {
                RouteLink::new(AppRoute::Help, Text::new(format!("Article {id} -> Help")))
                    .replace()
                    .boxed()
            }
            _ => Text::new("Other").boxed(),
        }
    })
    .guard(|nav| match nav.to() {
        AppRoute::Article { id: 99 } => Guard::Refuse,
        _ => Guard::Allow,
    });

    let mut t = mount_window(router, 400, 400);
    let r = handle_cell.borrow().clone().expect("router handle");
    assert!(home_active.get());
    assert!(!article_active.get());
    t.expect(&find::text("No refusal"), exists());

    // Tap the blocked link -> guard refuses, `on_refused` receives `&mut EventContext`
    // and writes `Signal<String>`, updating the UI banner immediately.
    t.tap(&find::text("Blocked Article"));
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Home));
    assert_eq!(
        *refused_seen.borrow(),
        Some(RouterError::Refused {
            to: RoutePath::parse("/articles/99").expect("valid route path")
        })
    );
    t.expect(
        &find::text("Refused: the Router's guard refuses /articles/99"),
        exists(),
    );

    // Tap the allowed link -> pushes Article(5) AND records an application-level
    // DEBUG trail handler entry naming `AppRoute` (ADR-0496).
    disarm_interest_cache();
    let ((), log) = capture(|| {
        t.tap(&find::text("Go Article 5"));
    });
    t.wait_settled();
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 5 }]);
    assert!(!home_active.get());
    assert!(article_active.get());
    assert!(
        log.records().iter().any(|rec| {
            rec.target == TRAIL_TARGET
                && rec.level == tracing::Level::DEBUG
                && rec.message.contains("AppRoute")
        }),
        "RouteLink activation must record an application-typed DEBUG trail handler, got {log}"
    );

    // Tap the `.replace()` link on Article(5) -> replaces top with Help.
    t.tap(&find::text("Article 5 -> Help"));
    t.wait_settled();
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Help]);
    t.finish();
}

/// Multi-instance `NavigationBlocker<R>` supports N concurrent blockers across
/// all router edits (`push`, `replace`, `go`, `pop`, `pop_with`), passes
/// `&mut EventContext` and `&BlockedNavigation` to `on_blocked` (allowing live
/// `Signal` writes), supports dynamic `when_fn`, and cleans up on unmount.
#[test]
pub(crate) fn navigation_blocker_supports_multiple_blockers_and_cleans_up_on_unmount() {
    type BlockedEvent = (char, BlockerCause, Option<String>, Option<String>);
    type BlockedLog = Rc<RefCell<Vec<BlockedEvent>>>;

    let handle_cell: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let dirty_a = Rc::new(Cell::new(true));
    let dirty_b = Rc::new(Cell::new(true));
    let mount_b = Rc::new(Cell::new(true));
    let blocked_events: BlockedLog = Rc::default();
    let toggle = Rc::new(ChangeNotifier::new());

    #[derive(Clone)]
    struct BlockerHost {
        toggle: Rc<ChangeNotifier>,
        dirty_a: Rc<Cell<bool>>,
        dirty_b: Rc<Cell<bool>>,
        mount_b: Rc<Cell<bool>>,
        events: BlockedLog,
    }

    impl View for BlockerHost {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }

    struct BlockerHostState {
        _sub: flui_foundation::Subscription,
        blocked_count: Signal<u32>,
    }

    impl StatefulView for BlockerHost {
        type State = BlockerHostState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let rebuild = ctx.rebuild_handle();
            let sub = self.toggle.listen(Rc::new(move || {
                rebuild.schedule(flui_view::RebuildReason::StateChange);
            }));
            BlockerHostState {
                _sub: sub,
                blocked_count: ctx.signal(0),
            }
        }
    }

    impl ViewState<BlockerHost> for BlockerHostState {
        fn build(&self, view: &BlockerHost, ctx: &dyn BuildContext) -> impl IntoView {
            let count = self.blocked_count.get(ctx);
            let sig = self.blocked_count;
            let ev_a = Rc::clone(&view.events);
            let ev_b = Rc::clone(&view.events);
            let da = view.dirty_a.get();
            let db = view.dirty_b.get();
            let blocker_a =
                NavigationBlocker::<AppRoute>::new(Text::new(format!("Form A (blocked {count})")))
                    .when_fn(move |blocked| {
                        if !da {
                            return BlockerDecision::Allow;
                        }
                        if blocked.to().is_some_and(|p| p.as_str() == "/help") {
                            BlockerDecision::Allow
                        } else {
                            BlockerDecision::Block
                        }
                    })
                    .on_blocked(move |event_ctx, blocked| {
                        ev_a.borrow_mut().push((
                            'A',
                            blocked.cause(),
                            blocked.from().map(|p| p.as_str().to_owned()),
                            blocked.to().map(|p| p.as_str().to_owned()),
                        ));
                        sig.update(event_ctx, |n| *n += 1)
                    });
            let second = if view.mount_b.get() {
                NavigationBlocker::<AppRoute>::new(Text::new("Form B"))
                    .when(db)
                    .on_blocked(move |_event_ctx, blocked| {
                        ev_b.borrow_mut().push((
                            'B',
                            blocked.cause(),
                            blocked.from().map(|p| p.as_str().to_owned()),
                            blocked.to().map(|p| p.as_str().to_owned()),
                        ));
                    })
                    .boxed()
            } else {
                Text::new("No Form B").boxed()
            };
            Column::new((blocker_a, second))
        }
    }

    let hc = Rc::clone(&handle_cell);
    let host_view = BlockerHost {
        toggle: Rc::clone(&toggle),
        dirty_a: Rc::clone(&dirty_a),
        dirty_b: Rc::clone(&dirty_b),
        mount_b: Rc::clone(&mount_b),
        events: Rc::clone(&blocked_events),
    };
    let router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *hc.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Article { .. } => host_view.clone().boxed(),
            _ => Text::new("Other").boxed(),
        }
    });

    let mut t = mount_window(router, 400, 400);
    let r = handle_cell.borrow().clone().expect("router handle");
    r.push(AppRoute::Article { id: 1 }).expect("push article 1");
    t.wait_settled();
    t.expect(&find::text("Form A (blocked 0)"), exists());

    // 1. Both A and B block push, replace, go, pop, pop_with and receive `from()` + `to()`.
    assert_eq!(
        r.push(AppRoute::Article { id: 2 }),
        Err(RouterError::Blocked)
    );
    assert_eq!(
        r.replace(AppRoute::Article { id: 3 }),
        Err(RouterError::Blocked)
    );
    assert_eq!(r.go("/"), Err(RouterError::Blocked));
    assert_eq!(r.pop(), Err(RouterError::Blocked));
    assert_eq!(r.pop_with(()), Err(RouterError::Blocked));
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 1 }]);
    t.wait_settled();
    t.expect(&find::text("Form A (blocked 5)"), exists());
    assert!(
        blocked_events.borrow().contains(&(
            'A',
            BlockerCause::Push,
            Some("/articles/1".to_owned()),
            Some("/articles/2".to_owned()),
        )) && blocked_events.borrow().contains(&(
            'B',
            BlockerCause::Push,
            Some("/articles/1".to_owned()),
            Some("/articles/2".to_owned()),
        )),
        "both concurrent blockers were notified with accurate from() and to()"
    );

    // 2. Same-location no-op `go("/articles/1")` does NOT trigger blockers.
    blocked_events.borrow_mut().clear();
    assert_eq!(r.go("/articles/1"), Ok(()));
    assert!(
        blocked_events.borrow().is_empty(),
        "no-op go to current location must bypass blockers"
    );

    // 3. Disable A -> B still blocks.
    dirty_a.set(false);
    toggle.notify_listeners();
    t.wait_settled();
    blocked_events.borrow_mut().clear();
    assert_eq!(r.pop(), Err(RouterError::Blocked));
    assert_eq!(
        *blocked_events.borrow(),
        vec![('B', BlockerCause::Pop, Some("/articles/1".to_owned()), None,)]
    );

    // 4. Unmount B while `dirty_b == true` -> dispose removes B automatically.
    mount_b.set(false);
    toggle.notify_listeners();
    t.wait_settled();
    assert_eq!(r.pop(), Ok(true));
    t.wait_settled();
    assert_eq!(r.stack(), vec![AppRoute::Home]);

    // 5. Re-enter Article(1) with only A dirty -> `/help` allowed by `when_fn`.
    dirty_a.set(true);
    toggle.notify_listeners();
    r.push(AppRoute::Article { id: 1 }).expect("push article 1");
    t.wait_settled();
    assert_eq!(
        r.push(AppRoute::Article { id: 2 }),
        Err(RouterError::Blocked)
    );
    assert_eq!(r.push(AppRoute::Help), Ok(()));
    t.wait_settled();
    assert_eq!(
        r.stack(),
        vec![AppRoute::Home, AppRoute::Article { id: 1 }, AppRoute::Help]
    );
    t.finish();
}

/// Adaptive `SceneStrategy<R>` (`SinglePaneStrategy`, `ListDetailStrategy`,
/// `AdaptiveRouterScene`) projects one flat stack `Vec<R>` as single-pane on
/// narrow widths and side-by-side list-detail on wide widths, honours
/// `pane_flex(primary, secondary)` width proportions, and adapts live on window
/// resize across the breakpoint.
#[test]
pub(crate) fn adaptive_router_scene_switches_single_pane_and_list_detail_over_one_flat_stack() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum MailRoute {
        #[route("/")]
        List,
        #[route("/msg/:id")]
        Detail { id: u32 },
        #[route("/settings")]
        Settings,
    }

    let strategy = ListDetailStrategy::new(600.0, |a: &MailRoute, b: &MailRoute| {
        matches!((a, b), (MailRoute::List, MailRoute::Detail { .. }))
    });

    // Pure strategy unit assertions.
    let stack = vec![MailRoute::List, MailRoute::Detail { id: 7 }];
    assert_eq!(
        SinglePaneStrategy.resolve(&stack, 900.0),
        Some(Scene::Single(MailRoute::Detail { id: 7 }))
    );
    assert_eq!(
        strategy.resolve(&stack, 400.0),
        Some(Scene::Single(MailRoute::Detail { id: 7 }))
    );
    assert_eq!(
        strategy.resolve(&stack, 800.0),
        Some(Scene::TwoPane {
            primary: MailRoute::List,
            secondary: MailRoute::Detail { id: 7 },
        })
    );
    assert_eq!(
        strategy.resolve(&[MailRoute::List, MailRoute::Settings], 800.0),
        Some(Scene::Single(MailRoute::Settings))
    );

    let list_width = Rc::new(Cell::new(0.0_f64));
    let detail_width = Rc::new(Cell::new(0.0_f64));
    let lw = Rc::clone(&list_width);
    let dw = Rc::clone(&detail_width);

    let router = Router::new(MailRoute::List, move |_route: &MailRoute, _ctx| {
        let lw = Rc::clone(&lw);
        let dw = Rc::clone(&dw);
        let strategy = ListDetailStrategy::new(600.0, |a: &MailRoute, b: &MailRoute| {
            matches!((a, b), (MailRoute::List, MailRoute::Detail { .. }))
        });
        AdaptiveRouterScene::new(strategy, move |r: &MailRoute, _ctx| match r {
            MailRoute::List => {
                let lw = Rc::clone(&lw);
                flui_widgets::LayoutBuilder::new(move |_ctx, constraints| {
                    lw.set(constraints.max_width);
                    Text::new("Mail List")
                })
                .boxed()
            }
            MailRoute::Detail { id } => {
                let dw = Rc::clone(&dw);
                let id = *id;
                flui_widgets::LayoutBuilder::new(move |_ctx, constraints| {
                    dw.set(constraints.max_width);
                    Text::new(format!("Detail {id}"))
                })
                .boxed()
            }
            MailRoute::Settings => Text::new("Settings").boxed(),
        })
        .pane_flex(1, 3)
        .boxed()
    })
    .restore(Restore::new(vec![
        MailRoute::List,
        MailRoute::Detail { id: 7 },
    ]));

    // Start narrow at 400px -> single-pane Detail 7.
    let mut t = mount_window(router, 400, 400);
    t.expect(&find::text("Detail 7"), exists());
    t.expect(&find::text("Mail List"), gone());

    // Resize live across the 600px breakpoint to 800px -> two-pane with 1:3 flex widths (200px / 600px).
    t.resize(800, 400, NonZeroU32::new(2).expect("two resize steps"));
    t.wait_settled();
    t.expect(&find::text("Mail List"), exists());
    t.expect(&find::text("Detail 7"), exists());
    assert!(
        (list_width.get() - 200.0).abs() < 1.0 && (detail_width.get() - 600.0).abs() < 1.0,
        "pane_flex(1, 3) on 800px viewport must allocate 200px and 600px, got ({}, {})",
        list_width.get(),
        detail_width.get(),
    );

    // Verify rendered horizontal order in window space via `Tester::frame`.
    let list_rect = t
        .frame()
        .geometry::<flui_objects::RenderParagraph>(&find::text("Mail List"))
        .expect("Mail List paragraph")
        .rect()
        .expect("Mail List rect");
    let detail_rect = t
        .frame()
        .geometry::<flui_objects::RenderParagraph>(&find::text("Detail 7"))
        .expect("Detail 7 paragraph")
        .rect()
        .expect("Detail 7 rect");
    assert!(
        list_rect.left() < detail_rect.left(),
        "primary List pane must render to the left of secondary Detail pane: {list_rect:?} vs {detail_rect:?}"
    );

    // Resize back below breakpoint to 450px -> returns to single-pane Detail 7.
    t.resize(450, 400, NonZeroU32::new(2).expect("two resize steps"));
    t.wait_settled();
    t.expect(&find::text("Detail 7"), exists());
    t.expect(&find::text("Mail List"), gone());
    t.finish();
}

/// Live reactivity and accessibility for `AdaptiveRouterScene` and `RouteLink`:
/// - `AdaptiveRouterScene` rebuilds automatically on live `push` / `pop`;
/// - `RouteLink::is_active` updates reactively inside a persistent shell;
/// - `RouteLink` exposes `Role::Link`, activates via `.go()` mode, semantic
///   click, and keyboard `Enter`.
#[test]
pub(crate) fn adaptive_router_scene_and_route_link_react_to_live_stack_changes_and_keyboard_activation()
 {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellChild {
        #[route("/")]
        List,
        #[route("/item/:id")]
        Detail { id: u32 },
        #[route("/about")]
        About,
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellApp {
        #[nest("/app")]
        App(Nested<ShellChild>),
    }

    #[derive(Clone, StatelessView)]
    struct ShellHeader;

    impl StatelessView for ShellHeader {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            let about = ShellApp::App(Nested::new(ShellChild::About));
            let detail3 = ShellApp::App(Nested::new(ShellChild::Detail { id: 3 }));
            let about_active = RouteLink::is_active(ctx, &about);
            let label = if about_active {
                "About [active]"
            } else {
                "About [inactive]"
            };
            Row::new((
                RouteLink::new(about, Text::new(label)).go(),
                RouteLink::new(detail3, Text::new("Open Detail 3")),
            ))
        }
    }

    let child_handle: Rc<RefCell<Option<RouterHandle<ShellChild>>>> = Rc::default();
    let ch = Rc::clone(&child_handle);

    let router = Router::new(
        ShellApp::App(Nested::new(ShellChild::List)),
        move |_route: &ShellApp, _ctx| {
            let ch = Rc::clone(&ch);
            let strategy = ListDetailStrategy::new(600.0, |a: &ShellChild, b: &ShellChild| {
                matches!((a, b), (ShellChild::List, ShellChild::Detail { .. }))
            });
            Column::new((
                ShellHeader,
                Expanded::new(Outlet::<ShellChild>::new(move |_sub: &ShellChild, ctx| {
                    *ch.borrow_mut() = Router::<ShellChild>::of(ctx).ok();
                    AdaptiveRouterScene::new(strategy.clone(), |r: &ShellChild, _ctx| match r {
                        ShellChild::List => Column::new((
                            Text::new("Pane List"),
                            RouteLink::new(
                                ShellChild::Detail { id: 9 },
                                Text::new("Keyboard Link"),
                            ),
                        ))
                        .boxed(),
                        ShellChild::Detail { id } => Text::new(format!("Pane Detail {id}")).boxed(),
                        ShellChild::About => Text::new("Pane About").boxed(),
                    })
                    .boxed()
                })),
            ))
            .boxed()
        },
    );

    let mut t = mount_window(DefaultFocusTraversal::new(router), 800, 400);
    let child = child_handle.borrow().clone().expect("child router handle");

    t.expect(&find::text("Pane List"), exists());
    t.expect(&find::text("Pane Detail 3"), gone());
    t.expect(
        &find::role(Role::Link).all().nth(0),
        name("About [inactive]"),
    );

    child
        .push(ShellChild::Detail { id: 3 })
        .expect("push detail 3");
    t.wait_settled();
    t.expect(&find::text("Pane List"), exists());
    t.expect(&find::text("Pane Detail 3"), exists());

    // Synchronous `push -> pop` without draining async tasks still updates
    // `RouterHandle::watch` subscribers (`AdaptiveRouterScene`, `RouteLink::is_active`).
    assert_eq!(child.pop(), Ok(true));
    child
        .push(ShellChild::Detail { id: 3 })
        .expect("re-push detail 3");
    assert_eq!(child.pop(), Ok(true));
    t.wait_settled();
    t.expect(&find::text("Pane List"), exists());
    t.expect(&find::text("Pane Detail 3"), gone());

    // Semantic click activates the ShellHeader RouteLink and records an app trail handler.
    let mut semantic = GestureOptions::default();
    semantic.via = Some(InputPolicy::require(InputPath::Semantic));
    disarm_interest_cache();
    let ((), sem_log) = capture(|| {
        t.with(semantic).tap(&find::role(Role::Link).all().nth(0));
    });
    t.wait_settled();
    assert_eq!(child.current(), Some(ShellChild::About));
    t.expect(&find::role(Role::Link).all().nth(0), name("About [active]"));
    t.expect(&find::text("Pane About"), exists());
    assert!(
        sem_log.records().iter().any(|rec| {
            rec.target == TRAIL_TARGET
                && rec.level == tracing::Level::DEBUG
                && rec.message.contains("ShellApp")
        }),
        "semantic click on RouteLink must record an application DEBUG trail handler"
    );

    assert_eq!(child.pop(), Ok(true));
    t.wait_settled();
    t.expect(
        &find::role(Role::Link).all().nth(0),
        name("About [inactive]"),
    );
    t.press_keys(&["Tab", "Shift+Tab", "Enter"]);
    t.wait_settled();
    assert_eq!(child.current(), Some(ShellChild::Detail { id: 9 }));
    t.expect(&find::text("Pane Detail 9"), exists());
    t.finish();
}

/// `NavigationBlocker` hardening across host intents, `PageHandle`, covered
/// pages, `NestLevel` blocker registration (`BlockedNavigation::from/to` outer
/// path consistency), `HiddenScope` (`Offstage`) filtering, and parked
/// `branches` deep links with `root` child variants.
#[test]
pub(crate) fn navigation_blocker_guards_system_back_page_handle_ignores_covered_and_parked_and_preserves_target()
 {
    use flui_testing::host::{HeadlessHost, HeadlessWindow};
    use flui_view::navigation::{NavigationIntent, NavigationOp, NavigationRefused};

    // Part 1: System Back, NavigationOp::Pop, PageHandle::pop/maybe_pop/dismiss,
    // target path preservation, and covered-page targeted `dismiss` isolation.
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let router_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let rh = Rc::clone(&router_handle);
    let home_page: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let hp = Rc::clone(&home_page);
    let article_page: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let ap = Rc::clone(&article_page);
    let home_blocks = Rc::new(Cell::new(true));
    let hb = Rc::clone(&home_blocks);
    let article_blocks = Rc::new(Cell::new(true));
    let ab = Rc::clone(&article_blocks);

    let app = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *rh.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => {
                *hp.borrow_mut() = PageHandle::of(ctx);
                let hb = Rc::clone(&hb);
                NavigationBlocker::<AppRoute>::new(Text::new("Home"))
                    .when_fn(move |_| {
                        if hb.get() {
                            BlockerDecision::Block
                        } else {
                            BlockerDecision::Allow
                        }
                    })
                    .boxed()
            }
            AppRoute::Article { id } => {
                *ap.borrow_mut() = PageHandle::of(ctx);
                let ab = Rc::clone(&ab);
                NavigationBlocker::<AppRoute>::new(Text::new(format!("Article {id}")))
                    .when_fn(move |_| {
                        if ab.get() {
                            BlockerDecision::Block
                        } else {
                            BlockerDecision::Allow
                        }
                    })
                    .boxed()
            }
            _ => Text::new("Other").boxed(),
        }
    });

    host.attach(&app).expect("attach");
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
    let r = router_handle.borrow().clone().expect("router handle");

    home_blocks.set(false);
    r.push(AppRoute::Article { id: 1 }).expect("push article 1");
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
    home_blocks.set(true);
    let covered_home = home_page.borrow().clone().expect("home page handle");
    let top_article = article_page.borrow().clone().expect("article page handle");

    // Covered page targeted `dismiss`: with `home_blocks == true` and
    // `article_blocks == false`, `covered_home.dismiss()` must consult Home's
    // blocker (returning `Ok(false)`), NOT `top_article`'s.
    article_blocks.set(false);
    assert_eq!(
        covered_home.dismiss(),
        Ok(false),
        "covered_page.dismiss() must check covered_page's own NavigationBlocker"
    );
    article_blocks.set(true);

    let _ = host.simulate_system_back(window);
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 1 }]);
    assert_eq!(
        host.navigate(window, NavigationIntent::new(NavigationOp::Pop)),
        Ok(()),
    );
    assert_eq!(
        host.navigate(
            window,
            NavigationIntent::new(NavigationOp::Go(
                RoutePath::parse("/articles/7").expect("valid route path")
            ))
        ),
        Err(NavigationRefused::Refused(
            RoutePath::parse("/articles/7").expect("valid route path")
        )),
    );
    assert_eq!(top_article.pop(), Ok(false));
    assert!(top_article.maybe_pop());
    assert_eq!(top_article.dismiss(), Ok(false));

    // Disabling ONLY top Article's blocker while covered Home's blocker stays TRUE allows popping Article(1).
    article_blocks.set(false);
    assert_eq!(top_article.pop(), Ok(true));
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
    assert_eq!(r.stack(), vec![AppRoute::Home]);

    // Part 2: `NestLevel::register_blocker`, `NestLevel::go` outer `BlockedNavigation::from/to`
    // paths, `HiddenScope` (`Offstage`) filtering of mounted parked blockers,
    // and deep links / queries into parked `branches` with `root` child variants.
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum TabA {
        #[route("/", root)]
        Index {
            #[query]
            q: Option<String>,
        },
        #[route("/edit")]
        Edit,
        #[route("/onboarding", root)]
        Onboarding,
        #[route("/help")]
        Help,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum TabB {
        #[route("/")]
        Index,
        #[route("/sub")]
        Sub,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Tabs {
        #[nest("/a")]
        A(Nested<TabA>),
        #[nest("/b")]
        B(Nested<TabB>),
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellTabs {
        #[nest("/tabs", branches)]
        Tabs(Nested<Tabs>),
    }

    type FromToLog = Rc<RefCell<Vec<(Option<String>, Option<String>)>>>;

    let outer_tabs: Rc<RefCell<Option<RouterHandle<ShellTabs>>>> = Rc::default();
    let tabs_outer = Rc::clone(&outer_tabs);
    let child_tab_a: Rc<RefCell<Option<RouterHandle<TabA>>>> = Rc::default();
    let cta = Rc::clone(&child_tab_a);
    let hide_a_blocker = Rc::new(Cell::new(false));
    let hab = Rc::clone(&hide_a_blocker);
    let seen_from_to: FromToLog = Rc::default();
    let sft = Rc::clone(&seen_from_to);
    let hide_toggle = Rc::new(ChangeNotifier::new());
    let ht = Rc::clone(&hide_toggle);

    // Mount a persistent `NavigationBlocker<TabA>` inside an `Offstage` wrapper
    // alongside the active tab content so when `hide_a_blocker` is true, the
    // blocker remains MOUNTED in the element tree under `HiddenScope(true)`.
    let branches_app = Router::new(
        ShellTabs::Tabs(Nested::new(Tabs::A(Nested::new(TabA::Index { q: None })))),
        move |_route: &ShellTabs, ctx| {
            *tabs_outer.borrow_mut() = Router::<ShellTabs>::of(ctx).ok();
            let cta = Rc::clone(&cta);
            let hab = Rc::clone(&hab);
            let sft = Rc::clone(&sft);
            let ht = Rc::clone(&ht);
            Outlet::<Tabs>::new(move |tab: &Tabs, _ctx| match tab {
                Tabs::A(_) => {
                    let cta = Rc::clone(&cta);
                    let hab = Rc::clone(&hab);
                    let sft = Rc::clone(&sft);
                    let ht = Rc::clone(&ht);
                    Outlet::<TabA>::new(move |sub: &TabA, ctx| {
                        *cta.borrow_mut() = Router::<TabA>::of(ctx).ok();
                        let hab = Rc::clone(&hab);
                        let sft = Rc::clone(&sft);
                        let label = format!("TabA: {sub:?}");
                        flui_widgets::AnimatedBuilder::new(
                            Rc::clone(&ht) as Rc<dyn flui_foundation::Listenable>,
                            move || {
                                let sft = Rc::clone(&sft);
                                Offstage::new()
                                    .offstage(hab.get())
                                    .child(
                                        NavigationBlocker::<TabA>::new(Text::new(label.clone()))
                                            .when(true)
                                            .on_blocked(move |_ctx, blocked| {
                                                sft.borrow_mut().push((
                                                    blocked.from().map(|p| p.as_str().to_owned()),
                                                    blocked.to().map(|p| p.as_str().to_owned()),
                                                ));
                                            }),
                                    )
                                    .boxed()
                            },
                        )
                        .boxed()
                    })
                    .boxed()
                }
                Tabs::B(_) => Outlet::<TabB>::new(|sub: &TabB, _ctx| match sub {
                    TabB::Index => Text::new("Tab B Index").boxed(),
                    TabB::Sub => Text::new("Tab B Sub").boxed(),
                })
                .boxed(),
            })
            .boxed()
        },
    );

    let mut t = mount_window(branches_app, 400, 400);
    let tr = outer_tabs.borrow().clone().expect("outer tabs router");
    let tab_a = child_tab_a.borrow().clone().expect("TabA nested router");

    // 1. While TabA's blocker is visible (`Offstage(false)`), `NestLevel::go` is blocked
    //    and reports full outer paths for BOTH `from()` and `to()`.
    assert_eq!(tab_a.go("/help"), Err(RouterError::Blocked));
    assert_eq!(
        *seen_from_to.borrow(),
        vec![(Some("/tabs/a".to_owned()), Some("/tabs/a/help".to_owned()),)],
        "NestLevel::go must report full outer paths for both from() and to()"
    );

    // 2. Park TabA's blocker under `Offstage(true)` (`HiddenScope(true)`) while keeping it
    //    mounted: navigation on TabA now succeeds because hidden blockers do not block.
    hide_a_blocker.set(true);
    hide_toggle.notify_listeners();
    t.wait_settled();
    tab_a
        .push(TabA::Edit)
        .expect("push edit while blocker is offstage");
    t.wait_settled();

    // 3. Switch to Tab B (parking Tab A at `[Index { q: None }, Edit]`), then deep-link
    //    back into Tab A with a query (`/tabs/a?q=rust`) and with a non-`/` `root` variant
    //    (`/tabs/a/onboarding`): neither must be discarded for the stale parked stack.
    tr.go("/tabs/b").expect("switch to tab B");
    t.wait_settled();
    tr.go("/tabs/a?q=rust")
        .expect("deep link with query into parked branch");
    t.wait_settled();
    assert_eq!(
        tr.current(),
        Some(ShellTabs::Tabs(Nested::new(Tabs::A(Nested::new(
            TabA::Index {
                q: Some("rust".to_owned()),
            }
        ))))),
        "deep link with query into parked branch must not be discarded as root `/`"
    );

    tr.go("/tabs/a/edit").expect("go edit");
    t.wait_settled();
    tr.go("/tabs/b").expect("park Tab A at edit");
    t.wait_settled();
    tr.go("/tabs/a/onboarding")
        .expect("deep link to root onboarding variant in parked branch");
    t.wait_settled();
    assert_eq!(
        tr.current(),
        Some(ShellTabs::Tabs(Nested::new(Tabs::A(Nested::new(
            TabA::Onboarding
        ))))),
        "non-`/` variant marked `root` must open directly rather than restoring stale parked stack"
    );
    t.finish();
}

/// Opening a `PopupRoute` dialog above a `Router` page keeps `AdaptiveRouterScene`
/// rendered underneath, keeps the active page's `NavigationBlocker` armed,
/// delivers typed `push_for_result` values from `PageHandle::dismiss_with`,
/// enforces `Router::guard` locking on `PageHandle::dismiss`, and preserves
/// caller values when a blocker callback panics in `maybe_pop_with`.
#[test]
pub(crate) fn popup_routes_preserve_active_blockers_adaptive_scene_and_typed_page_dismiss() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Picked {
        Teal,
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum FlowRoute {
        #[route("/")]
        List,
        #[route("/detail/:id")]
        Detail { id: u32 },
        #[route("/pick", returns = Picked)]
        Pick,
    }

    let router_slot: Rc<RefCell<Option<RouterHandle<FlowRoute>>>> = Rc::default();
    let rs = Rc::clone(&router_slot);
    let detail_slot: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let ds = Rc::clone(&detail_slot);
    let pick_slot: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let ps = Rc::clone(&pick_slot);
    let block_page = Rc::new(Cell::new(true));
    let bp = Rc::clone(&block_page);
    let panic_on_block = Rc::new(Cell::new(false));
    let pob = Rc::clone(&panic_on_block);
    let guard_dismiss_err: Rc<RefCell<Option<Result<bool, PageError>>>> = Rc::default();
    let gde = Rc::clone(&guard_dismiss_err);
    let try_dismiss_in_guard = Rc::new(Cell::new(false));
    let tdig = Rc::clone(&try_dismiss_in_guard);
    let ps_for_guard = Rc::clone(&pick_slot);

    let strategy = ListDetailStrategy::new(600.0, |a: &FlowRoute, b: &FlowRoute| {
        matches!((a, b), (FlowRoute::List, FlowRoute::Detail { .. }))
    });

    let router = Router::new(FlowRoute::List, move |route: &FlowRoute, ctx| {
        *rs.borrow_mut() = Router::<FlowRoute>::of(ctx).ok();
        match route {
            FlowRoute::Detail { id: 1 } => *ds.borrow_mut() = PageHandle::of(ctx),
            FlowRoute::Pick => *ps.borrow_mut() = PageHandle::of(ctx),
            _ => {}
        }
        let bp = Rc::clone(&bp);
        let pob = Rc::clone(&pob);
        let scene = AdaptiveRouterScene::new(strategy.clone(), |r: &FlowRoute, _ctx| match r {
            FlowRoute::List => Text::new("Background List").boxed(),
            FlowRoute::Detail { id } => Text::new(format!("Background Detail {id}")).boxed(),
            FlowRoute::Pick => Text::new("Color Picker").boxed(),
        });
        match route {
            FlowRoute::Detail { .. } | FlowRoute::Pick => {
                NavigationBlocker::<FlowRoute>::new(scene)
                    .when_fn(move |_| {
                        if bp.get() {
                            BlockerDecision::Block
                        } else {
                            BlockerDecision::Allow
                        }
                    })
                    .on_blocked(move |_ctx, _| {
                        assert!(!pob.get(), "blocker callback panics");
                    })
                    .boxed()
            }
            FlowRoute::List => scene.boxed(),
        }
    })
    .restore(Restore::new(vec![
        FlowRoute::List,
        FlowRoute::Detail { id: 1 },
    ]))
    .guard(move |_nav| {
        if tdig.get()
            && let Some(page) = ps_for_guard.borrow().clone()
        {
            *gde.borrow_mut() = Some(page.dismiss());
        }
        Guard::Allow
    });

    let mut t = mount_window(router, 800, 400);
    let r = router_slot.borrow().clone().expect("router handle");
    let detail_page = detail_slot.borrow().clone().expect("detail page handle");
    t.expect(&find::text("Background List"), exists());
    t.expect(&find::text("Background Detail 1"), exists());

    // 1. Open a modal PopupRoute above Detail(1): `AdaptiveRouterScene` stays
    //    mounted underneath (not blanked to SizedBox::shrink()) and Detail(1)'s
    //    `NavigationBlocker` still blocks `router.push`.
    let (dialog_handle, _) = detail_page
        .push_popup_with_handle(PopupRoute::<()>::new(|_, _, _| {
            Text::new("Floating Popup").boxed()
        }))
        .expect("open popup");
    t.wait_settled();
    assert_eq!(
        t.frame()
            .render_all::<flui_objects::RenderParagraph>()
            .len(),
        3,
        "Background List, Background Detail 1, and Floating Popup must all remain rendered"
    );
    assert_eq!(
        r.push(FlowRoute::Detail { id: 2 }),
        Err(RouterError::Blocked),
        "active page's NavigationBlocker must remain enforced while a PopupRoute is open above it"
    );
    dialog_handle.dismiss().expect("close popup");
    t.wait_settled();

    // 2. `Router::push_for_result` + `PageHandle::maybe_pop_with` preserves caller's
    //    typed `value` and captures panic payload when `NavigationBlocker::on_blocked` panics.
    block_page.set(false);
    let picked = r
        .push_for_result::<Picked>(FlowRoute::Pick)
        .expect("push pick route");
    t.wait_settled();
    let pick_page = pick_slot.borrow().clone().expect("pick page handle");

    block_page.set(true);
    panic_on_block.set(true);
    let Ok(flui_widgets::MaybePopped::Refused(refused)) = pick_page.maybe_pop_with(Picked::Teal)
    else {
        panic!("blocked maybe_pop_with must return Ok(MaybePopped::Refused)");
    };
    let (returned_value, captured_panic) = refused.into_parts();
    assert!(
        captured_panic.is_some(),
        "RefusedPop must carry the blocker callback's panic payload"
    );
    assert_eq!(returned_value, Picked::Teal);
    panic_on_block.set(false);
    block_page.set(false);

    // 3. `PageHandle::dismiss` inside `Router::guard` is refused cleanly with `Ok(false)`,
    //    and `PageHandle::dismiss_with` delivers `push_for_result`'s typed value.
    try_dismiss_in_guard.set(true);
    let _ = r.push(FlowRoute::Detail { id: 5 });
    try_dismiss_in_guard.set(false);
    t.wait_settled();
    assert_eq!(
        *guard_dismiss_err.borrow(),
        Some(Ok(false)),
        "PageHandle::dismiss called re-entrantly inside Router::guard must refuse with Ok(false)"
    );

    // Dismiss the covered `Pick` route with `Picked::Teal` while `Detail(5)` sits above it!
    assert_eq!(pick_page.dismiss_with(Picked::Teal), Ok(true));
    t.wait_settled();
    assert_eq!(
        picked.try_take(),
        Some(Some(Picked::Teal)),
        "PageHandle::dismiss_with on a Router page must deliver push_for_result's typed value"
    );
    t.finish();
}

/// `Routable::back_stack` never synthesizes catch-all (`/:..name`) routes as
/// intermediate ancestors, even when marked `root`.
#[test]
pub(crate) fn catch_all_routes_are_excluded_from_synthesized_back_stacks() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum WithCatchAll {
        #[route("/")]
        Home,
        #[route("/articles/:id")]
        Article { id: u32 },
        #[route("/:..segments")]
        NotFound { segments: Vec<String> },
    }
    assert_eq!(
        WithCatchAll::back_stack(&RoutePath::parse("/articles/42").expect("valid route path"))
            .expect("back stack synthesizes"),
        vec![WithCatchAll::Home, WithCatchAll::Article { id: 42 }],
    );
    assert_eq!(
        WithCatchAll::back_stack(&RoutePath::parse("/does/not/exist").expect("valid route path"))
            .expect("catch-all back stack synthesizes"),
        vec![
            WithCatchAll::Home,
            WithCatchAll::NotFound {
                segments: vec!["does".into(), "not".into(), "exist".into()],
            },
        ],
    );

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum WithRootCatchAll {
        #[route("/")]
        Home,
        #[route("/articles/:id")]
        Article { id: u32 },
        #[route("/:..segments", root)]
        NotFound { segments: Vec<String> },
    }
    assert_eq!(
        WithRootCatchAll::back_stack(&RoutePath::parse("/articles/42").expect("valid route path"))
            .expect("back stack synthesizes"),
        vec![WithRootCatchAll::Home, WithRootCatchAll::Article { id: 42 }],
    );
}

/// `AdaptiveRouterScene` inside a memoized `StatelessView` keeps its
/// `stack_signal` subscription while covered and re-renders after `pop`.
#[test]
pub(crate) fn memoized_adaptive_router_scene_recovers_after_push_and_pop() {
    #[derive(Clone, PartialEq, StatelessView)]
    struct MemoizedScenePage;

    impl StatelessView for MemoizedScenePage {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            AdaptiveRouterScene::new(SinglePaneStrategy, |route: &AppRoute, _ctx| match route {
                AppRoute::Home => Text::new("MemoHome").boxed(),
                AppRoute::Article { id } => Text::new(format!("MemoArticle {id}")).boxed(),
                _ => SizedBox::shrink().boxed(),
            })
        }
    }

    let scene_router_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let srh = Rc::clone(&scene_router_handle);
    let scene_router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *srh.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => MemoizedScenePage.boxed(),
            _ => Text::new("PushedDetail").boxed(),
        }
    });
    let mut t = mount_window(scene_router, 400, 400);
    t.expect(&find::text("MemoHome"), exists());
    let sr = scene_router_handle.borrow().clone().expect("scene router");
    sr.push(AppRoute::Article { id: 9 }).expect("push article");
    t.wait_settled();
    t.expect(&find::text("PushedDetail"), exists());
    assert_eq!(sr.pop(), Ok(true));
    t.wait_settled();
    t.expect(&find::text("MemoHome"), exists());
    t.finish();

    // Under `HeadlessHost` (where no `AsyncDriver` drains `deliver`, leaving `announcer.told`
    // permanently at `[Home]`), `[Home] -> push(Article(9)) -> pump -> pop() -> pump` still
    // updates `RouterHandle::watch` subscribers because `signal_told` tracks signal revisions
    // independently of async listener delivery.
    use flui_testing::host::{HeadlessHost, HeadlessWindow};
    use flui_widgets::__test_access::NavigatorHandle;

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum WatchChild {
        #[route("/")]
        List,
        #[route("/detail/:id")]
        Detail { id: u32 },
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum WatchShell {
        #[nest("/s")]
        Shell(Nested<WatchChild>),
    }

    #[derive(Clone, StatelessView)]
    struct ActiveListProbe {
        log: Rc<RefCell<Vec<bool>>>,
    }

    impl StatelessView for ActiveListProbe {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            let active = RouteLink::<WatchChild>::is_active(ctx, &WatchChild::List);
            self.log.borrow_mut().push(active);
            Text::new(if active { "ListActive" } else { "ListInactive" })
        }
    }

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let headless_handle: Rc<RefCell<Option<RouterHandle<WatchChild>>>> = Rc::default();
    let hh = Rc::clone(&headless_handle);
    let nav_slot: Rc<RefCell<Option<NavigatorHandle>>> = Rc::default();
    let ns = Rc::clone(&nav_slot);
    let seen_active: Rc<RefCell<Vec<bool>>> = Rc::default();
    let sa = Rc::clone(&seen_active);

    let headless_app = Router::new(
        WatchShell::Shell(Nested::new(WatchChild::List)),
        move |_route: &WatchShell, _ctx| {
            let hh = Rc::clone(&hh);
            let ns = Rc::clone(&ns);
            let sa = Rc::clone(&sa);
            Column::new((
                ActiveListProbe { log: sa },
                Outlet::<WatchChild>::new(move |sub: &WatchChild, ctx| {
                    *hh.borrow_mut() = Router::<WatchChild>::of(ctx).ok();
                    *ns.borrow_mut() = NavigatorHandle::maybe_of(ctx);
                    Text::new(format!("{sub:?}")).boxed()
                }),
            ))
            .boxed()
        },
    )
    .transition_duration(Duration::ZERO);

    host.attach(&headless_app).expect("attach headless");
    let _ = host.pump(FRAME);
    let hr = headless_handle.borrow().clone().expect("headless router");
    assert_eq!(seen_active.borrow().last().copied(), Some(true));

    hr.push(WatchChild::Detail { id: 9 })
        .expect("push detail 9");
    let _ = host.pump(FRAME);
    assert_eq!(seen_active.borrow().last().copied(), Some(false));

    // Pop back to `[List]` while `announcer.told` is still `[List]`: `RouteLink::is_active`
    // in the visible shell header must still observe the transition back to `true`!
    assert_eq!(hr.pop(), Ok(true));
    let _ = host.pump(FRAME);
    assert_eq!(
        seen_active.borrow().last().copied(),
        Some(true),
        "watch subscribers must update on pop back to initial stack even before async announcer delivery runs"
    );

    // A post-commit observer panic (`std::thread::panicking() == true` inside `AnnounceOnExit::drop`)
    // must still update `stack_signal` so subscribers reflect the committed stack!
    struct PanicOnPushObserver(Rc<Cell<bool>>);
    impl flui_widgets::__test_access::NavigatorObserver for PanicOnPushObserver {
        fn did_push(
            &self,
            _route: flui_widgets::RouteId,
            _previous: Option<flui_widgets::RouteId>,
        ) {
            assert!(!self.0.get(), "post-commit observer panic");
        }
    }
    let arm_obs_panic = Rc::new(Cell::new(true));
    let nav = nav_slot.borrow().clone().expect("outlet navigator");
    nav.add_observer(Rc::new(PanicOnPushObserver(Rc::clone(&arm_obs_panic))));
    let obs_unwind = flui_foundation::panic::catch(|| {
        let _ = hr.push(WatchChild::Detail { id: 4 });
    });
    arm_obs_panic.set(false);
    assert!(obs_unwind.is_err());
    let _ = host.pump(FRAME);
    assert_eq!(
        seen_active.borrow().last().copied(),
        Some(false),
        "sync_stack_signal must notify watch subscribers even when an observer panics after commit"
    );
}

/// `NavigationBlockerState` unregisters cleanly on `Drop` when a sibling panics
/// during mount before `dispose` runs, and commits `hidden` / `mounted` state
/// before dropping a replaced `PageHandle`.
#[test]
pub(crate) fn navigation_blocker_cleans_up_when_mount_or_dependency_drop_panics() {
    use flui_testing::host::{HeadlessHost, HeadlessWindow};

    #[derive(Clone, StatelessView)]
    struct PanicInBuild {
        arm: bool,
    }

    impl StatelessView for PanicInBuild {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            assert!(!self.arm, "simulated sibling mount panic");
            SizedBox::shrink()
        }
    }

    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let panic_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let ph = Rc::clone(&panic_handle);
    let trigger_panic_child = Rc::new(Cell::new(true));
    let tpc = Rc::clone(&trigger_panic_child);
    let unwind_router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *ph.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => Text::new("Home").boxed(),
            AppRoute::Article { .. } if tpc.get() => Row::new((
                NavigationBlocker::<AppRoute>::new(Text::new("B")).when(true),
                PanicInBuild { arm: true },
            ))
            .boxed(),
            _ => Text::new("Recovered").boxed(),
        }
    });
    host.attach(&unwind_router).expect("attach");
    let _ = host.pump(FRAME);
    let ur = panic_handle.borrow().clone().expect("unwind router");
    assert_eq!(ur.push(AppRoute::Article { id: 1 }), Ok(()));
    let _ = flui_foundation::panic::catch(|| {
        let _ = host.pump(FRAME);
    });
    trigger_panic_child.set(false);
    assert_eq!(
        ur.push(AppRoute::Article { id: 2 }),
        Ok(()),
        "blocker dropped during mount unwind must be unregistered"
    );

    // Replacing a `PageHandle` whose captured `InheritedThemeCapture` token panics on `Drop`
    // while simultaneously hiding `NavigationBlocker` under `Offstage(true)` must commit
    // `hidden = true` BEFORE dropping the replaced `PageHandle`.
    struct DropPanicPayload {
        arm: Rc<Cell<bool>>,
        fired: Rc<Cell<bool>>,
    }
    impl PartialEq for DropPanicPayload {
        fn eq(&self, _other: &Self) -> bool {
            true
        }
    }
    impl Drop for DropPanicPayload {
        fn drop(&mut self) {
            if self.arm.replace(false) {
                self.fired.set(true);
                panic!("simulated panic dropping replaced PageHandle theme capture");
            }
        }
    }

    #[derive(Clone)]
    struct PoisonTheme {
        version: u8,
        child: BoxedView,
    }

    flui_view::impl_inherited_view!(PoisonTheme);

    impl flui_view::InheritedView for PoisonTheme {
        type Data = u8;

        fn data(&self) -> &Self::Data {
            &self.version
        }

        fn update_should_notify(&self, old: &Self) -> bool {
            self.version != old.version
        }

        fn child(&self) -> &BoxedView {
            &self.child
        }
    }

    impl InheritedTheme for PoisonTheme {
        fn wrap(&self, _ctx: &dyn BuildContext, child: BoxedView) -> BoxedView {
            Self {
                version: self.version,
                child,
            }
            .boxed()
        }
    }

    let mut dep_host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let dep_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let dh = Rc::clone(&dep_handle);
    let hide_and_replace = Rc::new(Cell::new(false));
    let har = Rc::clone(&hide_and_replace);
    let arm_drop_panic = Rc::new(Cell::new(false));
    let adp = Rc::clone(&arm_drop_panic);
    let drop_panic_fired = Rc::new(Cell::new(false));
    let dpf = Rc::clone(&drop_panic_fired);
    let rebuild = Rc::new(ChangeNotifier::new());
    let rb = Rc::clone(&rebuild);

    let dep_router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *dh.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => {
                let har = Rc::clone(&har);
                let adp = Rc::clone(&adp);
                let dpf = Rc::clone(&dpf);
                AnimatedBuilder::new(
                    Rc::clone(&rb) as Rc<dyn flui_foundation::Listenable>,
                    move || {
                        let hidden = har.get();
                        let version = u8::from(hidden);
                        let payload = Rc::new((
                            version,
                            DropPanicPayload {
                                arm: Rc::clone(&adp),
                                fired: Rc::clone(&dpf),
                            },
                        ));
                        let inner = PoisonTheme {
                            version,
                            child: flui_widgets::Offstage::new()
                                .offstage(hidden)
                                .child(
                                    NavigationBlocker::<AppRoute>::new(Text::new("Guarded"))
                                        .when(true),
                                )
                                .boxed(),
                        };
                        InheritedThemeCapture::new::<PoisonTheme, (u8, DropPanicPayload)>(
                            payload,
                            |p, _ctx, child| {
                                PoisonTheme {
                                    version: p.0,
                                    child,
                                }
                                .boxed()
                            },
                            inner,
                        )
                        .boxed()
                    },
                )
                .boxed()
            }
            _ => Text::new("Other").boxed(),
        }
    });
    dep_host.attach(&dep_router).expect("attach dep router");
    let _ = dep_host.pump(FRAME);
    let dr = dep_handle.borrow().clone().expect("dep router");
    assert_eq!(
        dr.push(AppRoute::Article { id: 1 }),
        Err(RouterError::Blocked)
    );

    // Flip `hide_and_replace = true` and arm `DropPanicPayload`: `PoisonTheme` notifies
    // `did_change_dependencies` on `NavigationBlocker` while `Offstage(true)` hides it,
    // and dropping the previous `PageHandle`'s `CapturedThemes` panics!
    hide_and_replace.set(true);
    arm_drop_panic.set(true);
    rebuild.notify_listeners();
    let _ = flui_foundation::panic::catch(|| {
        let _ = dep_host.pump(FRAME);
    });
    assert!(
        drop_panic_fired.get(),
        "dropping the replaced PageHandle's theme payload must panic inside sync_scope"
    );
    assert_eq!(
        dr.push(AppRoute::Article { id: 1 }),
        Ok(()),
        "sync_scope must commit hidden = true before dropping the replaced PageHandle"
    );
}

/// Local `InheritedThemeCapture` on a shell page survives the inner `Outlet`
/// navigator boundary and reaches popups opened from inside `Outlet`, and
/// `PageHandle::{push_popup_with_handle, dismiss, dismiss_with}` target a
/// specific popup (top, covered, wrong result type, already dismissed).
#[test]
pub(crate) fn local_shell_theme_reaches_outlet_popups_and_targeted_popup_dismiss() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    struct AccentToken(u8);

    #[derive(Clone)]
    struct AccentTheme {
        token: AccentToken,
        child: BoxedView,
    }

    flui_view::impl_inherited_view!(AccentTheme);

    impl flui_view::InheritedView for AccentTheme {
        type Data = AccentToken;

        fn data(&self) -> &Self::Data {
            &self.token
        }

        fn update_should_notify(&self, old: &Self) -> bool {
            self.token != old.token
        }

        fn child(&self) -> &BoxedView {
            &self.child
        }
    }

    impl InheritedTheme for AccentTheme {
        fn wrap(&self, _ctx: &dyn BuildContext, child: BoxedView) -> BoxedView {
            Self {
                token: self.token,
                child,
            }
            .boxed()
        }
    }

    impl AccentTheme {
        fn provide(token: AccentToken, child: impl IntoView) -> BoxedView {
            let inner = Self {
                token,
                child: child.into_view().boxed(),
            };
            InheritedThemeCapture::new::<Self, AccentToken>(
                Rc::new(token),
                |tok, _ctx, child| {
                    Self {
                        token: **tok,
                        child,
                    }
                    .boxed()
                },
                inner,
            )
            .boxed()
        }

        fn of(ctx: &dyn BuildContext) -> AccentToken {
            ctx.depend_on::<Self, _>(|t| t.token).unwrap_or_default()
        }
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum OutletSub {
        #[route("/")]
        Index,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellApp {
        #[nest("/shell")]
        Shell(Nested<OutletSub>),
    }

    let inner_page: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let ip = Rc::clone(&inner_page);
    let outlet_router = Router::new(
        ShellApp::Shell(Nested::new(OutletSub::Index)),
        move |_route: &ShellApp, _ctx| {
            let ip = Rc::clone(&ip);
            AccentTheme::provide(
                AccentToken(42),
                Outlet::<OutletSub>::new(move |_: &OutletSub, ctx| {
                    *ip.borrow_mut() = PageHandle::of(ctx);
                    Text::new("Inside Outlet").boxed()
                }),
            )
        },
    );
    let root_themed = AccentTheme::provide(AccentToken(1), outlet_router);
    let mut t = mount_window(root_themed, 400, 400);

    let page_in_outlet = inner_page.borrow().clone().expect("inner page handle");
    let seen_token = Rc::new(Cell::new(AccentToken(0)));
    let st = Rc::clone(&seen_token);
    let (popup1_handle, popup1_result) = page_in_outlet
        .push_popup_with_handle(PopupRoute::<u32>::new(move |ctx, _, _| {
            st.set(AccentTheme::of(ctx));
            Text::new("Popup 1").boxed()
        }))
        .expect("push popup 1");
    t.wait_settled();
    assert_eq!(
        seen_token.get(),
        AccentToken(42),
        "popup opened from inside Outlet must inherit shell page's local theme"
    );

    let (popup2_handle, popup2_result) = page_in_outlet
        .push_popup_with_handle(PopupRoute::<()>::new(|_, _, _| {
            Text::new("Popup 2").boxed()
        }))
        .expect("push popup 2");
    t.wait_settled();

    assert!(matches!(
        popup1_handle.dismiss_with("wrong_type"),
        Err(PageError::ResultType { .. })
    ));
    assert_eq!(popup1_handle.dismiss_with(77_u32), Ok(true));
    t.wait_settled();
    assert_eq!(popup1_result.try_take(), Some(Some(77_u32)));
    assert_eq!(popup2_result.try_take(), None);
    assert_eq!(popup1_handle.dismiss(), Err(PageError::Gone));

    assert_eq!(popup2_handle.dismiss(), Ok(true));
    t.wait_settled();
    assert_eq!(popup2_result.try_take(), Some(None));
    assert_eq!(popup2_handle.dismiss(), Err(PageError::Gone));
    t.finish();
}

/// `RouteLink` exposes focusable semantics and declines Space (`ActivateIntent`)
/// so Space neither activates the link nor bubbles to an enclosing control.
#[test]
pub(crate) fn route_link_exposes_focusable_semantics_and_declines_space() {
    let outer_activated = Rc::new(Cell::new(false));
    struct OuterActivate(Rc<Cell<bool>>);
    impl Action<ActivateIntent> for OuterActivate {
        fn invoke(
            &self,
            _ctx: &mut flui_view::EventContext<'_>,
            _intent: &ActivateIntent,
        ) -> ActionOutcome {
            self.0.set(true);
            ActionOutcome::Performed
        }
    }

    let oa = Rc::clone(&outer_activated);
    let link_router_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let lrh = Rc::clone(&link_router_handle);
    let link_app = Actions::new(
        Shortcuts::new(Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
            *lrh.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::Home => RouteLink::new(AppRoute::Article { id: 5 }, Text::new("Read"))
                    .mode(LinkMode::Push)
                    .boxed(),
                _ => Text::new("Article 5").boxed(),
            }
        }))
        .shortcut(SingleActivator::character(" "), ActivateIntent),
    )
    .action::<ActivateIntent>(OuterActivate(oa));

    let mut t = mount_window(DefaultFocusTraversal::new(link_app), 400, 400);
    t.press_keys(&["Tab"]);
    t.wait_settled();
    t.expect(&find::role(Role::Link).all().nth(0), focused());
    t.press_keys(&[" "]);
    t.wait_settled();
    let lr = link_router_handle.borrow().clone().expect("link router");
    assert_eq!(lr.stack(), vec![AppRoute::Home]);
    assert!(!outer_activated.get());
    t.finish();
}

/// Nested `#[nest]` shell dismissal, `Outlet`-hosted popup & `LocalHistoryEntry`
/// pops above `NavigationBlocker`, same-location `branches` no-op `go`, and
/// canonical `BlockedNavigation::to()` on `#[redirect]` aliases.
#[test]
pub(crate) fn nested_shell_dismiss_outlet_popups_branch_noop_and_redirect_blockers() {
    use crate::navigator::local_history::HandleProbe;
    use flui_widgets::__test_access::{
        LocalHistoryEntry, LocalHistoryHandle, NavigatorHandle, NavigatorObserver,
    };
    use flui_widgets::RouteId;

    type FromToPaths = Rc<RefCell<Vec<(Option<RoutePath>, Option<RoutePath>)>>>;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Picked {
        Teal,
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum NestChild {
        #[route("/step/:n")]
        Step { n: u32 },
        #[route("/pick", returns = Picked)]
        Pick,
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum NestOuter {
        #[route("/")]
        Home,
        #[nest("/app")]
        App(Nested<NestChild>),
        #[route("/help")]
        Help,
        #[route("/logout")]
        #[redirect("/signout")]
        Logout,
    }

    let router_handle: Rc<RefCell<Option<RouterHandle<NestOuter>>>> = Rc::default();
    let rh = Rc::clone(&router_handle);
    let shell_page_slot: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let sps = Rc::clone(&shell_page_slot);
    let pick_page_slot: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let pps = Rc::clone(&pick_page_slot);
    let step1_page_slot: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let s1ps = Rc::clone(&step1_page_slot);
    let outlet_nav_slot: Rc<RefCell<Option<NavigatorHandle>>> = Rc::default();
    let ons = Rc::clone(&outlet_nav_slot);
    let local_hist_slot: Rc<RefCell<Option<LocalHistoryHandle>>> = Rc::default();
    let lhs = Rc::clone(&local_hist_slot);
    let block_pick = Rc::new(Cell::new(false));
    let bp = Rc::clone(&block_pick);
    let panic_on_remove = Rc::new(Cell::new(false));
    let blocked_records: FromToPaths = Rc::default();
    let br = Rc::clone(&blocked_records);
    let toggle = Rc::new(ChangeNotifier::new());
    let tog = Rc::clone(&toggle);

    let router = Router::new(NestOuter::Home, move |route: &NestOuter, ctx| {
        *rh.borrow_mut() = Router::<NestOuter>::of(ctx).ok();
        match route {
            NestOuter::Home => Text::new("Home").boxed(),
            NestOuter::Help => Text::new("Help").boxed(),
            NestOuter::Logout => Text::new("Logout").boxed(),
            NestOuter::App(nested) => {
                *sps.borrow_mut() = PageHandle::of(ctx);
                let header = match &**nested {
                    NestChild::Step { n } => format!("Shell Bottom: {n}"),
                    NestChild::Pick => "Shell Bottom: pick".to_owned(),
                };
                let pps = Rc::clone(&pps);
                let s1ps = Rc::clone(&s1ps);
                let ons = Rc::clone(&ons);
                let lhs = Rc::clone(&lhs);
                let bp = Rc::clone(&bp);
                let br = Rc::clone(&br);
                let tog = Rc::clone(&tog);
                Column::new((
                    Text::new(header),
                    Outlet::<NestChild>::new(move |sub: &NestChild, ctx| {
                        *ons.borrow_mut() = NavigatorHandle::maybe_of(ctx);
                        match sub {
                            NestChild::Step { n } => {
                                if *n == 1 {
                                    *s1ps.borrow_mut() = PageHandle::of(ctx);
                                }
                                Text::new(format!("Step {n}")).boxed()
                            }
                            NestChild::Pick => {
                                *pps.borrow_mut() = PageHandle::of(ctx);
                                let bp = Rc::clone(&bp);
                                let br = Rc::clone(&br);
                                let lhs = Rc::clone(&lhs);
                                AnimatedBuilder::new(
                                    Rc::clone(&tog) as Rc<dyn flui_foundation::Listenable>,
                                    move || {
                                        let br = Rc::clone(&br);
                                        NavigationBlocker::<NestOuter>::new(Column::new((
                                            Text::new("Pick"),
                                            HandleProbe {
                                                sink: Rc::clone(&lhs),
                                            },
                                        )))
                                        .when(bp.get())
                                        .on_blocked(move |_ctx, b| {
                                            br.borrow_mut()
                                                .push((b.from().cloned(), b.to().cloned()));
                                        })
                                        .boxed()
                                    },
                                )
                                .boxed()
                            }
                        }
                    }),
                ))
                .boxed()
            }
        }
    });

    let mut t = mount_window(router, 400, 400);
    let r = router_handle.borrow().clone().expect("router handle");

    // 1. 1-entry `Outlet` page pushed via `push_for_result`:
    //    - canonical `BlockedNavigation::to()` on `router.go("/signout")` (`#[redirect]` -> `"/logout"`);
    //    - `RouterHandle::pop` dismisses an `Outlet`-hosted `PopupRoute` and a `LocalHistoryEntry`
    //      before consulting `NavigationBlocker`;
    //    - covered `dismiss()` consults the inner `Outlet` blocker and reports `blocked.from() == "/app/pick"`
    //      (not the covering top route `"/help"`);
    //    - disarming the blocker lets `pick_page.dismiss_with(Picked::Teal)` remove the 1-entry shell
    //      and resolve `RouteResult<Picked>`.
    let pick_result = r
        .push_for_result::<Picked>(NestOuter::App(Nested::new(NestChild::Pick)))
        .expect("push_for_result pick");
    t.wait_settled();
    let pick_page = pick_page_slot.borrow().clone().expect("pick page");

    block_pick.set(true);
    toggle.notify_listeners();
    t.wait_settled();

    // Outer `#[redirect("/signout")]` reports canonical `"/logout"` in `BlockedNavigation::to()`.
    assert_eq!(r.go("/signout"), Err(RouterError::Blocked));
    assert_eq!(
        blocked_records.borrow().last().cloned(),
        Some((
            Some(RoutePath::parse("/app/pick").expect("valid route path")),
            Some(RoutePath::parse("/logout").expect("valid route path")),
        )),
        "outer go via #[redirect] must pass canonical route.to_path() to BlockedNavigation::to()"
    );
    blocked_records.borrow_mut().clear();

    // Open a pageless `PopupRoute` directly on `Outlet`'s inner navigator while `block_pick` is true:
    // `r.pop()` must dismiss the `Outlet` popup without firing `on_blocked`!
    let outlet_nav = outlet_nav_slot.borrow().clone().expect("outlet navigator");
    drop(outlet_nav.push(PopupRoute::<()>::new(|_, _, _| {
        Text::new("OutletMenu").boxed()
    })));
    t.wait_settled();
    t.expect(&find::text("OutletMenu"), exists());
    assert_eq!(
        r.pop(),
        Ok(true),
        "RouterHandle::pop must dismiss an Outlet-hosted PopupRoute before checking NavigationBlocker"
    );
    t.wait_settled();
    t.expect(&find::text("OutletMenu"), gone());
    assert!(blocked_records.borrow().is_empty());

    // Add a `LocalHistoryEntry` inside `Outlet`'s `Pick` page while `block_pick` is true:
    // `r.pop()` must pop the `LocalHistoryEntry` without firing `on_blocked`!
    let local_removed = Rc::new(Cell::new(0_u32));
    let lr_count = Rc::clone(&local_removed);
    let _local_reg = local_hist_slot
        .borrow()
        .clone()
        .expect("local history handle")
        .add(LocalHistoryEntry::new().on_remove(move || {
            lr_count.set(lr_count.get() + 1);
        }));
    assert_eq!(
        r.pop(),
        Ok(true),
        "RouterHandle::pop must pop an active LocalHistoryEntry before checking NavigationBlocker"
    );
    t.wait_settled();
    assert_eq!(local_removed.get(), 1);
    assert!(blocked_records.borrow().is_empty());

    // Cover `App(Pick)` with `Help` (disarming blocker briefly for the push, then re-arming):
    // dismissing covered `pick_page` must consult `Pick`'s inner blocker with `from == "/app/pick"`.
    block_pick.set(false);
    toggle.notify_listeners();
    t.wait_settled();
    r.push(NestOuter::Help).expect("push help");
    t.wait_settled();
    block_pick.set(true);
    toggle.notify_listeners();
    t.wait_settled();

    assert_eq!(pick_page.dismiss(), Ok(false));
    assert_eq!(
        blocked_records.borrow().last().cloned(),
        Some((
            Some(RoutePath::parse("/app/pick").expect("valid route path")),
            None
        )),
        "covered PageHandle::dismiss must attribute BlockedNavigation::from() to the dismissed route, not top_location()"
    );

    // Disarm blocker and call `pick_page.dismiss_with(Picked::Teal)` on the 1-entry `Outlet` page:
    // escalates to the outer shell, removes `App(Pick)`, and delivers `Picked::Teal`!
    block_pick.set(false);
    toggle.notify_listeners();
    t.wait_settled();
    assert_eq!(
        pick_page.dismiss_with(Picked::Teal),
        Ok(true),
        "dismiss_with on a 1-entry Outlet page above Home must escalate to its enclosing shell"
    );
    t.wait_settled();
    assert_eq!(pick_result.try_take(), Some(Some(Picked::Teal)));
    assert_eq!(r.stack(), vec![NestOuter::Home, NestOuter::Help]);

    // 2. Multi-entry shell `result_entry_of` + unwinding containment during shell `dismiss_with`,
    //    plus 3-entry `Outlet` bottom dismissal rebuilding the outer shell header!
    r.go("/app/step/1").expect("go step 1");
    r.push(NestOuter::App(Nested::new(NestChild::Step { n: 2 })))
        .expect("push step 2");
    r.push(NestOuter::App(Nested::new(NestChild::Step { n: 3 })))
        .expect("push step 3");
    t.wait_settled();
    t.expect(&find::text("Shell Bottom: 1"), exists());

    let step1_page = step1_page_slot.borrow().clone().expect("step 1 page");
    assert_eq!(step1_page.dismiss(), Ok(true));
    t.wait_settled();
    t.expect(
        &find::text("Shell Bottom: 2"),
        exists(),
        // Dismissing the bottom page of a 3-entry Outlet run must rebuild the outer shell page!
    );

    // Open a fresh multi-entry shell whose first entry is pushed via `push_for_result`,
    // push a second entry into its `Outlet`, cover with `Help`, and dismiss the outer
    // shell with `Picked::Teal` while an observer panics on `did_remove`: pins that the
    // shell answers for its first entry (`ends_of` bottom) and cleans up inner pages under
    // `FirstPanic`!
    r.go("/").expect("go home");
    t.wait_settled();
    let shell_pick_res = r
        .push_for_result::<Picked>(NestOuter::App(Nested::new(NestChild::Pick)))
        .expect("push_for_result pick opening multi-entry shell");
    r.push(NestOuter::App(Nested::new(NestChild::Step { n: 2 })))
        .expect("push step 2 in multi-entry shell");
    t.wait_settled();
    let shell_page = shell_page_slot.borrow().clone().expect("shell page");
    r.push(NestOuter::Help).expect("cover shell with help");
    t.wait_settled();

    struct PanicOnRemoveObserver(Rc<Cell<bool>>);
    impl NavigatorObserver for PanicOnRemoveObserver {
        fn did_remove(&self, _route: RouteId, _previous: Option<RouteId>) {
            assert!(
                !self.0.replace(false),
                "simulated observer panic on shell remove"
            );
        }
    }
    let outlet_nav2 = outlet_nav_slot.borrow().clone().expect("outlet nav 2");
    outlet_nav2.add_observer(Rc::new(PanicOnRemoveObserver(Rc::clone(&panic_on_remove))));
    panic_on_remove.set(true);
    let remove_unwind = flui_foundation::panic::catch(|| {
        let _ = shell_page.dismiss_with(Picked::Teal);
    });
    assert!(remove_unwind.is_err());
    t.wait_settled();
    assert_eq!(shell_pick_res.try_take(), Some(Some(Picked::Teal)));
    assert_eq!(r.stack(), vec![NestOuter::Home, NestOuter::Help]);
    t.finish();

    // 3. `#[nest("/", branches)]` same-location `go("/b")` with an active `NavigationBlocker`
    //    on branch B is recognized as a no-op after `of_one_branch` normalization.
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum BranchA {
        #[route("/")]
        Root,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum BranchB {
        #[route("/")]
        Root,
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum BranchInner {
        #[nest("/")]
        A(Nested<BranchA>),
        #[nest("/b")]
        B(Nested<BranchB>),
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum BranchedTabs {
        #[nest("/", branches)]
        Tabs(Nested<BranchInner>),
    }

    let tabs_handle: Rc<RefCell<Option<RouterHandle<BranchedTabs>>>> = Rc::default();
    let th = Rc::clone(&tabs_handle);
    let branch_blocked = Rc::new(Cell::new(0_u32));
    let bb = Rc::clone(&branch_blocked);
    let tabs_router = Router::new(
        BranchedTabs::Tabs(Nested::new(BranchInner::A(Nested::new(BranchA::Root)))),
        move |_route: &BranchedTabs, ctx| {
            *th.borrow_mut() = Router::<BranchedTabs>::of(ctx).ok();
            let bb = Rc::clone(&bb);
            Outlet::<BranchInner>::new(move |tab: &BranchInner, _| match tab {
                BranchInner::A(_) => {
                    Outlet::<BranchA>::new(|_: &BranchA, _| Text::new("Tab A").boxed()).boxed()
                }
                BranchInner::B(_) => {
                    let bb = Rc::clone(&bb);
                    Outlet::<BranchB>::new(move |_: &BranchB, _| {
                        let bb = Rc::clone(&bb);
                        NavigationBlocker::<BranchedTabs>::new(Text::new("Tab B"))
                            .when(true)
                            .on_blocked(move |_ctx, _| {
                                bb.set(bb.get() + 1);
                            })
                            .boxed()
                    })
                    .boxed()
                }
            })
            .boxed()
        },
    );
    let mut bt = mount_window(tabs_router, 400, 400);
    let tr = tabs_handle.borrow().clone().expect("tabs router");
    tr.go("/b").expect("switch to branch B");
    bt.wait_settled();
    assert_eq!(
        tr.go("/b"),
        Ok(()),
        "same-location go(\"/b\") on an active branches tab must be a no-op without triggering NavigationBlocker"
    );
    assert_eq!(branch_blocked.get(), 0);
    bt.finish();
}
