//! Public-API tests for `Hero`.
//!
//! Driven through the real `flui_widgets::prelude` surface and a
//! frame of a UI runtime — the production path. If `Hero` or `HeroController` were
//! not exported, this file would not compile.
//!
//! A flight is observed the only way public API allows: by scanning the render tree
//! (`Frame::render_all`) for the shuttle's `RenderIgnorePointer`
//! across the whole transition rather than at one fragile frame.
//! `max == 1` means a single shuttle flew and never stacked; `end == 0` means it
//! landed. Entry-count and internal-state assertions go through the temporary
//! test-access path instead (`hero_flight.rs`, ADR-0083 §4).
//!
//! # Scenarios
//!
//! Heroes animate; a stateful hero child's state survives the flight; a
//! destination hero disappearing mid-flight is handled; a push interrupted by
//! a pop is diverted; one route with two heroes of the same tag logs instead
//! of throwing.

use std::time::Duration;
use std::{cell::Cell, rc::Rc};

use crate::common::in_window;
use flui_objects::RenderIgnorePointer;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::tap_at;
use flui_widgets::__test_access::{Navigator, NavigatorHandle};
use flui_widgets::prelude::*;

const TRANSITION: Duration = Duration::from_millis(100);
const FRAME: Duration = Duration::from_millis(16);
/// Enough 16 ms frames to run a 100 ms transition to completion, twice over.
const SETTLE: usize = 16;

/// A window of 400 by 400 that shows a `Navigator` and **nothing else**: no
/// `HeroControllerScope`, no manual `add_observer`. The Navigator creates its own default
/// `HeroController`, so heroes fly with zero boilerplate. This is exactly what an app author
/// writes.
fn shown(navigator: &NavigatorHandle) -> Tester {
    in_window(Navigator::new(navigator.clone()), 400, 400)
}

/// How many shuttle `RenderIgnorePointer`s are currently airborne.
fn shuttles(t: &mut Tester) -> usize {
    t.frame().render_all::<Mounted<RenderIgnorePointer>>().len()
}

/// Pump `frames` and report `(max shuttles seen at any frame, shuttles at the end)`.
///
/// The maximum is counted *including* the state on entry, so a divert pushed just
/// before the call is observed. Deterministic: `pump_for` advances a virtual clock, so
/// the animation timeline is fixed run to run.
fn run(t: &mut Tester, frames: usize) -> (usize, usize) {
    let mut max = shuttles(t);
    for _ in 0..frames {
        t.pump_for(FRAME);
        max = max.max(shuttles(t));
    }
    (max, shuttles(t))
}

/// A `PageRoute` whose page centres one `Hero` tagged `"shared"`.
fn hero_page() -> PageRoute<i32> {
    PageRoute::<i32>::new(|_ctx, _p, _s| {
        Center::new()
            .child(Hero::new(
                ValueKey::new("shared"),
                SizedBox::new(30.0, 20.0),
            ))
            .into_view()
            .boxed()
    })
    .transition_duration(TRANSITION)
}

fn seeded() -> NavigatorHandle {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(hero_page());
    navigator
}

/// **A push flight runs and settles, through the public API.** Pushing a second hero
/// page raises a shuttle in the overlay; running the transition to completion lands it.
///
/// This is the **automatic** path: no controller is attached by hand. A shuttle proves
/// the Navigator created its own default controller.
///
/// Red-check: install no default controller (no shuttle flies).
/// ```diff
/// src/navigator/navigator.rs
/// -                    if already_manual {
/// +                    if true {
/// ```
#[test]
pub(crate) fn a_hero_push_flight_runs_and_settles() {
    let navigator = seeded();
    let mut t = shown(&navigator);

    let _push = navigator.push(hero_page());
    let (max, end) = run(&mut t, SETTLE);

    assert_eq!(max, 1, "exactly one shuttle flew");
    assert_eq!(end, 0, "and it landed — no shuttle remains");
    assert_eq!(navigator.route_ids().len(), 2, "the push completed");
    t.finish();
}

#[test]
pub(crate) fn replacing_the_hero_observer_inside_its_builder_cancels_the_flight() {
    for divert in [false, true] {
        let navigator = seeded();
        let mut t = shown(&navigator);
        if divert {
            let _push = navigator.push(hero_page());
            t.pump_for(FRAME);
            t.pump_for(FRAME);
            assert_eq!(shuttles(&mut t), 1, "the old flight is already airborne");
        }
        let replacement = HeroController::new();
        let replaced = Rc::new(Cell::new(false));
        let taps = Rc::new(Cell::new(0));
        let route = PageRoute::<i32>::new({
            let navigator = navigator.clone();
            let replacement = Rc::clone(&replacement);
            let replaced = Rc::clone(&replaced);
            let taps = Rc::clone(&taps);
            move |_ctx, _primary, _secondary| {
                let navigator = navigator.clone();
                let replacement = Rc::clone(&replacement);
                let replaced = Rc::clone(&replaced);
                let taps = Rc::clone(&taps);
                Center::new()
                    .child(
                        Hero::new(
                            ValueKey::new("shared"),
                            GestureDetector::new()
                                .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                                .on_tap(move |_| taps.set(taps.get() + 1))
                                .child(SizedBox::new(60.0, 45.0)),
                        )
                        .flight_shuttle_builder(
                            move |_animation, _direction, _from, to| {
                                if !replaced.replace(true) {
                                    navigator.add_observer(replacement.clone());
                                }
                                to.clone()
                            },
                        ),
                    )
                    .into_view()
                    .boxed()
            }
        })
        .transition_duration(TRANSITION);

        let _push = navigator.push(route);
        t.pump_for(FRAME);
        assert!(
            replaced.get(),
            "the real shuttle builder replaced its observer"
        );
        t.pump_for(FRAME);
        assert_eq!(
            shuttles(&mut t),
            0,
            "a detached observer cannot publish the flight its builder cancelled"
        );
        t.perform(&tap_at(LogicalPoint::new(200.0, 200.0)));
        t.pump_for(FRAME);
        assert_eq!(
            taps.get(),
            1,
            "cancellation restores the new destination child"
        );

        let _next = navigator.push(hero_page());
        let (max, end) = run(&mut t, SETTLE);
        assert_eq!(max, 1, "the replacement controller flies one fresh shuttle");
        assert_eq!(end, 0, "the replacement flight lands");
        t.finish();
    }
}

#[test]
pub(crate) fn replacing_the_hero_observer_cancels_queued_measurement() {
    let navigator = seeded();
    let mut t = shown(&navigator);
    let _push = navigator.push(hero_page());
    navigator.add_observer(HeroController::new());
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert_eq!(
        shuttles(&mut t),
        0,
        "cancelled measurement cannot launch a flight"
    );
    let _next = navigator.push(hero_page());
    let (max, end) = run(&mut t, SETTLE);
    assert_eq!(max, 1, "the new observer admits a fresh flight");
    assert_eq!(end, 0);
    t.finish();
}

#[test]
pub(crate) fn a_failed_hero_builder_restores_its_child_and_allows_a_fresh_flight() {
    for divert in [false, true] {
        let navigator = seeded();
        let mut t = shown(&navigator);
        if divert {
            let _push = navigator.push(hero_page());
            t.pump_for(FRAME);
            t.pump_for(FRAME);
            assert_eq!(shuttles(&mut t), 1);
        }
        let fail_once = Rc::new(Cell::new(true));
        let taps = Rc::new(Cell::new(0));
        let page = PageRoute::<i32>::new({
            let fail_once = Rc::clone(&fail_once);
            let taps = Rc::clone(&taps);
            move |_ctx, _primary, _secondary| {
                let taps = Rc::clone(&taps);
                let fail_once = Rc::clone(&fail_once);
                Center::new()
                    .child(
                        Hero::new(
                            ValueKey::new("shared"),
                            GestureDetector::new()
                                .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                                .on_tap(move |_| taps.set(taps.get() + 1))
                                .child(SizedBox::new(60.0, 45.0)),
                        )
                        .flight_shuttle_builder(
                            move |_animation, _direction, _from, to| {
                                assert!(!fail_once.replace(false), "authored Hero builder failure");
                                to.clone()
                            },
                        ),
                    )
                    .into_view()
                    .boxed()
            }
        })
        .transition_duration(TRANSITION);
        let _push = navigator.push(page);
        let failure = flui_foundation::panic::catch(|| t.pump_for(FRAME))
            .expect_err("the authored builder failure propagates");
        assert_eq!(failure.text(), Some("authored Hero builder failure"),);
        t.pump_for(FRAME);
        assert_eq!(shuttles(&mut t), 0, "failed construction leaves no shuttle");
        t.perform(&tap_at(LogicalPoint::new(200.0, 200.0)));
        t.pump_for(FRAME);
        assert_eq!(
            taps.get(),
            1,
            "the destination child is restored for hit testing"
        );
        let _next = navigator.push(hero_page());
        let (max, end) = run(&mut t, SETTLE);
        assert_eq!(
            max, 1,
            "the same controller admits another flight after failure"
        );
        assert_eq!(end, 0);
        t.finish_unchecked("a builder of the page panicked in one of its steps");
    }
}

#[test]
pub(crate) fn hero_builder_cancellation_and_failure_account_for_the_matched_tail() {
    for behavior in ["cancel", "one_failure", "competing"] {
        let replace = behavior == "cancel";
        let source = || {
            PageRoute::<i32>::new(|_ctx, _primary, _secondary| {
                Column::new((
                    Hero::new(ValueKey::new("one"), SizedBox::new(30.0, 20.0)),
                    Hero::new(ValueKey::new("two"), SizedBox::new(30.0, 20.0)),
                ))
                .into_view()
                .boxed()
            })
            .transition_duration(TRANSITION)
        };
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        navigator.seed_initial(source());
        let mut t = shown(&navigator);
        let calls = Rc::new(Cell::new(0));
        let page = PageRoute::<i32>::new({
            let navigator = navigator.clone();
            let calls = Rc::clone(&calls);
            move |_ctx, _primary, _secondary| {
                let hero = |name: &'static str| {
                    let navigator = navigator.clone();
                    let calls = Rc::clone(&calls);
                    Hero::new(ValueKey::new(name), SizedBox::new(60.0, 45.0))
                        .flight_shuttle_builder(move |_animation, _direction, _from, to| {
                            let previous = calls.get();
                            calls.set(previous + 1);
                            if previous == 0 {
                                if replace {
                                    navigator.add_observer(HeroController::new());
                                } else {
                                    panic!("first matched Hero builder failure");
                                }
                            } else if previous == 1 && behavior == "competing" {
                                panic!("second matched Hero builder failure");
                            }
                            to.clone()
                        })
                };
                Column::new((hero("one"), hero("two"))).into_view().boxed()
            }
        })
        .transition_duration(TRANSITION);
        let _push = navigator.push(page);
        let result = flui_foundation::panic::catch(|| t.pump_for(FRAME));
        if replace {
            result.expect("observer replacement is a healthy cancellation");
        } else {
            let failure = result.expect_err("the first builder failure propagates after the tail");
            assert_eq!(failure.text(), Some("first matched Hero builder failure"));
        }
        t.pump_for(FRAME);
        assert_eq!(
            calls.get(),
            if replace { 1 } else { 2 },
            "cancellation refuses the tail; failure delivers its healthy peer"
        );
        assert_eq!(
            shuttles(&mut t),
            usize::from(behavior == "one_failure"),
            "only admitted healthy work flies"
        );
        run(&mut t, SETTLE);
        let _next = navigator.push(source());
        let (max, end) = run(&mut t, SETTLE);
        assert_eq!(max, 2, "both tags remain usable after recovery");
        assert_eq!(end, 0);
        if replace {
            t.finish();
        } else {
            t.finish_unchecked("a builder of the page panicked in one of its steps");
        }
    }
}

// ============================================================================
// Advanced hooks — public surface, placeholder shape
// ============================================================================

// ============================================================================
// Automatic attach, scope.none, nested isolation, manual path
// ============================================================================
