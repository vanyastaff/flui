//! What a run answers of its next positions ([`AnimationController::samples_ahead`]): what ticks at
//! those times would sample.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{
    Animation, AnimationController, AnimationRegistry, Curve, FrictionSimulation, PlaybackRate,
    ScreenTime, Simulation, Tolerance, curves,
};

const STEP: Duration = Duration::from_millis(16);
const MIDDLE: Duration = Duration::from_millis(96);

fn eased() -> AnimationController {
    let run = AnimationController::builder(Duration::from_millis(250))
        .unbounded()
        .build();
    run.animate_to_curved(300.0, None, Rc::new(curves::EASE_OUT))
        .expect("a run");
    run
}

fn coasting() -> AnimationController {
    let run = AnimationController::builder(Duration::from_millis(250))
        .unbounded()
        .build();
    let friction = FrictionSimulation::try_new(0.135, 50.0, 4000.0, Tolerance::DEFAULT);
    run.animate_with(Box::new(friction.expect("finite")))
        .expect("a run");
    run
}

/// Goes on at 100 a second, also past the time it says it is over at, within the samples.
#[derive(Debug)]
struct OverAt150Millis;

impl Simulation for OverAt150Millis {
    fn x(&self, time: f64) -> f64 {
        time * 100.0
    }

    fn dx(&self, _time: f64) -> f64 {
        100.0
    }

    fn is_done(&self, time: f64) -> bool {
        time >= 0.15
    }
}

fn ending() -> AnimationController {
    let run = AnimationController::builder(Duration::from_millis(250))
        .unbounded()
        .build();
    run.animate_with(Box::new(OverAt150Millis)).expect("a run");
    run
}

/// Red-check: sample from the start of the run instead of its last position, or answer no end.
/// ```diff
/// src/controller/ahead.rs
/// -                let elapsed = inner.last_elapsed.saturating_add(after);
/// +                let elapsed = after;
/// ```
/// ```diff
/// src/controller/ahead.rs
/// -                        ended = Some(sample.value);
/// +                        ended = None;
/// ```
#[test]
fn samples_ahead_are_what_ticks_at_their_times_sample() {
    let doubled = |run: AnimationController| {
        run.set_playback_rate(PlaybackRate::try_new(2.0).expect("a rate"));
        run
    };
    let runs: [(&str, &dyn Fn() -> AnimationController); 4] = [
        ("eased", &eased),
        ("coasting", &coasting),
        ("ending", &ending),
        ("eased at double rate", &|| doubled(eased())),
    ];
    for (name, start) in runs {
        let (run, twin) = (start(), start());
        run.tick_at(Duration::ZERO);
        twin.tick_at(Duration::ZERO);
        run.tick_at(MIDDLE);
        let samples = run.samples_ahead::<16>(STEP).expect("a run tells its way");
        for (index, sample) in (0_u32..).zip(samples) {
            twin.tick_at(MIDDLE + STEP * index);
            assert!(
                (sample.value - twin.value()).abs() < 1e-9,
                "{name}, {index} steps ahead: {} and ticked {}",
                sample.value,
                twin.value()
            );
            assert!(
                (sample.velocity - twin.velocity()).abs() < 1e-6,
                "{name}, {index} steps ahead: speed {} and ticked {}",
                sample.velocity,
                twin.velocity()
            );
        }
        assert_eq!(run.value(), samples[0].value, "{name} itself did not move");
    }
}

/// A curve that starts another run of its controller while it is asked.
struct Restarting(std::cell::RefCell<Option<AnimationController>>);

impl Curve for Restarting {
    fn transform(&self, t: f64) -> f64 {
        if let Some(run) = self.0.take() {
            run.animate_to_curved(7.0, None, Rc::new(curves::LINEAR))
                .expect("another run");
        }
        t
    }
}

/// Red-check: answer the samples of a run that was replaced.
/// ```diff
/// src/controller/ahead.rs
/// -        samples.filter(|_| self.inner.borrow().matches_sample(&identity))
/// +        let _ = identity;
/// +        samples
/// ```
#[test]
fn a_run_whose_way_is_not_known_answers_none() {
    let still = AnimationController::builder(Duration::from_millis(250)).build();
    assert_eq!(still.samples_ahead::<4>(STEP), None, "nothing runs");

    let paused = eased();
    paused.set_playback_rate(PlaybackRate::PAUSED);
    paused.tick_at(Duration::ZERO);
    assert_eq!(paused.samples_ahead::<4>(STEP), None, "paused");

    let turning = eased();
    turning.tick_at(Duration::ZERO);
    turning.set_playback_rate(PlaybackRate::try_new(3.0).expect("a rate"));
    assert_eq!(
        turning.samples_ahead::<4>(STEP),
        None,
        "about to change its rate"
    );
    turning.tick_at(STEP);
    assert!(
        turning.samples_ahead::<4>(STEP).is_some(),
        "at its new rate"
    );

    let replaced = eased();
    let curve = Rc::new(Restarting(std::cell::RefCell::new(None)));
    replaced
        .animate_to_curved(300.0, None, curve.clone())
        .expect("a run");
    replaced.tick_at(Duration::ZERO);
    *curve.0.borrow_mut() = Some(replaced.clone());
    assert_eq!(
        replaced.samples_ahead::<4>(STEP),
        None,
        "replaced by its own curve"
    );
}

/// A presentation whose frames are at fixed times.
struct Fixed;

impl ScreenTime for Fixed {
    fn frame(&self) -> Option<Duration> {
        Some(MIDDLE)
    }

    fn interval(&self) -> Duration {
        STEP
    }

    fn shown(&self) -> Option<Duration> {
        None
    }
}

/// Red-check: answer the times of a presentation whose clock stands still.
/// ```diff
/// src/controller.rs
/// -        if registry.runs_in_real_time() {
/// +        if registry.is_advancing() {
/// ```
#[test]
fn a_controller_reads_the_times_of_its_presentation_while_its_clock_runs() {
    let driver = AnimationRegistryDriver::new();
    let nested = AnimationRegistry::new();
    let _seat = driver
        .animation_registry()
        .attach_child(&nested)
        .expect("attached");
    let driven = AnimationController::builder(Duration::from_millis(250)).build_on(Some(&nested));
    let run = driven.controller();
    let _ = driver.set_real_time(true);
    assert!(run.screen_time().is_none(), "the presentation gave none");
    driver.set_screen_time(Rc::new(Fixed));
    let frame = || run.screen_time().and_then(|times| times.frame());
    assert_eq!(frame(), Some(MIDDLE));
    let _ = driver.set_real_time(false);
    assert_eq!(frame(), None, "a clock that does not run with the screen's");
}
