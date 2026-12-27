//! A presentation's one Back root and the descent from it (ADR-0443 §3),
//! through a headless host: a system Back reaches the Router that owns the
//! URL, which asks the Routers built in its top page before it pops its own.
//!
//! # Scenarios
//!
//! Two Routers side by side in the outer Router's page: the one a pointer
//! touched last takes the Back, the one that holds the focus takes it first
//! whatever was touched, and with neither able to pop the outer Router pops
//! its own page. A Router kept offstage or hidden by `Visibility` takes no
//! Back until it is shown again, and the window's `handles_back` answers the
//! same descent.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ChangeNotifier;
use flui_foundation::geometry::Offset;
use flui_interaction::focus::FocusNode;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::replay::PointerScript;
use flui_view::navigation::{NavigationIntent, NavigationOp, RoutePath};
use flui_widgets::prelude::*;
use flui_widgets::{
    AnimatedBuilder, CustomScrollView, Focus, IndexedStack, Offstage, Restore, Row, SizedBox,
    SliverToBoxAdapter, SliverVisibility, Visibility, WidgetsApp,
};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/about")]
    About,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SideRoute {
    #[route("/")]
    First,
    #[route("/second")]
    Second,
}

/// The handle of a Router, captured from the pages it builds.
type Captured<R> = Rc<RefCell<Option<RouterHandle<R>>>>;

fn settle(host: &mut HeadlessHost) {
    for _ in 0..10 {
        let _ = host.pump(FRAME);
    }
}

fn stack<R: Routable>(captured: &Captured<R>) -> Vec<R> {
    captured
        .borrow()
        .as_ref()
        .expect("the Router built a page")
        .stack()
}

fn push<R: Routable>(captured: &Captured<R>, route: R) {
    let handle = captured.borrow().clone().expect("the Router built a page");
    handle.push(route).expect("the Router takes the push");
}

/// A Router built in a page, 200 by 400, whose `Second` page holds an
/// autofocused node when `focus_second` is set.
fn side(captured: &Captured<SideRoute>, focus_second: bool) -> BoxedView {
    let captured = Rc::clone(captured);
    let router = Router::new(
        SideRoute::First,
        move |route: &SideRoute, ctx: &dyn BuildContext| {
            *captured.borrow_mut() = Router::<SideRoute>::of(ctx).ok();
            let page = SizedBox::new(200.0, 400.0).boxed();
            match route {
                SideRoute::Second if focus_second => Focus::new(page).autofocus(true).boxed(),
                _ => page,
            }
        },
    );
    SizedBox::new(200.0, 400.0).child(router).boxed()
}

/// The URL-owning Router whose `Home` page is `home`.
fn app(outer: &Captured<AppRoute>, home: impl Fn() -> BoxedView + 'static) -> Router<AppRoute> {
    let outer = Rc::clone(outer);
    Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            *outer.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::Home => home(),
                AppRoute::About => SizedBox::new(10.0, 10.0).boxed(),
            }
        },
    )
}

fn tap(host: &mut HeadlessHost, x: f64, y: f64) {
    host.run_script(&PointerScript::tap(Offset::new(x, y)));
    settle(host);
}

#[test]
fn back_without_focus_enters_the_last_activated_local_router() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(600, 400));
    let window = host.primary_window();
    let outer = Captured::<AppRoute>::default();
    let left = Captured::<SideRoute>::default();
    let right = Captured::<SideRoute>::default();
    // A node of the outer page, beside both Routers: with the focus there,
    // neither Router holds it and activation orders them.
    let field = FocusNode::new();
    let app = {
        let (left, right, field) = (Rc::clone(&left), Rc::clone(&right), Rc::clone(&field));
        app(&outer, move || {
            let field = Focus::new(SizedBox::new(200.0, 400.0))
                .focus_node(Rc::clone(&field))
                .boxed();
            Row::new(vec![side(&left, false), side(&right, false), field]).boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    assert!(
        !host.simulate_system_back(window),
        "no Router can pop: the Back leaves the application"
    );

    // The page a push opens takes the focus, so the Router pushed last
    // takes the Back.
    push(&left, SideRoute::Second);
    settle(&mut host);
    push(&right, SideRoute::Second);
    settle(&mut host);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&left), [SideRoute::First, SideRoute::Second]);
    assert_eq!(stack(&right), [SideRoute::First]);

    // With the focus outside both, the one a pointer touched last takes it.
    push(&right, SideRoute::Second);
    settle(&mut host);
    let _ = field.request_focus();
    settle(&mut host);
    tap(&mut host, 100.0, 200.0);
    assert!(
        host.simulate_system_back(window),
        "the left Router was touched last"
    );
    settle(&mut host);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);

    // A Router with nothing to pop is passed over for the next.
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&right), [SideRoute::First]);

    // With neither able to pop, the outer Router pops its own page.
    let about = NavigationIntent::new(NavigationOp::Push(
        RoutePath::parse("/about").expect("a valid location"),
    ));
    assert_eq!(host.navigate(window, about), Ok(()));
    settle(&mut host);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&outer), [AppRoute::Home]);
    assert!(!host.simulate_system_back(window));
}

/// A page keeps which of its Routers was touched last while another page
/// covers it.
#[test]
fn a_page_uncovered_sends_back_where_it_went_before() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(600, 400));
    let window = host.primary_window();
    let outer = Captured::<AppRoute>::default();
    let left = Captured::<SideRoute>::default();
    let right = Captured::<SideRoute>::default();
    let field = FocusNode::new();
    let app = {
        let (left, right, field) = (Rc::clone(&left), Rc::clone(&right), Rc::clone(&field));
        app(&outer, move || {
            let field = Focus::new(SizedBox::new(200.0, 400.0))
                .focus_node(Rc::clone(&field))
                .boxed();
            Row::new(vec![side_on_second(&left), side_on_second(&right), field]).boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    tap(&mut host, 100.0, 200.0);

    push(&outer, AppRoute::About);
    settle(&mut host);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&outer), [AppRoute::Home]);

    let _ = field.request_focus();
    settle(&mut host);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&left), [SideRoute::First], "touched last");
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);
}

#[test]
fn back_enters_the_focused_local_router_of_two() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let outer = Captured::<AppRoute>::default();
    let left = Captured::<SideRoute>::default();
    let right = Captured::<SideRoute>::default();
    let app = {
        let (left, right) = (Rc::clone(&left), Rc::clone(&right));
        app(&outer, move || {
            Row::new(vec![side(&left, true), side(&right, false)]).boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    push(&right, SideRoute::Second);
    push(&left, SideRoute::Second);
    settle(&mut host);
    // The right Router is touched last, but the focus is in the left one's
    // page, which took it with `autofocus`.
    tap(&mut host, 300.0, 200.0);

    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);

    // A `NavigationOp::Pop` takes the same descent as a system Back.
    push(&left, SideRoute::Second);
    settle(&mut host);
    let pop = NavigationIntent::new(NavigationOp::Pop);
    assert_eq!(host.navigate(window, pop), Ok(()));
    settle(&mut host);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);
}

/// How a test hides the Router it builds.
#[derive(Clone, Copy, Debug)]
enum Hiding {
    Offstage,
    Visibility,
    IndexedStack,
    /// In a scroll view, taking no extent.
    Sliver,
    /// In a scroll view, its place kept.
    SizedSliver,
}

fn a_hidden_router_takes_no_back_until_shown(hiding: Hiding) {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let outer = Captured::<AppRoute>::default();
    let inner = Captured::<SideRoute>::default();
    let shown = Rc::new(Cell::new(true));
    let toggle = Rc::new(ChangeNotifier::new());
    let app = {
        let inner = Rc::clone(&inner);
        let shown = Rc::clone(&shown);
        let toggle = Rc::clone(&toggle);
        app(&outer, move || {
            let inner = Rc::clone(&inner);
            let shown = Rc::clone(&shown);
            AnimatedBuilder::new(
                Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
                move || match hiding {
                    Hiding::Offstage => Offstage::new()
                        .offstage(!shown.get())
                        .child(side(&inner, false))
                        .boxed(),
                    Hiding::Visibility => Visibility::new(side(&inner, false))
                        .visible(shown.get())
                        .maintain_state(true)
                        .maintain_animation(true)
                        .maintain_size(true)
                        .boxed(),
                    Hiding::IndexedStack => IndexedStack::new(vec![
                        side(&inner, false),
                        SizedBox::new(10.0, 10.0).boxed(),
                    ])
                    .index(Some(usize::from(!shown.get())))
                    .boxed(),
                    Hiding::Sliver | Hiding::SizedSliver => {
                        let sized = matches!(hiding, Hiding::SizedSliver);
                        CustomScrollView::new((SliverVisibility::new(
                            SliverToBoxAdapter::new().child(side(&inner, false)),
                        )
                        .visible(shown.get())
                        .maintain_state(true)
                        .maintain_animation(sized)
                        .maintain_size(sized)
                        .boxed(),))
                        .boxed()
                    }
                },
            )
            .boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    push(&inner, SideRoute::Second);
    settle(&mut host);
    assert!(
        host.window().system_navigation_state().handles_back,
        "{hiding:?}"
    );

    shown.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(
        !host.window().system_navigation_state().handles_back,
        "{hiding:?}: a hidden Router is not asked"
    );
    assert!(!host.simulate_system_back(window), "{hiding:?}");
    assert_eq!(
        stack(&inner),
        [SideRoute::First, SideRoute::Second],
        "{hiding:?}"
    );

    shown.set(true);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(host.simulate_system_back(window), "{hiding:?}: shown again");
    settle(&mut host);
    assert_eq!(stack(&inner), [SideRoute::First], "{hiding:?}");
}

#[test]
fn back_never_enters_a_local_router_kept_offstage() {
    a_hidden_router_takes_no_back_until_shown(Hiding::Offstage);
}

#[test]
fn back_never_enters_a_local_router_visibility_hides() {
    a_hidden_router_takes_no_back_until_shown(Hiding::Visibility);
}

#[test]
fn back_never_enters_a_local_router_a_scroll_view_hides() {
    a_hidden_router_takes_no_back_until_shown(Hiding::Sliver);
    a_hidden_router_takes_no_back_until_shown(Hiding::SizedSliver);
}

#[test]
fn back_never_enters_a_local_router_in_an_unselected_tab() {
    a_hidden_router_takes_no_back_until_shown(Hiding::IndexedStack);
}

#[test]
fn selecting_a_tab_activates_its_local_router() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(600, 400));
    let window = host.primary_window();
    let outer = Captured::<AppRoute>::default();
    let left = Captured::<SideRoute>::default();
    let right = Captured::<SideRoute>::default();
    let selected = Rc::new(Cell::new(false));
    let toggle = Rc::new(ChangeNotifier::new());
    let field = FocusNode::new();
    let app = {
        let (left, right, field) = (Rc::clone(&left), Rc::clone(&right), Rc::clone(&field));
        let (selected, toggle) = (Rc::clone(&selected), Rc::clone(&toggle));
        app(&outer, move || {
            let (left, right, field) = (Rc::clone(&left), Rc::clone(&right), Rc::clone(&field));
            let selected = Rc::clone(&selected);
            AnimatedBuilder::new(
                Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
                move || {
                    // The left Router mounts first, in a tab not selected;
                    // the right one mounts after it, shown.
                    let tabs = IndexedStack::new(vec![
                        side_on_second(&left),
                        SizedBox::new(10.0, 10.0).boxed(),
                    ])
                    .index(Some(usize::from(!selected.get())))
                    .boxed();
                    let field = Focus::new(SizedBox::new(200.0, 400.0))
                        .focus_node(Rc::clone(&field))
                        .boxed();
                    Row::new(vec![tabs, side_on_second(&right), field]).boxed()
                },
            )
            .boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    let _ = field.request_focus();
    settle(&mut host);

    // A tap stamps the right Router; selecting the tab then stamps the left
    // one after it.
    tap(&mut host, 300.0, 200.0);
    selected.set(true);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);
}

#[test]
fn a_home_navigator_moved_by_the_app_builder_stays_the_back_root() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let inner = Captured::<SideRoute>::default();
    let wide = Rc::new(Cell::new(false));
    let toggle = Rc::new(ChangeNotifier::new());
    let app = {
        let (wide, toggle) = (Rc::clone(&wide), Rc::clone(&toggle));
        WidgetsApp::new(side(&inner, false)).builder(move |_ctx, child| {
            let child = child.expect("the home page");
            let wide = Rc::clone(&wide);
            AnimatedBuilder::new(
                Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
                move || {
                    // Unkeyed and matched at neither end, so the sidebar
                    // swapping sides moves the home navigator to a new
                    // element over the same handle; the old one is disposed
                    // before the new one mounts.
                    let side = SizedBox::new(10.0, 10.0).boxed();
                    let row = if wide.get() {
                        vec![side, child.clone()]
                    } else {
                        vec![child.clone(), side]
                    };
                    Row::new(row).boxed()
                },
            )
            .boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);

    wide.set(true);
    toggle.notify_listeners();
    settle(&mut host);
    push(&inner, SideRoute::Second);
    settle(&mut host);
    assert!(host.window().system_navigation_state().handles_back);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&inner), [SideRoute::First]);
}

/// A Router built in a page that opens on `First` under `Second`.
fn side_on_second(captured: &Captured<SideRoute>) -> BoxedView {
    let captured = Rc::clone(captured);
    let router = Router::new(
        SideRoute::First,
        move |_route: &SideRoute, ctx: &dyn BuildContext| {
            *captured.borrow_mut() = Router::<SideRoute>::of(ctx).ok();
            SizedBox::new(200.0, 400.0).boxed()
        },
    )
    .restore(Restore::new(vec![SideRoute::First, SideRoute::Second]));
    SizedBox::new(200.0, 400.0).child(router).boxed()
}

#[test]
fn back_before_any_activation_enters_the_last_mounted_local_router() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(600, 400));
    let window = host.primary_window();
    let outer = Captured::<AppRoute>::default();
    let left = Captured::<SideRoute>::default();
    let right = Captured::<SideRoute>::default();
    let field = FocusNode::new();
    let app = {
        let (left, right, field) = (Rc::clone(&left), Rc::clone(&right), Rc::clone(&field));
        app(&outer, move || {
            let field = Focus::new(SizedBox::new(200.0, 400.0))
                .focus_node(Rc::clone(&field))
                .boxed();
            Row::new(vec![side_on_second(&left), side_on_second(&right), field]).boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    let _ = field.request_focus();
    settle(&mut host);

    // Tree order is mount order: the right Router mounted last.
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&left), [SideRoute::First, SideRoute::Second]);
    assert_eq!(stack(&right), [SideRoute::First]);
}

#[test]
fn a_home_app_takes_back_through_its_root_navigator() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let inner = Captured::<SideRoute>::default();
    let app = WidgetsApp::new(side(&inner, false));
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    assert!(!host.window().system_navigation_state().handles_back);

    push(&inner, SideRoute::Second);
    settle(&mut host);
    assert!(host.window().system_navigation_state().handles_back);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&inner), [SideRoute::First]);
    assert!(
        !host.simulate_system_back(window),
        "the home page is the last: the Back leaves the application"
    );
}

#[test]
fn a_second_back_root_waits_until_the_first_leaves() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let first = Captured::<AppRoute>::default();
    let second = Captured::<AppRoute>::default();
    let both = Rc::new(Cell::new(true));
    let toggle = Rc::new(ChangeNotifier::new());
    let app = {
        let (first, second, both) = (Rc::clone(&first), Rc::clone(&second), Rc::clone(&both));
        AnimatedBuilder::new(
            Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
            move || {
                // The first slot stays in the row when its Router leaves, so
                // the second Router keeps its element.
                let first_slot = if both.get() {
                    SizedBox::new(200.0, 400.0)
                        .child(app(&first, || SizedBox::new(10.0, 10.0).boxed()))
                        .boxed()
                } else {
                    SizedBox::new(200.0, 400.0).boxed()
                };
                let second_slot = SizedBox::new(200.0, 400.0)
                    .child(app(&second, || SizedBox::new(10.0, 10.0).boxed()))
                    .boxed();
                Row::new(vec![first_slot, second_slot]).boxed()
            },
        )
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);
    push(&first, AppRoute::About);
    push(&second, AppRoute::About);
    settle(&mut host);

    assert!(
        host.simulate_system_back(window),
        "the first root takes the Back"
    );
    settle(&mut host);
    assert_eq!(stack(&first), [AppRoute::Home]);
    assert_eq!(stack(&second), [AppRoute::Home, AppRoute::About]);
    assert!(
        !host.simulate_system_back(window),
        "the second root waits while the first is mounted"
    );

    both.set(false);
    toggle.notify_listeners();
    settle(&mut host);
    assert!(
        host.simulate_system_back(window),
        "the second root took over"
    );
    settle(&mut host);
    assert_eq!(stack(&second), [AppRoute::Home]);
}

#[test]
fn a_home_navigator_outliving_a_global_keyed_layout_keeps_its_pages_and_back() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let window = host.primary_window();
    let inner = Captured::<SideRoute>::default();
    let wide = Rc::new(Cell::new(false));
    let toggle = Rc::new(ChangeNotifier::new());
    let app = {
        let (wide, toggle) = (Rc::clone(&wide), Rc::clone(&toggle));
        let key = flui_view::GlobalKey::<()>::new();
        WidgetsApp::new(side(&inner, false)).builder(move |_ctx, child| {
            let child = child.expect("the home page");
            let (wide, key) = (Rc::clone(&wide), key.clone());
            AnimatedBuilder::new(
                Rc::clone(&toggle) as Rc<dyn flui_foundation::Listenable>,
                move || {
                    // The narrow layout sits under a global key, so when it
                    // leaves, its elements wait in the inactive list and are
                    // disposed at the end of the frame, after the home
                    // navigator's new element has mounted over the same
                    // handle.
                    if wide.get() {
                        child.clone()
                    } else {
                        Kept {
                            key: key.clone(),
                            child: Row::new(vec![child.clone()]).boxed(),
                        }
                        .boxed()
                    }
                },
            )
            .boxed()
        })
    };
    host.attach(&app).expect("a fresh window");
    settle(&mut host);

    wide.set(true);
    toggle.notify_listeners();
    settle(&mut host);
    push(&inner, SideRoute::Second);
    settle(&mut host);
    assert!(host.window().system_navigation_state().handles_back);
    assert!(host.simulate_system_back(window));
    settle(&mut host);
    assert_eq!(stack(&inner), [SideRoute::First]);
}

/// Its child, under a global key.
#[derive(Clone, StatelessView)]
struct Kept {
    #[view(key)]
    key: flui_view::GlobalKey<()>,
    child: BoxedView,
}

impl StatelessView for Kept {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}
