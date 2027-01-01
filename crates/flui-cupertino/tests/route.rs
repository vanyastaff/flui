//! The iOS page slide end to end: a [`CupertinoApp::router`] on the window's
//! frame clock, a page pushed through its `Router`. Proves the slide the
//! app installs for its routes (ADR-0221): its geometry over the 500 ms
//! duration, its edge shadow, and its reduced-motion settle.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_cupertino::{CupertinoApp, CupertinoButton};
use flui_objects::{RenderAnimatedTransform, RenderDecoratedBox, Sliding};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::animation::{Curve, curves};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{BlurSigma, DrawOp};
use flui_sdk::rendering::layout::Mounted;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{ColoredBox, Routable, Router, RouterHandle, Text};
use flui_testing::frame::{DrawList, RenderGeometry};
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::{
    Headless, TestWindow, Tester, UnobservedWindow, WindowSpec, find, matcher,
};

/// `CupertinoRouteTransitionMixin.kTransitionDuration`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/route.dart:155`).
const TRANSITION: Duration = Duration::from_millis(500);

/// The colour of the pushed page, which tells its painting apart from the
/// black home page's.
const NEXT_PAGE: Color = Color::rgb(10, 20, 30);

#[derive(Routable, Clone, Debug, PartialEq)]
enum Screen {
    #[route("/")]
    Home,
    #[route("/next")]
    Next,
}

/// Where the home page leaves its router handle.
type RouterSlot = Rc<RefCell<Option<RouterHandle<Screen>>>>;

/// The home page: black, recording its router.
#[derive(Clone, StatelessView)]
struct Home(RouterSlot);

impl StatelessView for Home {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        *self.0.borrow_mut() = Router::<Screen>::of(ctx).ok();
        ColoredBox::new(Color::rgb(0, 0, 0))
    }
}

/// A `CupertinoApp` rooted in a Router whose `Next` page `next` builds, and
/// the slot its home page fills with the router's handle.
fn app(next: impl Fn() -> BoxedView + 'static) -> (impl View, RouterSlot) {
    let slot = RouterSlot::default();
    let home = Rc::clone(&slot);
    let router = Router::new(Screen::Home, move |screen: &Screen, _ctx| match screen {
        Screen::Home => Home(Rc::clone(&home)).boxed(),
        Screen::Next => next(),
    });
    (CupertinoApp::router(router), slot)
}

/// The phone-sized window every case runs in.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 800))
}

fn push_next(slot: &RouterSlot) {
    slot.borrow()
        .clone()
        .expect("the home page is mounted under the Router")
        .push(Screen::Next)
        .expect("the Router takes the push");
}

fn next_page() -> BoxedView {
    ColoredBox::new(NEXT_PAGE).into_view().boxed()
}

#[test]
fn cupertino_route_does_not_slide_under_reduced_motion() {
    use flui_sdk::animation::MotionPolicy;
    use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
    use flui_sdk::widgets::GestureDetector;
    use std::cell::Cell;
    let taps = Rc::new(Cell::new(0));
    let received = Rc::clone(&taps);
    let (app, slot) = app(move || {
        let received = Rc::clone(&received);
        GestureDetector::new()
            .on_tap(move |_| received.set(received.get() + 1))
            .child(ColoredBox::new(NEXT_PAGE))
            .boxed()
    });
    let root = MediaQuery::new(
        MediaQueryData {
            motion: MotionPolicy::Reduce,
            ..MediaQueryData::default()
        },
        app,
    );
    let mut t = Tester::mount_unobserved(root, window());
    push_next(&slot);
    // The Router places the page in the first frame, and the page takes
    // pointers from the next.
    t.pump();
    t.pump();
    let left_of_centre = LogicalPoint::new(20.0, 200.0);
    t.perform(&tap_at(left_of_centre));
    assert_eq!(
        taps.get(),
        1,
        "the pushed page is interactive at its final position once its run settles"
    );
    t.pump_for(TRANSITION / 2);
    t.perform(&tap_at(left_of_centre));
    assert_eq!(
        taps.get(),
        2,
        "the reduced-motion page keeps its settled hit geometry"
    );
    assert!(
        edge_shadows(&t.frame().draw_list()).is_empty(),
        "a page that does not move casts no edge shadow"
    );
    t.finish();
}

/// The sigma of every box shadow among `drawn`.
fn edge_shadows(drawn: &DrawList) -> Vec<f64> {
    drawn
        .iter()
        .filter_map(|command| match command.op {
            DrawOp::BoxShadow { sigma, .. } => Some(f64::from(sigma.get())),
            _ => None,
        })
        .collect()
}

/// While the page slides in it casts a shadow off its leading edge, grown in
/// part way at the midpoint; settled at either end it casts none.
///
/// Red-check: hand the primary slide the page without its
/// `DecoratedBoxTransition` (the midpoint frame paints no shadow).
/// ```diff
/// /crates/flui-widgets/src/navigator/parallax_transition.rs
/// -        let shadowed = DecoratedBoxTransition::new(Rc::new(edge_shadow), child);
/// +        let shadowed = child;
/// ```
#[test]
fn cupertino_route_casts_its_edge_shadow_only_while_moving() {
    let (app, slot) = app(next_page);
    let mut t = Tester::mount_unobserved(app, window());
    push_next(&slot);
    t.pump();
    assert!(
        edge_shadows(&t.frame().draw_list()).is_empty(),
        "the page waiting off screen casts no shadow"
    );

    t.pump_for(TRANSITION / 2);
    let shadows = edge_shadows(&t.frame().draw_list());
    assert_eq!(shadows.len(), 1, "the moving page casts one edge shadow");
    // The full shadow blurs over 12 logical pixels; it grows in from none. The margin is a
    // twentieth of a pixel of blur radius, so the full shadow's own sigma does not pass.
    let sigma = |blur_radius| {
        f64::from(
            BlurSigma::from_blur_radius(blur_radius)
                .expect("a finite radius has a sigma")
                .get(),
        )
    };
    assert!(
        shadows[0] > 0.0 && shadows[0] < sigma(11.95),
        "half way the shadow has grown part way in: sigma {} of {}",
        shadows[0],
        sigma(12.0)
    );

    drop(t.settle());
    assert!(
        edge_shadows(&t.frame().draw_list()).is_empty(),
        "the settled page casts no shadow"
    );
    t.finish();
}

/// The shared `ParallaxPageTransition` mounts two `SlideTransition`s for each
/// page: the **primary** (the page's own entrance, tweened `1.0 -> 0.0`) and
/// the **secondary** (the parallax a covering page applies). The pushed page
/// is the top of the stack, so its two come last in tree order, after the
/// home page's, the outer one first; nothing covers it, so its secondary
/// stays at `0`. Each one's horizontal fraction is read back from where what
/// it holds is laid out in the window, the next transition for the outer one
/// and the page's fill, the last decorated box, for the inner one, past the
/// transition's own left edge, over the transition's width. The primary is
/// whichever reads the larger `|dx|`.
fn pushed_primary_slide_dx(t: &mut Tester<Headless<UnobservedWindow>>) -> f64 {
    let mut frame = t.frame();
    let transitions = frame.render_all::<Mounted<RenderAnimatedTransform<Sliding>>>();
    assert_eq!(
        transitions.len(),
        4,
        "the home page and the pushed page each mount a primary and a secondary SlideTransition"
    );
    let page = *frame
        .render_all::<Mounted<RenderDecoratedBox>>()
        .last()
        .expect("the pushed page's fill is laid out");
    let placed = |geometry: &RenderGeometry| {
        geometry
            .rect()
            .expect("the transition and what it holds are laid out")
    };
    let (outer, inner) = (placed(&transitions[2]), placed(&transitions[3]));
    [(outer, inner.min.x), (inner, placed(&page).min.x)]
        .into_iter()
        .map(|(transition, held_at)| (held_at - transition.min.x) / transition.width())
        .fold(0.0_f64, |largest, dx| {
            if dx.abs() > largest.abs() {
                dx
            } else {
                largest
            }
        })
}

/// A page pushed under a `CupertinoApp` slides in from fully off the right
/// edge of the viewport to flush with it, over Flutter's 500ms
/// `kTransitionDuration` — not a jump cut, and not settled before the
/// duration elapses. The midpoint value is pinned against
/// `curves::FAST_EASE_IN_TO_SLOW_EASE_OUT`'s own math (the exact curve
/// `route.dart`'s `_setupAnimation` applies to the primary position), not a
/// loose "still mid-flight" range a plain linear interpolation would also
/// satisfy.
///
/// Red-check: install no `PageTransitions` in the app (no page slides), or
/// swap the entrance curve for a linear one (the midpoint reads `0.5`).
/// ```diff
/// src/app.rs
/// -        let app = PageTransitions::new(app)
/// -            .page(Rc::new(ParallaxPageTransition::new().barrier(PAGE_BARRIER)));
/// ```
/// ```diff
/// /crates/flui-widgets/src/navigator/parallax_transition.rs
/// -                    SharedCurve::new(curves::FAST_EASE_IN_TO_SLOW_EASE_OUT),
/// +                    SharedCurve::new(curves::LINEAR),
/// ```
#[test]
fn cupertino_app_slides_a_page_in_from_off_the_right_edge_over_500ms() {
    let (app, slot) = app(next_page);
    let mut t = Tester::mount_unobserved(app, window());
    push_next(&slot);
    t.pump();

    let start_dx = pushed_primary_slide_dx(&mut t);
    assert!(
        (start_dx - 1.0).abs() < 0.01,
        "the page must start fully off-screen to the right (dx == 1.0): {start_dx}"
    );

    // Halfway through the 500ms transition: still animating, not settled,
    // and at the exact value `FastEaseInToSlowEaseOut` (not linear) predicts.
    t.pump_for(TRANSITION / 2);
    let midpoint_dx = pushed_primary_slide_dx(&mut t);
    let curved_progress = curves::FAST_EASE_IN_TO_SLOW_EASE_OUT.transform(0.5);
    let expected_midpoint_dx = 1.0 - curved_progress;
    assert!(
        (midpoint_dx - expected_midpoint_dx).abs() < 0.01,
        "at raw progress 0.5, FastEaseInToSlowEaseOut.transform(0.5) = {curved_progress}, so \
         dx must read {expected_midpoint_dx} (1.0 - curved progress), not linear's 0.5: \
         got {midpoint_dx}"
    );
    assert!(
        (midpoint_dx - 0.5).abs() > 0.05,
        "sanity: the curved midpoint must be measurably different from a plain linear \
         interpolation's 0.5, or this assertion isn't actually distinguishing the two: \
         midpoint_dx={midpoint_dx}"
    );

    drop(t.settle());
    let settled_dx = pushed_primary_slide_dx(&mut t);
    assert!(
        settled_dx.abs() < 0.01,
        "the page must settle flush with the viewport's left edge (dx == 0.0) \
         once the transition completes: {settled_dx}"
    );
    t.finish();
}

/// The opacity of every translucent black fill among `drawn`: the barrier
/// under the pushed page. The home page is opaque black, so it is not among
/// them.
fn barrier_opacities(drawn: &DrawList) -> Vec<f32> {
    drawn
        .iter()
        .filter_map(|command| match command.op {
            DrawOp::Rect { ref paint, .. }
                if paint.color.with_opacity(1.0) == Color::rgb(0, 0, 0)
                    && paint.color.opacity() < 1.0 =>
            {
                Some(paint.color.opacity())
            }
            _ => None,
        })
        .collect()
}

/// While the pushed page slides over the home page, the home page dims under
/// it: `CupertinoPageRoute`'s barrier, `0x18000000`, faded in along the
/// route's entrance through `Curves.ease`. Before the push nothing dims it.
///
/// Red-check: give the app's transition no barrier (the midpoint frame paints
/// no translucent fill), or paint the barrier flat (the midpoint reads the
/// full `0x18`).
/// ```diff
/// src/app.rs
/// -            .page(Rc::new(ParallaxPageTransition::new().barrier(PAGE_BARRIER)));
/// +            .page(Rc::new(ParallaxPageTransition::new()));
/// ```
/// ```diff
/// /crates/flui-widgets/src/navigator/modal_route.rs
/// -            let progress = BARRIER_CURVE.transform(value);
/// +            let progress = 1.0;
/// ```
#[test]
fn cupertino_app_dims_the_page_below_while_the_next_slides_over_it() {
    let (app, slot) = app(next_page);
    let mut t = Tester::mount_unobserved(app, window());
    assert!(
        barrier_opacities(&t.frame().draw_list()).is_empty(),
        "nothing dims the home page before a push"
    );
    push_next(&slot);
    t.pump();
    t.pump_for(TRANSITION / 2);
    let full = f64::from(0x18_u8) / 255.0;
    let expected = full * curves::EASE.transform(0.5);
    let opacities = barrier_opacities(&t.frame().draw_list());
    assert_eq!(opacities.len(), 1, "one barrier under the sliding page");
    assert!(
        (f64::from(opacities[0]) - expected).abs() < 0.005,
        "half way the dim has faded in along Curves.ease to {expected}: {}",
        opacities[0]
    );
    t.finish();
}

/// A page pushed under a `CupertinoApp` pops on a drag from its leading edge,
/// as a `CupertinoPageRoute` does, and the Router's stack follows.
///
/// Red-check: take the back gesture from the transition (the drag reaches the
/// page and the Router stays on `Next`).
/// ```diff
/// /crates/flui-widgets/src/navigator/parallax_transition.rs
///      fn back_gesture(&self) -> bool {
/// -        true
/// +        false
/// ```
#[test]
fn cupertino_app_page_pops_on_an_edge_swipe() {
    let (app, slot) = app(next_page);
    let mut t = Tester::mount_unobserved(app, window());
    push_next(&slot);
    t.pump();
    drop(t.settle());
    let router = slot
        .borrow()
        .clone()
        .expect("the home page is mounted under the Router");
    assert_eq!(
        router.current(),
        Some(Screen::Next),
        "the pushed page settled"
    );

    // The drag starts on the window's leading edge, where no element's
    // centre is.
    let step = Duration::from_millis(16);
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(LogicalPoint::new(5.0, 400.0))
                    .down()
                    .move_to(LogicalPoint::new(105.0, 400.0), step)
                    .move_to(LogicalPoint::new(305.0, 400.0), step)
                    .up(),
            )
            .build(),
    );
    drop(t.settle());
    assert_eq!(
        router.current(),
        Some(Screen::Home),
        "a drag from the leading edge past half way pops the page"
    );
    assert!(
        barrier_opacities(&t.frame().draw_list()).is_empty(),
        "the popped page's barrier left with it"
    );
    t.finish();
}

/// The home page of the scenario below: a button that opens `Next`, which
/// shows its name.
#[derive(Clone, StatelessView)]
struct OpensNext;

impl StatelessView for OpensNext {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let router = Router::<Screen>::of(ctx).expect("BUG: the home page is under the Router");
        CupertinoButton::new(Text::new("Open next")).on_pressed(move |_ctx| {
            let _ = router.push(Screen::Next);
        })
    }
}

/// The edge swipe as an application's test writes it: mounted through the
/// `Tester`, the page opened with a tap and dismissed with a drag that starts
/// at the window's leading edge, where no element's centre is.
///
/// Red-check: take the back gesture from the transition (the drag reaches the
/// page and "Next page" stays on screen).
/// ```diff
/// /crates/flui-widgets/src/navigator/parallax_transition.rs
///      fn back_gesture(&self) -> bool {
/// -        true
/// +        false
/// ```
#[test]
fn cupertino_app_page_pops_on_an_edge_swipe_through_the_tester() {
    let router = Router::new(Screen::Home, |screen: &Screen, _ctx| match screen {
        Screen::Home => OpensNext.boxed(),
        Screen::Next => Text::new("Next page").boxed(),
    });
    let mut t = Tester::mount_in(CupertinoApp::router(router), window());
    t.tap(&find::button("Open next"));
    drop(t.settle());
    t.expect(&find::text("Next page"), matcher::exists());
    t.expect(&find::button("Open next").all(), matcher::count(0));

    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(LogicalPoint::new(5.0, 400.0))
                    .down()
                    .move_by(300.0, 0.0, Duration::from_millis(200))
                    .up(),
            )
            .build(),
    );
    drop(t.settle());

    t.expect(&find::text("Next page").all(), matcher::count(0));
    t.expect(&find::button("Open next"), matcher::exists());
    t.finish();
}

/// The swipe that takes a pushed page back is no finding, by the word its strip gives, and it leaves nothing on the page for
/// a reader to stop at. A card on the page that drags to the side has no other way of its own.
#[test]
fn the_back_swipe_of_a_page_is_no_finding_and_a_card_on_it_is() {
    use flui_protocol::audit::AuditRule;
    use flui_protocol::wire::Role;
    use flui_sdk::widgets::{Center, DragSlot, GestureDetector};
    use flui_testing::scenario::TestError;

    let router = Router::new(Screen::Home, |screen: &Screen, _ctx| match screen {
        Screen::Home => OpensNext.boxed(),
        Screen::Next => Center::new()
            .child(
                GestureDetector::new()
                    .drag(DragSlot::horizontal().on_update(|_, _| {}))
                    .child(Text::new("Card")),
            )
            .boxed(),
    });
    let mut t = Tester::mount_in(CupertinoApp::router(router), window());
    t.tap(&find::button("Open next"));
    drop(t.settle());

    let Err(TestError::AuditFailed { report, .. }) = t.try_audit(&[AuditRule::NoAlternative])
    else {
        panic!("the card is dragged and offers nothing");
    };
    let found: Vec<&str> = report
        .findings
        .iter()
        .map(|finding| finding.detail.as_str())
        .collect();
    assert!(
        matches!(*found, [one] if one.contains("\"Card\" takes a horizontal drag")),
        "the card alone is found, not the strip: {found:#?}"
    );

    t.expect(&find::role(Role::Group).all(), matcher::count(0));
    t.expect_finding(AuditRule::NoAlternative, "the card is what the page shows");
    t.finish();
}
