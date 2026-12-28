//! The edge-swipe back gesture against a mounted navigator: the release
//! matrix, a programmatic pop mid-drag, and the gesture counter across settle
//! and dispose. The private `BackGestureController`/`BackGestureRuntime` are
//! reached through the temporary `flui_widgets::__test_access` path
//! (ADR-0083 §4); the tests that need no mounted tree stay in
//! `src/navigator/back_gesture.rs`.

use std::time::Duration;

use flui_animation::{Animation, AnimationController, AnimationStatus};
use flui_view::prelude::*;
use flui_widgets::__test_access::{BackGestureController, RouteProbe as _};
use flui_widgets::__test_access::{Navigator, NavigatorHandle, SimpleRoute};
use flui_widgets::SizedBox;
use flui_widgets::{PageRoute, RouteId};

use crate::common::harness::{Harness, mount};

/// A mounted navigator with a pushed [`PageRoute`], and that route's own
/// [`AnimationController`] — the same one `pop_paced` reaches through
/// `did_pop`. Needed by any test that drives `drag_end`'s pop branch:
/// `BackGestureController` must be constructed with the route's *real*
/// controller, or the pacing it applies through `pop_paced` lands on a
/// route with no relationship to the controller the test observes.
fn mounted_with_transition_route() -> (NavigatorHandle, Harness, RouteId, AnimationController) {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_ctx| {
        SizedBox::new(1.0, 1.0).into_view().boxed()
    }));
    let mut harness = mount(Navigator::new(navigator.clone()));

    let route = PageRoute::<i32>::new(|_ctx, _primary, _secondary| {
        SizedBox::new(1.0, 1.0).into_view().boxed()
    })
    .transition_duration(Duration::from_millis(300));
    let transition = route.transition_handle();
    let _pushed = harness.enter_owner_scope(|| navigator.push(route));
    harness.tick();

    let top = *navigator.route_ids().last().expect("pushed");
    let controller = transition
        .controller()
        .expect("install() created the controller");
    (navigator, harness, top, controller)
}

// ---- release matrix: v = -2.0 / +2.0 / 0 at value 0.49 / 0.51 ----

pub(crate) fn release_matrix_fling_and_slow_release() {
    for (value, velocity) in [(1.0, -2.0), (0.0, 2.0)] {
        let (navigator, _harness, top, controller) = mounted_with_transition_route();
        controller.set_value(value).expect("no build is running");
        let gesture = BackGestureController::new(navigator.clone(), top, controller.clone());
        assert!(
            !gesture.drag_end(velocity),
            "a reached destination settles synchronously"
        );
        assert!(!controller.is_animating());
        assert!(!navigator.user_gesture_in_progress());
    }

    // Fast negative velocity (screen-widths/s): stay (route animates
    // forward to 1.0 = new page fully covers again) regardless of value.
    {
        let (navigator, _harness, top, c) = mounted_with_transition_route();
        c.set_value(0.51).expect("no build is running");
        let gesture = BackGestureController::new(navigator, top, c.clone());
        let still_settling = gesture.drag_end(-2.0);
        assert!(still_settling, "an animated release keeps the run going");
        assert_eq!(c.status(), AnimationStatus::Forward);
        // The settle starts at the finger's speed (screen-widths/s are
        // controller units/s), not at a fixed duration's average.
        assert!(
            (c.velocity() - 2.0).abs() < 1e-9,
            "stay settle starts at {} widths/s",
            c.velocity()
        );
    }
    // Fast positive velocity: pop (route animates back to 0.0).
    {
        let (navigator, _harness, top, c) = mounted_with_transition_route();
        c.set_value(0.49).expect("no build is running");
        let gesture = BackGestureController::new(navigator, top, c.clone());
        let still_settling = gesture.drag_end(2.0);
        assert!(still_settling);
        assert_eq!(c.status(), AnimationStatus::Reverse);
        assert!(
            (c.velocity() + 2.0).abs() < 1e-9,
            "pop settle starts at {} widths/s",
            c.velocity()
        );
    }
    // No meaningful velocity, value > 0.5: stay.
    {
        let (navigator, _harness, top, c) = mounted_with_transition_route();
        c.set_value(0.51).expect("no build is running");
        let gesture = BackGestureController::new(navigator, top, c.clone());
        let still_settling = gesture.drag_end(0.0);
        assert!(still_settling);
        assert_eq!(c.status(), AnimationStatus::Forward);
    }
    // No meaningful velocity, value <= 0.5: pop.
    {
        let (navigator, _harness, top, c) = mounted_with_transition_route();
        c.set_value(0.49).expect("no build is running");
        let gesture = BackGestureController::new(navigator, top, c.clone());
        let still_settling = gesture.drag_end(0.0);
        assert!(still_settling);
        assert_eq!(c.status(), AnimationStatus::Reverse);
    }
}

// ---- mid-drag programmatic pop: the pop itself must not be clobbered ----

// ---- dispose-mid-settle: counter returns to 0 ----

// ---- full settle after release: did_stop fires, counter clears ----

// ---- dispose while awaiting settle (post-release, pre-poll): counter clears ----

pub(crate) fn cancelling_a_back_swipe_past_halfway_keeps_the_route() {
    use crate::common::{lay_out_animated, tight};
    use flui_animation::Vsync;
    use flui_painting::styling::Color;
    use flui_view::environment::VsyncScope;
    use flui_widgets::ColoredBox;
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_| {
        ColoredBox::new(Color::BLACK).boxed()
    }));
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), Navigator::new(navigator.clone())),
        tight(300.0, 300.0),
        vsync,
    );
    let route = PageRoute::<i32>::new(|_, _, _| ColoredBox::new(Color::WHITE).boxed())
        .back_gesture(true)
        .transition_duration(Duration::from_millis(100));
    laid.enter_owner_scope(|| {
        drop(navigator.push(route));
    });
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    let top = navigator.current().expect("pushed route is current");
    assert_eq!(navigator.route_ids().len(), 2);
    laid.dispatch_pointer_down(10.0, 150.0);
    laid.dispatch_pointer_move(210.0, 150.0);
    assert!(
        navigator.user_gesture_in_progress(),
        "actual edge gesture started"
    );
    laid.dispatch_pointer_cancel();
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(
        navigator.current(),
        Some(top),
        "cancel never commits a pop past halfway"
    );
    assert!(!navigator.user_gesture_in_progress());
    laid.dispatch_pointer_down(10.0, 150.0);
    laid.dispatch_pointer_move(210.0, 150.0);
    laid.dispatch_pointer_up(210.0, 150.0);
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(
        navigator.route_ids().len(),
        1,
        "next completed swipe still pops"
    );
    assert!(!navigator.user_gesture_in_progress());
}

pub(crate) fn mounted_back_swipe_reads_retained_admission_settings() {
    use crate::common::{lay_out_animated, tight};
    use crate::gesture_settings::SettingsScope;
    use flui_animation::Vsync;
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_cancel_event_for_id, make_down_event_for_id, make_move_event_for_id,
    };
    use flui_interaction::{
        gesture::{GestureSettings, GestureSettingsSource},
        ids::PointerId,
    };
    use flui_painting::styling::Color;
    use flui_view::environment::VsyncScope;
    use flui_widgets::{ColoredBox, GestureDetector};

    let profile = |slop| {
        GestureSettings::default()
            .try_with_touch_slop(200.0)
            .expect("finite touch slop")
            .try_with_pan_slop_horizontal(slop)
            .expect("finite axis slop")
    };
    let source = GestureSettingsSource::new(profile(20.0));
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_| {
        ColoredBox::new(Color::BLACK).boxed()
    }));
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(
            vsync.clone(),
            SettingsScope::new(source.provider(), Navigator::new(navigator.clone())),
        ),
        tight(300.0, 300.0),
        vsync,
    );
    let route = PageRoute::<i32>::new(|_, _, _| {
        GestureDetector::new()
            .on_tap(|_| {})
            .child(ColoredBox::new(Color::WHITE))
            .boxed()
    })
    .back_gesture(true)
    .transition_duration(Duration::from_millis(100));
    laid.enter_owner_scope(|| drop(navigator.push(route)));
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    let top = navigator.current().expect("pushed route is current");
    let pointer = PointerId::try_from(1_u64).expect("nonzero touch");
    let down = make_down_event_for_id(pointer, Offset::new(10.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let small = make_move_event_for_id(pointer, Offset::new(50.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let large = make_move_event_for_id(pointer, Offset::new(130.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let cancel = make_cancel_event_for_id(pointer, PointerKind::Touch);

    laid.dispatch_pointer_event(&down);
    source.replace(profile(100.0));
    laid.dispatch_pointer_event(&small);
    assert!(
        navigator.user_gesture_in_progress(),
        "active edge contact retains its short admitted threshold"
    );
    laid.dispatch_pointer_event(&cancel);
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(navigator.current(), Some(top));
    assert!(!navigator.user_gesture_in_progress());

    laid.dispatch_pointer_event(&down);
    laid.dispatch_pointer_event(&small);
    assert!(
        !navigator.user_gesture_in_progress(),
        "fresh edge contact reads the updated large threshold"
    );
    laid.dispatch_pointer_event(&large);
    assert!(
        navigator.user_gesture_in_progress(),
        "a deliberate edge swipe still starts"
    );
    laid.dispatch_pointer_event(&cancel);
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(navigator.current(), Some(top));
    assert!(!navigator.user_gesture_in_progress());
}

pub(crate) fn replacing_authored_back_swipe_policy_cancels_the_outgoing_contact() {
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::common::{ProbeSignals, SignalProbe, lay_out_animated, tight};
    use crate::gesture_settings::SettingsScope;
    use flui_animation::Vsync;
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::{gesture::GestureSettings, ids::PointerId};
    use flui_painting::styling::Color;
    use flui_view::environment::VsyncScope;
    use flui_widgets::{ColoredBox, GestureDetector};

    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_| {
        ColoredBox::new(Color::BLACK).boxed()
    }));
    let threshold = Rc::new(Cell::new(20.0));
    let signal = Rc::new(Cell::new(None));
    let (profile, remembered, navigation) = (threshold.clone(), signal.clone(), navigator.clone());
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        remembered.set(Some(count));
        SettingsScope::new(
            GestureSettings::default()
                .try_with_touch_slop(250.0)
                .expect("finite touch slop")
                .try_with_pan_slop_horizontal(profile.get())
                .expect("finite axis slop"),
            Navigator::new(navigation.clone()),
        )
    });
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), probe.view()),
        tight(300.0, 300.0),
        vsync,
    );
    let route = PageRoute::<i32>::new(|_, _, _| {
        GestureDetector::new()
            .on_tap(|_| {})
            .child(ColoredBox::new(Color::WHITE))
            .boxed()
    })
    .back_gesture(true)
    .transition_duration(Duration::from_millis(100));
    let transition = route.transition_handle();
    laid.enter_owner_scope(|| drop(navigator.push(route)));
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    let top = navigator.current().expect("pushed route is current");
    let pointer = PointerId::try_from(1_u64).expect("nonzero touch");
    let down = make_down_event_for_id(pointer, Offset::new(10.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let large = make_move_event_for_id(pointer, Offset::new(210.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let up = make_up_event_for_id(pointer, Offset::new(210.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let small = make_move_event_for_id(pointer, Offset::new(50.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let intermediate =
        make_move_event_for_id(pointer, Offset::new(130.0, 150.0), PointerKind::Touch)
            .expect("finite touch fixture");
    let far = make_move_event_for_id(pointer, Offset::new(290.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    let far_up = make_up_event_for_id(pointer, Offset::new(290.0, 150.0), PointerKind::Touch)
        .expect("finite touch fixture");
    laid.dispatch_pointer_event(&down);
    laid.dispatch_pointer_event(&small);
    laid.dispatch_pointer_event(&large);
    assert!(navigator.user_gesture_in_progress());
    assert!(
        transition
            .controller()
            .expect("mounted route controller")
            .value()
            < 0.5,
        "outgoing swipe has actually crossed halfway"
    );
    probe
        .write(|ctx| signal.get().expect("mounted probe").set(ctx, 1))
        .expect("publish equal authored back swipe policy");
    laid.pump();
    assert!(
        navigator.user_gesture_in_progress(),
        "equal policy keeps the accepted edge contact"
    );
    threshold.set(100.0);
    probe
        .write(|ctx| signal.get().expect("mounted probe").set(ctx, 2))
        .expect("replace authored back swipe policy");
    laid.pump();
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert!(
        !navigator.user_gesture_in_progress(),
        "authored replacement cancels the outgoing edge contact"
    );
    assert_eq!(
        navigator.current(),
        Some(top),
        "replacement cancellation keeps the route past halfway"
    );
    laid.dispatch_pointer_event(&up);
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(
        navigator.current(),
        Some(top),
        "stale release cannot pop the retained route"
    );
    laid.dispatch_pointer_event(&down);
    laid.dispatch_pointer_event(&intermediate);
    laid.dispatch_pointer_event(&far);
    assert!(
        transition
            .controller()
            .expect("mounted route controller")
            .value()
            < 0.5,
        "fresh swipe actually crosses halfway"
    );
    laid.dispatch_pointer_event(&far_up);
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(
        navigator.route_ids().len(),
        1,
        "replacement admits a healthy subsequent swipe"
    );
    assert!(!navigator.user_gesture_in_progress());
}

pub(crate) fn mounted_back_swipe_settle_uses_the_admitted_fling_bound() {
    use crate::common::{lay_out_animated, tight};
    use crate::gesture_settings::SettingsScope;
    use flui_animation::Vsync;
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{GestureSettings, GestureSettingsSource};
    use flui_painting::styling::Color;
    use flui_platform::{
        EventTime,
        input::pointer::{
            PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerMove,
            PointerPosition, PointerPress, PointerRelease, PointerSample, PointerSource,
        },
    };
    use flui_view::environment::VsyncScope;
    use flui_widgets::ColoredBox;

    let profile = |max| {
        GestureSettings::default()
            .try_with_fling_velocity(50.0, max)
            .expect("finite fling range")
    };
    let source = GestureSettingsSource::new(profile(200.0));
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_| {
        ColoredBox::new(Color::BLACK).boxed()
    }));
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(
            vsync.clone(),
            SettingsScope::new(source.provider(), Navigator::new(navigator.clone())),
        ),
        tight(300.0, 300.0),
        vsync,
    );
    let route = PageRoute::<i32>::new(|_, _, _| ColoredBox::new(Color::WHITE).boxed())
        .back_gesture(true)
        .transition_duration(Duration::from_millis(100));
    laid.enter_owner_scope(|| drop(navigator.push(route)));
    for _ in 0..40 {
        laid.pump_for(Duration::from_millis(16));
    }
    let top = navigator.current().expect("pushed route is current");
    let held = PointerButtons::only(PointerButton::PRIMARY);
    for contact in [1_u64, 2] {
        let info = PointerSource::new(
            PointerId::try_from(contact).expect("nonzero touch"),
            PointerKind::Touch,
        );
        let sample = |millis: u64, x| {
            PointerSample::new(
                EventTime::from_nanos((contact * 1_000 + millis) * 1_000_000),
                PointerPosition::try_new(Point::new(x, 150.0)).expect("finite touch position"),
            )
        };
        laid.dispatch_pointer_event(&PointerEvent::Down(PointerPress::new(
            info,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample(0, 10.0),
        )));
        if contact == 1 {
            source.replace(profile(8_000.0));
        }
        for (millis, x) in [(10, 40.0), (20, 70.0), (30, 100.0), (40, 130.0)] {
            laid.dispatch_pointer_event(&PointerEvent::Move(PointerMove::new(
                info,
                held,
                sample(millis, x),
            )));
        }
        assert!(
            navigator.user_gesture_in_progress(),
            "actual fast edge swipe is admitted"
        );
        laid.dispatch_pointer_event(&PointerEvent::Up(PointerRelease::new(
            info,
            PointerButton::PRIMARY,
            held,
            sample(40, 130.0),
        )));
        for _ in 0..40 {
            laid.pump_for(Duration::from_millis(16));
        }
        assert!(!navigator.user_gesture_in_progress());
        if contact == 1 {
            assert_eq!(
                navigator.current(),
                Some(top),
                "retained 200px/s release stays below the product fling threshold before halfway"
            );
        } else {
            assert_eq!(
                navigator.route_ids().len(),
                1,
                "fresh contact uses the new bound and commits a fast release"
            );
        }
    }
}

pub(crate) fn finish_recovers_from_mid_gesture_veto_local_history_blocker_and_callback_panic() {
    use std::cell::{Cell, RefCell};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;

    use crate::common::{lay_out_animated, tight};
    use crate::navigator::local_history::HandleProbe;
    use flui_animation::Vsync;
    use flui_painting::styling::Color;
    use flui_view::environment::VsyncScope;
    use flui_widgets::__test_access::LocalHistoryEntry;
    use flui_widgets::{
        BlockerCause, ColoredBox, NavigationBlocker, PageTransitions, ParallaxPageTransition,
        PopOutcome, PopScope, Routable, Router, RouterHandle,
    };

    // 1. Mid-drag `PopScope(can_pop: false)` and `LocalHistoryEntry` settle forward to 1.0.
    let veto = Rc::new(Cell::new(false));
    let veto_flag = Rc::clone(&veto);
    let veto_toggle = Rc::new(flui_foundation::ChangeNotifier::new());
    let vt = Rc::clone(&veto_toggle);
    let pop_outcomes = Rc::new(RefCell::new(Vec::new()));
    let outcomes_sink = Rc::clone(&pop_outcomes);
    let local_sink = Rc::new(RefCell::new(None));
    let local_capture = Rc::clone(&local_sink);

    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_| {
        ColoredBox::new(Color::BLACK).boxed()
    }));
    let mut harness = mount(Navigator::new(navigator.clone()));

    let route = PageRoute::<i32>::new(move |_ctx, _primary, _secondary| {
        let outcomes_sink = Rc::clone(&outcomes_sink);
        let local_capture = Rc::clone(&local_capture);
        let veto_flag = Rc::clone(&veto_flag);
        flui_widgets::AnimatedBuilder::new(
            Rc::clone(&vt) as Rc<dyn flui_foundation::Listenable>,
            move || {
                let outcomes_sink = Rc::clone(&outcomes_sink);
                let local_capture = Rc::clone(&local_capture);
                PopScope::new(HandleProbe {
                    sink: local_capture,
                })
                .can_pop(!veto_flag.get())
                .on_pop_invoked(move |_ctx, pop| {
                    outcomes_sink.borrow_mut().push(pop.outcome());
                })
                .boxed()
            },
        )
        .boxed()
    })
    .transition_duration(Duration::from_millis(200));
    let transition = route.transition_handle();
    let _pushed = harness.enter_owner_scope(|| navigator.push(route));
    harness.tick();
    let top = *navigator.route_ids().last().expect("pushed top route");
    let controller = transition.controller().expect("installed controller");

    // 1a. Mid-drag LocalHistoryEntry: `drag_end(2.0)` pops the local entry and animates Forward.
    let local = local_sink.borrow().clone().expect("local history handle");
    let local_removed = Rc::new(Cell::new(0_u32));
    let lr = Rc::clone(&local_removed);
    let _entry = local.add(LocalHistoryEntry::new().on_remove(move || {
        lr.set(lr.get() + 1);
    }));
    controller.set_value(0.35).expect("scrubbed");
    let gesture_local = BackGestureController::new(navigator.clone(), top, controller.clone());
    assert!(gesture_local.drag_end(2.0));
    assert_eq!(
        controller.status(),
        AnimationStatus::Forward,
        "route holding local history animates forward back to 1.0"
    );
    harness.tick();
    assert_eq!(local_removed.get(), 1, "local history entry popped once");
    assert_eq!(navigator.route_ids().len(), 2);

    // 1b. Mid-drag PopScope toggle: rebuild route with `veto = true`, then `drag_end(2.0)`.
    controller.set_value(1.0).expect("reset to 1.0");
    veto.set(true);
    veto_toggle.notify_listeners();
    harness.tick();
    controller.set_value(0.35).expect("scrubbed");
    let gesture_veto = BackGestureController::new(navigator.clone(), top, controller.clone());
    assert!(gesture_veto.drag_end(2.0));
    assert_eq!(*pop_outcomes.borrow(), [PopOutcome::Refused]);
    assert_eq!(
        controller.status(),
        AnimationStatus::Forward,
        "mid-gesture PopScope veto animates forward back to 1.0"
    );
    assert_eq!(navigator.route_ids().len(), 2);

    // 2. Mid-drag `NavigationBlocker` on a `Router` page settles forward to 1.0.
    #[derive(Routable, Clone, Debug, PartialEq)]
    enum SwipeRoute {
        #[route("/")]
        Home,
        #[route("/edit")]
        Edit,
    }
    let router_handle: Rc<RefCell<Option<RouterHandle<SwipeRoute>>>> = Rc::default();
    let rh = Rc::clone(&router_handle);
    let nav_slot: Rc<RefCell<Option<NavigatorHandle>>> = Rc::default();
    let ns = Rc::clone(&nav_slot);
    let block_edit = Rc::new(Cell::new(false));
    let be = Rc::clone(&block_edit);
    let blocked_causes: Rc<RefCell<Vec<BlockerCause>>> = Rc::default();
    let bc = Rc::clone(&blocked_causes);
    let toggle = Rc::new(flui_foundation::ChangeNotifier::new());
    let tog = Rc::clone(&toggle);

    let router = Router::new(SwipeRoute::Home, move |r: &SwipeRoute, ctx| {
        *rh.borrow_mut() = Router::<SwipeRoute>::of(ctx).ok();
        *ns.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        match r {
            SwipeRoute::Home => ColoredBox::new(Color::BLACK).boxed(),
            SwipeRoute::Edit => {
                let be = Rc::clone(&be);
                let bc = Rc::clone(&bc);
                flui_widgets::AnimatedBuilder::new(
                    Rc::clone(&tog) as Rc<dyn flui_foundation::Listenable>,
                    move || {
                        let bc = Rc::clone(&bc);
                        NavigationBlocker::<SwipeRoute>::new(ColoredBox::new(Color::WHITE))
                            .when(be.get())
                            .on_blocked(move |_ctx, blocked| {
                                bc.borrow_mut().push(blocked.cause());
                            })
                            .boxed()
                    },
                )
                .boxed()
            }
        }
    });
    use flui_protocol::geometry::LogicalPoint;
    use flui_testing::scenario::{HeldPointer, Tester};

    let mut r_t =
        Tester::mount(PageTransitions::new(router).page(Rc::new(ParallaxPageTransition::new())));
    r_t.wait_settled();
    let r = router_handle.borrow().clone().expect("router handle");
    r.push(SwipeRoute::Edit).expect("push edit");
    r_t.wait_settled();
    let r_nav = nav_slot.borrow().clone().expect("router navigator");

    // When `NavigationBlocker` is active before pointer-down, `pop_gesture_enabled`
    // refuses admitting the edge swipe without firing `on_blocked`.
    block_edit.set(true);
    toggle.notify_listeners();
    r_t.wait_settled();
    let blocked_finger = HeldPointer::touch();
    blocked_finger.press(&mut r_t, LogicalPoint::new(4.0, 150.0));
    blocked_finger.sweep(
        &mut r_t,
        &[
            LogicalPoint::new(80.0, 150.0),
            LogicalPoint::new(160.0, 150.0),
            LogicalPoint::new(240.0, 150.0),
        ],
    );
    assert!(
        !r_nav.user_gesture_in_progress(),
        "active NavigationBlocker must disable edge-swipe admission"
    );
    blocked_finger.release(&mut r_t);
    r_t.wait_settled();
    assert!(blocked_causes.borrow().is_empty());

    // Disarm blocker, start edge drag, then arm blocker mid-drag before release.
    block_edit.set(false);
    toggle.notify_listeners();
    r_t.wait_settled();
    let finger = HeldPointer::touch();
    finger.press(&mut r_t, LogicalPoint::new(4.0, 150.0));
    finger.sweep(
        &mut r_t,
        &[
            LogicalPoint::new(120.0, 150.0),
            LogicalPoint::new(260.0, 150.0),
            LogicalPoint::new(520.0, 150.0),
        ],
    );
    assert!(r_nav.user_gesture_in_progress());
    block_edit.set(true);
    toggle.notify_listeners();
    r_t.pump();
    finger.release(&mut r_t);
    r_t.wait_settled();
    assert_eq!(r.stack(), vec![SwipeRoute::Home, SwipeRoute::Edit]);
    assert_eq!(*blocked_causes.borrow(), vec![BlockerCause::Pop]);
    assert!(!r_nav.user_gesture_in_progress());
    r_t.finish();

    // 2b. 1-entry `#[nest]` shell whose inner `Outlet` page arms `PopScope(can_pop: false)`
    //     mid-drag descends into the `Outlet` on swipe commit to fire `on_pop_invoked(Refused)`
    //     while settling the shell animation back to 1.0.
    #[derive(Routable, Clone, Debug, PartialEq)]
    enum SwipeInner {
        #[route("/")]
        Index,
    }
    #[derive(Routable, Clone, Debug, PartialEq)]
    enum SwipeOuter {
        #[route("/")]
        Home,
        #[nest("/docs")]
        Docs(flui_widgets::Nested<SwipeInner>),
    }
    let nested_router_handle: Rc<RefCell<Option<RouterHandle<SwipeOuter>>>> = Rc::default();
    let nrh = Rc::clone(&nested_router_handle);
    let inner_veto = Rc::new(Cell::new(false));
    let iv = Rc::clone(&inner_veto);
    let inner_refused = Rc::new(Cell::new(0_u32));
    let ir = Rc::clone(&inner_refused);
    let nested_toggle = Rc::new(flui_foundation::ChangeNotifier::new());
    let ntog = Rc::clone(&nested_toggle);

    let nested_router = Router::new(SwipeOuter::Home, move |route: &SwipeOuter, ctx| {
        *nrh.borrow_mut() = Router::<SwipeOuter>::of(ctx).ok();
        match route {
            SwipeOuter::Home => ColoredBox::new(Color::BLACK).boxed(),
            SwipeOuter::Docs(_) => {
                let iv = Rc::clone(&iv);
                let ir = Rc::clone(&ir);
                let ntog = Rc::clone(&ntog);
                flui_widgets::Outlet::<SwipeInner>::new(move |_: &SwipeInner, _ctx| {
                    let iv = Rc::clone(&iv);
                    let ir = Rc::clone(&ir);
                    flui_widgets::AnimatedBuilder::new(
                        Rc::clone(&ntog) as Rc<dyn flui_foundation::Listenable>,
                        move || {
                            let ir = Rc::clone(&ir);
                            PopScope::new(ColoredBox::new(Color::WHITE))
                                .can_pop(!iv.get())
                                .on_pop_invoked(move |_ctx, pop| {
                                    if pop.outcome() == PopOutcome::Refused {
                                        ir.set(ir.get() + 1);
                                    }
                                })
                                .boxed()
                        },
                    )
                    .boxed()
                })
                .boxed()
            }
        }
    });
    let mut nr_t = Tester::mount(
        PageTransitions::new(nested_router).page(Rc::new(ParallaxPageTransition::new())),
    );
    nr_t.wait_settled();
    let nr = nested_router_handle
        .borrow()
        .clone()
        .expect("nested router");
    nr.push(SwipeOuter::Docs(flui_widgets::Nested::new(
        SwipeInner::Index,
    )))
    .expect("push docs shell");
    nr_t.wait_settled();

    let n_finger = HeldPointer::touch();
    n_finger.press(&mut nr_t, LogicalPoint::new(4.0, 150.0));
    n_finger.sweep(
        &mut nr_t,
        &[
            LogicalPoint::new(140.0, 150.0),
            LogicalPoint::new(300.0, 150.0),
            LogicalPoint::new(560.0, 150.0),
        ],
    );
    inner_veto.set(true);
    nested_toggle.notify_listeners();
    nr_t.pump();
    n_finger.release(&mut nr_t);
    nr_t.wait_settled();
    assert_eq!(
        nr.stack(),
        vec![
            SwipeOuter::Home,
            SwipeOuter::Docs(flui_widgets::Nested::new(SwipeInner::Index)),
        ]
    );
    assert_eq!(
        inner_refused.get(),
        1,
        "edge-swipe commit on a 1-entry shell must descend into Outlet to notify inner PopScope refusal"
    );
    nr_t.finish();

    // 3. A panic in `PopScope::on_pop_invoked` during edge-swipe release restores the route
    //    animation to 1.0 and never leaks `user_gesture_in_progress`.
    let panic_on_pop = Rc::new(Cell::new(true));
    let pop_flag = Rc::clone(&panic_on_pop);
    let p_nav = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    p_nav.seed_initial(SimpleRoute::<i32>::new(|_| {
        ColoredBox::new(Color::BLACK).boxed()
    }));
    let vsync2 = Vsync::new();
    let mut p_laid = lay_out_animated(
        VsyncScope::new(vsync2.clone(), Navigator::new(p_nav.clone())),
        tight(300.0, 300.0),
        vsync2,
    );
    let p_route = PageRoute::<i32>::new(move |_, _, _| {
        let pop_flag = Rc::clone(&pop_flag);
        PopScope::new(ColoredBox::new(Color::WHITE))
            .can_pop(false)
            .on_pop_invoked(move |_ctx, _| {
                assert!(!pop_flag.get(), "pop callback panics on release");
            })
            .boxed()
    })
    .back_gesture(true)
    .transition_duration(Duration::from_millis(100));
    let p_transition = p_route.transition_handle();
    p_laid.enter_owner_scope(|| drop(p_nav.push(p_route)));
    for _ in 0..25 {
        p_laid.pump_for(Duration::from_millis(16));
    }
    let p_controller = p_transition.controller().expect("controller");
    // Temporarily allow starting the gesture by driving `BackGestureRuntime` or flipping `can_pop`
    // via a fresh route whose `can_pop` starts true and flips false mid-drag.
    let mid_veto = Rc::new(Cell::new(false));
    let mv = Rc::clone(&mid_veto);
    let mid_veto_toggle = Rc::new(flui_foundation::ChangeNotifier::new());
    let mvt = Rc::clone(&mid_veto_toggle);
    let p_route2 = PageRoute::<i32>::new(move |_, _, _| {
        let mv = Rc::clone(&mv);
        let pop_flag = Rc::clone(&panic_on_pop);
        flui_widgets::AnimatedBuilder::new(
            Rc::clone(&mvt) as Rc<dyn flui_foundation::Listenable>,
            move || {
                let pop_flag = Rc::clone(&pop_flag);
                PopScope::new(ColoredBox::new(Color::WHITE))
                    .can_pop(!mv.get())
                    .on_pop_invoked(move |_ctx, _| {
                        assert!(!pop_flag.get(), "mid-gesture pop callback panics");
                    })
                    .boxed()
            },
        )
        .boxed()
    })
    .back_gesture(true)
    .transition_duration(Duration::from_millis(100));
    let p_transition2 = p_route2.transition_handle();
    p_laid.enter_owner_scope(|| drop(p_nav.push(p_route2)));
    for _ in 0..25 {
        p_laid.pump_for(Duration::from_millis(16));
    }
    let c2 = p_transition2.controller().expect("controller 2");
    let _ = p_controller;
    p_laid.dispatch_pointer_down(10.0, 150.0);
    p_laid.dispatch_pointer_move(220.0, 150.0);
    assert!(p_nav.user_gesture_in_progress());
    assert!(c2.value() < 0.5);

    mid_veto.set(true);
    mid_veto_toggle.notify_listeners();
    p_laid.pump();

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        p_laid.dispatch_pointer_up(220.0, 150.0);
    }));
    assert!(
        unwound.is_err(),
        "panic from on_pop_invoked propagates after containment"
    );

    for _ in 0..25 {
        p_laid.pump_for(Duration::from_millis(16));
    }
    assert!(
        (c2.value() - 1.0).abs() < 1e-4,
        "panicking release must still restore route animation to 1.0, got {}",
        c2.value()
    );
    assert!(
        !p_nav.user_gesture_in_progress(),
        "panicking release must not leak user_gesture_in_progress"
    );
}
