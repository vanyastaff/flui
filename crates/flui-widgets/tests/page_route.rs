//! Tests for [`PageRoute`] and [`PopupRoute`].
//!
//! # Scenarios
//!
//! `PageRoute` opacity and transition eligibility, `PopupRoute` opacity and
//! state maintenance, status-change handling, and the secondary animation.
//! Expected values are fixed by the documented contract, not by running this
//! code.
//!
//! Most rows drive the animation by hand through the temporary test-access
//! probe `RouteProbe::transition_handle()` (ADR-0083 §4). The separate entrance
//! and exit duration row uses public route configuration and submitted paint.

use flui_animation::{Animation, AnimationStatus};
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContext};
use flui_widgets::__test_access::{Navigator, NavigatorHandle, SimpleRoute};
use flui_widgets::__test_access::{
    NavigatorProbe as _, OverlayEntryProbe as _, RouteProbe as _, TransitionHandle,
};
use flui_widgets::SizedBox;
use flui_widgets::{PageRoute, RouteAnimation, RouteId};

use crate::common::harness::{Harness, mount};

fn leaf(_ctx: &dyn BuildContext, _a: &RouteAnimation, _s: &RouteAnimation) -> BoxedView {
    SizedBox::new(10.0, 10.0).into_view().boxed()
}

fn plain_page() -> SimpleRoute<i32> {
    SimpleRoute::new(|_ctx| SizedBox::new(10.0, 10.0).into_view().boxed())
}

/// A navigator with one non-animated route seeded, mounted and settled.
fn navigator_with_seed() -> (NavigatorHandle, Harness, RouteId) {
    let handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    handle.seed_initial(plain_page());
    let harness = mount(Navigator::new(handle.clone()));
    let bottom = handle.route_ids()[0];
    (handle, harness, bottom)
}

/// Run an entrance transition to completion, then settle the owner status bridge
/// and the overlay rebuild it schedules. `set_value(1.0)` fires `ForwardSettled`,
/// which is queued by the animation listener and drained from owner-local
/// `ModalScope` build; the resulting `OverlayEntry.opaque` write rebuilds the
/// overlay on the following tick.
fn complete_entrance(transition: &TransitionHandle, harness: &mut Harness) {
    let controller = transition.controller().expect("install created it");
    controller.set_value(1.0).expect("no build is running");
    assert_eq!(controller.status(), AnimationStatus::ForwardSettled);
    harness.tick();
    harness.tick();
}

// ============================================================================
// opaque
// ============================================================================

/// `PageRoute` is opaque: once the entrance transition
/// completes, the route below is dropped from the widget tree.
#[test]
pub(crate) fn page_route_occludes_the_route_below_once_its_transition_completes() {
    let (navigator, mut harness, bottom) = navigator_with_seed();
    let bottom_entry = navigator
        .entry_of(bottom)
        .expect("seeded route has an entry");

    let route = PageRoute::<i32>::new(leaf);
    let transition = route.transition_handle();
    let _result = navigator.push(route);
    harness.tick();

    let top = *navigator.route_ids().last().expect("pushed");
    assert!(
        !navigator.entry_of(top).expect("entry").opaque(),
        "a route mid-transition never occludes"
    );
    assert!(bottom_entry.is_mounted());

    complete_entrance(&transition, &mut harness);

    assert!(navigator.entry_of(top).expect("entry").opaque());
    assert!(
        !bottom_entry.is_mounted(),
        "the covered route has no maintain_state, so it left the tree"
    );
}

/// Public route configuration controls both directions of the submitted fade.
#[test]
pub(crate) fn page_route_paints_its_separate_entrance_and_exit_durations() {
    use std::{rc::Rc, time::Duration};

    use flui_animation::Vsync;
    use flui_layer::Layer;
    use flui_painting::{DrawOp, styling::Color};
    use flui_view::environment::VsyncScope;
    use flui_widgets::{ColoredBox, FadeTransition};

    fn painted_alpha(app: &crate::common::LaidOut) -> Option<f64> {
        let scene = app.layer_tree().expect("submitted page scene");
        let mut alpha = 1.0;
        let mut page_is_painted = false;
        for (_, node) in scene.iter() {
            match node.layer() {
                Layer::Opacity(layer) => alpha *= layer.alpha(),
                Layer::Picture(picture) => {
                    for command in picture.picture() {
                        if let DrawOp::Rect { rect, paint } = &command.op
                            && paint.color == Color::RED
                        {
                            assert!(rect.width() > 0.0 && rect.height() > 0.0);
                            page_is_painted = true;
                        }
                    }
                }
                _ => {}
            }
        }
        page_is_painted.then_some(alpha)
    }

    for (entrance, exit) in [(1000, 2000), (2000, 1000)] {
        let registry = Vsync::new();
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        navigator.seed_initial(plain_page());
        let mut app = crate::common::lay_out_animated(
            VsyncScope::new(registry.clone(), Navigator::new(navigator.clone())),
            crate::common::tight(200.0, 100.0),
            registry.clone(),
        );
        let _result = navigator.push(
            PageRoute::<i32>::new(|_, _, _| {
                ColoredBox::new(Color::RED)
                    .child(SizedBox::new(80.0, 40.0))
                    .into_view()
                    .boxed()
            })
            .transitions(|_, animation, _, child| {
                FadeTransition::new(Rc::clone(animation))
                    .child(child)
                    .into_view()
                    .boxed()
            })
            .transition_duration(Duration::from_millis(entrance))
            .reverse_transition_duration(Duration::from_millis(exit)),
        );
        app.pump_for(Duration::ZERO);
        app.pump_for(Duration::from_millis(entrance / 2));
        let halfway = painted_alpha(&app).expect("entering page is painted");
        assert!(
            (halfway - 0.5).abs() < 1e-12,
            "entrance {entrance}: {halfway}"
        );
        assert!(registry.has_running());
        app.pump_for(Duration::from_millis(entrance / 2));
        assert_eq!(painted_alpha(&app), Some(1.0));
        assert!(!registry.has_running());

        assert!(navigator.pop());
        app.pump_for(Duration::ZERO);
        app.pump_for(Duration::from_millis(exit / 2));
        let halfway = painted_alpha(&app).expect("exiting page remains painted");
        assert!((halfway - 0.5).abs() < 1e-12, "exit {exit}: {halfway}");
        assert!(registry.has_running(), "the exit has not finished early");
        app.pump_for(Duration::from_millis(exit / 2));
        app.tick();
        assert_eq!(painted_alpha(&app), None, "the exited page is retired");
        assert!(registry.is_empty(), "retirement withdraws the route owner");
        let _next = navigator.push(plain_page());
        app.tick();
        assert_eq!(navigator.route_ids().len(), 2, "navigation remains usable");
    }
}

// ============================================================================
// maintainState
// ============================================================================

// ============================================================================
// secondaryAnimation
// ============================================================================

/// Pushing a `PageRoute` over a `PageRoute` drives the lower route's
/// `secondaryAnimation` from the upper route's primary animation
/// Popping it re-points the proxy at the popped route,
/// so the lower page animates back in as the upper reverses away.
#[test]
pub(crate) fn secondary_animation_runs_on_the_previous_page_route_when_pushing_and_popping() {
    let (navigator, mut harness, _bottom) = navigator_with_seed();

    let lower = PageRoute::<i32>::new(leaf);
    let lower_transition = lower.transition_handle();
    let _lower = navigator.push(lower);
    harness.tick();
    complete_entrance(&lower_transition, &mut harness);

    assert!(
        lower_transition.secondary_is_resting(),
        "no route above: the proxy rests at kAlwaysDismissedAnimation"
    );

    let upper = PageRoute::<i32>::new(leaf);
    let upper_transition = upper.transition_handle();
    let _upper = navigator.push(upper);
    harness.tick();

    let secondary = lower_transition.secondary_animation();
    let upper_controller = upper_transition.controller().expect("installed");

    upper_controller
        .set_value(0.4)
        .expect("no build is running");
    assert!(
        (secondary.value() - 0.4).abs() < 1e-6,
        "the lower page's secondaryAnimation tracks the upper page's animation, got {}",
        secondary.value()
    );

    upper_controller
        .set_value(1.0)
        .expect("no build is running");
    harness.tick();
    assert!((secondary.value() - 1.0).abs() < 1e-6);

    assert!(navigator.pop());
    harness.tick();
    upper_controller
        .set_value(0.25)
        .expect("no build is running");
    assert!(
        (secondary.value() - 0.25).abs() < 1e-6,
        "popping drives the secondary animation backwards, got {}",
        secondary.value()
    );
}

// ============================================================================
// pop
// ============================================================================

// ============================================================================
// barrier
// ============================================================================

// ============================================================================
// buildPage / buildTransitions
// ============================================================================

// ============================================================================
// back_gesture — the swipe-back detector substrate (back_gesture.rs)
// ============================================================================

/// A real, hit-tested horizontal drag through the mounted tree must move the
/// controller's value by `delta / route_width` — the harness's fixed 800px
/// screen, which the route's page fills
/// (`Stack(fit: expand)`) — never by `delta / BACK_GESTURE_WIDTH` (20px).
/// This is exactly the path that would have caught
/// `BackGestureRuntime::normalized_width` never reading the route's real
/// laid-out size and silently normalizing against the 20px hit strip
/// instead.
///
/// Every dispatched position stays inside the 20px-wide, full-height edge
/// strip on purpose: the harness re-hit-tests at each call, so a position
/// outside the strip's own bounds would
/// simply stop reaching the detector's `Listener` — the same constraint
/// `gesture_detector_recognizes_a_pan_and_suppresses_the_tap`
/// (`tests/gesture_detector.rs`) documents for that harness. The
/// recognizer's own delta reporting (`DragGestureRecognizer::handle_move`)
/// is a clean *incremental* delta since the last update once the run has
/// started, not "total move minus slop" — so a sub-pixel post-slop move is
/// still a clean, exact signal, not a fragile one.
///
/// Red-check: normalize against the hit strip's width instead of the route's; the observed value drop is
/// ~40x larger (18.9/20 instead of 18.9/800) and the exact expectation fails.
/// ```diff
/// src/navigator/back_gesture.rs
/// -        width.max(1.0)
/// +        let _ = width;
/// +        BACK_GESTURE_WIDTH
/// ```
#[test]
pub(crate) fn back_gesture_edge_drag_normalizes_against_the_routes_real_width_not_the_hit_strip() {
    let (navigator, mut harness, _bottom) = navigator_with_seed();

    let route = PageRoute::<i32>::new(leaf).back_gesture(true);
    let transition = route.transition_handle();
    let _pushed = harness.enter_owner_scope(|| navigator.push(route));
    complete_entrance(&transition, &mut harness);
    let controller = transition.controller().expect("installed");
    assert_eq!(controller.value(), 1.0);

    // Down at x=1 (inside [0, 20)). This is the arena's lone recognizer, so
    // the deferred default accepts it after Down; both subsequent moves
    // are updates. The total logical movement is therefore 18.9px, and both
    // positions stay inside the 20px strip.
    harness.dispatch_pointer_down(1.0, 300.0);
    harness.dispatch_pointer_move(19.5, 300.0);
    harness.dispatch_pointer_move(19.9, 300.0);

    let dropped = 1.0 - controller.value();
    assert!(
        dropped > 0.0,
        "the drag must have moved the controller at all through real hit-testing \
         — got value={}",
        controller.value()
    );
    let expected = (19.9 - 1.0) / 800.0;
    assert!(
        (dropped - expected).abs() < 1e-4,
        "18.9px over an 800px-wide route should drop by {expected}; got \
         {dropped}. Normalizing against the 20px hit strip would be ~0.945"
    );

    harness.dispatch_pointer_up(19.9, 300.0);
}

// ============================================================================
// The page a route keeps
// ============================================================================

/// The route below a popped one keeps the page its builder made: becoming current again
/// rebuilds the route's scope, not its page, as Flutter's modal route keeps `_page` across
/// `didPopNext` and clears it only when a dependency changes (`routes.dart`,
/// `_ModalScopeState`).
#[test]
pub(crate) fn popping_the_route_above_keeps_the_page_below() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_testing::scenario::Tester;

    let built = Rc::new(Cell::new(0_usize));
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(plain_page());
    let mut t = Tester::mount(Navigator::new(navigator.clone()));
    let counted = Rc::clone(&built);
    let _below = navigator.push(PageRoute::<i32>::new(move |_, _, _| {
        counted.set(counted.get() + 1);
        SizedBox::new(10.0, 10.0).into_view().boxed()
    }));
    t.settle();
    let _above = navigator.push(PageRoute::<i32>::new(leaf));
    t.settle();
    let before = built.get();
    assert!(navigator.pop());
    t.settle();
    assert_eq!(
        built.get(),
        before,
        "the pop ran the page builder of the route it revealed"
    );
}
