//! A scene with rules of its own under the gestures of a viewer (ADR-0613 §2): where it is sent,
//! where it comes to rest, and what shows it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_testing::scenario::gesture::Pointer;
use flui_testing::scenario::{Gesture, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_widgets::scene::{
    AppliedStep, DoubleTap, SceneController, SceneGestures, SceneInput, SceneReading, SceneRoute,
    SceneRules, SceneStep, SceneStretch,
};
use flui_widgets::{
    Alternative, AnimatedBuilder, ControlPlacement, ControlSpec, GestureAlternatives,
    GestureCommand, LayoutBuilder, MatrixTransition, Messages, NestedScroll, Row, ScrollEndReason,
    SizedBox, Text, TickerMode, ZoomIntent,
};

use crate::nested_scroll::{Probe, ScrollEvent};

/// A strip that slides sideways between 0 and `end`, and has one size.
#[derive(Debug, Clone, PartialEq)]
struct Strip {
    end: f64,
}

impl SceneRules for Strip {
    type Place = f64;

    fn after(&self, from: f64, step: SceneStep, _view: Size<f64>) -> Option<AppliedStep<f64>> {
        let pan = match step {
            SceneStep::Pan(by) | SceneStep::Pinch { pan: by, .. } => by.dx,
            SceneStep::Wheel { .. } => 0.0,
            SceneStep::Notch { .. } | SceneStep::Reading { .. } => return None,
        };
        let place = (from + pan).clamp(0.0, self.end);
        Some(AppliedStep {
            place,
            pan: Offset::new(place - from, 0.0),
            log_scale: 0.0,
        })
    }

    fn stretched(&self, place: f64, stretch: SceneStretch) -> Option<f64> {
        Some(place + stretch.pan.dx)
    }

    fn double_tap(&self, _place: f64) -> DoubleTap {
        DoubleTap::FirstCommand
    }

    fn reading(&self, _place: f64) -> SceneReading {
        SceneReading {
            value: 1.0,
            bounds: (1.0, 1.0),
            step: 1.0,
        }
    }

    fn words(&self, value: f64, _messages: &Messages) -> String {
        value.to_string()
    }
}

fn strip(controller: &SceneController<f64>, end: f64) -> impl IntoView + use<> {
    let nearer = GestureCommand::new("Nearer", ZoomIntent::In);
    let controls =
        ControlSpec::new(nearer, SizedBox::new(24.0, 24.0)).placement(ControlPlacement::Over);
    SceneGestures::new(
        "Strip",
        controller.clone(),
        Strip { end },
        GestureAlternatives::try_new(Alternative::VisibleControl(controls)).expect("one name"),
        SizedBox::new(300.0, 200.0).child(Text::new("strip")),
    )
}

fn show(controller: &SceneController<f64>) -> Tester {
    Tester::mount_in(
        strip(controller, 1000.0),
        TestWindow::new(WindowSpec::new(300, 200)),
    )
}

fn slide(from: f64, to: f64) -> Gesture {
    let at = |x: f64| LogicalPoint::new(x, 100.0);
    let mut finger = Pointer::touch(at(from)).down();
    for step in 1..=8 {
        finger = finger.move_to(
            at(from + (to - from) * f64::from(step) / 8.0),
            Duration::ZERO,
        );
    }
    Gesture::new().pointer(finger.up())
}

/// Red-check: a route that tells no one where it ends sends a map to the tiles it flies past.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -            mover: Cell::new(Some(scene.begin_run(Some(trip.end.get())))),
/// +            mover: Cell::new(Some(scene.begin_run(None))),
/// ```
#[test]
pub(crate) fn a_scene_goes_where_it_is_sent_and_says_so_ahead() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    controller.go(|from, view| {
        assert!((view.width - 300.0).abs() < f64::EPSILON);
        SceneRoute::new(Duration::from_millis(400), move |share| {
            from + (600.0 - from) * share
        })
    });
    assert!((controller.rests_at() - 600.0).abs() < f64::EPSILON);
    t.pump_for(Duration::from_millis(200));
    let half = controller.place();
    assert!(half > 200.0 && half < 400.0, "{half}");
    assert!(controller.is_moving());
    t.pump_for(Duration::from_millis(300));
    assert!((controller.place() - 600.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
}

#[test]
pub(crate) fn a_scene_nobody_shows_is_there_at_once() {
    let controller = SceneController::new(0.0);
    controller.go(|_, _| SceneRoute::new(Duration::from_secs(1), |share| share * 50.0));
    assert!((controller.place() - 50.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
}

/// Red-check: a place written over a run that goes on is left at the next frame.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
///          self.hand_over(|| {
/// -            self.retire();
///              self.move_to(place);
/// ```
#[test]
pub(crate) fn a_place_written_on_the_way_ends_it() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    controller.go(|_, _| SceneRoute::new(Duration::from_secs(1), |share| share * 500.0));
    t.pump_for(Duration::from_millis(200));
    controller.set_place(10.0);
    assert!((controller.rests_at() - 10.0).abs() < f64::EPSILON);
    t.pump_for(Duration::from_secs(1));
    assert!((controller.place() - 10.0).abs() < f64::EPSILON);
}

/// The way friction leaves is known as the finger lifts, so what is seen there can be fetched
/// first. It is over once half a pixel of it is left.
///
/// Red-check: a coast that rests by the library's own measure has its last pixel take seconds.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -        let simulation = FrictionSimulation::try_new(0.1, 0.0, speed, core.rest_tolerance());
/// +        let simulation =
/// +            FrictionSimulation::try_new(0.1, 0.0, speed, flui_animation::Tolerance::DEFAULT);
/// ```
#[test]
pub(crate) fn a_fling_knows_where_it_ends() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    t.perform(&slide(50.0, 200.0).build());
    assert!(controller.is_moving(), "the finger lifted at speed");
    let told = controller.rests_at();
    assert!(told > controller.place() + 1.0, "{told}");
    t.pump_for(Duration::from_secs(4));
    assert!(!controller.is_moving(), "at {}", controller.place());
    let ended = controller.place();
    assert!((told - ended).abs() < 1.0, "told {told}, ended {ended}");
    assert!((controller.rests_at() - ended).abs() < f64::EPSILON);
}

/// The control lies in the upper corner where a line ends, over the scene, which keeps the whole
/// view.
#[test]
pub(crate) fn controls_over_a_scene_take_none_of_it() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    let scene = t.rect(&find::text("strip"));
    assert!(scene.x.abs() < f64::EPSILON && scene.y.abs() < f64::EPSILON);
    let control = t.rect(&find::button("Nearer"));
    assert!(control.x > 250.0 && control.y < 20.0, "{control:?}");
}

/// A matrix an application animates itself moves the child's layer alone.
#[test]
pub(crate) fn a_matrix_transition_follows_its_animation() {
    let builds = Rc::new(Cell::new(0));
    let controller = SceneController::new(Matrix4::IDENTITY);
    let counted = Rc::clone(&builds);
    let matrix = controller.animation();
    let mut t = Tester::mount_in(
        LayoutBuilder::new(move |_, _| {
            counted.set(counted.get() + 1);
            MatrixTransition::new(Rc::clone(&matrix))
                .child(Text::new("moved"))
                .boxed()
        }),
        TestWindow::new(WindowSpec::new(300, 200)),
    );
    t.pump();
    let before = t.rect(&find::text("moved"));
    let built = builds.get();
    controller.set_place(Matrix4::translation(40.0, 30.0, 0.0));
    assert!(controller.animation().value() != Matrix4::IDENTITY);
    t.pump();
    let after = t.rect(&find::text("moved"));
    assert!((after.x - before.x - 40.0).abs() < 0.01, "{after:?}");
    assert!((after.y - before.y - 30.0).abs() < 0.01, "{after:?}");
    assert_eq!(builds.get(), built);
}

fn to(end: f64) -> impl Fn(f64, Size<f64>) -> SceneRoute<f64> {
    move |from, _| {
        SceneRoute::new(Duration::from_millis(400), move |share| {
            from + (end - from) * share
        })
    }
}

fn two_views(controller: &SceneController<f64>) -> Tester {
    let half = || SizedBox::new(300.0, 200.0).child(strip(controller, 1000.0));
    Tester::mount_in(
        Row::new((half(), half())),
        TestWindow::new(WindowSpec::new(600, 200)),
    )
}

/// A scene has one run, in whichever of its views: one is sent somewhere over the fling of
/// another, and a press on either ends the way.
///
/// Red-check: a view that ends its own runs alone leaves the fling of the other to win.
///
/// ```diff
/// src/scroll/scene_gestures/mounted.rs
///          self.run.stop(ScrollEndReason::Preempted);
/// -        if let Some(run) = of_any_view {
/// +        if let Some(run) = of_any_view.filter(|_| false) {
/// ```
///
/// Red-check: so does a press.
///
/// ```diff
/// src/scroll/scene_gestures/state.rs
/// -                down_core.controller().stop();
/// +                down_core.run.stop(ScrollEndReason::Preempted);
/// ```
#[test]
pub(crate) fn two_views_of_a_scene_move_it_one_at_a_time() {
    let controller = SceneController::new(0.0);
    let mut t = two_views(&controller);
    t.perform(&slide(350.0, 500.0).build());
    assert!(controller.is_moving(), "the second view coasts");
    controller.go(to(700.0));
    t.pump_for(Duration::from_millis(500));
    assert!((controller.place() - 700.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());

    controller.go(to(100.0));
    t.pump_for(Duration::from_millis(100));
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(450.0, 100.0));
    let pressed = controller.place();
    t.pump_for(Duration::from_millis(300));
    assert!((controller.place() - pressed).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
    finger.release(&mut t);
}

/// Who listens hears of a rest where the scene rests: not as one run gives it to the next.
///
/// Red-check: tell as each of them begins and ends.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
/// -        if self.handovers.get() == 0 && self.owed.take() {
/// +        if self.owed.take() {
/// ```
#[test]
pub(crate) fn a_scene_that_changes_hands_tells_of_no_rest() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    let rests = Rc::new(RefCell::new(Vec::new()));
    let (heard, moves) = (Rc::clone(&rests), controller.clone());
    let _heard = controller.animation().listen(Rc::new(move || {
        let ahead = moves.rests_at();
        if !moves.is_moving() || (ahead - moves.place()).abs() < f64::EPSILON {
            heard.borrow_mut().push(moves.place());
        }
    }));
    controller.go(to(300.0));
    t.pump_for(Duration::from_millis(100));
    controller.go(to(600.0));
    t.pump_for(Duration::from_millis(500));
    let rests = rests.take();
    assert_ne!(rests.first(), None);
    assert!(
        rests.iter().all(|at| (at - 600.0).abs() < f64::EPSILON),
        "{rests:?}"
    );
}

/// A way that lasts no time is a rest too, and who listens hears it as one.
///
/// Red-check: the last a listener hears is that the scene moves.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
///              // Who hears of the place now hears that the scene moves.
/// -            self.inner.owed.set(true);
/// ```
#[test]
pub(crate) fn a_way_of_no_time_ends_in_a_rest() {
    let controller = SceneController::new(0.0);
    let _t = show(&controller);
    let (heard, moves) = (Rc::new(Cell::new(None)), controller.clone());
    let last = Rc::clone(&heard);
    let _heard = controller.animation().listen(Rc::new(move || {
        last.set(Some((moves.place(), moves.is_moving())));
    }));
    controller.go(|_, _| SceneRoute::new(Duration::ZERO, |_| 300.0));
    assert_eq!(heard.get(), Some((300.0, false)));
}

/// A listener may answer a move with another: the newer is the one that is gone.
///
/// Red-check: a run that tells of itself before it is kept.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
///          if ahead.is_some() {
///              self.set_run_target(ahead);
/// +            self.inner.motion.notify_listeners();
///          }
/// ```
#[test]
pub(crate) fn a_listener_sends_the_scene_elsewhere() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    let (again, asks) = (controller.clone(), Cell::new(true));
    let _heard = controller.animation().listen(Rc::new(move || {
        if again.is_moving() && asks.replace(false) {
            again.go(to(50.0));
        }
    }));
    controller.go(to(600.0));
    assert!((controller.rests_at() - 50.0).abs() < f64::EPSILON);
    t.pump_for(Duration::from_millis(500));
    assert!((controller.place() - 50.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
}

/// A listener that panics as the scene sets out harms nothing but itself: the scene goes, and
/// comes to rest.
#[test]
pub(crate) fn a_listener_that_panics_leaves_the_scene_going() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    let panics = Cell::new(true);
    let _heard = controller.animation().listen(Rc::new(move || {
        assert!(!panics.replace(false), "a listener's own fault");
    }));
    let sent = flui_foundation::panic::catch(|| {
        controller.go(to(600.0));
    });
    assert!(sent.is_err());
    assert!(controller.is_moving());
    t.pump_for(Duration::from_millis(500));
    assert!((controller.place() - 600.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
    controller.set_place(20.0);
    assert!((controller.rests_at() - 20.0).abs() < f64::EPSILON);
}

/// A view that is kept and not shown has no frames: another one takes the scene there.
///
/// Red-check: the first that is laid out never arrives.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
/// -        if let Some(at) = laid.iter().position(|(view, _)| view.ticks()) {
/// +        if let Some(at) = (!laid.is_empty()).then_some(0) {
/// ```
#[test]
pub(crate) fn a_view_whose_clock_stands_still_takes_the_scene_nowhere() {
    let controller = SceneController::new(0.0);
    let half = || SizedBox::new(300.0, 200.0).child(strip(&controller, 1000.0));
    let mut t = Tester::mount_in(
        Row::new((TickerMode::new(half()).enabled(false), half())),
        TestWindow::new(WindowSpec::new(600, 200)),
    );
    controller.go(to(600.0));
    t.pump_for(Duration::from_millis(200));
    assert!(controller.is_moving());
    t.pump_for(Duration::from_millis(300));
    assert!((controller.place() - 600.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
    t.replace_root(TickerMode::new(half()).enabled(false));
    controller.go(to(10.0));
    assert!((controller.place() - 10.0).abs() < f64::EPSILON, "at once");
}

/// A view that gets another size asks for the way again, for that size; one that goes away leaves
/// the scene at the end.
///
/// Red-check: the way of the first size ends elsewhere.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -                trip.fit(view);
/// ```
///
/// Red-check: a view that goes leaves the scene halfway.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -                if let Some(trip) = &self.trip {
/// +                if let Some(trip) = self.trip.as_ref().filter(|_| false) {
/// ```
#[test]
pub(crate) fn a_route_outlives_the_size_of_its_view() {
    let controller = SceneController::new(0.0);
    let page =
        |width: f64| Row::new((SizedBox::new(width, 200.0).child(strip(&controller, 1000.0)),));
    let mut t = Tester::mount_in(page(300.0), TestWindow::new(WindowSpec::new(300, 200)));
    controller.go(|from, view| {
        let end = view.width * 2.0;
        SceneRoute::new(Duration::from_millis(400), move |share| {
            from + (end - from) * share
        })
    });
    t.pump_for(Duration::from_millis(100));
    t.replace_root(page(200.0));
    t.pump_for(Duration::from_millis(100));
    assert!((controller.rests_at() - 400.0).abs() < f64::EPSILON);
    assert!(controller.is_moving());
    t.pump_for(Duration::from_millis(300));
    assert!((controller.place() - 400.0).abs() < f64::EPSILON);

    controller.go(to(50.0));
    t.pump_for(Duration::from_millis(100));
    t.replace_root(SizedBox::new(10.0, 10.0));
    t.pump();
    assert!((controller.place() - 50.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
}

/// What is in a scene keeps its state as the scene is given something over it or hears no double
/// tap any more, and it is laid out as it is without what lies over it.
///
/// Red-check: a scene in a stack of its own size.
///
/// ```diff
/// src/scroll/scene_gestures/state.rs
/// -        let layers = Stack::new(layers).fit(StackFit::Passthrough);
/// +        let layers = Stack::new(layers).fit(StackFit::Loose);
/// ```
#[test]
pub(crate) fn a_scene_keeps_its_state_under_what_lies_over_it() {
    let controller = SceneController::new(0.0);
    let builds = Rc::new(Cell::new(0));
    let sizes = Rc::new(RefCell::new(Vec::new()));
    let page = |over: bool, taps: bool| {
        let (builds, sizes) = (Rc::clone(&builds), Rc::clone(&sizes));
        let inside = LayoutBuilder::new(move |_, constraints| {
            sizes.borrow_mut().push(constraints.smallest());
            Counted(Rc::clone(&builds))
        });
        let nearer = GestureCommand::new("Nearer", ZoomIntent::In);
        let controls = ControlSpec::new(nearer, SizedBox::new(24.0, 24.0));
        let ways = GestureAlternatives::try_new(Alternative::VisibleControl(
            controls.placement(ControlPlacement::Over),
        ));
        let scene = SceneGestures::new(
            "Strip",
            controller.clone(),
            Strip { end: 1000.0 },
            ways.expect("one name"),
            inside,
        )
        .input(SceneInput::default().double_tap_zoom(taps));
        if over {
            scene.over(Text::new("over"))
        } else {
            scene
        }
    };
    let mut t = Tester::mount_in(
        page(false, true),
        TestWindow::new(WindowSpec::new(300, 200)),
    );
    for (over, taps) in [(true, true), (true, false), (false, false)] {
        t.replace_root(page(over, taps));
        t.pump();
        assert_eq!(builds.get(), 1, "over: {over}, double tap: {taps}");
    }
    let sizes = sizes.take();
    assert!(
        sizes.iter().all(|&it| it == Size::new(300.0, 200.0)),
        "{sizes:?}"
    );
}

/// Counts the states made of it.
#[derive(Clone, StatefulView)]
struct Counted(Rc<Cell<u32>>);

struct CountedState;

impl StatefulView for Counted {
    type State = CountedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> CountedState {
        self.0.set(self.0.get() + 1);
        CountedState
    }
}

impl ViewState<Counted> for CountedState {
    fn build(&self, _view: &Counted, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("counted")
    }
}

/// What an application writes as it hears of a step of a fling corrects the step: the fling goes
/// on from there. Written at any other time it ends the fling.
///
/// Red-check: a scene held to bounds of the application's own stops where it meets them.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
/// -        if (self.running()).is_none_or(|run| corrects && run.coasts()) {
/// +        if self.running().is_none() {
/// ```
///
/// Red-check: a place written between two frames does not end the fling.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
/// -        if (self.running()).is_none_or(|run| corrects && run.coasts()) {
/// +        if (self.running()).is_none_or(|run| run.coasts()) {
/// ```
#[test]
pub(crate) fn a_listener_holds_a_fling_to_bounds_of_its_own() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    let (held, corrected) = (controller.clone(), Rc::new(Cell::new(0)));
    let count = Rc::clone(&corrected);
    let holds = controller.listenable().listen(Rc::new(move || {
        // Whole points alone.
        let place = held.place();
        if place.fract() != 0.0 {
            held.set_place(place.floor());
            count.set(count.get() + 1);
        }
    }));
    t.perform(&slide(50.0, 200.0).build());
    let (released, before) = (controller.place(), corrected.get());
    assert!(controller.is_moving());
    t.pump_for(Duration::from_millis(200));
    assert!(corrected.get() > before + 2, "corrected on the way");
    assert!(controller.is_moving());
    assert!((controller.place() - released).abs() > 5.0);
    drop(holds);

    controller.set_place(20.0);
    assert!(!controller.is_moving());
    t.pump_for(Duration::from_millis(100));
    assert!((controller.place() - 20.0).abs() < f64::EPSILON);
}

/// Who heard of the scene coming back inside its bounds sends it home: the way that was asked for
/// before does not win over it.
///
/// Red-check: the older way goes, and nobody ends the newer.
///
/// ```diff
/// src/scroll/scene_gestures/mounted.rs
/// -            if !self.controller().is_running() {
/// +            if true {
/// ```
#[test]
pub(crate) fn the_newest_way_is_the_one_that_is_gone() {
    let controller = SceneController::new(40.0);
    let mut t = show(&controller);
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(250.0, 100.0));
    finger.sweep(
        &mut t,
        &[
            LogicalPoint::new(200.0, 100.0),
            LogicalPoint::new(100.0, 100.0),
        ],
    );
    assert!(controller.place() < 0.0, "pulled past the bound");
    let (home, asks) = (controller.clone(), Cell::new(true));
    let _heard = controller.listenable().listen(Rc::new(move || {
        if asks.replace(false) {
            home.go(to(50.0));
        }
    }));
    controller.go(to(600.0));
    assert!((controller.rests_at() - 50.0).abs() < f64::EPSILON);
    t.pump_for(Duration::from_millis(500));
    assert!((controller.place() - 50.0).abs() < f64::EPSILON);
    finger.release(&mut t);
}

/// A listener of the place that panics keeps nobody from hearing that the scene rests.
///
/// Red-check: the panic goes on before the end is told.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
/// -        failure.contain(change);
/// +        change();
/// ```
#[test]
pub(crate) fn a_rest_is_told_past_a_listener_that_panics() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    controller.go(to(600.0));
    t.pump_for(Duration::from_millis(100));
    let (moving, scene) = (Rc::new(Cell::new(true)), controller.clone());
    let last = Rc::clone(&moving);
    let _motion = controller.animation().listen(Rc::new(move || {
        last.set(scene.is_moving());
    }));
    let _place = (controller.listenable()).listen(Rc::new(|| panic!("a listener's own fault")));
    let written = flui_foundation::panic::catch(|| controller.set_place(20.0));
    assert!(written.is_err());
    assert!((controller.place() - 20.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving() && !moving.get());
}

/// The scrollables around a scene hear of the end of its fling, whatever a listener does.
///
/// Red-check: a panic of who hears of the rest leaves them waiting.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -        if let Some(sequence) = &self.sequence {
/// +        if let Some(sequence) = (self.sequence.as_ref()).filter(|_| !failure.is_held()) {
/// ```
#[test]
pub(crate) fn a_fling_ends_for_the_scrollables_around_it() {
    let controller = SceneController::new(0.0);
    let probe = Probe::new();
    let mut t = Tester::mount_in(
        NestedScroll::new(probe.connection(), strip(&controller, 1000.0)),
        TestWindow::new(WindowSpec::new(300, 200)),
    );
    t.perform(&slide(50.0, 200.0).build());
    assert!(controller.is_moving());
    let scene = controller.clone();
    let _rest = controller.animation().listen(Rc::new(move || {
        assert!(scene.is_moving(), "a listener's own fault");
    }));
    assert!(flui_foundation::panic::catch(|| controller.stop()).is_err());
    assert_eq!(
        probe.ended(),
        [(probe.started()[0], ScrollEndReason::Preempted)]
    );
}

/// A route that panics as it is made for another size leaves the run on the way it has.
///
/// Red-check: nobody looks after the run any more.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
///                  if self.animation.is_animating() {
/// -                    self.schedule();
///                  } else {
///                      failure.contain(|| self.finish(ScrollEndReason::Released));
/// ```
#[test]
pub(crate) fn a_route_that_can_not_be_fitted_goes_on() {
    let controller = SceneController::new(0.0);
    let page =
        |width: f64| Row::new((SizedBox::new(width, 200.0).child(strip(&controller, 1000.0)),));
    let mut t = Tester::mount_in(page(300.0), TestWindow::new(WindowSpec::new(300, 200)));
    controller.go(|from, view| {
        assert!(view.width > 250.0, "a route's own fault");
        SceneRoute::new(Duration::from_millis(400), move |share| {
            from + (600.0 - from) * share
        })
    });
    t.pump_for(Duration::from_millis(100));
    let fitted = flui_foundation::panic::catch(|| {
        t.replace_root(page(200.0));
        t.pump();
    });
    assert!(fitted.is_err());
    t.pump_for(Duration::from_millis(500));
    assert!((controller.place() - 600.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
}

/// A gesture that is taken away ends a route where it is, as a press does.
///
/// Red-check: the scene is at the end of the route at once.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -        self.stop(if on_a_route {
/// +        self.stop(if on_a_route && false {
/// ```
#[test]
pub(crate) fn a_cancelled_gesture_ends_a_route_where_it_is() {
    let controller = SceneController::new(0.0);
    let mut t = show(&controller);
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(100.0, 100.0));
    finger.sweep(
        &mut t,
        &[
            LogicalPoint::new(150.0, 100.0),
            LogicalPoint::new(200.0, 100.0),
        ],
    );
    controller.go(to(600.0));
    t.pump_for(Duration::from_millis(100));
    let on_the_way = controller.place();
    assert!(controller.is_moving() && on_the_way < 400.0);
    finger.cancel(&mut t);
    assert!((controller.place() - on_the_way).abs() < 20.0);
    assert!(!controller.is_moving());
}

/// A view that is given another scene leaves the first inside its bounds, and moves none of the
/// second.
///
/// Red-check: the second is put to rest for the first.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -                        Some(core) if core.controller().ptr_eq(&self.scene) => core.rest(),
/// +                        Some(core) => core.rest(),
/// ```
#[test]
pub(crate) fn a_scene_that_is_taken_off_its_view_is_inside_its_bounds() {
    let (first, second) = (SceneController::new(40.0), SceneController::new(300.0));
    let mut t = show(&first);
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(250.0, 100.0));
    finger.sweep(
        &mut t,
        &[
            LogicalPoint::new(200.0, 100.0),
            LogicalPoint::new(100.0, 100.0),
        ],
    );
    finger.release(&mut t);
    assert!(first.place() < 0.0 && first.is_moving(), "on its way back");
    t.replace_root(strip(&second, 1000.0));
    assert!(first.place().abs() < f64::EPSILON && !first.is_moving());
    assert!((second.place() - 300.0).abs() < f64::EPSILON);
}

/// The second scene may be made at the place the first shows, past the bounds: nothing of the way
/// back is left in the view, and the next way goes on from there.
///
/// Red-check: the view takes the place for a stretch of its own, and jumps inside the bounds.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -                                core.relax();
/// ```
#[test]
pub(crate) fn a_scene_made_where_another_is_shown_goes_on_from_there() {
    let first = SceneController::new(40.0);
    let mut t = show(&first);
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(250.0, 100.0));
    finger.sweep(
        &mut t,
        &[
            LogicalPoint::new(200.0, 100.0),
            LogicalPoint::new(100.0, 100.0),
        ],
    );
    finger.release(&mut t);
    let shown = first.place();
    assert!(shown < -5.0, "past the bound");
    let second = SceneController::new(shown);
    t.replace_root(strip(&second, 1000.0));
    let begins = Rc::new(Cell::new(f64::NAN));
    let told = Rc::clone(&begins);
    second.go(move |from, _| {
        told.set(from);
        SceneRoute::new(Duration::from_millis(400), move |share| {
            from + (600.0 - from) * share
        })
    });
    assert!((begins.get() - shown).abs() < f64::EPSILON);
    assert!((second.place() - shown).abs() < f64::EPSILON);
}

/// A scrollable around the scene that answers the end of a fling by sending the scene home is
/// newer than the way that ended the fling.
///
/// Red-check: the older way ends whatever runs by then.
///
/// ```diff
/// src/scroll/scene_gestures/mounted.rs
/// -        if let Some(run) = of_any_view {
/// +        if let Some(run) = of_any_view.and_then(|_| self.controller().running()) {
/// ```
#[test]
pub(crate) fn the_end_of_a_fling_is_answered_with_a_newer_way() {
    let controller = SceneController::new(0.0);
    let probe = Probe::new();
    let mut t = Tester::mount_in(
        NestedScroll::new(probe.connection(), strip(&controller, 1000.0)),
        TestWindow::new(WindowSpec::new(300, 200)),
    );
    t.perform(&slide(50.0, 200.0).build());
    assert!(controller.is_moving());
    let home = controller.clone();
    probe.set_observe(move |scroll_event| {
        if matches!(scroll_event, ScrollEvent::Ended(..)) {
            home.go(to(50.0));
        }
    });
    controller.go(to(600.0));
    assert!((controller.rests_at() - 50.0).abs() < f64::EPSILON);
    t.pump_for(Duration::from_millis(500));
    assert!((controller.place() - 50.0).abs() < f64::EPSILON);
}

/// Other bounds end the way back inside the old ones. Who hears of that sends the scene home, and
/// it goes there, frame by frame.
///
/// Red-check: the end of the older run stops the clock of the newer, which is at its end at once.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
///              run.finish(reason);
/// +            let _ = self.controller.stop();
/// ```
#[test]
pub(crate) fn a_way_begun_at_the_end_of_another_keeps_its_clock() {
    let controller = SceneController::new(40.0);
    let mut t = show(&controller);
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(250.0, 100.0));
    finger.sweep(
        &mut t,
        &[
            LogicalPoint::new(200.0, 100.0),
            LogicalPoint::new(100.0, 100.0),
        ],
    );
    finger.release(&mut t);
    assert!(controller.place() < 0.0 && controller.is_moving());
    let (home, asks) = (controller.clone(), Cell::new(true));
    let _heard = controller.listenable().listen(Rc::new(move || {
        if asks.replace(false) {
            home.go(to(600.0));
        }
    }));
    t.replace_root(strip(&controller, 900.0));
    t.pump_for(Duration::from_millis(100));
    assert!(controller.is_moving() && controller.place() < 400.0);
    t.pump_for(Duration::from_millis(500));
    assert!((controller.place() - 600.0).abs() < f64::EPSILON);
}

/// A fling is let go in one view as another brings the scene back inside its bounds, and who
/// hears of the place it comes to panics: the scrollables around the first hear of the end.
///
/// Red-check: the panic leaves them waiting.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -    failure.contain(|| core.end_runs());
/// +    core.end_runs();
/// ```
#[test]
pub(crate) fn a_fling_that_can_not_begin_ends_for_the_scrollables_around_it() {
    let controller = SceneController::new(100.0);
    let probe = Probe::new();
    let half = || SizedBox::new(300.0, 200.0);
    let around = NestedScroll::new(probe.connection(), strip(&controller, 1000.0));
    let mut t = Tester::mount_in(
        Row::new((
            half().child(around),
            half().child(strip(&controller, 1000.0)),
        )),
        TestWindow::new(WindowSpec::new(600, 200)),
    );
    let flings = HeldPointer::touch();
    let pulls = HeldPointer::named("second", PointerDevice::Touch);
    flings.press(&mut t, LogicalPoint::new(250.0, 100.0));
    flings.sweep(
        &mut t,
        &[230.0, 210.0, 190.0].map(|x| LogicalPoint::new(x, 100.0)),
    );
    pulls.press(&mut t, LogicalPoint::new(550.0, 100.0));
    pulls.move_to(&mut t, LogicalPoint::new(450.0, 100.0));
    pulls.move_to(&mut t, LogicalPoint::new(350.0, 100.0));
    pulls.release(&mut t);
    assert!(controller.place() < 0.0, "on its way back");
    assert_eq!(probe.ended(), []);
    let _place = (controller.listenable()).listen(Rc::new(|| panic!("a listener's own fault")));
    let released = flui_foundation::panic::catch(|| flings.release(&mut t));
    assert!(released.is_err());
    assert_eq!(probe.ended().len(), 1);
    assert!(!controller.is_moving());
}

/// The same in a view that gets its other size as the scene comes to the end: it is at rest there.
///
/// Red-check: a run that no frame looks after is one for ever.
///
/// ```diff
/// src/scroll/scene_gestures/run.rs
/// -                    failure.contain(|| self.finish(ScrollEndReason::Released));
/// +                    self.schedule();
/// ```
#[test]
pub(crate) fn a_route_that_can_not_be_fitted_at_its_end_is_over() {
    let controller = SceneController::new(0.0);
    let scene = controller.clone();
    let page = AnimatedBuilder::new(controller.listenable(), move || {
        let width = if scene.place() < 600.0 { 300.0 } else { 200.0 };
        Row::new((SizedBox::new(width, 200.0).child(strip(&scene, 1000.0)),))
    });
    let mut t = Tester::mount_in(page, TestWindow::new(WindowSpec::new(300, 200)));
    controller.go(|from, view| {
        assert!(view.width > 250.0, "a route's own fault");
        SceneRoute::new(Duration::from_millis(100), move |share| {
            from + (600.0 - from) * share
        })
    });
    let gone = flui_foundation::panic::catch(|| {
        t.pump_for(Duration::from_millis(200));
    });
    assert!(gone.is_err());
    assert!((controller.place() - 600.0).abs() < f64::EPSILON);
    assert!(!controller.is_moving());
}
