//! Routing ergonomics and platform next-gen contracts:
//! - `/:..catchall` multi-segment wildcard and `#[redirect("...")]` in `#[derive(Routable)]`
//! - In-place `#[query]` updates without remounting stateful pages
//! - Typed `RouteLink<R>` (compile-time open-redirect immunity, `Dioxus#4134`)
//! - Multi-instance `NavigationBlocker<R>` (`TanStack#701/#834/#6393`, `react-router#10073/#12182`)
//! - Adaptive `SceneStrategy<R>` (`SinglePaneStrategy`, `ListDetailStrategy`, `AdaptiveRouterScene`)

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::Vsync;
use flui_foundation::ChangeNotifier;
use flui_view::environment::VsyncScope;
use flui_view::navigation::RoutePath;
use flui_widgets::prelude::*;
use flui_widgets::{
    AdaptiveRouterScene, BlockerCause, BlockerDecision, Guard, ListDetailStrategy,
    NavigationBlocker, RouteLink, RouterError, Scene, SceneStrategy, SinglePaneStrategy, Text,
};

use crate::common::{LaidOut, lay_out_animated, tight};

const FRAME: Duration = Duration::from_millis(50);

fn mount_sized<R: Routable>(router: Router<R>, width: f64, height: f64) -> LaidOut {
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), router),
        tight(width, height),
        vsync,
    );
    laid.pump_for(FRAME);
    laid
}

fn settle(laid: &mut LaidOut) {
    for _ in 0..10 {
        laid.pump_for(FRAME);
    }
}

fn center_of(laid: &LaidOut, id: flui_foundation::RenderId) -> (f64, f64) {
    let origin = laid.absolute_offset(id);
    let size = laid.size(id);
    (origin.dx + size.width * 0.5, origin.dy + size.height * 0.5)
}

fn tap_text(laid: &mut LaidOut, label: &str) {
    let id = laid.find_text(label).expect(label);
    let (x, y) = center_of(laid, id);
    laid.dispatch_pointer_down(x, y);
    laid.dispatch_pointer_up(x, y);
    settle(laid);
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
    let mut laid = mount_sized(router, 400.0, 400.0);
    settle(&mut laid);
    let r = handle_cell.borrow().clone().expect("router handle");

    // Redirect `/posts/42` lands on canonical `/articles/42`.
    r.go("/posts/42").expect("go via redirect");
    settle(&mut laid);
    assert_eq!(r.current(), Some(AppRoute::Article { id: 42 }));
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/articles/42").unwrap())
    );

    // Second redirect `/legacy/article/9` also lands on canonical `/articles/9`.
    r.go("/legacy/article/9").expect("go via legacy redirect");
    settle(&mut laid);
    assert_eq!(r.current(), Some(AppRoute::Article { id: 9 }));
    assert_eq!(r.location(), Some(RoutePath::parse("/articles/9").unwrap()));

    // Prefixed catch-all `/docs/:..path` matches 0 and N segments.
    r.go("/docs").expect("go to empty docs catch-all");
    settle(&mut laid);
    assert_eq!(r.current(), Some(AppRoute::Docs { path: vec![] }));
    assert_eq!(r.location(), Some(RoutePath::parse("/docs").unwrap()));

    r.go("/docs/guides/routing/v4")
        .expect("go to nested docs catch-all");
    settle(&mut laid);
    assert_eq!(
        r.current(),
        Some(AppRoute::Docs {
            path: vec!["guides".into(), "routing".into(), "v4".into()]
        })
    );
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/docs/guides/routing/v4").unwrap())
    );

    // Global catch-all `/:..segments` handles unknown paths without shadowing `/`.
    r.go("/does/not/exist").expect("go to global catch-all");
    settle(&mut laid);
    assert_eq!(
        r.current(),
        Some(AppRoute::NotFound {
            segments: vec!["does".into(), "not".into(), "exist".into()]
        })
    );
    r.go("/").expect("go home");
    settle(&mut laid);
    assert_eq!(r.current(), Some(AppRoute::Home));
}

/// Updating only `#[query]` fields via `go` refreshes the page in place
/// without remounting stateful widgets or resetting their local state, while
/// still notifying `RouterHandle` listeners.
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
            Text::new(format!("Query: {}", view.query))
        }
    }

    let handle_cell: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let hc = Rc::clone(&handle_cell);
    let mounts = Rc::new(Cell::new(0_u32));
    let m = Rc::clone(&mounts);

    let router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *hc.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Search { q } => StatefulSearchPage {
                query: q.clone(),
                mounts: Rc::clone(&m),
            }
            .boxed(),
            _ => Text::new("Home").boxed(),
        }
    });

    let mut laid = mount_sized(router, 400.0, 400.0);
    settle(&mut laid);
    let r = handle_cell.borrow().clone().expect("router handle");

    let listener_hits = Rc::new(Cell::new(0_u32));
    let hits = Rc::clone(&listener_hits);
    let _sub = r.listen(Rc::new(move || {
        hits.set(hits.get() + 1);
    }));

    r.go("/search?q=alpha").expect("go search alpha");
    settle(&mut laid);
    assert_eq!(mounts.get(), 1);
    assert!(laid.find_text("Query: alpha").is_some());

    let hits_before = listener_hits.get();
    r.go("/search?q=beta").expect("go search beta in place");
    settle(&mut laid);
    assert_eq!(
        mounts.get(),
        1,
        "query-only go must update the page in place without remounting state"
    );
    assert_eq!(
        r.current(),
        Some(AppRoute::Search {
            q: "beta".to_owned()
        })
    );
    assert!(laid.find_text("Query: beta").is_some());
    assert!(
        listener_hits.get() > hits_before,
        "in-place query update must still notify RouterHandle listeners"
    );
}

/// Typed `RouteLink<R>` reports active state, navigates on tap in Push / Go /
/// Replace modes, and invokes `on_refused` when the router guard refuses.
pub(crate) fn route_link_navigates_typed_routes_reports_active_and_refused() {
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
            AppRoute::Home => {
                let rs = Rc::clone(&rs);
                Column::new((
                    RouteLink::new(AppRoute::Article { id: 5 }, Text::new("Go Article 5")),
                    RouteLink::new(AppRoute::Article { id: 99 }, Text::new("Blocked Article"))
                        .on_refused(move |err| {
                            *rs.borrow_mut() = Some(err.clone());
                        }),
                ))
                .boxed()
            }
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

    let mut laid = mount_sized(router, 400.0, 400.0);
    settle(&mut laid);
    let r = handle_cell.borrow().clone().expect("router handle");
    assert!(home_active.get());
    assert!(!article_active.get());

    // Tap the blocked link -> guard refuses and `on_refused` hears `RouterError::Refused`.
    tap_text(&mut laid, "Blocked Article");
    assert_eq!(r.current(), Some(AppRoute::Home));
    assert_eq!(
        *refused_seen.borrow(),
        Some(RouterError::Refused {
            to: RoutePath::parse("/articles/99").unwrap()
        })
    );

    // Tap the allowed link -> pushes Article(5).
    tap_text(&mut laid, "Go Article 5");
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 5 }]);
    assert!(!home_active.get());
    assert!(article_active.get());

    // Tap the `.replace()` link on Article(5) -> replaces top with Help.
    tap_text(&mut laid, "Article 5 -> Help");
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Help]);
}

/// Multi-instance `NavigationBlocker<R>` supports N concurrent blockers across
/// all router edits (`push`, `replace`, `go`, `pop`, `pop_with`), supports
/// dynamic `when_fn`, notifies `on_blocked` outside borrows, and cleans up
/// automatically on unmount.
pub(crate) fn navigation_blocker_supports_multiple_blockers_and_cleans_up_on_unmount() {
    let handle_cell: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let dirty_a = Rc::new(Cell::new(true));
    let dirty_b = Rc::new(Cell::new(true));
    let mount_b = Rc::new(Cell::new(true));
    let blocked_events: Rc<RefCell<Vec<(char, BlockerCause)>>> = Rc::default();
    let toggle = Rc::new(ChangeNotifier::new());

    #[derive(Clone)]
    struct BlockerHost {
        toggle: Rc<ChangeNotifier>,
        dirty_a: Rc<Cell<bool>>,
        dirty_b: Rc<Cell<bool>>,
        mount_b: Rc<Cell<bool>>,
        events: Rc<RefCell<Vec<(char, BlockerCause)>>>,
    }

    impl View for BlockerHost {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }

    struct BlockerHostState {
        _sub: flui_foundation::Subscription,
    }

    impl StatefulView for BlockerHost {
        type State = BlockerHostState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let rebuild = ctx.rebuild_handle();
            let sub = self.toggle.listen(Rc::new(move || {
                rebuild.schedule(flui_view::RebuildReason::StateChange);
            }));
            BlockerHostState { _sub: sub }
        }
    }

    impl ViewState<BlockerHost> for BlockerHostState {
        fn build(&self, view: &BlockerHost, _ctx: &dyn BuildContext) -> impl IntoView {
            let ev_a = Rc::clone(&view.events);
            let ev_b = Rc::clone(&view.events);
            let da = view.dirty_a.get();
            let db = view.dirty_b.get();
            let blocker_a = NavigationBlocker::<AppRoute>::new(Text::new("Form A"))
                .when_fn(move |ctx| {
                    if !da {
                        return BlockerDecision::Allow;
                    }
                    // Dynamic predicate: allow `/help`, block everything else.
                    if ctx.to().is_some_and(|p| p.as_str() == "/help") {
                        BlockerDecision::Allow
                    } else {
                        BlockerDecision::Block
                    }
                })
                .on_blocked(move |ctx| {
                    ev_a.borrow_mut().push(('A', ctx.cause()));
                });
            let second = if view.mount_b.get() {
                NavigationBlocker::<AppRoute>::new(Text::new("Form B"))
                    .when(db)
                    .on_blocked(move |ctx| {
                        ev_b.borrow_mut().push(('B', ctx.cause()));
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

    let mut laid = mount_sized(router, 400.0, 400.0);
    settle(&mut laid);
    let r = handle_cell.borrow().clone().expect("router handle");
    r.push(AppRoute::Article { id: 1 }).expect("push article 1");
    settle(&mut laid);

    // 1. Both A and B block push, replace, go, pop, pop_with.
    assert_eq!(
        r.push(AppRoute::Article { id: 2 }),
        Err(RouterError::Blocked)
    );
    assert_eq!(r.replace(AppRoute::Help), Err(RouterError::Blocked));
    assert_eq!(r.go("/"), Err(RouterError::Blocked));
    assert_eq!(r.pop(), Err(RouterError::Blocked));
    assert_eq!(r.pop_with(()), Err(RouterError::Blocked));
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 1 }]);
    assert!(
        blocked_events.borrow().contains(&('A', BlockerCause::Push))
            && blocked_events.borrow().contains(&('B', BlockerCause::Push)),
        "both concurrent blockers were notified"
    );

    // 2. Disable A -> B still blocks.
    dirty_a.set(false);
    toggle.notify_listeners();
    settle(&mut laid);
    blocked_events.borrow_mut().clear();
    assert_eq!(r.pop(), Err(RouterError::Blocked));
    assert_eq!(*blocked_events.borrow(), vec![('B', BlockerCause::Pop)]);

    // 3. Unmount B while `dirty_b == true` -> dispose removes B automatically.
    mount_b.set(false);
    toggle.notify_listeners();
    settle(&mut laid);
    assert_eq!(r.pop(), Ok(true));
    settle(&mut laid);
    assert_eq!(r.stack(), vec![AppRoute::Home]);

    // 4. Re-enter Article(1) with only A dirty -> `/help` allowed by `when_fn`.
    dirty_a.set(true);
    toggle.notify_listeners();
    r.push(AppRoute::Article { id: 1 }).expect("push article 1");
    settle(&mut laid);
    assert_eq!(
        r.push(AppRoute::Article { id: 2 }),
        Err(RouterError::Blocked)
    );
    assert_eq!(r.push(AppRoute::Help), Ok(()));
    settle(&mut laid);
    assert_eq!(
        r.stack(),
        vec![AppRoute::Home, AppRoute::Article { id: 1 }, AppRoute::Help]
    );
}

/// Adaptive `SceneStrategy<R>` (`SinglePaneStrategy`, `ListDetailStrategy`,
/// `AdaptiveRouterScene`) projects one flat stack `Vec<R>` as single-pane on
/// narrow widths and side-by-side list-detail on wide widths.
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

    // Mount AdaptiveRouterScene on a narrow 400px viewport -> only Detail 7 visible.
    let make_router = || {
        let strategy = ListDetailStrategy::new(600.0, |a: &MailRoute, b: &MailRoute| {
            matches!((a, b), (MailRoute::List, MailRoute::Detail { .. }))
        });
        Router::new(MailRoute::List, move |_route: &MailRoute, _ctx| {
            AdaptiveRouterScene::new(strategy.clone(), |r: &MailRoute, _ctx| match r {
                MailRoute::List => Text::new("Mail List").boxed(),
                MailRoute::Detail { id } => Text::new(format!("Detail {id}")).boxed(),
                MailRoute::Settings => Text::new("Settings").boxed(),
            })
            .boxed()
        })
        .restore(flui_widgets::Restore::new(vec![
            MailRoute::List,
            MailRoute::Detail { id: 7 },
        ]))
    };

    let mut narrow = mount_sized(make_router(), 400.0, 400.0);
    settle(&mut narrow);
    assert!(narrow.find_text("Detail 7").is_some());
    assert!(
        narrow.find_text("Mail List").is_none(),
        "narrow viewport shows only Detail 7"
    );

    // Mount same flat stack on a wide 800px viewport -> both Mail List and Detail 7 visible side by side.
    let mut wide = mount_sized(make_router(), 800.0, 400.0);
    settle(&mut wide);
    let list_id = wide
        .find_text("Mail List")
        .expect("wide viewport shows Mail List");
    let detail_id = wide
        .find_text("Detail 7")
        .expect("wide viewport shows Detail 7");
    let list_pos = center_of(&wide, list_id);
    let detail_pos = center_of(&wide, detail_id);
    assert!(
        list_pos.0 < detail_pos.0,
        "primary List pane sits to the left of secondary Detail pane: {list_pos:?} vs {detail_pos:?}"
    );
}

/// Live reactivity and accessibility for `AdaptiveRouterScene` and `RouteLink`:
/// - `AdaptiveRouterScene` rebuilds automatically on live `push` / `pop`;
/// - `RouteLink::is_active` updates reactively inside a persistent shell;
/// - `RouteLink` exposes `Role::Link`, activates via `.go()` mode, semantic
///   click, and keyboard `Enter`.
pub(crate) fn adaptive_router_scene_and_route_link_react_to_live_stack_changes_and_keyboard_activation()
 {
    use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};
    use flui_protocol::wire::Role;
    use flui_testing::scenario::matcher::{exists, gone, name};
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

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

    // Persistent shell header reading `RouteLink::is_active` alongside an
    // `AdaptiveRouterScene` over the nested child router.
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

    let mut t = Tester::mount_in(
        DefaultFocusTraversal::new(router),
        TestWindow::new(WindowSpec::new(800, 400)),
    );
    t.wait_settled();
    let child = child_handle.borrow().clone().expect("child router handle");

    // Initial state: single-pane List, About link inactive and published with Role::Link.
    t.expect(&find::text("Pane List"), exists());
    t.expect(&find::text("Pane Detail 3"), gone());
    t.expect(
        &find::role(Role::Link).all().nth(0),
        name("About [inactive]"),
    );

    // Live push switches AdaptiveRouterScene to TwoPane without remounting.
    child
        .push(ShellChild::Detail { id: 3 })
        .expect("push detail 3");
    t.wait_settled();
    t.expect(&find::text("Pane List"), exists());
    t.expect(&find::text("Pane Detail 3"), exists());

    // Live pop returns AdaptiveRouterScene to Single(List).
    assert_eq!(child.pop(), Ok(true));
    t.wait_settled();
    t.expect(&find::text("Pane List"), exists());
    t.expect(&find::text("Pane Detail 3"), gone());

    // Semantic click activates the ShellHeader RouteLink (`About` in `.go()` mode)
    // and reactively updates `RouteLink::is_active` in the persistent ShellHeader.
    let mut semantic = GestureOptions::default();
    semantic.via = Some(InputPolicy::require(InputPath::Semantic));
    t.with(semantic).tap(&find::role(Role::Link).all().nth(0));
    t.wait_settled();
    assert_eq!(child.current(), Some(ShellChild::About));
    t.expect(&find::role(Role::Link).all().nth(0), name("About [active]"));
    t.expect(&find::text("Pane About"), exists());

    // Return to List and activate the in-page RouteLink from the keyboard.
    assert_eq!(child.pop(), Ok(true));
    t.wait_settled();
    t.expect(
        &find::role(Role::Link).all().nth(0),
        name("About [inactive]"),
    );
    // The pop gave the link the focus; Tab goes on to the header and back.
    t.press_keys(&["Tab", "Shift+Tab", "Enter"]);
    t.wait_settled();
    assert_eq!(child.current(), Some(ShellChild::Detail { id: 9 }));
    t.expect(&find::text("Pane Detail 9"), exists());
    t.finish();
}

/// `NavigationBlocker` hardening:
/// - Blocks System Back, `NavigationOp::Pop`, `PageHandle::pop`, `maybe_pop`,
///   and `dismiss`;
/// - Preserves the attempted target path in `NavigationRefused::Refused(path)`;
/// - Does NOT block pops when mounted on a covered page or a parked `branches` tab.
pub(crate) fn navigation_blocker_guards_system_back_page_handle_ignores_covered_and_parked_and_preserves_target()
 {
    use flui_testing::host::{HeadlessHost, HeadlessWindow};
    use flui_view::navigation::{NavigationIntent, NavigationOp, NavigationRefused};
    use flui_widgets::{Nested, Outlet, PageHandle};

    // Part 1: System Back, NavigationOp::Pop, PageHandle::pop/maybe_pop/dismiss,
    // target path preservation, and covered-page isolation.
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let router_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let rh = Rc::clone(&router_handle);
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

    // Allow pushing Article(1) by temporarily disabling Home's blocker.
    home_blocks.set(false);
    r.push(AppRoute::Article { id: 1 }).expect("push article 1");
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
    // Re-enable Home's blocker while Home is COVERED by Article(1).
    home_blocks.set(true);
    let page = article_page.borrow().clone().expect("article page handle");

    // With Article's blocker active: System Back, NavigationOp::Pop, PageHandle::pop/maybe_pop/dismiss all keep Article(1) on top.
    let _ = host.simulate_system_back(window);
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 1 }]);
    assert_eq!(
        host.navigate(window, NavigationIntent::new(NavigationOp::Pop)),
        Ok(()),
        "NavigationOp::Pop treats a blocker veto as handled Back while keeping the page"
    );
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 1 }]);
    assert_eq!(
        host.navigate(
            window,
            NavigationIntent::new(NavigationOp::Go(RoutePath::parse("/articles/7").unwrap()))
        ),
        Err(NavigationRefused::Refused(
            RoutePath::parse("/articles/7").unwrap()
        )),
        "blocked NavigationOp::Go must preserve the attempted target path"
    );
    assert_eq!(page.pop(), Ok(false));
    assert!(
        page.maybe_pop(),
        "NavigationBlocker veto handles maybe_pop while keeping the page"
    );
    assert_eq!(page.dismiss(), Ok(false));
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 1 }]);

    // Disabling ONLY Article's blocker while covered Home's blocker stays TRUE allows popping Article(1).
    article_blocks.set(false);
    assert_eq!(page.pop(), Ok(true));
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
    assert_eq!(r.stack(), vec![AppRoute::Home]);

    // Part 2: A blocker inside a PARKED `branches` tab does NOT block navigation on the active tab.
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum TabA {
        #[route("/")]
        Index,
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

    let tabs_handle: Rc<RefCell<Option<RouterHandle<ShellTabs>>>> = Rc::default();
    let th = Rc::clone(&tabs_handle);
    let block_tab_a = Rc::new(Cell::new(false));
    let ba = Rc::clone(&block_tab_a);
    let branches_app = Router::new(
        ShellTabs::Tabs(Nested::new(Tabs::A(Nested::new(TabA::Index)))),
        move |_route: &ShellTabs, ctx| {
            *th.borrow_mut() = Router::<ShellTabs>::of(ctx).ok();
            let ba = Rc::clone(&ba);
            Outlet::<Tabs>::new(move |tab: &Tabs, _ctx| match tab {
                Tabs::A(_) => {
                    let ba = Rc::clone(&ba);
                    Outlet::<TabA>::new(move |_: &TabA, _ctx| {
                        let ba = Rc::clone(&ba);
                        NavigationBlocker::<ShellTabs>::new(Text::new("Tab A"))
                            .when_fn(move |_| {
                                if ba.get() {
                                    BlockerDecision::Block
                                } else {
                                    BlockerDecision::Allow
                                }
                            })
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
    let mut laid = mount_sized(branches_app, 400.0, 400.0);
    settle(&mut laid);
    let tr = tabs_handle.borrow().clone().expect("tabs handle");

    // Switch to Tab B (parking Tab A), then arm Tab A's blocker.
    tr.go("/tabs/b").expect("switch to tab B");
    settle(&mut laid);
    block_tab_a.set(true);

    // Navigation inside active Tab B must succeed despite parked Tab A's blocker.
    assert_eq!(tr.go("/tabs/b/sub"), Ok(()));
    settle(&mut laid);
    assert_eq!(
        tr.location().as_ref().map(RoutePath::as_str),
        Some("/tabs/b/sub")
    );
}

/// Regression contracts from review:
/// 1. `Routable::back_stack` never synthesizes catch-all (`/:..name`) routes
///    as intermediate ancestors (even when marked `root` or nested).
/// 2. `AdaptiveRouterScene` inside a memoized `StatelessView` keeps its
///    `stack_signal` subscription while covered and re-renders after `pop`.
/// 3. `NavigationBlockerState` unregisters on `Drop` even if a sibling panics
///    during mount before `dispose` runs.
/// 4. Local `InheritedThemeCapture` on a shell page survives the inner `Outlet`
///    navigator boundary and reaches popups opened from inside `Outlet`.
/// 5. `PageHandle::{push_popup_with_handle, dismiss, dismiss_with}` target a
///    specific popup (top, covered, wrong result type, already dismissed).
/// 6. `RouteLink` exposes focusable semantics and declines Space (`ActivateIntent`)
///    so Space neither activates the link nor bubbles to an enclosing control.
pub(crate) fn review_regression_contracts() {
    use flui_protocol::wire::Role;
    use flui_testing::scenario::matcher::{exists, focused};
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
    use flui_widgets::{
        Action, ActionOutcome, Actions, ActivateIntent, DefaultFocusTraversal, InheritedTheme,
        InheritedThemeCapture, Nested, Outlet, PageError, PageHandle, PopupRoute, Shortcuts,
        SingleActivator,
    };

    // --- 1. Catch-all routes are never synthesized as back_stack ancestors ---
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
        WithCatchAll::back_stack(&RoutePath::parse("/articles/42").unwrap()).unwrap(),
        vec![WithCatchAll::Home, WithCatchAll::Article { id: 42 }],
        "/articles prefix must not synthesize NotFound([\"articles\"])"
    );
    assert_eq!(
        WithCatchAll::back_stack(&RoutePath::parse("/does/not/exist").unwrap()).unwrap(),
        vec![
            WithCatchAll::Home,
            WithCatchAll::NotFound {
                segments: vec!["does".into(), "not".into(), "exist".into()],
            },
        ],
        "multi-segment unknown path must keep only one NotFound entry"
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
        WithRootCatchAll::back_stack(&RoutePath::parse("/articles/42").unwrap()).unwrap(),
        vec![WithRootCatchAll::Home, WithRootCatchAll::Article { id: 42 }],
        "a root catch-all prefix must not clear Home from back_stack"
    );

    // --- 2. Memoized AdaptiveRouterScene recovers after push -> pop ---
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
    let mut scene_t = Tester::mount_in(scene_router, TestWindow::new(WindowSpec::new(400, 400)));
    scene_t.wait_settled();
    scene_t.expect(&find::text("MemoHome"), exists());
    let sr = scene_router_handle.borrow().clone().expect("scene router");
    sr.push(AppRoute::Article { id: 9 }).expect("push article");
    scene_t.wait_settled();
    scene_t.expect(&find::text("PushedDetail"), exists());
    assert_eq!(sr.pop(), Ok(true));
    scene_t.wait_settled();
    scene_t.expect(&find::text("MemoHome"), exists());
    scene_t.finish();

    // --- 3. NavigationBlockerState unregisters on Drop when mount unwinds ---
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

    let panic_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let ph = Rc::clone(&panic_handle);
    let trigger_panic_child = Rc::new(Cell::new(true));
    let tpc = Rc::clone(&trigger_panic_child);
    let unwind_router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *ph.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => Text::new("Home").boxed(),
            AppRoute::Article { .. } if tpc.get() => {
                // Mounts NavigationBlocker (create_state registers blocker)
                // followed by a panicking sibling in the same Row.
                Row::new((
                    NavigationBlocker::<AppRoute>::new(Text::new("B")).when(true),
                    PanicInBuild { arm: true },
                ))
                .boxed()
            }
            _ => Text::new("Recovered").boxed(),
        }
    });
    let mut unwind_laid = mount_sized(unwind_router, 400.0, 400.0);
    settle(&mut unwind_laid);
    let ur = panic_handle.borrow().clone().expect("unwind router");
    assert_eq!(ur.push(AppRoute::Article { id: 1 }), Ok(()));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        unwind_laid.pump_for(FRAME);
    }));
    trigger_panic_child.set(false);
    // If NavigationBlocker leaked on unwind, pushing another route would return
    // Err(RouterError::Blocked).
    assert_eq!(
        ur.push(AppRoute::Article { id: 2 }),
        Ok(()),
        "blocker dropped during mount unwind must be unregistered"
    );

    // --- 4. Local InheritedThemeCapture on shell page reaches Outlet popups ---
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
            // Shell page mounts a local AccentTheme(42) around its Outlet.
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
    let vsync = Vsync::new();
    let mut outlet_laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), root_themed),
        tight(400.0, 400.0),
        vsync,
    );
    settle(&mut outlet_laid);
    let page_in_outlet = inner_page.borrow().clone().expect("inner page handle");
    let seen_token = Rc::new(Cell::new(AccentToken(0)));
    let st = Rc::clone(&seen_token);
    let (popup1_handle, popup1_result) = page_in_outlet
        .push_popup_with_handle(PopupRoute::<u32>::new(move |ctx, _, _| {
            st.set(AccentTheme::of(ctx));
            Text::new("Popup 1").boxed()
        }))
        .expect("push popup 1");
    settle(&mut outlet_laid);
    assert_eq!(
        seen_token.get(),
        AccentToken(42),
        "popup opened from inside Outlet must inherit shell page's local theme"
    );

    // --- 5. PageHandle::{push_popup_with_handle, dismiss, dismiss_with} ---
    let (popup2_handle, popup2_result) = page_in_outlet
        .push_popup_with_handle(PopupRoute::<()>::new(|_, _, _| {
            Text::new("Popup 2").boxed()
        }))
        .expect("push popup 2");
    settle(&mut outlet_laid);

    // Wrong result type is refused with PageError::ResultType without closing popup 1.
    assert!(matches!(
        popup1_handle.dismiss_with("wrong_type"),
        Err(PageError::ResultType { .. })
    ));
    // Dismiss covered popup 1 by handle with its typed result while popup 2 stays open.
    assert_eq!(popup1_handle.dismiss_with(77_u32), Ok(true));
    settle(&mut outlet_laid);
    assert_eq!(popup1_result.try_take(), Some(Some(77_u32)));
    assert_eq!(popup2_result.try_take(), None, "popup 2 stays open");
    // Dismissing already-dismissed popup 1 reports PageError::Gone.
    assert_eq!(popup1_handle.dismiss(), Err(PageError::Gone));
    // Dismiss top popup 2 via dismiss() (completes its result with `None`).
    assert_eq!(popup2_handle.dismiss(), Ok(true));
    settle(&mut outlet_laid);
    assert_eq!(popup2_result.try_take(), Some(None));
    assert_eq!(popup2_handle.dismiss(), Err(PageError::Gone));

    // --- 6. RouteLink exposes focusable semantics and declines Space ---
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
                    .mode(flui_widgets::LinkMode::Push)
                    .boxed(),
                _ => Text::new("Article 5").boxed(),
            }
        }))
        .shortcut(SingleActivator::character(" "), ActivateIntent),
    )
    .action::<ActivateIntent>(OuterActivate(oa));

    let mut link_t = Tester::mount_in(
        DefaultFocusTraversal::new(link_app),
        TestWindow::new(WindowSpec::new(400, 400)),
    );
    link_t.wait_settled();
    // Focus the link via Tab: verify its semantics node reports focused
    // (proving Focus semantics were not suppressed), then press Space and
    // confirm neither the link nor the enclosing OuterActivate fires.
    link_t.press_keys(&["Tab"]);
    link_t.wait_settled();
    link_t.expect(&find::role(Role::Link).all().nth(0), focused());
    link_t.press_keys(&[" "]);
    link_t.wait_settled();
    let lr = link_router_handle.borrow().clone().expect("link router");
    assert_eq!(
        lr.stack(),
        vec![AppRoute::Home],
        "Space must not activate RouteLink"
    );
    assert!(
        !outer_activated.get(),
        "RouteLink must decline ActivateIntent so Space does not bubble to outer control"
    );
    link_t.finish();
}
