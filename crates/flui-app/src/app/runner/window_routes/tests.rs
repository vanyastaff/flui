//! What the runner's window handler does before and after its routes point
//! at a presentation.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{IdMint, NativeViewId, PopupId};
use flui_platform::input::capabilities::InputCapabilities;
use flui_platform::native_view::NativeViewEvent;
use flui_platform::popup::{PopupDismissal, PopupEvent};
use flui_platform::{
    Availability, CloseDecision, DispatchEventResult, EventTime, FrameOutcome, FrameRequest,
    ImeEvent, PlatformInput, SurfaceChange, WindowHandler,
};

use super::WindowRoutes;

/// Every input that arrives before the input route is kept in order and
/// answered with its deferred form; the route hears them all, in order, when
/// it is set, then the input after them.
fn the_input_route_hears_everything_before_it_in_order() {
    let routes = WindowRoutes::new();
    let pen = InputCapabilities::builder()
        .pen(Availability::Native)
        .build();
    for early in [
        PlatformInput::Capabilities(InputCapabilities::UNAVAILABLE),
        PlatformInput::Ime(ImeEvent::Enabled),
        PlatformInput::Capabilities(pen),
    ] {
        assert_eq!(
            routes.input(early),
            DispatchEventResult::DEFERRED,
            "its outcome is not known yet"
        );
    }
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let popup = IdMint::<PopupId>::new().next().expect("an id");
    assert_eq!(
        routes.popup_input(popup, PlatformInput::Ime(ImeEvent::Enabled)),
        DispatchEventResult::DEFERRED
    );
    routes.route_input(move |from, input| {
        log.borrow_mut().push((from, input));
        DispatchEventResult::resolved(false, true)
    });
    assert_eq!(
        routes.input(PlatformInput::Ime(ImeEvent::Disabled)),
        DispatchEventResult::resolved(false, true),
        "a routed input is answered by the route"
    );
    let heard = heard.borrow();
    assert_eq!(heard.len(), 5, "{heard:?}");
    let from: Vec<_> = heard.iter().map(|(from, _)| *from).collect();
    assert_eq!(
        from,
        [None, None, None, Some(popup), None],
        "in one order with the window's"
    );
    assert!(
        matches!(heard[0].1, PlatformInput::Capabilities(c) if c == InputCapabilities::UNAVAILABLE)
    );
    assert!(matches!(heard[1].1, PlatformInput::Ime(ImeEvent::Enabled)));
    assert!(matches!(heard[2].1, PlatformInput::Capabilities(c) if c == pen));
    assert!(matches!(heard[4].1, PlatformInput::Ime(ImeEvent::Disabled)));
}

/// A state change, a frame request and a surface change that arrive before
/// their route are kept, the newest of each, and handed over when it is set;
/// the frame request was declined when it arrived, and one that arrives
/// after the route is answered by the route.
fn state_frame_and_surface_wait_for_their_routes() {
    let routes = WindowRoutes::new();
    routes.state_changed();
    routes.state_changed();
    assert_eq!(
        routes.frame_requested(FrameRequest::new(EventTime::from_nanos(1))),
        FrameOutcome::Declined
    );
    routes.frame_requested(FrameRequest::new(EventTime::from_nanos(2)));
    routes.surface_changed(SurfaceChange::Release);
    routes.surface_changed(SurfaceChange::Rebuild);

    let states = Rc::new(Cell::new(0));
    let count = Rc::clone(&states);
    routes.route_state_changed(move || count.set(count.get() + 1));
    assert_eq!(states.get(), 1, "one state change was owed");

    let frames = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&frames);
    let answer = Rc::new(Cell::new(FrameOutcome::Produced));
    let answering = Rc::clone(&answer);
    routes.route_frame_requested(move |request| {
        log.borrow_mut().push(request.vsync);
        answering.get()
    });
    assert_eq!(
        *frames.borrow(),
        [EventTime::from_nanos(2)],
        "the newest request"
    );
    // A routed request is answered by its route: a route that ran no frame
    // says so, and the window does not answer `Produced` in its place.
    for outcome in [
        FrameOutcome::Produced,
        FrameOutcome::Declined,
        FrameOutcome::Failed,
    ] {
        answer.set(outcome);
        assert_eq!(
            routes.frame_requested(FrameRequest::new(EventTime::from_nanos(3))),
            outcome,
            "the route's answer is the window's"
        );
    }

    let surfaces = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&surfaces);
    routes.route_surface_changed(move |change| log.borrow_mut().push(change));
    assert_eq!(
        *surfaces.borrow(),
        [SurfaceChange::Rebuild],
        "the surface the window needs now"
    );
}

/// A window that closed before its close route was set still runs it, once,
/// when it is set; a close request with no route keeps the window.
fn a_close_heard_early_runs_its_route() {
    let routes = WindowRoutes::new();
    assert_eq!(routes.close_requested(), CloseDecision::KeepOpen);
    routes.closed();
    let ran = Rc::new(Cell::new(0));
    let count = Rc::clone(&ran);
    routes.route_closed(move || count.set(count.get() + 1));
    assert_eq!(ran.get(), 1, "the close heard before the route was lost");
}

/// A route that sets its successor from inside its call is replaced; one that
/// panics stays, so the next call still reaches the presentation. The panic
/// does not leave the method: the first is held as the loop's terminal
/// failure.
fn a_route_survives_its_panic_and_yields_to_its_successor() {
    let routes = WindowRoutes::new();
    let calls = Rc::new(Cell::new(0));
    let count = Rc::clone(&calls);
    routes.route_surface_changed(move |_| {
        count.set(count.get() + 1);
        panic!("the route fails");
    });
    routes.surface_changed(SurfaceChange::Release);
    routes.surface_changed(SurfaceChange::Rebuild);
    assert_eq!(calls.get(), 2, "the panicking route was lost");
    let held = super::super::terminal::take_terminal().expect("the route's panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("the route fails")
    );

    let successor = Rc::new(Cell::new(false));
    let reached = Rc::clone(&successor);
    let weak = Rc::downgrade(&routes);
    routes.route_state_changed(move || {
        let reached = Rc::clone(&reached);
        weak.upgrade()
            .expect("live routes")
            .route_state_changed(move || reached.set(true));
    });
    routes.state_changed();
    routes.state_changed();
    assert!(successor.get(), "the route set from inside its call lost");
}

/// A close request before the close route keeps the window and is asked of
/// the route exactly once when it is set, however many came; granted, the
/// window is closed then, refused, it is not.
fn a_close_request_before_its_route_is_asked_once() {
    for (answer, closes) in [(CloseDecision::Close, 1), (CloseDecision::KeepOpen, 0)] {
        let routes = WindowRoutes::new();
        assert_eq!(routes.close_requested(), CloseDecision::KeepOpen);
        assert_eq!(routes.close_requested(), CloseDecision::KeepOpen);
        let asked = Rc::new(Cell::new(0));
        let closed = Rc::new(Cell::new(0));
        let (count, closing) = (Rc::clone(&asked), Rc::clone(&closed));
        routes.route_close_requested(
            move || {
                count.set(count.get() + 1);
                answer
            },
            move || closing.set(closing.get() + 1),
        );
        assert_eq!(
            asked.get(),
            1,
            "{answer:?}: the held request reached the route once"
        );
        assert_eq!(
            closed.get(),
            closes,
            "{answer:?}: the close follows the answer"
        );
        assert_eq!(
            routes.close_requested(),
            answer,
            "a later request asks the route"
        );
        assert_eq!(asked.get(), 2);
        assert_eq!(
            closed.get(),
            closes,
            "{answer:?}: a later request is its caller's"
        );
    }
}

/// A frame route that panics answers `Failed`, so the platform keeps what
/// waited on the frame owed; the panic is not the loop's terminal failure.
fn a_failed_frame_is_answered_and_not_terminal() {
    let routes = WindowRoutes::new();
    routes.route_frame_requested(|_| panic!("the frame fails"));
    assert_eq!(
        routes.frame_requested(FrameRequest::new(EventTime::from_nanos(1))),
        FrameOutcome::Failed
    );
    assert!(
        super::super::terminal::take_terminal().is_none(),
        "a failed frame ended the loop"
    );
}

/// Each system Back that arrives before its route is kept, every one of them,
/// and handed over in order when the route is set; one after the route is
/// heard at once, and re-entrant or panicking calls drain in FIFO order.
fn every_back_request_reaches_its_route() {
    let routes = WindowRoutes::new();
    routes.back_requested();
    routes.back_requested();
    let backs = Rc::new(Cell::new(0));
    let count = Rc::clone(&backs);
    let weak = Rc::downgrade(&routes);
    let reenter_mode = Rc::new(Cell::new(0_u8));
    let mode = Rc::clone(&reenter_mode);
    routes.route_back_requested(move || {
        count.set(count.get() + 1);
        match mode.get() {
            1 => {
                mode.set(0);
                weak.upgrade().expect("live routes").back_requested();
                assert_eq!(count.get(), 3, "re-entrant back waits behind running call");
            }
            2 => {
                mode.set(0);
                weak.upgrade().expect("live routes").back_requested();
                panic!("back route fails");
            }
            _ => {}
        }
    });
    assert_eq!(backs.get(), 2, "both early requests were delivered");

    reenter_mode.set(1);
    routes.back_requested();
    assert_eq!(
        backs.get(),
        4,
        "re-entrant back drains before outer back_requested returns"
    );

    reenter_mode.set(2);
    routes.back_requested();
    let held = super::super::terminal::take_terminal().expect("back route panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("back route fails")
    );
    routes.back_requested();
    assert_eq!(
        backs.get(),
        7,
        "back queued before panic drains ahead of post-panic back"
    );
}

/// Platform history location requests, system Back requests, and predictive-back
/// gestures arriving before their routes are installed share one causal FIFO
/// queue (so installing `route_back_requested` first does not overtake an
/// earlier `location_requested`), and re-entrant or panicking calls on both
/// `route_location_requested` and `route_back_gesture` drain in FIFO order.
fn every_location_request_and_back_gesture_reaches_its_route() {
    use flui_platform::{BackGestureEdge, BackGestureEvent};

    let started = BackGestureEvent::Started {
        edge: BackGestureEdge::Left,
        touch_x: 2.0,
        touch_y: 80.0,
    };
    let progressed = BackGestureEvent::Progressed {
        edge: BackGestureEdge::Left,
        progress: 0.5,
        touch_x: 120.0,
        touch_y: 80.0,
    };
    let cancelled = BackGestureEvent::Cancelled;
    let committed = BackGestureEvent::Committed;

    // 1. Causal FIFO ordering across interleaved pre-installation events when
    //    `route_back_requested` is installed BEFORE `route_location_requested`
    //    and `route_back_gesture` (matching `WindowInstall::observe_window`).
    let causal_routes = WindowRoutes::new();
    causal_routes.location_requested("/note/1".to_owned());
    causal_routes.back_requested();
    causal_routes.back_gesture(started);
    causal_routes.back_gesture(cancelled);
    causal_routes.back_requested();

    let causal_trace = Rc::new(RefCell::new(Vec::<String>::new()));
    let ct1 = Rc::clone(&causal_trace);
    causal_routes.route_back_requested(move || ct1.borrow_mut().push("back".to_owned()));
    assert!(
        causal_trace.borrow().is_empty(),
        "early back_requested must wait behind earlier location_requested"
    );
    let ct2 = Rc::clone(&causal_trace);
    causal_routes.route_location_requested(move |loc| ct2.borrow_mut().push(format!("loc:{loc}")));
    assert_eq!(
        *causal_trace.borrow(),
        ["loc:/note/1".to_owned(), "back".to_owned()],
        "first location and following back flush in causal order, stopping at unrouted back_gesture"
    );
    let ct3 = Rc::clone(&causal_trace);
    causal_routes.route_back_gesture(move |ev| ct3.borrow_mut().push(format!("gesture:{ev:?}")));
    assert_eq!(
        *causal_trace.borrow(),
        [
            "loc:/note/1".to_owned(),
            "back".to_owned(),
            format!("gesture:{started:?}"),
            format!("gesture:{cancelled:?}"),
            "back".to_owned(),
        ],
        "remaining held gestures and trailing back flush in exact causal order"
    );

    // Cross-route re-entrancy (`back_requested` queuing `location_requested` and
    // `back_gesture` before returning) must NOT execute nested inside the active
    // `back_requested` callback; queued items drain after the active callback exits.
    causal_trace.borrow_mut().clear();
    let cross_routes = WindowRoutes::new();
    let weak_cross = Rc::downgrade(&cross_routes);
    let ct_back = Rc::clone(&causal_trace);
    cross_routes.route_back_requested(move || {
        ct_back.borrow_mut().push("back:enter".to_owned());
        let up = weak_cross.upgrade().expect("live cross routes");
        up.location_requested("/cross".to_owned());
        up.back_gesture(committed);
        assert_eq!(
            *ct_back.borrow(),
            ["back:enter".to_owned()],
            "cross-route events queued during back_requested must wait until back_requested finishes"
        );
        ct_back.borrow_mut().push("back:exit".to_owned());
    });
    let ct_loc = Rc::clone(&causal_trace);
    cross_routes
        .route_location_requested(move |loc| ct_loc.borrow_mut().push(format!("loc:{loc}")));
    let ct_gesture = Rc::clone(&causal_trace);
    cross_routes
        .route_back_gesture(move |ev| ct_gesture.borrow_mut().push(format!("gesture:{ev:?}")));
    cross_routes.back_requested();
    assert_eq!(
        *causal_trace.borrow(),
        [
            "back:enter".to_owned(),
            "back:exit".to_owned(),
            "loc:/cross".to_owned(),
            format!("gesture:{committed:?}"),
        ],
        "cross-route re-entrant events must drain strictly after the outer route returns"
    );

    // 2. Re-entrancy and panic recovery on `route_location_requested` and `route_back_gesture`.
    let routes = WindowRoutes::new();
    routes.location_requested("/note/1".to_owned());
    routes.location_requested("/note/2".to_owned());

    let heard_locations = Rc::new(RefCell::new(Vec::new()));
    let loc_log = Rc::clone(&heard_locations);
    let weak_for_loc = Rc::downgrade(&routes);
    routes.route_location_requested(move |loc| {
        loc_log.borrow_mut().push(loc.clone());
        if loc == "/reenter-ok" {
            weak_for_loc
                .upgrade()
                .expect("live routes")
                .location_requested("/queued-ok".to_owned());
            assert_eq!(
                loc_log.borrow().len(),
                3,
                "re-entrant location request waits behind the running route"
            );
        } else if loc == "/reenter-panic" {
            weak_for_loc
                .upgrade()
                .expect("live routes")
                .location_requested("/queued-after-panic".to_owned());
            panic!("location route fails");
        }
    });
    assert_eq!(
        *heard_locations.borrow(),
        ["/note/1".to_owned(), "/note/2".to_owned()],
        "early location requests flush in order when route is set"
    );

    routes.location_requested("/reenter-ok".to_owned());
    assert_eq!(
        *heard_locations.borrow(),
        [
            "/note/1".to_owned(),
            "/note/2".to_owned(),
            "/reenter-ok".to_owned(),
            "/queued-ok".to_owned(),
        ],
        "re-entrant location request drains before outer call returns"
    );

    routes.location_requested("/reenter-panic".to_owned());
    let held = super::super::terminal::take_terminal().expect("location route panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("location route fails")
    );
    routes.location_requested("/after".to_owned());
    assert_eq!(
        *heard_locations.borrow(),
        [
            "/note/1".to_owned(),
            "/note/2".to_owned(),
            "/reenter-ok".to_owned(),
            "/queued-ok".to_owned(),
            "/reenter-panic".to_owned(),
            "/queued-after-panic".to_owned(),
            "/after".to_owned(),
        ],
        "queued location request behind a panic drains ahead of later calls"
    );

    routes.back_gesture(started);
    routes.back_gesture(progressed);
    let heard_gestures = Rc::new(RefCell::new(Vec::new()));
    let gesture_log = Rc::clone(&heard_gestures);
    let weak_for_gesture = Rc::downgrade(&routes);
    let gesture_mode = Rc::new(Cell::new(0_u8));
    let gm = Rc::clone(&gesture_mode);
    routes.route_back_gesture(move |event| {
        gesture_log.borrow_mut().push(event);
        match gm.get() {
            1 => {
                gm.set(0);
                weak_for_gesture
                    .upgrade()
                    .expect("live routes")
                    .back_gesture(cancelled);
                assert_eq!(
                    gesture_log.borrow().len(),
                    3,
                    "re-entrant back_gesture waits behind running call"
                );
            }
            2 => {
                gm.set(0);
                weak_for_gesture
                    .upgrade()
                    .expect("live routes")
                    .back_gesture(committed);
                panic!("gesture route fails");
            }
            _ => {}
        }
    });
    assert_eq!(
        *heard_gestures.borrow(),
        [started, progressed],
        "early back-gesture events flush in order when route is set"
    );

    gesture_mode.set(1);
    routes.back_gesture(started);
    assert_eq!(
        *heard_gestures.borrow(),
        [started, progressed, started, cancelled],
        "re-entrant back_gesture drains before outer back_gesture returns"
    );

    gesture_mode.set(2);
    routes.back_gesture(progressed);
    let held_g = super::super::terminal::take_terminal().expect("gesture route panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held_g.as_ref()),
        Some("gesture route fails")
    );
    routes.back_gesture(cancelled);
    assert_eq!(
        *heard_gestures.borrow(),
        [
            started, progressed, started, cancelled, progressed, committed, cancelled,
        ],
        "queued back_gesture behind a panic drains ahead of later calls"
    );
}

/// Reports of popups reach their route in order, one the window system makes
/// from inside the route after it, and one that failed the route loses none
/// behind it.
///
/// Red-check: call the slot without keeping the report, and the one made from inside the route is
/// lost.
/// ```diff
/// src/app/runner/window_routes.rs
/// -            self.held.borrow_mut().popups.push_back((id, event));
/// -            self.deliver_held_popups();
/// +            let _ = self.popup.call((id, event));
/// ```
fn every_popup_report_reaches_its_route_in_order() {
    let ids = flui_foundation::IdMint::<PopupId>::new();
    let (menu, submenu) = (ids.next().expect("an id"), ids.next().expect("an id"));
    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    let system = PopupEvent::Dismissed(PopupDismissal::System);

    let routes = WindowRoutes::new();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let window = Rc::downgrade(&routes);
    routes.route_popup(move |id, event| {
        log.borrow_mut().push((id, event));
        if event == gone {
            let window = window.upgrade().expect("live routes");
            window.popup(menu, system);
            assert_eq!(log.borrow().len(), 1, "not from inside the route");
            panic!("the route fails");
        }
    });
    routes.popup(submenu, gone);
    let held = super::super::terminal::take_terminal().expect("the route's panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("the route fails")
    );
    routes.popup(submenu, system);
    assert_eq!(
        *heard.borrow(),
        [(submenu, gone), (menu, system), (submenu, system)]
    );
}

/// Reports of native views reach their route in order, one made from inside the route after it,
/// and one that failed the route loses none behind it.
///
/// Red-check: call the slot without keeping the report, and the one made from inside the route is
/// lost.
/// ```diff
/// src/app/runner/window_routes.rs
/// -            self.held.borrow_mut().native_views.push_back((id, event));
/// -            self.deliver_held_native_views();
/// +            let _ = self.native_view.call((id, event));
/// ```
fn every_native_view_report_reaches_its_route_in_order() {
    let ids = flui_foundation::IdMint::<NativeViewId>::new();
    let (page, map) = (ids.next().expect("an id"), ids.next().expect("an id"));

    let routes = WindowRoutes::new();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let window = Rc::downgrade(&routes);
    routes.native_view(page, NativeViewEvent::Ready);
    routes.route_native_view(move |id, event| {
        log.borrow_mut().push((id, event.clone()));
        if event == NativeViewEvent::Focused {
            let window = window.upgrade().expect("live routes");
            window.native_view(map, NativeViewEvent::Ready);
            assert_eq!(log.borrow().len(), 2, "not from inside the route");
            panic!("the route fails");
        }
    });
    routes.native_view(page, NativeViewEvent::Focused);
    let held = super::super::terminal::take_terminal().expect("the route's panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("the route fails")
    );
    routes.native_view(page, NativeViewEvent::Placed);
    assert_eq!(
        *heard.borrow(),
        [
            (page, NativeViewEvent::Ready),
            (page, NativeViewEvent::Focused),
            (map, NativeViewEvent::Ready),
            (page, NativeViewEvent::Placed),
        ]
    );
}

/// A route that sets its successor and then panics is displaced, and
/// destroyed under containment: a capture whose drop panics too leaves the
/// route's own failure the one the window holds, and the successor is reached.
///
/// If reverted: drop the displaced route plainly and the capture's panic
/// replaces the route's.
fn a_displaced_route_is_destroyed_under_containment() {
    struct FailsOnDrop;
    impl Drop for FailsOnDrop {
        fn drop(&mut self) {
            panic!("the capture fails");
        }
    }

    let routes = WindowRoutes::new();
    let successor = Rc::new(Cell::new(false));
    let reached = Rc::clone(&successor);
    let weak = Rc::downgrade(&routes);
    let capture = FailsOnDrop;
    routes.route_state_changed(move || {
        let _held = &capture;
        let reached = Rc::clone(&reached);
        weak.upgrade()
            .expect("live routes")
            .route_state_changed(move || reached.set(true));
        panic!("the route fails");
    });
    routes.state_changed();
    let held = super::super::terminal::take_terminal().expect("the route's panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("the route fails"),
        "the displaced route's drop replaced its failure"
    );
    routes.state_changed();
    assert!(successor.get(), "the successor set before the panic lost");
}

/// A frame route that panics is answered `Failed` and stays off the loop's
/// terminal failure even when its diagnostic panics too, here a subscriber
/// failing on the error event.
///
/// If reverted: emit the diagnostic outside containment and the
/// subscriber's panic escapes the frame's answer.
fn a_failed_frame_is_answered_when_its_diagnostic_panics() {
    use crate::app::window_test_support::PanicsOnEvent;

    let routes = WindowRoutes::new();
    routes.route_frame_requested(|_| panic!("the frame fails"));
    let events = std::sync::Arc::default();
    let answer =
        tracing::subscriber::with_default(PanicsOnEvent(std::sync::Arc::clone(&events)), || {
            routes.frame_requested(FrameRequest::new(EventTime::from_nanos(1)))
        });
    assert_eq!(answer, FrameOutcome::Failed);
    assert_eq!(
        events.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the failed frame was logged"
    );
    assert!(
        super::super::terminal::take_terminal().is_none(),
        "a failed frame ended the loop"
    );
}

/// A second terminal failure, refused because the loop holds the first, is
/// logged under containment: a subscriber that panics on that log leaves
/// the first failure the one the loop resumes.
///
/// If reverted: log the refused failure outside containment and the
/// subscriber's panic escapes the window's handler.
fn a_refused_terminal_failure_is_logged_under_containment() {
    use crate::app::window_test_support::PanicsOnEvent;

    let routes = WindowRoutes::new();
    routes.route_state_changed(|| panic!("the first route fails"));
    routes.route_surface_changed(|_| panic!("the second route fails"));
    routes.state_changed();
    let events = std::sync::Arc::default();
    tracing::subscriber::with_default(PanicsOnEvent(std::sync::Arc::clone(&events)), || {
        routes.surface_changed(SurfaceChange::Release);
    });
    assert!(
        events.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "the refused failure was logged"
    );
    let held = super::super::terminal::take_terminal().expect("the first panic is held");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("the first route fails")
    );
}

#[test]
fn window_routes_contract() {
    let rows: &[(&str, fn())] = &[
        (
            "every back request reaches its route",
            every_back_request_reaches_its_route,
        ),
        (
            "every location request and back gesture reaches its route",
            every_location_request_and_back_gesture_reaches_its_route,
        ),
        (
            "every popup report reaches its route in order",
            every_popup_report_reaches_its_route_in_order,
        ),
        (
            "every native view report reaches its route in order",
            every_native_view_report_reaches_its_route_in_order,
        ),
        (
            "the input route hears everything before it in order",
            the_input_route_hears_everything_before_it_in_order,
        ),
        (
            "state, frame and surface wait for their routes",
            state_frame_and_surface_wait_for_their_routes,
        ),
        (
            "a close request before its route is asked once",
            a_close_request_before_its_route_is_asked_once,
        ),
        (
            "a close heard early runs its route",
            a_close_heard_early_runs_its_route,
        ),
        (
            "a route survives its panic and yields to its successor",
            a_route_survives_its_panic_and_yields_to_its_successor,
        ),
        (
            "a failed frame is answered and not terminal",
            a_failed_frame_is_answered_and_not_terminal,
        ),
        (
            "a displaced route is destroyed under containment",
            a_displaced_route_is_destroyed_under_containment,
        ),
        (
            "a failed frame is answered when its diagnostic panics",
            a_failed_frame_is_answered_when_its_diagnostic_panics,
        ),
        (
            "a refused terminal failure is logged under containment",
            a_refused_terminal_failure_is_logged_under_containment,
        ),
    ];
    let failed: Vec<_> = rows
        .iter()
        .filter(|(_, row)| flui_foundation::panic::catch(*row).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
fn reentrant_input_state_surface_and_frame_drain_before_returning() {
    let routes = WindowRoutes::new();

    // Reentrant input during fast-path input dispatch drains before returning.
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let inputs_log = Rc::clone(&inputs);
    let routes_for_input = Rc::clone(&routes);
    routes.route_input(move |_popup, input| {
        let is_first = inputs_log.borrow().is_empty();
        inputs_log.borrow_mut().push(input);
        if is_first {
            assert_eq!(
                routes_for_input.input(PlatformInput::Ime(ImeEvent::Disabled)),
                DispatchEventResult::DEFERRED
            );
        }
        DispatchEventResult::resolved(false, true)
    });
    assert_eq!(
        routes.input(PlatformInput::Ime(ImeEvent::Enabled)),
        DispatchEventResult::resolved(false, true)
    );
    assert_eq!(
        inputs.borrow().len(),
        2,
        "reentrant input must drain before outer input() returns"
    );

    // Reentrant state_changed drains before returning.
    let states = Rc::new(Cell::new(0usize));
    let states_count = Rc::clone(&states);
    let routes_for_state = Rc::clone(&routes);
    routes.route_state_changed(move || {
        let n = states_count.get();
        states_count.set(n + 1);
        if n == 0 {
            routes_for_state.state_changed();
        }
    });
    routes.state_changed();
    assert_eq!(
        states.get(),
        2,
        "reentrant state_changed must drain before outer call returns"
    );

    // Reentrant surface_changed drains before returning.
    let surfaces = Rc::new(RefCell::new(Vec::new()));
    let surfaces_log = Rc::clone(&surfaces);
    let routes_for_surface = Rc::clone(&routes);
    routes.route_surface_changed(move |change| {
        let is_first = surfaces_log.borrow().is_empty();
        surfaces_log.borrow_mut().push(change);
        if is_first {
            routes_for_surface.surface_changed(SurfaceChange::Rebuild);
        }
    });
    routes.surface_changed(SurfaceChange::Release);
    assert_eq!(
        *surfaces.borrow(),
        vec![SurfaceChange::Release, SurfaceChange::Rebuild],
        "reentrant surface_changed must drain before outer call returns"
    );

    // Reentrant frame_requested drains before returning.
    let frames = Rc::new(RefCell::new(Vec::new()));
    let frames_log = Rc::clone(&frames);
    let routes_for_frame = Rc::clone(&routes);
    routes.route_frame_requested(move |req| {
        let is_first = frames_log.borrow().is_empty();
        frames_log.borrow_mut().push(req.vsync);
        if is_first {
            assert_eq!(
                routes_for_frame.frame_requested(FrameRequest::new(EventTime::from_nanos(20))),
                FrameOutcome::Declined
            );
        }
        FrameOutcome::Produced
    });
    assert_eq!(
        routes.frame_requested(FrameRequest::new(EventTime::from_nanos(10))),
        FrameOutcome::Produced
    );
    assert_eq!(
        *frames.borrow(),
        vec![EventTime::from_nanos(10), EventTime::from_nanos(20)],
        "reentrant frame_requested must drain before outer call returns"
    );
}

/// The runner paths that open a window, each in an application run on the
/// headless platform. Input waits for its route only between a window's open
/// and the end of the owner turn that installs it: once that turn is over
/// the route is set and has heard everything, so the held queue never
/// outlives it.
#[cfg(all(
    feature = "testing",
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
mod runner_paths {
    use flui_platform::PlatformWindow;
    use flui_view::NewWindow;
    use flui_widgets::SizedBox;

    use super::WindowRoutes;
    use crate::app::Application;
    use crate::testing::{HeadlessRun, HeadlessRunHandle};

    fn started() -> HeadlessRunHandle {
        HeadlessRun::start(Application::new(), SizedBox::shrink())
    }

    /// How many inputs wait for the window's input route; `None` once the
    /// route is set and has heard them all, so input reaches the
    /// presentation as it arrives.
    fn waiting(window: &(impl PlatformWindow + ?Sized)) -> Option<usize> {
        let routes = WindowRoutes::of(window);
        let waiting = routes.held.borrow().inputs.len();
        (waiting > 0 || !routes.input.is_set()).then_some(waiting)
    }

    fn the_main_window() {
        let run = started();
        let windows = run.open_windows();
        assert_eq!(windows.len(), 1, "the main window opens as the run starts");
        assert_eq!(
            waiting(&windows[0]),
            None,
            "the main window is installed by the call that opens it"
        );
        run.join().expect("the run ends");
    }

    fn a_window_opened_through_windows() {
        let run = HeadlessRun::start(
            Application::new().on_ready(|_, windows| {
                windows
                    .expect("the desktop runner hands on_ready the capability")
                    .open(NewWindow::new(), SizedBox::shrink())
                    .expect("the open is admitted")
                    .detach();
            }),
            SizedBox::shrink(),
        );
        for _ in 0..4 {
            if run.open_windows().len() == 2 {
                break;
            }
            run.run_owner_turn();
        }
        let windows = run.open_windows();
        assert_eq!(windows.len(), 2, "the main window and the opened one");
        assert_eq!(
            waiting(&windows[1]),
            None,
            "the owner turn that opens the window installs its content and its input route"
        );
        run.join().expect("the run ends");
    }

    fn location_and_back_gesture_reach_the_mounted_router() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use flui_platform::{BackGestureEdge, BackGestureEvent, WindowHandler as _};
        use flui_view::prelude::*;
        use flui_widgets::{Routable, Router, RouterHandle};

        #[derive(Routable, Clone, Debug, PartialEq)]
        enum RunRoute {
            #[route("/")]
            Home,
            #[route("/note/:id")]
            Note { id: u32 },
        }

        let captured: Rc<RefCell<Option<RouterHandle<RunRoute>>>> = Rc::default();
        let cap = Rc::clone(&captured);
        let root = Router::new(RunRoute::Home, move |_route: &RunRoute, ctx| {
            *cap.borrow_mut() = Router::<RunRoute>::of(ctx).ok();
            SizedBox::new(10.0, 10.0).boxed()
        });

        let run = HeadlessRun::start(Application::new(), root);
        for _ in 0..4 {
            run.run_owner_turn();
        }
        let windows = run.open_windows();
        let routes = WindowRoutes::of(&windows[0]);
        let handle = captured.borrow().clone().expect("mounted router handle");
        assert_eq!(handle.stack(), vec![RunRoute::Home]);

        // Drive `WindowHandler::location_requested` through `WindowRoutes` ->
        // `WindowInstall::observe_window` -> `RuntimeEvent::SystemLocation` -> `UiRuntime`.
        routes.location_requested("/note/7".to_owned());
        for _ in 0..4 {
            run.run_owner_turn();
        }
        assert_eq!(
            handle.stack(),
            vec![RunRoute::Home, RunRoute::Note { id: 7 }],
            "WindowHandler::location_requested must navigate the mounted Router end-to-end"
        );

        // Drive `WindowHandler::back_gesture` (`Started` -> `Progressed` -> `Committed`)
        // through the full runner dispatch pipeline to pop `/note/7`.
        routes.back_gesture(BackGestureEvent::Started {
            edge: BackGestureEdge::Left,
            touch_x: 0.0,
            touch_y: 50.0,
        });
        routes.back_gesture(BackGestureEvent::Progressed {
            edge: BackGestureEdge::Left,
            progress: 0.6,
            touch_x: 120.0,
            touch_y: 50.0,
        });
        routes.back_gesture(BackGestureEvent::Committed);
        for _ in 0..6 {
            run.run_owner_turn();
        }
        assert_eq!(
            handle.stack(),
            vec![RunRoute::Home],
            "WindowHandler::back_gesture Committed must pop the mounted Router end-to-end"
        );
        run.join().expect("the run ends");
    }

    #[test]
    fn every_runner_path_routes_input_by_the_end_of_its_installing_turn() {
        crate::table_test::run_table(
            "every_runner_path_routes_input_by_the_end_of_its_installing_turn",
            &[
                ("the main window", the_main_window as fn()),
                (
                    "a window opened through Windows",
                    a_window_opened_through_windows as fn(),
                ),
                (
                    "location and back gesture reach the mounted router",
                    location_and_back_gesture_reach_the_mounted_router as fn(),
                ),
            ],
        );
    }
}
