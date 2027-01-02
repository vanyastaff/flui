//! `AdaptiveRouterScene` over the strategies that show one stack as a single pane or a list with
//! its detail.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::trail::TRAIL_TARGET;
use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};
use flui_protocol::wire::Role;
use flui_testing::log_capture::{capture, disarm_interest_cache};
use flui_testing::scenario::find;
use flui_testing::scenario::matcher::{exists, gone, name};
use flui_widgets::prelude::*;
use flui_widgets::{
    AdaptiveRouterScene, DefaultFocusTraversal, ListDetailStrategy, Nested, Outlet, Restore,
    RouteLink, Scene, SceneStrategy, SinglePaneStrategy, Text,
};

use crate::common::article_routes::AppRoute;
use crate::common::settled_in_window;

const FRAME: Duration = Duration::from_millis(50);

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
    let mut t = settled_in_window(router, 400, 400);
    t.expect(&find::text("Detail 7"), exists());
    t.expect(&find::text("Mail List"), gone());

    // Resize live across the 600px breakpoint to 800px -> two-pane with 1:3 flex widths (200px /
    // 600px).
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

    let mut t = settled_in_window(DefaultFocusTraversal::new(router), 800, 400);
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
    let mut t = settled_in_window(scene_router, 400, 400);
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

    // A post-commit observer panic (`std::thread::panicking() == true` inside
    // `AnnounceOnExit::drop`) must still update `stack_signal` so subscribers reflect the committed
    // stack!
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
