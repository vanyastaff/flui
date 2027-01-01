//! A presentation's one Back root and the descent from it (ADR-0443 §3),
//! as the platform reports it: a system Back reaches the Router that owns the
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
use flui_interaction::focus::FocusNode;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::navigation::{NavigationIntent, NavigationOp, RoutePath};
use flui_widgets::prelude::*;
use flui_widgets::{
    AnimatedBuilder, CustomScrollView, Focus, IndexedStack, Offstage, Restore, Row, SizedBox,
    SliverToBoxAdapter, SliverVisibility, Visibility, WidgetsApp,
};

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

/// `view` in a window of `width` by `height`, at rest.
fn mount(view: impl IntoView, width: u32, height: u32) -> Tester {
    let window = TestWindow::new(WindowSpec::new(width, height));
    let mut t = Tester::mount_in(view, window);
    settle(&mut t);
    t
}

fn settle(t: &mut Tester) {
    let _ = t.settle();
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

fn tap(t: &mut Tester, x: f64, y: f64) {
    t.perform(&tap_at(LogicalPoint::new(x, y)));
    settle(t);
}

#[test]
fn back_without_focus_enters_the_last_activated_local_router() {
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
    let mut t = mount(app, 600, 400);
    assert!(
        !t.platform().system_back(),
        "no Router can pop: the Back leaves the application"
    );

    // The page a push opens takes the focus, so the Router pushed last
    // takes the Back.
    push(&left, SideRoute::Second);
    settle(&mut t);
    push(&right, SideRoute::Second);
    settle(&mut t);
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&left), [SideRoute::First, SideRoute::Second]);
    assert_eq!(stack(&right), [SideRoute::First]);

    // With the focus outside both, the one a pointer touched last takes it.
    push(&right, SideRoute::Second);
    settle(&mut t);
    let _ = field.request_focus();
    settle(&mut t);
    tap(&mut t, 100.0, 200.0);
    assert!(
        t.platform().system_back(),
        "the left Router was touched last"
    );
    settle(&mut t);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);

    // A Router with nothing to pop is passed over for the next.
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&right), [SideRoute::First]);

    // With neither able to pop, the outer Router pops its own page.
    let about = NavigationIntent::new(NavigationOp::Push(
        RoutePath::parse("/about").expect("a valid location"),
    ));
    assert_eq!(t.platform().navigate(about), Ok(()));
    settle(&mut t);
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&outer), [AppRoute::Home]);
    assert!(!t.platform().system_back());
    t.finish();
}

/// A page keeps which of its Routers was touched last while another page
/// covers it.
#[test]
fn a_page_uncovered_sends_back_where_it_went_before() {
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
    let mut t = mount(app, 600, 400);
    tap(&mut t, 100.0, 200.0);

    push(&outer, AppRoute::About);
    settle(&mut t);
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&outer), [AppRoute::Home]);

    let _ = field.request_focus();
    settle(&mut t);
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&left), [SideRoute::First], "touched last");
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);
    t.finish();
}

#[test]
fn back_enters_the_focused_local_router_of_two() {
    let outer = Captured::<AppRoute>::default();
    let left = Captured::<SideRoute>::default();
    let right = Captured::<SideRoute>::default();
    let app = {
        let (left, right) = (Rc::clone(&left), Rc::clone(&right));
        app(&outer, move || {
            Row::new(vec![side(&left, true), side(&right, false)]).boxed()
        })
    };
    let mut t = mount(app, 400, 400);
    push(&right, SideRoute::Second);
    push(&left, SideRoute::Second);
    settle(&mut t);
    // The right Router is touched last, but the focus is in the left one's
    // page, which took it with `autofocus`.
    tap(&mut t, 300.0, 200.0);

    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);

    // A `NavigationOp::Pop` takes the same descent as a system Back.
    push(&left, SideRoute::Second);
    settle(&mut t);
    let pop = NavigationIntent::new(NavigationOp::Pop);
    assert_eq!(t.platform().navigate(pop), Ok(()));
    settle(&mut t);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);
    t.finish();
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
    let mut t = mount(app, 400, 400);
    push(&inner, SideRoute::Second);
    settle(&mut t);
    assert!(t.platform().handles_back(), "{hiding:?}");

    shown.set(false);
    toggle.notify_listeners();
    settle(&mut t);
    assert!(
        !t.platform().handles_back(),
        "{hiding:?}: a hidden Router is not asked"
    );
    assert!(!t.platform().system_back(), "{hiding:?}");
    assert_eq!(
        stack(&inner),
        [SideRoute::First, SideRoute::Second],
        "{hiding:?}"
    );

    shown.set(true);
    toggle.notify_listeners();
    settle(&mut t);
    assert!(t.platform().system_back(), "{hiding:?}: shown again");
    settle(&mut t);
    assert_eq!(stack(&inner), [SideRoute::First], "{hiding:?}");
    t.finish();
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
    let mut t = mount(app, 600, 400);
    let _ = field.request_focus();
    settle(&mut t);

    // A tap stamps the right Router; selecting the tab then stamps the left
    // one after it.
    tap(&mut t, 300.0, 200.0);
    selected.set(true);
    toggle.notify_listeners();
    settle(&mut t);
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&left), [SideRoute::First]);
    assert_eq!(stack(&right), [SideRoute::First, SideRoute::Second]);
    t.finish();
}

#[test]
fn a_home_navigator_moved_by_the_app_builder_stays_the_back_root() {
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
    let mut t = mount(app, 400, 400);

    wide.set(true);
    toggle.notify_listeners();
    settle(&mut t);
    push(&inner, SideRoute::Second);
    settle(&mut t);
    assert!(t.platform().handles_back());
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&inner), [SideRoute::First]);
    t.finish();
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
    let mut t = mount(app, 600, 400);
    let _ = field.request_focus();
    settle(&mut t);

    // Tree order is mount order: the right Router mounted last.
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&left), [SideRoute::First, SideRoute::Second]);
    assert_eq!(stack(&right), [SideRoute::First]);
    t.finish();
}

#[test]
fn a_home_app_takes_back_through_its_root_navigator() {
    let inner = Captured::<SideRoute>::default();
    let app = WidgetsApp::new(side(&inner, false));
    let mut t = mount(app, 400, 400);
    assert!(!t.platform().handles_back());

    push(&inner, SideRoute::Second);
    settle(&mut t);
    assert!(t.platform().handles_back());
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&inner), [SideRoute::First]);
    assert!(
        !t.platform().system_back(),
        "the home page is the last: the Back leaves the application"
    );
    t.finish();
}

#[test]
fn a_second_back_root_waits_until_the_first_leaves() {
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
    let mut t = mount(app, 400, 400);
    push(&first, AppRoute::About);
    push(&second, AppRoute::About);
    settle(&mut t);

    assert!(t.platform().system_back(), "the first root takes the Back");
    settle(&mut t);
    assert_eq!(stack(&first), [AppRoute::Home]);
    assert_eq!(stack(&second), [AppRoute::Home, AppRoute::About]);
    assert!(
        !t.platform().system_back(),
        "the second root waits while the first is mounted"
    );

    both.set(false);
    toggle.notify_listeners();
    settle(&mut t);
    assert!(t.platform().system_back(), "the second root took over");
    settle(&mut t);
    assert_eq!(stack(&second), [AppRoute::Home]);
    t.finish();
}

#[test]
fn a_home_navigator_outliving_a_global_keyed_layout_keeps_its_pages_and_back() {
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
                        KeyedChild {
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
    let mut t = mount(app, 400, 400);

    wide.set(true);
    toggle.notify_listeners();
    settle(&mut t);
    push(&inner, SideRoute::Second);
    settle(&mut t);
    assert!(t.platform().handles_back());
    assert!(t.platform().system_back());
    settle(&mut t);
    assert_eq!(stack(&inner), [SideRoute::First]);
    t.finish();
}

/// Its child, under a global key.
#[derive(Clone, StatelessView)]
struct KeyedChild {
    #[view(key)]
    key: flui_view::GlobalKey<()>,
    child: BoxedView,
}

impl StatelessView for KeyedChild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// Where the author keeps the animations of a hidden Router going, a page popped
/// in it runs its exit to the end.
#[test]
fn a_hidden_router_whose_animations_go_on_runs_its_transitions() {
    let shown = Rc::new(Cell::new(true));
    let toggle = Rc::new(ChangeNotifier::new());
    let inner = Captured::<SideRoute>::default();
    let page = Rc::new(());
    let router = {
        let (inner, page) = (Rc::clone(&inner), Rc::clone(&page));
        move || {
            let (inner, page) = (Rc::clone(&inner), Rc::clone(&page));
            Router::new(
                SideRoute::First,
                move |route: &SideRoute, ctx: &dyn BuildContext| {
                    *inner.borrow_mut() = Router::<SideRoute>::of(ctx).ok();
                    let held = (*route == SideRoute::Second).then(|| Rc::clone(&page));
                    AnimatedBuilder::new(
                        Rc::new(ChangeNotifier::new()) as Rc<dyn flui_foundation::Listenable>,
                        move || {
                            assert!(held.as_ref().is_none_or(|held| Rc::strong_count(held) > 1));
                            SizedBox::new(10.0, 10.0).boxed()
                        },
                    )
                    .boxed()
                },
            )
        }
    };
    let view = {
        let (shown, toggle) = (Rc::clone(&shown), Rc::clone(&toggle));
        AnimatedBuilder::new(toggle as Rc<dyn flui_foundation::Listenable>, move || {
            Offstage::new()
                .offstage(!shown.get())
                .child(router())
                .boxed()
        })
    };
    let mut t = mount(view, 400, 400);
    let free = Rc::strong_count(&page);
    push(&inner, SideRoute::Second);
    settle(&mut t);
    assert!(Rc::strong_count(&page) > free, "the page is mounted");

    let router = inner.borrow().clone().expect("the Router built a page");
    router.pop().expect("an edit");
    shown.set(false);
    toggle.notify_listeners();
    for _ in 0..3 {
        t.pump_for(Duration::from_millis(16));
    }
    assert!(Rc::strong_count(&page) > free, "its exit goes on");
    settle(&mut t);
    assert_eq!(Rc::strong_count(&page), free);
    t.finish();
}
