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
use flui_widgets::{AnimatedBuilder, Focus, Offstage, Row, SizedBox, Visibility};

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
fn back_pops_the_router_touched_last_then_the_outer_page() {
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

#[test]
fn the_router_that_holds_the_focus_takes_the_back_first() {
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
}

/// How a test hides the Router it builds.
#[derive(Clone, Copy, Debug)]
enum Hiding {
    Offstage,
    Visibility,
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
fn a_router_kept_offstage_takes_no_back_until_shown() {
    a_hidden_router_takes_no_back_until_shown(Hiding::Offstage);
}

#[test]
fn a_router_visibility_hides_takes_no_back_until_shown() {
    a_hidden_router_takes_no_back_until_shown(Hiding::Visibility);
}
