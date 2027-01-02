//! A finger is drawn where it is for the frame: at one age however the readings
//! fall between the frames, back at its measured position once it rests or
//! lifts, and with nothing of it in what the recognizers decide.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Point};
use flui_foundation::{ManualClock, MonotonicClock as _, RenderId};
use flui_interaction::binding::GestureBinding;
use flui_interaction::events::{
    PointerEvent, PointerKind, PointerPosition, PointerSource, make_cancel_event_for_id,
    make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
};
use flui_interaction::gesture::{
    DragAxis, DragGestureRecognizer, GestureRecognizer, GestureSettings, MultiDragAxis,
    MultiDragEndDetails, MultiDragGestureRecognizer, MultiDragHandle, MultiDragUpdateDetails,
    OneEuroTuning, RecognizerSet, ScaleGestureRecognizer, ScaleStartMode,
    TapAndDragGestureRecognizer,
};
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::{ContactPath, HitTestEntry, HitTestResult, InteractionLane};
use flui_platform::EventTime;
use flui_platform::input::pointer::{
    PenTool, PointerButton, PointerButtons, PointerMove, PointerPress, PointerRelease,
    PointerSample,
};
use proptest::prelude::*;

fn ms(value: f64) -> Duration {
    Duration::from_secs_f64(value / 1e3)
}

fn at(millis: f64) -> EventTime {
    EventTime::from_nanos((millis * 1e6) as u64)
}

fn place(x: f64) -> PointerPosition {
    PointerPosition::try_new(Point::new(x, 200.0)).expect("finite position")
}

fn contact() -> PointerId {
    PointerId::try_from(1_u64).expect("a pointer id")
}

fn finger(id: u64) -> PointerSource {
    PointerSource::new(
        PointerId::try_from(id).expect("a pointer id"),
        PointerKind::Touch,
    )
}

fn reading(millis: f64, x: f64) -> PointerMove {
    PointerMove::new(
        finger(1),
        PointerButtons::only(PointerButton::PRIMARY),
        PointerSample::new(at(millis), place(x)),
    )
}

// ----------------------------------------------------------------------------
// The path
// ----------------------------------------------------------------------------

/// A small generator, so that every run draws the same delays and noise.
struct Draws(u64);

impl Draws {
    /// Evenly in `-1.0..1.0`.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 52) as f64 - 1.0
    }
}

/// What a frame sequence drew against where the finger was.
struct Followed {
    /// How far behind the finger the drawing was, in milliseconds.
    lag: f64,
    /// The root mean square of the unevenness of its steps, in pixels.
    jitter: f64,
    /// The furthest the drawing was past the finger on its way, in pixels.
    overshoot: f64,
}

/// Draw `finger` (pixels at milliseconds) for two seconds on a display of
/// `frames` Hz from readings at `readings` Hz, which arrive 2 to 6 ms late.
fn follow(
    finger: impl Fn(f64) -> f64,
    readings: f64,
    frames: f64,
    draw: impl Fn(&ContactPath, EventTime, f64) -> f64,
) -> Followed {
    let mut draws = Draws(0x9E37_79B9_7F4A_7C15);
    let mut path = ContactPath::new(at(0.0), place(finger(0.0)));
    let mut latest = finger(0.0);
    let (mut read, mut arrives) = (1000.0 / readings, 0.0_f64);
    arrives = arrives.max(read + 4.0 + 2.0 * draws.next());
    let (mut drawn, mut truth) = (Vec::new(), Vec::new());
    let (mut behind, mut speeds) = (0.0, 0.0);
    let mut frame = 100.0;
    while frame < 2_000.0 {
        while arrives <= frame {
            latest = finger(read) + 0.3 * draws.next();
            path.record(&reading(read, latest));
            read += 1000.0 / readings;
            arrives = arrives.max(read + 4.0 + 2.0 * draws.next());
        }
        let (x, real) = (draw(&path, at(frame), latest), finger(frame));
        let speed = (finger(frame + 0.1) - finger(frame - 0.1)) / 0.2;
        behind += (real - x) * speed;
        speeds += speed * speed;
        drawn.push(x);
        truth.push(real);
        frame += 1000.0 / frames;
    }
    let step = |of: &[f64], i: usize| of[i + 1] - 2.0 * of[i] + of[i - 1];
    let uneven: Vec<f64> = (1..drawn.len() - 1)
        .map(|i| step(&drawn, i) - step(&truth, i))
        .collect();
    Followed {
        lag: behind / speeds,
        jitter: (uneven.iter().map(|u| u * u).sum::<f64>() / uneven.len() as f64).sqrt(),
        overshoot: drawn
            .iter()
            .zip(&truth)
            .map(|(x, real)| x - real)
            .fold(0.0, f64::max),
    }
}

/// 900 px a second with the small changes of speed a hand makes.
fn steady_drag(millis: f64) -> f64 {
    0.9 * millis + 60.0 * (millis * 1.1 * std::f64::consts::TAU / 1e3).sin()
}

/// 500 px in 350 ms from rest to rest, 2700 px a second in the middle.
fn reach_and_stop(millis: f64) -> f64 {
    let done = ((millis - 400.0) / 350.0).clamp(0.0, 1.0);
    500.0 * done.powi(3) * (10.0 - 15.0 * done + 6.0 * done * done)
}

fn on_the_path(path: &ContactPath, frame: EventTime, _: f64) -> f64 {
    path.at(frame).dx
}

fn at_the_latest_reading(_: &ContactPath, _: EventTime, latest: f64) -> f64 {
    latest
}

/// The targets of ADR-0648: the drawing is 5 ms behind a moving finger at every
/// pair of rates and its steps are even within a pixel. The latest reading is
/// as even only where a reading falls at one place of every frame, and is 8 to
/// 17 ms behind there.
#[test]
fn a_moving_finger_is_drawn_at_one_age_whatever_the_rates() {
    for (readings, frames) in [
        (60.0, 60.0),
        (90.0, 120.0),
        (120.0, 60.0),
        (120.0, 120.0),
        (125.0, 144.0),
        (240.0, 120.0),
        (1000.0, 120.0),
    ] {
        let followed = follow(steady_drag, readings, frames, on_the_path);
        let latest = follow(steady_drag, readings, frames, at_the_latest_reading);
        let told = format!(
            "{readings} Hz on {frames} Hz: {:.2} ms and {:.2} px, the latest reading {:.2} ms and {:.2} px",
            followed.lag, followed.jitter, latest.lag, latest.jitter
        );
        assert!((followed.lag - 5.0).abs() < 0.1, "{told}");
        assert!(followed.jitter < 1.0, "{told}");
        assert!(
            followed.jitter * 5.0 < latest.jitter || followed.lag * 1.6 < latest.lag,
            "{told}"
        );
    }
}

/// The price of a guess past the newest reading, on a reach that stops.
#[test]
fn a_finger_that_stops_is_passed_by_a_few_pixels_at_most() {
    for (readings, frames, below) in [(60.0, 60.0, 7.0), (120.0, 120.0, 4.0), (240.0, 120.0, 2.5)] {
        let Followed { overshoot, .. } = follow(reach_and_stop, readings, frames, on_the_path);
        assert!(
            overshoot < below,
            "{readings} Hz on {frames} Hz: {overshoot:.2} px"
        );
    }
}

#[test]
fn a_frame_among_the_readings_lies_on_the_line_between_its_two() {
    let mut path = ContactPath::new(at(100.0), place(0.0));
    for (millis, x) in [(108.0, 8.0), (116.0, 24.0), (124.0, 24.0)] {
        path.record(&reading(millis, x));
    }
    let drawn = |frame: f64| path.at(at(frame)).dx;
    assert!((drawn(109.0) - 4.0).abs() < 1e-9, "halfway to the first");
    assert!((drawn(117.0) - 16.0).abs() < 1e-9, "halfway to the second");
    assert_eq!(drawn(129.0), 24.0, "the newest reading");
    assert_eq!(drawn(90.0), 0.0, "the path begins at the press");
    assert_eq!(
        drawn(40.0),
        24.0,
        "a frame on another clock follows the readings"
    );
}

/// Readings of one time are one reading, and none divides by a zero interval.
/// A move older than the newest reading means that the clock was ahead before:
/// the path ends where the finger was measured last, and begins there.
#[test]
fn readings_of_one_time_are_one_and_a_late_one_begins_the_path_anew() {
    let mut path = ContactPath::new(at(100.0), place(0.0));
    path.record(&reading(108.0, 8.0));
    path.record(&reading(108.0, 10.0));
    assert_eq!(path.at(at(113.0)).dx, 10.0, "the last of one time counts");
    path.record(&reading(104.0, 50.0));
    assert_eq!(path.at(at(109.0)).dx, 50.0);
    path.record(&reading(112.0, 58.0));
    assert!((path.at(at(113.0)).dx - 54.0).abs() < 1e-9);
}

/// Two readings a moment apart differ by the noise of the digitizer, which is
/// no speed to go on at.
#[test]
fn two_readings_a_moment_apart_throw_the_finger_nowhere() {
    let mut path = ContactPath::new(at(100.0), place(0.0));
    path.record(&reading(100.05, 5.0));
    assert_eq!(path.at(at(109.0)).dx, 5.0, "no path to tell a speed from");
    path.record(&reading(160.0, 5.0));
    path.record(&reading(160.05, 10.0));
    assert!(
        (path.at(at(166.0)).dx - 10.0).abs() < 1.0,
        "after a rest: {}",
        path.at(at(166.0)).dx
    );
}

/// A move that carries more readings than the path keeps leaves the latest.
#[test]
fn a_long_history_leaves_its_latest_readings() {
    let mut path = ContactPath::new(at(0.0), place(0.0));
    let sample = |millis: u32| PointerSample::new(at(millis.into()), place(millis.into()));
    path.record(&reading(100.0, 100.0).with_coalesced((1..100).map(sample).collect()));
    assert!((path.at(at(95.0)).dx - 90.0).abs() < 1e-9);
    assert!(
        (path.at(at(108.0)).dx - 102.0).abs() < 1e-9,
        "one more step"
    );
}

proptest! {
    #[test]
    fn any_readings_give_a_finite_position(
        readings in prop::collection::vec((0_u64..u64::MAX, -f64::MAX..f64::MAX), 1..40),
        frame in 0_u64..u64::MAX,
        near in 0_u64..40_000_000,
    ) {
        let mut path = ContactPath::new(EventTime::from_nanos(readings[0].0), place(readings[0].1));
        for (nanos, x) in &readings {
            path.record(&PointerMove::new(
                finger(1),
                PointerButtons::NONE,
                PointerSample::new(EventTime::from_nanos(*nanos), place(*x)),
            ));
        }
        let newest = readings.iter().map(|(nanos, _)| *nanos).max().expect("a reading");
        for frame in [frame, newest.saturating_add(near), newest.saturating_sub(near)] {
            prop_assert!(path.at(EventTime::from_nanos(frame)).is_finite());
        }
    }
}

// ----------------------------------------------------------------------------
// The gestures
// ----------------------------------------------------------------------------

/// A binding on a manual clock with recognizers behind one target.
struct Rig {
    clock: ManualClock,
    binding: Rc<GestureBinding>,
    lane: InteractionLane,
    route: HitTestResult,
    /// Moves the target heard, and how many of them repeat a reading.
    heard: Rc<Cell<(usize, usize)>>,
    now: Cell<f64>,
}

impl Rig {
    fn new(attach: impl FnOnce(&GestureBinding, &mut RecognizerSet)) -> Self {
        let clock = ManualClock::new();
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(clock.clone())));
        binding
            .set_resampling_enabled(true)
            .expect("no contact yet");
        let lane = InteractionLane::try_new().expect("lane");
        let heard = Rc::new(Cell::new((0, 0)));
        let mut set = RecognizerSet::default();
        attach(&binding, &mut set);
        let count = Rc::clone(&heard);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if let PointerEvent::Move(movement) = dispatch.local {
                        let (moves, repeats) = count.get();
                        count.set((moves + 1, repeats + usize::from(movement.is_repeat())));
                    }
                    set.dispatch(dispatch);
                })
                .expect("pointer target")
        });
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        Self {
            clock,
            binding,
            lane,
            route,
            heard,
            now: Cell::new(0.0),
        }
    }

    fn advance_to(&self, millis: f64) {
        self.clock.advance(ms(millis - self.now.replace(millis)));
    }

    fn send(&self, millis: f64, event: &PointerEvent) {
        self.advance_to(millis);
        self.lane.enter(|| {
            self.binding
                .handle_pointer_event(event, |_| self.route.clone());
        });
    }

    fn press(&self, millis: f64, source: PointerSource, x: f64) {
        let press = PointerPress::new(
            source,
            PointerButton::PRIMARY,
            PointerButtons::only(PointerButton::PRIMARY),
            PointerSample::new(at(millis), place(x)),
        );
        self.send(millis, &PointerEvent::Down(press));
    }

    fn read(&self, millis: f64, source: PointerSource, x: f64) {
        let movement = PointerMove::new(
            source,
            PointerButtons::only(PointerButton::PRIMARY),
            PointerSample::new(at(millis), place(x)),
        );
        self.send(millis, &PointerEvent::Move(movement));
    }

    fn lift(&self, millis: f64, source: PointerSource, x: f64) {
        let release = PointerRelease::new(
            source,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            PointerSample::new(at(millis), place(x)),
        );
        self.send(millis, &PointerEvent::Up(release));
    }

    /// Deliver a frame; answers how many moves it delivered.
    fn frame(&self, millis: f64) -> usize {
        self.advance_to(millis);
        self.lane
            .enter(|| self.binding.flush_pending_moves_at(self.clock.now()))
    }
}

/// Where a recognizer published the finger: the position, and what its deltas
/// add up to from where it was when the drag began.
#[derive(Default)]
struct Published {
    x: Cell<f64>,
    moved: Cell<f64>,
    updates: Cell<usize>,
}

impl Published {
    fn hear(&self, x: f64, delta: f64) {
        self.x.set(x);
        self.moved.set(self.moved.get() + delta);
        self.updates.set(self.updates.get() + 1);
    }
}

impl MultiDragHandle for Published {
    fn update(&self, details: MultiDragUpdateDetails) {
        self.hear(details.global_position.dx, details.delta.dx);
    }
    fn end(&self, _: MultiDragEndDetails) {}
    fn cancel(&self) {}
}

type Attach = fn(
    &GestureBinding,
    &mut RecognizerSet,
    &GestureSettings,
    &Rc<Published>,
) -> Rc<dyn GestureRecognizer>;

/// Every recognizer that publishes where a finger is.
const FOLLOWERS: [(&str, Attach); 4] = [
    ("drag", |binding, set, settings, published| {
        let heard = Rc::clone(published);
        let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Free)
            .settings(settings.clone())
            .on_update(move |update| heard.hear(update.global_position.dx, update.delta.dx))
            .build();
        set.attach(&drag);
        drag
    }),
    ("multi-drag", |binding, set, settings, published| {
        let handle = Rc::clone(published);
        let drag =
            MultiDragGestureRecognizer::builder(binding.arena().clone(), MultiDragAxis::Free)
                .settings(settings.clone())
                .on_start(move |_, _| Some(Rc::clone(&handle) as Rc<dyn MultiDragHandle>))
                .build();
        set.attach(&drag);
        drag
    }),
    ("tap and drag", |binding, set, settings, published| {
        let heard = Rc::clone(published);
        let drag = TapAndDragGestureRecognizer::builder(binding.arena().clone())
            .settings(settings.clone())
            .on_drag_update(move |update| heard.hear(update.global_position.dx, update.delta.dx))
            .build();
        set.attach(&drag);
        drag
    }),
    ("scale", |binding, set, settings, published| {
        let heard = Rc::clone(published);
        let scale = ScaleGestureRecognizer::builder(binding.arena().clone())
            .start_mode(ScaleStartMode::PanOrScale)
            .settings(settings.clone())
            .on_update(move |update| heard.hear(update.focal_point.dx, update.focal_point_delta.dx))
            .build();
        set.attach(&scale);
        scale
    }),
];

fn following(
    attach: Attach,
    settings: &GestureSettings,
) -> (Rig, Rc<Published>, Rc<dyn GestureRecognizer>) {
    let published = Rc::new(Published::default());
    let kept = RefCell::new(None);
    let rig = Rig::new(|binding, set| {
        *kept.borrow_mut() = Some(attach(binding, set, settings, &published));
    });
    let recognizer = kept.into_inner().expect("an attached recognizer");
    (rig, published, recognizer)
}

/// Drag 100 px past any slop at 1 px a millisecond with a reading each 8 ms and
/// a frame 2 ms after it, and stop reading at 148 ms, 148 px from the press.
fn drag_evenly(rig: &Rig) {
    rig.press(100.0, finger(1), 0.0);
    for step in 1..=6 {
        let millis = 100.0 + 8.0 * f64::from(step);
        rig.read(millis, finger(1), 100.0 + 8.0 * f64::from(step));
        rig.frame(millis + 2.0);
    }
}

/// While the finger moves the drag is published where it is for the frame,
/// 5 ms before it; once it rests, where it was measured, without a reading and
/// then without a frame.
#[test]
fn every_gesture_with_a_position_follows_the_frame_and_comes_to_rest() {
    for (name, attach) in FOLLOWERS {
        let (rig, published, _recognizer) = following(attach, &GestureSettings::default());
        drag_evenly(&rig);
        assert!(
            (published.x.get() - 145.0).abs() < 1e-9,
            "{name}: a frame at 150 ms shows the finger as it was at 145, got {}",
            published.x.get()
        );
        let updates = published.updates.get();
        assert!(rig.binding.has_pending_motion(), "{name}: the way to rest");

        assert_eq!(rig.frame(158.0), 1, "{name}: a frame with no reading");
        assert!(
            (published.x.get() - 153.0).abs() < 1e-9,
            "{name}: the next reading is not due yet, got {}",
            published.x.get()
        );
        rig.frame(175.0);
        assert_eq!(published.x.get(), 148.0, "{name}: the finger rests");
        assert_eq!(published.updates.get(), updates + 2, "{name}");
        assert!(
            !rig.binding.has_pending_motion(),
            "{name}: no frame is owed"
        );
        assert_eq!(rig.frame(183.0), 0, "{name}");

        rig.lift(190.0, finger(1), 148.0);
        assert_eq!(rig.binding.active_pointer_count(), 0);
    }
}

/// A finger that lifts while the frame has it elsewhere leaves the drag where
/// it was measured, so the deltas add up to the way of the finger.
#[test]
fn a_lift_leaves_the_gesture_at_the_measured_position() {
    for (name, attach) in FOLLOWERS {
        let (rig, published, _recognizer) = following(attach, &GestureSettings::default());
        drag_evenly(&rig);
        assert_ne!(published.x.get(), 148.0, "{name}");
        rig.lift(151.0, finger(1), 148.0);
        assert_eq!(published.x.get(), 148.0, "{name}");

        let (direct, unfollowed, _recognizer) = following(attach, &GestureSettings::default());
        direct
            .binding
            .set_resampling_enabled(false)
            .expect("no contact yet");
        drag_evenly(&direct);
        direct.lift(151.0, finger(1), 148.0);
        assert!(
            (published.moved.get() - unfollowed.moved.get()).abs() < 1e-9,
            "{name}: {} against {} of the readings",
            published.moved.get(),
            unfollowed.moved.get()
        );
    }
}

type Steps = Rc<RefCell<Vec<f64>>>;

/// A horizontal drag and what it moved, update by update.
fn horizontal_drag() -> (Rig, Steps, Rc<DragGestureRecognizer>) {
    let steps = Steps::default();
    let kept = RefCell::new(None);
    let heard = Rc::clone(&steps);
    let rig = Rig::new(|binding, set| {
        let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
            .on_update(move |update| heard.borrow_mut().push(update.primary_delta))
            .build();
        set.attach(&drag);
        *kept.borrow_mut() = Some(drag);
    });
    let drag = kept.into_inner().expect("attached");
    (rig, steps, drag)
}

fn went(steps: &Steps) -> f64 {
    steps.borrow().iter().sum()
}

/// A list dragged to its end, a header that reads the direction of a scroll:
/// what moves along an axis hears no step back when a frame took the finger for
/// further than it went. The next movement takes the difference in.
#[test]
fn an_axis_drag_goes_back_with_the_finger_alone() {
    let (rig, steps, _drag) = horizontal_drag();
    drag_evenly(&rig);
    rig.frame(158.0);
    let guessed = went(&steps);
    rig.frame(175.0);
    rig.frame(183.0);
    assert!(!rig.binding.has_pending_motion(), "the finger rests");
    assert_eq!(went(&steps), guessed, "the step back waits");

    for (millis, x) in [(190.0, 158.0), (198.0, 168.0)] {
        rig.read(millis, finger(1), x);
        rig.frame(millis + 5.0);
    }
    assert!(
        steps.borrow().iter().all(|step| *step >= 0.0),
        "{:?}",
        steps.borrow()
    );
    assert!(
        (went(&steps) - guessed - 15.0).abs() < 1e-9,
        "from 153 to 168, the 5 px it was ahead taken in: {:?}",
        steps.borrow()
    );
    rig.read(206.0, finger(1), 150.0);
    rig.frame(211.0);
    assert_eq!(steps.borrow().last(), Some(&-18.0), "the finger turns");
}

/// A drag that won with a single reading already knows its way.
#[test]
fn a_finger_that_stops_at_its_first_reading_pulls_nothing_back() {
    let (rig, steps, _drag) = horizontal_drag();
    rig.press(100.0, finger(1), 0.0);
    rig.read(108.0, finger(1), 40.0);
    rig.frame(110.0);
    rig.frame(118.0);
    assert!(went(&steps) > 0.0, "the frame guesses past the finger");
    rig.frame(135.0);
    assert!(!rig.binding.has_pending_motion(), "the finger rests");
    assert!(
        steps.borrow().iter().all(|step| *step >= 0.0),
        "{:?}",
        steps.borrow()
    );
}

/// Frames are behind the finger: one that turns is still on its way there in
/// the next of them, and a lift must not cut that way off.
#[test]
fn a_finger_that_turns_just_before_it_lifts_loses_no_way() {
    let (rig, steps, _drag) = horizontal_drag();
    drag_evenly(&rig);
    let before = went(&steps);
    rig.read(156.0, finger(1), 147.0);
    rig.frame(156.0);
    rig.lift(158.0, finger(1), 147.0);
    assert!(
        (went(&steps) - before - 2.0).abs() < 1e-9,
        "drawn at 145, lifted at 147: {:?}",
        steps.borrow()
    );
}

/// A callback may end another finger that the same frame has still to move. The
/// end leaves that finger where it was measured all the same.
#[test]
fn a_finger_ended_by_the_callback_of_another_ends_where_it_was_measured() {
    for moves_queued in [false, true] {
        let other = Rc::new(Published::default());
        let ends = Action::default();
        let kept = RefCell::new(None);
        let rig = Rig::new(|binding, set| {
            let (other, ends) = (Rc::clone(&other), Rc::clone(&ends));
            let drag =
                MultiDragGestureRecognizer::builder(binding.arena().clone(), MultiDragAxis::Free)
                    .on_start(move |pointer, _| {
                        Some(if pointer == contact() {
                            Rc::new(EndsAnother(Rc::clone(&ends))) as Rc<dyn MultiDragHandle>
                        } else {
                            Rc::clone(&other) as Rc<dyn MultiDragHandle>
                        })
                    })
                    .build();
            set.attach(&drag);
            *kept.borrow_mut() = Some(drag);
        });
        for id in [1, 2] {
            rig.press(100.0, finger(id), 0.0);
        }
        for step in 1..=6 {
            let way = 8.0 * f64::from(step);
            for id in [1, 2] {
                rig.read(100.0 + way, finger(id), 100.0 + way);
            }
            rig.frame(102.0 + way);
        }
        assert_ne!(other.x.get(), 148.0, "the frame has it elsewhere");
        let measured = if moves_queued {
            for id in [1, 2] {
                rig.read(156.0, finger(id), 158.0);
            }
            158.0
        } else {
            148.0
        };
        let (binding, route) = (Rc::downgrade(&rig.binding), rig.route.clone());
        *ends.borrow_mut() = Some(Box::new(move || {
            let binding = binding.upgrade().expect("the binding of the callback");
            let release = PointerRelease::new(
                finger(2),
                PointerButton::PRIMARY,
                PointerButtons::NONE,
                PointerSample::new(at(158.0), place(measured)),
            );
            binding.handle_pointer_event(&PointerEvent::Up(release), |_| route.clone());
        }));
        rig.frame(if moves_queued { 158.0 } else { 175.0 });
        assert_eq!(
            other.x.get(),
            measured,
            "a move of its own queued: {moves_queued}"
        );
    }
}

/// What a callback does, set once the test has all it needs.
type Action = Rc<RefCell<Option<Box<dyn Fn()>>>>;

/// Runs what it holds at its next update, once.
struct EndsAnother(Action);

impl MultiDragHandle for EndsAnother {
    fn update(&self, _: MultiDragUpdateDetails) {
        let end = self.0.borrow_mut().take();
        if let Some(end) = end {
            end();
        }
    }
    fn end(&self, _: MultiDragEndDetails) {}
    fn cancel(&self) {}
}

/// A smoothing filter reads the readings; a frame without one tells it nothing.
#[test]
fn a_smoothed_gesture_publishes_its_filter_and_no_frame_between_readings() {
    let settings =
        GestureSettings::default().with_position_smoothing(Some(OneEuroTuning::default()));
    for (name, attach) in FOLLOWERS {
        let run = |followed: bool| {
            let (rig, published, _recognizer) = following(attach, &settings);
            rig.binding
                .set_resampling_enabled(followed)
                .expect("no contact yet");
            drag_evenly(&rig);
            rig.frame(158.0);
            (published.x.get(), published.updates.get())
        };
        assert_eq!(run(true), run(false), "{name}");
    }
}

/// The speed of a release is that of the readings: the moves a frame repeats
/// add nothing to it.
#[test]
fn a_repeated_reading_adds_nothing_to_the_velocity() {
    let velocity = |followed: bool| {
        let ended = Rc::new(Cell::new(None));
        let heard = Rc::clone(&ended);
        let kept = RefCell::new(None);
        let rig = Rig::new(|binding, set| {
            let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Free)
                .on_end(move |end| heard.set(Some(end.velocity.pixels_per_second.dx)))
                .build();
            set.attach(&drag);
            *kept.borrow_mut() = Some(drag);
        });
        rig.binding
            .set_resampling_enabled(followed)
            .expect("no contact yet");
        rig.press(100.0, finger(1), 0.0);
        for step in 1..=6 {
            let millis = 100.0 + 16.0 * f64::from(step);
            rig.read(millis, finger(1), f64::from(step * step) * 10.0);
            rig.frame(millis + 1.0);
            rig.frame(millis + 9.0);
        }
        rig.lift(206.0, finger(1), 360.0);
        ended.get().expect("the drag ended")
    };
    assert_eq!(velocity(true), velocity(false));
}

/// A pinch is published once for a frame in which both of its fingers only
/// follow it.
#[test]
fn a_pinch_follows_both_fingers_in_one_update() {
    let (_, attach) = FOLLOWERS[3];
    let (rig, published, _recognizer) = following(attach, &GestureSettings::default());
    rig.press(100.0, finger(1), 100.0);
    rig.press(100.0, finger(2), 300.0);
    for step in 1..=6 {
        let (millis, way) = (100.0 + 8.0 * f64::from(step), 16.0 * f64::from(step));
        rig.read(millis, finger(1), 100.0 - way);
        rig.read(millis, finger(2), 300.0 + 2.0 * way);
        rig.frame(millis + 2.0);
    }
    // The middle moves at 1 px a millisecond: 48 px at 148 ms, 45 at 145.
    assert!(
        (published.x.get() - 245.0).abs() < 1e-9,
        "{}",
        published.x.get()
    );
    let updates = published.updates.get();
    assert_eq!(rig.frame(175.0), 2, "both fingers rest");
    assert_eq!(published.updates.get(), updates + 1);
    assert!((published.x.get() - 248.0).abs() < 1e-9);
}

/// The pointer of a mouse or a pen is seen on the screen, so what it drags stays
/// at its latest reading.
#[test]
fn a_mouse_and_a_pen_are_drawn_at_their_latest_reading() {
    for kind in [PointerKind::Mouse, PointerKind::Pen { tool: PenTool::Tip }] {
        let source = PointerSource::new(contact(), kind);
        let (_, attach) = FOLLOWERS[0];
        let (rig, published, _recognizer) = following(attach, &GestureSettings::default());
        rig.press(100.0, source, 0.0);
        for millis in [108.0, 116.0] {
            rig.read(millis, source, millis);
            rig.frame(millis + 2.0);
        }
        assert_eq!(published.x.get(), 116.0, "{kind:?}");
        assert!(!rig.binding.has_pending_motion(), "{kind:?}");
    }
}

/// Who observes the input has read every reading once: a repeated move goes to
/// the contact's own route and not to the global observers.
#[test]
fn a_repeated_move_reaches_the_route_and_no_observer() {
    let (_, attach) = FOLLOWERS[0];
    let (rig, _published, _recognizer) = following(attach, &GestureSettings::default());
    let observed = Rc::new(Cell::new(0));
    let count = Rc::clone(&observed);
    rig.binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            count.set(count.get() + usize::from(matches!(event, PointerEvent::Move(_))));
        }));
    drag_evenly(&rig);
    rig.frame(158.0);
    rig.lift(160.0, finger(1), 148.0);
    assert_eq!(observed.get(), 6, "one for each reading");
    assert_eq!(rig.heard.get(), (8, 2), "a frame's and the lift's besides");
}

// ----------------------------------------------------------------------------
// The binding
// ----------------------------------------------------------------------------

/// `event` as it was read `nanos` after the epoch.
fn with_time(event: PointerEvent, nanos: u64) -> PointerEvent {
    let PointerEvent::Move(movement) = event else {
        return event;
    };
    let mut sample = *movement.current();
    sample.time = EventTime::from_nanos(nanos);
    PointerEvent::Move(PointerMove::new(movement.pointer, movement.buttons, sample))
}

#[test]
fn a_move_queued_after_a_terminal_belongs_to_the_next_contact() {
    use flui_foundation::MonotonicClock;
    for before_input in [false, true] {
        for cancel in [false, true] {
            let lane = flui_interaction::pointer::InteractionLane::try_new().expect("lane");
            let clock = Rc::new(flui_foundation::ManualClock::new());
            let binding = Rc::new(GestureBinding::with_clock(clock.clone()));
            binding.set_resampling_enabled(true).expect("mode");
            let observed = Rc::new(RefCell::new(Vec::new()));
            let output = Rc::clone(&observed);
            let reentrant = Rc::downgrade(&binding);
            binding
                .pointer_router()
                .add_global_handler(Rc::new(move |event| {
                    let PointerEvent::Move(movement) = event else {
                        return;
                    };
                    let x = movement.current().position.get().x;
                    output.borrow_mut().push(x);
                    if x == 20.0 {
                        let binding = reentrant.upgrade().expect("binding alive");
                        let terminal = if cancel {
                            make_cancel_event_for_id(contact(), PointerKind::Touch)
                        } else {
                            make_up_event_for_id(
                                contact(),
                                Offset::new(10.0, 0.0),
                                PointerKind::Touch,
                            )
                            .expect("up")
                        };
                        binding.handle_pointer_event(&terminal, |_| HitTestResult::new());
                        binding.handle_pointer_event(
                            &make_down_event_for_id(
                                contact(),
                                Offset::new(90.0, 0.0),
                                PointerKind::Touch,
                            )
                            .expect("replacement down"),
                            |_| HitTestResult::new(),
                        );
                        binding.handle_pointer_event(
                            &with_time(
                                make_move_event_for_id(
                                    contact(),
                                    Offset::new(99.0, 0.0),
                                    PointerKind::Touch,
                                )
                                .expect("replacement move"),
                                40_000_000,
                            ),
                            |_| HitTestResult::new(),
                        );
                    }
                }));
            lane.enter(|| {
                binding.handle_pointer_event(
                    &make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                        .expect("down"),
                    |_| HitTestResult::new(),
                );
                for x in [10_u64, 20] {
                    binding.handle_pointer_event(
                        &with_time(
                            make_move_event_for_id(
                                contact(),
                                Offset::new(x as f64, 0.0),
                                PointerKind::Touch,
                            )
                            .expect("move"),
                            x * 1_000_000,
                        ),
                        |_| HitTestResult::new(),
                    );
                }
                let sample = clock.now() + ms(30.0);
                let delivered = if before_input {
                    binding.flush_pending_input()
                } else {
                    binding.flush_pending_moves_at(sample)
                };
                assert_eq!(delivered, 1);
                assert_eq!(
                    observed.borrow().as_slice(),
                    [20.0],
                    "one move with the latest reading, and nothing of the ended contact after it"
                );
                assert_eq!(
                    binding.pending_move_count(),
                    1,
                    "replacement retains its own next-frame work"
                );
                let sample = clock.now() + ms(60.0);
                binding.flush_pending_moves_at(sample);
                assert_eq!(observed.borrow().as_slice(), [20.0, 99.0]);
                binding.handle_pointer_event(
                    &make_up_event_for_id(contact(), Offset::new(99.0, 0.0), PointerKind::Touch)
                        .expect("up"),
                    |_| HitTestResult::new(),
                );
                assert_eq!(binding.active_pointer_count(), 0);
            });
        }
    }
}

#[test]
fn binding_reentry_orders_motion_before_observing_input() {
    use flui_foundation::MonotonicClock;
    use flui_platform::input::pointer::{
        ButtonChange, PointerButton, PointerButtons, PointerPress, PointerSample,
    };
    for button_edge in [false, true] {
        let lane = flui_interaction::pointer::InteractionLane::try_new().expect("lane");
        let clock = Rc::new(flui_foundation::ManualClock::new());
        let binding = Rc::new(GestureBinding::with_clock(clock.clone()));
        binding.set_resampling_enabled(true).expect("mode");
        let observed = Rc::new(RefCell::new(Vec::new()));
        let output = Rc::clone(&observed);
        let reentrant = Rc::downgrade(&binding);
        binding
            .pointer_router()
            .add_global_handler(Rc::new(move |event| match event {
                PointerEvent::Move(movement) => {
                    let time = movement.current().time.as_nanos();
                    output.borrow_mut().push(time);
                    if time == 15_000_000 {
                        let binding = reentrant.upgrade().expect("binding alive");
                        if button_edge {
                            let sample = PointerSample::new(
                                flui_platform::EventTime::from_nanos(20_000_000),
                                PointerPosition::try_new(flui_foundation::geometry::Point::new(
                                    20.0, 0.0,
                                ))
                                .expect("position"),
                            );
                            binding.handle_pointer_event(
                                &PointerEvent::ButtonChange(ButtonChange::Pressed(
                                    PointerPress::new(
                                        PointerSource::new(contact(), PointerKind::Mouse),
                                        PointerButton::SECONDARY,
                                        PointerButtons::only(PointerButton::PRIMARY)
                                            .with(PointerButton::SECONDARY),
                                        sample,
                                    ),
                                )),
                                |_| HitTestResult::new(),
                            );
                        } else {
                            binding.flush_pending_input();
                            output.borrow_mut().push(20_000_000);
                        }
                    }
                }
                PointerEvent::ButtonChange(_) => output.borrow_mut().push(20_000_000),
                _ => {}
            }));
        lane.enter(|| {
            binding.handle_pointer_event(
                &make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Mouse).expect("down"),
                |_| HitTestResult::new(),
            );
            for time in [10_000_000, 15_000_000] {
                binding.handle_pointer_event(
                    &with_time(
                        make_move_event_for_id(
                            contact(),
                            Offset::new(1.0, 0.0),
                            PointerKind::Mouse,
                        )
                        .expect("move"),
                        time,
                    ),
                    |_| HitTestResult::new(),
                );
            }
            let sample = clock.now() + ms(30.0);
            binding.flush_pending_moves_at(sample);
            assert_eq!(observed.borrow().as_slice(), [15_000_000, 20_000_000]);
            binding.handle_pointer_event(
                &make_cancel_event_for_id(contact(), PointerKind::Mouse),
                |_| HitTestResult::new(),
            );
        });
    }
}

#[test]
fn binding_keeps_all_measured_packets_and_only_latest_predictions() {
    use flui_foundation::geometry::Point;
    use flui_platform::{
        EventTime,
        input::pointer::{PointerButtons, PointerMove, PointerSample},
    };
    for (contact_active, before_input) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let binding = GestureBinding::new();
        let observed = Rc::new(RefCell::new(Vec::new()));
        let output = observed.clone();
        binding
            .pointer_router()
            .add_global_handler(Rc::new(move |event| {
                if let PointerEvent::Move(update) = event {
                    output.borrow_mut().push(update.clone());
                }
            }));
        let kind = if contact_active {
            PointerKind::Touch
        } else {
            PointerKind::Mouse
        };
        if contact_active {
            binding.handle_pointer_event(
                &make_down_event_for_id(contact(), Offset::ZERO, kind).expect("finite Down"),
                |_| HitTestResult::new(),
            );
        }
        let sample = |at: u64| {
            PointerSample::new(
                EventTime::from_nanos(at * 1_000_000),
                PointerPosition::try_new(Point::new(at as f64, 0.0))
                    .expect("finite measured position"),
            )
        };
        for at in [10_u64, 20, 30] {
            let update = PointerMove::new(
                PointerSource::new(contact(), kind),
                PointerButtons::NONE,
                sample(at),
            )
            .with_coalesced(vec![sample(at - 5)])
            .with_predicted(vec![sample(at + 5)]);
            binding.handle_pointer_event(&PointerEvent::Move(update), |_| HitTestResult::new());
        }
        let delivered = if before_input {
            binding.flush_pending_input()
        } else {
            binding.flush_pending_moves()
        };
        assert_eq!(delivered, 1, "one combined observation");
        let updates = observed.borrow();
        let [update] = updates.as_slice() else {
            panic!("one Move")
        };
        let measured: Vec<_> = update
            .coalesced()
            .iter()
            .chain(std::iter::once(update.current()))
            .map(|sample| (sample.time.as_nanos(), sample.position.get().x))
            .collect();
        assert_eq!(
            measured,
            [
                (5_000_000, 5.0),
                (10_000_000, 10.0),
                (15_000_000, 15.0),
                (20_000_000, 20.0),
                (25_000_000, 25.0),
                (30_000_000, 30.0)
            ],
            "all measured samples survive, contact={contact_active}"
        );
        assert_eq!(update.predicted().len(), 1);
        assert_eq!(
            update.predicted()[0].time.as_nanos(),
            35_000_000,
            "old predictions are not measurements"
        );
    }
}
