//! A precision-touchpad pan reaches the same owners a touch drag would: a
//! pan-only `GestureDetector`, or the `Scrollable` the ownership table picks
//! (ADR-0251). A swipe of three fingers reaches swipe recognizers, and no
//! scrollable.

use std::{cell::RefCell, rc::Rc};

use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::ScrollPhase;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::{Gesture, Wheel};
use flui_view::IntoView;
use flui_widgets::{
    DragSlot, GestureDetector, ScrollController, ScrollView, SingleChildScrollView, SizedBox,
};

/// Why a mounted subject of this file breaks a rule of the screen: it stands alone, and what
/// answers for it (its name, its keys, the action beside the gesture) is the application's.
const BARE: &str = "the subject stands alone, without what an application puts around it";

/// `view` in a window 300 pixels square.
fn mount(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::tight(Size::new(300.0, 300.0)).child(view))
}

/// A pan of the given steps (scroll deltas) at the centre of the window, from `Began` to
/// `Ended`, eight milliseconds apart.
fn pan(t: &mut Tester, steps: &[(f64, f64)]) {
    let step = Duration::from_millis(8);
    let begun = Wheel::at(LogicalPoint::new(150.0, 150.0))
        .precise()
        .in_phase(ScrollPhase::Began, 0.0, 0.0);
    let moved = steps.iter().fold(begun, |wheel, &(dx, dy)| {
        wheel.hold(step).in_phase(ScrollPhase::Changed, dx, dy)
    });
    let wheel = moved.hold(step).in_phase(ScrollPhase::Ended, 0.0, 0.0);
    t.perform(&Gesture::new().wheel(wheel).build());
}

fn list(controller: &ScrollController, height: f64) -> SingleChildScrollView {
    SingleChildScrollView::new()
        .controller(controller.clone())
        .child(SizedBox::new(300.0, height))
}

#[test]
pub(crate) fn a_touchpad_pan_drives_a_pan_only_gesture_detector() {
    let starts = Rc::new(RefCell::new(0_u32));
    let updates = Rc::new(RefCell::new(0_u32));
    let (started, updated) = (Rc::clone(&starts), Rc::clone(&updates));
    let mut t = mount(
        GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .drag(
                DragSlot::pan()
                    .on_start(move |_, _| *started.borrow_mut() += 1)
                    .on_update(move |_, _| *updated.borrow_mut() += 1),
            )
            .child(SizedBox::new(300.0, 300.0)),
    );
    pan(&mut t, &[(0.0, 40.0), (0.0, 40.0), (0.0, 40.0)]);
    assert_eq!(*starts.borrow(), 1, "the pan began once");
    assert!(*updates.borrow() >= 1, "the pan moved the detector");
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn a_scrollable_inside_a_horizontal_drag_wins_a_vertical_pan() {
    let controller = ScrollController::new();
    let drags = Rc::new(RefCell::new(0_u32));
    let started = Rc::clone(&drags);
    let mut t = mount(
        GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .drag(DragSlot::horizontal().on_start(move |_, _| *started.borrow_mut() += 1))
            .child(list(&controller, 1000.0)),
    );
    pan(&mut t, &[(0.0, 40.0), (0.0, 40.0), (0.0, 40.0)]);
    assert!(
        controller.pixels() > 0.0,
        "the list scrolled with the pan: {}",
        controller.pixels()
    );
    assert_eq!(*drags.borrow(), 0, "the horizontal drag did not start");
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn a_horizontal_pan_beside_a_vertical_list_goes_to_the_drag() {
    let controller = ScrollController::new();
    let drags = Rc::new(RefCell::new(0_u32));
    let started = Rc::clone(&drags);
    let mut t = mount(
        GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .drag(DragSlot::horizontal().on_start(move |_, _| *started.borrow_mut() += 1))
            .child(list(&controller, 1000.0)),
    );
    pan(&mut t, &[(40.0, 0.0), (40.0, 0.0), (40.0, 0.0)]);
    assert_eq!(*drags.borrow(), 1, "the horizontal drag took the pan");
    assert_eq!(controller.pixels(), 0.0, "the list stayed put");
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn a_list_with_nowhere_to_go_leaves_the_pan_to_the_drag() {
    let controller = ScrollController::new();
    let drags = Rc::new(RefCell::new(0_u32));
    let started = Rc::clone(&drags);
    let mut t = mount(
        GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .drag(DragSlot::pan().on_start(move |_, _| *started.borrow_mut() += 1))
            .child(list(&controller, 100.0)),
    );
    pan(&mut t, &[(0.0, 40.0), (0.0, 40.0), (0.0, 40.0)]);
    assert_eq!(*drags.borrow(), 1, "the list sat the contest out");
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn a_plain_list_scrolls_with_a_touchpad_pan_as_before() {
    let controller = ScrollController::new();
    let mut t = mount(list(&controller, 1000.0));
    pan(&mut t, &[(0.0, 40.0), (0.0, 40.0)]);
    assert_eq!(controller.pixels(), 80.0);
    t.finish();
}

/// A swipe recognizer for each axis, the vertical one around the horizontal
/// one, over a list that can scroll: the edges each reported, by the kind of
/// device that swiped.
mod swipes {
    use std::cell::RefCell;
    use std::num::NonZeroU8;
    use std::rc::Rc;
    use std::time::Duration;

    use flui_foundation::geometry::{Axis, Offset, Point};
    use flui_interaction::events::{
        PointerEvent, PointerId, PointerKind, PointerPosition, PointerRole, PointerSource,
        SwipeOffset, TouchpadSwipeEvent, TouchpadSwipePhase,
    };
    use flui_interaction::gesture::{PhysicalEdge, SwipeGestureRecognizer, SwipeStart};
    use flui_platform::EventTime;
    use flui_testing::scenario::Tester;
    use flui_view::environment::GestureArenaScope;
    use flui_view::prelude::*;
    use flui_widgets::prelude::HitTestBehavior;
    use flui_widgets::{Listener, ScrollController};

    pub(super) type Swiped = Rc<RefCell<Vec<(Axis, PhysicalEdge, PointerKind)>>>;

    #[derive(Clone)]
    pub(super) struct Swipes {
        pub(super) swiped: Swiped,
        pub(super) list: ScrollController,
        /// Where the inner, horizontal recognizer's swipes may start.
        pub(super) horizontal: SwipeStart,
    }

    impl View for Swipes {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }

    pub(super) struct State {
        vertical: Rc<SwipeGestureRecognizer>,
        horizontal: Rc<SwipeGestureRecognizer>,
    }

    fn recognizer(
        ctx: &dyn LifecycleContext,
        (axis, start): (Axis, SwipeStart),
        swiped: &Swiped,
    ) -> Rc<SwipeGestureRecognizer> {
        let swiped = Rc::clone(swiped);
        SwipeGestureRecognizer::builder(GestureArenaScope::of(ctx), start)
            .on_swipe(move |details| {
                swiped
                    .borrow_mut()
                    .push((axis, details.towards, details.kind));
            })
            .build()
    }

    impl StatefulView for Swipes {
        type State = State;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> State {
            State {
                vertical: recognizer(
                    ctx,
                    (Axis::Vertical, SwipeStart::Anywhere(Axis::Vertical)),
                    &self.swiped,
                ),
                horizontal: recognizer(ctx, (Axis::Horizontal, self.horizontal), &self.swiped),
            }
        }
    }

    impl ViewState<Swipes> for State {
        fn build(&self, view: &Swipes, _: &dyn BuildContext) -> impl IntoView {
            Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .recognizer(&self.vertical)
                .child(
                    Listener::new()
                        .behavior(HitTestBehavior::Opaque)
                        .recognizer(&self.horizontal)
                        .child(super::list(&view.list, 1000.0)),
                )
        }
    }

    /// A swipe of three fingers from the middle, `step` a sample, six samples
    /// 16 ms apart, then the lift.
    pub(super) fn swipe(t: &mut Tester, step: Offset<f64>) {
        let mut at = Duration::ZERO;
        let mut report = |t: &mut Tester, after: u64, phase: TouchpadSwipePhase| {
            t.pump_for(Duration::from_millis(after));
            at += Duration::from_millis(after);
            t.platform()
                .pointer(PointerEvent::TouchpadSwipe(TouchpadSwipeEvent::new(
                    PointerSource::new(
                        PointerId::try_from(9_u64).expect("nonzero"),
                        PointerKind::Trackpad,
                    )
                    .with_role(PointerRole::Primary),
                    EventTime::from_nanos(0) + at,
                    PointerPosition::try_new(Point::new(150.0, 150.0)).expect("finite"),
                    NonZeroU8::new(3).expect("three fingers"),
                    phase,
                )));
        };
        report(t, 0, TouchpadSwipePhase::Start);
        let mut travel = Offset::new(0.0, 0.0);
        for _ in 0..6 {
            travel += step;
            let travelled = SwipeOffset::try_new(travel).expect("finite");
            report(t, 16, TouchpadSwipePhase::Update(travelled));
        }
        report(t, 8, TouchpadSwipePhase::End);
    }
}

/// A touchpad swipe of three fingers is a gesture, never a scroll: the swipe
/// recognizer of its axis takes it from the arena keyed by the swipe's
/// pointer and reports the edge it heads to as a trackpad's, the recognizer of
/// the other axis loses it, and the list under both never moves. A swipe
/// recognizer that only takes swipes from an edge takes no touchpad swipe,
/// which starts where the cursor rests, not from an edge.
#[test]
pub(crate) fn a_touchpad_swipe_is_a_gesture_and_no_scroll() {
    use flui_foundation::geometry::{Axis, Offset};
    use flui_interaction::gesture::{PhysicalEdge, SwipeStart};
    use flui_platform::input::pointer::PointerKind;

    let anywhere = SwipeStart::Anywhere(Axis::Horizontal);
    let from_left = SwipeStart::FromEdge(PhysicalEdge::Left);
    let swiped_to = |axis, edge| vec![(axis, edge, PointerKind::Trackpad)];
    for (horizontal, step, expected) in [
        (
            anywhere,
            Offset::new(40.0, 2.0),
            swiped_to(Axis::Horizontal, PhysicalEdge::Right),
        ),
        (
            anywhere,
            Offset::new(-40.0, 0.0),
            swiped_to(Axis::Horizontal, PhysicalEdge::Left),
        ),
        (
            anywhere,
            Offset::new(1.0, 40.0),
            swiped_to(Axis::Vertical, PhysicalEdge::Bottom),
        ),
        (
            anywhere,
            Offset::new(0.0, -40.0),
            swiped_to(Axis::Vertical, PhysicalEdge::Top),
        ),
        (from_left, Offset::new(40.0, 0.0), Vec::new()),
    ] {
        let swiped = swipes::Swiped::default();
        let list = ScrollController::new();
        let mut t = mount(swipes::Swipes {
            swiped: Rc::clone(&swiped),
            list: list.clone(),
            horizontal,
        });
        swipes::swipe(&mut t, step);
        assert_eq!(
            *swiped.borrow(),
            expected,
            "a swipe of {step:?} over {horizontal:?}"
        );
        assert_eq!(list.pixels(), 0.0, "a swipe of {step:?} scrolled the list");
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}
