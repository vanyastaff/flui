//! Rest distances that name their unit, and the device pixel ratio a spring
//! on a length rests against (ADR-0415).

use std::time::Duration;

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{
    AnimatedValue, AnimationError, AnimationRegistry, MotionClock, MotionSpec, MotionValue,
    REST_DEVICE_PIXELS, RestDistance, Simulation, SimulationError, SimulationParameter, SpeedLimit,
    SpringDescription, SpringSimulation, Tolerance,
};
use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets, Lerp, Offset, Rect, Size};
use flui_painting::Alignment;
use flui_painting::styling::Color;

/// Critically damped at `ω = 10`: its rest time is searched on the motion
/// itself, so a run rests at the first moment it stays within its distance.
fn spring() -> SpringDescription {
    SpringDescription::with_damping_ratio(1.0, 100.0, 1.0).expect("admitted spring")
}

const OMEGA: f64 = 10.0;

fn ratio(value: f64) -> DevicePixelRatio {
    DevicePixelRatio::try_new(value).expect("a ratio within MIN..=MAX")
}

/// The analytic spring a component follows until its rest transition: a
/// simulation whose own rest is far past every frame these tests draw.
fn analytic(start: f64, end: f64) -> SpringSimulation {
    SpringSimulation::try_new(
        spring(),
        start,
        end,
        0.0,
        Tolerance::try_new(1e-12, SpeedLimit::AtMost(1e-12)).expect("finite tolerance"),
    )
    .expect("finite spring")
}

fn time(millis: u64) -> f64 {
    Duration::from_millis(millis).as_secs_f64()
}

/// An `Offset` whose components rest within a fixed 0.01 logical pixels, the
/// distance geometry used before it named its unit.
#[derive(Clone, Debug, PartialEq)]
struct FixedOffset(Offset<f64>);

impl MotionValue for FixedOffset {
    type Vector = [f64; 2];
    fn to_vector(&self) -> Self::Vector {
        self.0.to_vector()
    }
    fn from_vector(vector: Self::Vector) -> Self {
        Self(Offset::from_vector(vector))
    }
    fn rest_distances() -> [RestDistance; 2] {
        [RestDistance::Units(0.01); 2]
    }
}

/// A card moving its position, a length kept in an `f64` and an opacity.
#[derive(Clone, Debug, PartialEq, Lerp, MotionValue)]
struct Card {
    position: Offset<f64>,
    #[motion(length)]
    width: f64,
    #[motion(fraction)]
    opacity: f64,
}

/// An opacity before a length: the length's rest decides the shared rest
/// start, and the opacity's fixed distance comes first in the value's list.
#[derive(Clone, Debug, PartialEq, Lerp, MotionValue)]
struct Fade {
    #[motion(fraction)]
    opacity: f64,
    #[motion(length)]
    width: f64,
}

/// The frames of one spring run, drawn every millisecond from its admission.
struct Trace {
    /// Each component's sample, velocity and analytic value and velocity, per
    /// millisecond from 0.
    frames: Vec<Vec<[f64; 4]>>,
    /// The first millisecond at which each component left its analytic
    /// spring: the frame inside its rest transition.
    entries: Vec<u64>,
    /// The millisecond at which the run completed.
    complete: u64,
}

/// Run a spring on `T` from `from` to `to` on a presentation at `initial`,
/// changing its ratio to `change.1` just before the frame at `change.0` ms.
fn trace<T: MotionValue + 'static>(
    from: T,
    to: T,
    initial: f64,
    change: Option<(u64, f64)>,
) -> Trace {
    let driver = AnimationRegistryDriver::new();
    driver.set_device_pixel_ratio(ratio(initial));
    let mut clock = MotionClock::new();
    let mut value = AnimatedValue::try_new(
        from.clone(),
        MotionSpec::Spring(spring()),
        Some(driver.animation_registry()),
    )
    .expect("finite value");
    let run = value.animate_to(to.clone()).expect("admitted spring");
    let springs: Vec<SpringSimulation> = from
        .to_vector()
        .as_ref()
        .iter()
        .zip(to.to_vector().as_ref())
        .map(|(&start, &end)| analytic(start, end))
        .collect();
    let mut frames = Vec::new();
    let mut entries = vec![None; springs.len()];
    for millis in 0..=5_000 {
        if let Some((at, next)) = change
            && at == millis
        {
            driver.set_device_pixel_ratio(ratio(next));
        }
        driver.tick_all(&clock.frame(Duration::from_millis(millis)));
        let t = time(millis);
        let sample = value.value().to_vector();
        let velocity = value.velocity();
        let frame: Vec<[f64; 4]> = springs
            .iter()
            .enumerate()
            .map(|(component, spring)| {
                [
                    sample.as_ref()[component],
                    velocity.as_ref()[component],
                    spring.x(t),
                    spring.dx(t),
                ]
            })
            .collect();
        for (entry, [x, _, analytic_x, _]) in entries.iter_mut().zip(&frame) {
            if entry.is_none() && x != analytic_x {
                *entry = Some(millis);
            }
        }
        frames.push(frame);
        if run.is_complete() {
            return Trace {
                frames,
                entries: entries
                    .into_iter()
                    .map(|entry| entry.expect("a completed spring entered its rest"))
                    .collect(),
                complete: millis,
            };
        }
    }
    panic!("the spring must complete within five seconds");
}

impl Trace {
    /// The one millisecond every component entered its rest transition at.
    fn entry(&self) -> u64 {
        let entry = self.entries[0];
        assert!(
            self.entries.iter().all(|&other| other == entry),
            "the components share one rest start: {:?}",
            self.entries
        );
        entry
    }

    /// The analytic displacement and velocity of each component at `millis`.
    fn analytic_at(&self, millis: u64, goal: &[f64]) -> Vec<(f64, f64)> {
        self.frames[usize::try_from(millis).expect("a frame index")]
            .iter()
            .zip(goal)
            .map(|([_, _, x, dx], target)| ((x - target).abs(), dx.abs()))
            .collect()
    }

    /// Whether the sample and velocity of every component equal the analytic
    /// spring's at `millis`.
    fn follows_the_spring_at(&self, millis: u64) -> bool {
        self.frames[usize::try_from(millis).expect("a frame index")]
            .iter()
            .all(|[x, dx, analytic_x, analytic_dx]| x == analytic_x && dx == analytic_dx)
    }
}

#[test]
fn library_converters_state_their_rest_units() {
    let length = RestDistance::DevicePixels(REST_DEVICE_PIXELS);
    let units = RestDistance::Units(0.001);
    assert_eq!(REST_DEVICE_PIXELS, 0.5);
    assert_eq!(<Offset<f64> as MotionValue>::rest_distances(), [length; 2]);
    assert_eq!(<Size<f64> as MotionValue>::rest_distances(), [length; 2]);
    assert_eq!(<Rect<f64> as MotionValue>::rest_distances(), [length; 4]);
    assert_eq!(<EdgeInsets as MotionValue>::rest_distances(), [length; 4]);
    assert_eq!(<f64 as MotionValue>::rest_distances(), [units]);
    assert_eq!(<Alignment as MotionValue>::rest_distances(), [units; 2]);
    assert_eq!(<Color as MotionValue>::rest_distances(), [units; 4]);
}

#[test]
fn a_derived_value_takes_each_fields_rest_units() {
    let length = RestDistance::DevicePixels(0.5);
    assert_eq!(
        Card::rest_distances(),
        [length, length, length, RestDistance::Units(0.001)]
    );
}

#[test]
fn an_offset_spring_rests_within_half_a_device_pixel() {
    let goal = Offset::new(100.0, -60.0);
    let mut completions = Vec::new();
    for presentation in [1.0, 3.0] {
        let trace = trace(Offset::ZERO, goal, presentation, None);
        let distance = REST_DEVICE_PIXELS / presentation;
        let entry = trace.entry();
        for (displacement, _) in trace.analytic_at(entry, &[goal.dx, goal.dy]) {
            assert!(
                displacement <= distance,
                "at ratio {presentation} the rest transition starts within {distance}: {displacement}"
            );
        }
        // The larger component is outside its distance, or faster than the
        // speed it derives, until the frame before the transition.
        let (displacement, speed) = trace.analytic_at(entry - 1, &[goal.dx, goal.dy])[0];
        assert!(
            displacement > distance || speed > distance * OMEGA,
            "at ratio {presentation} the rest transition does not start early: \
             {displacement} at {speed} per second"
        );
        completions.push(trace.complete);
    }
    let fixed = trace(FixedOffset(Offset::ZERO), FixedOffset(goal), 1.0, None);
    assert!(
        completions[0] < completions[1] && completions[1] < fixed.complete,
        "half a device pixel at 1 rests before 3, and both before 0.01 logical pixels: \
         {completions:?} and {}",
        fixed.complete
    );
}

#[test]
fn a_spring_reads_the_ratio_of_its_registry_at_admission() {
    // Within half a logical pixel of its target, but not within half a
    // device pixel at a ratio of 3.
    let goal = Offset::new(0.3, -0.3);
    let targets = [goal.dx, goal.dy];
    let dense = REST_DEVICE_PIXELS / 3.0;

    // At a ratio of 1 the move starts inside its distance and rests at once.
    let sparse = trace(Offset::ZERO, goal, 1.0, None);
    assert_eq!(sparse.entry(), 1, "the rest transition starts at admission");

    // At 3 it moves as a spring until it is within half a device pixel.
    let admitted = trace(Offset::ZERO, goal, 3.0, None);
    let entry = admitted.entry();
    assert!(entry > 1, "a move beyond {dense} does not rest at once");
    for (displacement, _) in admitted.analytic_at(entry, &targets) {
        assert!(displacement <= dense, "{displacement}");
    }
    let (displacement, speed) = admitted.analytic_at(entry - 1, &targets)[0];
    assert!(
        displacement > dense || speed > dense * OMEGA,
        "the rest transition does not start early: {displacement} at {speed} per second"
    );

    // A change between admission and the first tick re-plans a run that has
    // not reached its rest start at that tick. A run planned to rest at once
    // has reached it, and keeps its plan.
    let far = Offset::new(100.0, -60.0);
    for (initial, next) in [(1.0, 3.0), (3.0, 1.0)] {
        let changed = trace(Offset::ZERO, far, initial, Some((0, next)));
        assert_eq!(changed.frames, trace(Offset::ZERO, far, next, None).frames);
    }
    let kept = trace(Offset::ZERO, goal, 1.0, Some((0, 3.0)));
    assert_eq!(kept.frames, sparse.frames);
}

#[test]
fn a_ratio_change_re_plans_a_running_spring() {
    let goal = Offset::new(100.0, -60.0);
    let targets = [goal.dx, goal.dy];
    let steady_one = trace(Offset::ZERO, goal, 1.0, None);
    let steady_three = trace(Offset::ZERO, goal, 3.0, None);

    // Rising: the plan made at 1 is replaced by one at 3 before its rest.
    let rising = trace(Offset::ZERO, goal, 1.0, Some((200, 3.0)));
    assert!(rising.follows_the_spring_at(200), "no jump at the re-plan");
    for (displacement, _) in rising.analytic_at(rising.entry(), &targets) {
        assert!(displacement <= REST_DEVICE_PIXELS / 3.0, "{displacement}");
    }
    assert_eq!(rising.complete, steady_three.complete);
    assert!(rising.complete > steady_one.complete);

    // Falling early: the run rests as one planned at 1 would.
    let falling = trace(Offset::ZERO, goal, 3.0, Some((200, 1.0)));
    assert!(falling.follows_the_spring_at(200), "no jump at the re-plan");
    assert_eq!(falling.complete, steady_one.complete);
    assert!(falling.complete < steady_three.complete);

    // Falling past the new rest start: the transition starts at the frame
    // that reads the new ratio, from the spring's value and velocity there.
    let late = steady_one.entry() + 20;
    assert!(late < steady_three.entry());
    let falling_late = trace(Offset::ZERO, goal, 3.0, Some((late, 1.0)));
    assert!(
        falling_late.follows_the_spring_at(late),
        "C¹ at the clamped start"
    );
    assert_eq!(falling_late.entry(), late + 1);
    for (displacement, _) in falling_late.analytic_at(late, &targets) {
        assert!(displacement <= REST_DEVICE_PIXELS, "{displacement}");
    }
    assert!(falling_late.complete < steady_three.complete);

    // A change inside the transition keeps it.
    let inside = steady_one.entry() + 5;
    let kept = trace(Offset::ZERO, goal, 1.0, Some((inside, 3.0)));
    assert_eq!(kept.frames, steady_one.frames);
    assert_eq!(kept.complete, steady_one.complete);

    // A value of lengths and a fraction keeps one shared rest start.
    let from = Card {
        position: Offset::ZERO,
        width: 10.0,
        opacity: 0.0,
    };
    let to = Card {
        position: goal,
        width: 40.0,
        opacity: 1.0,
    };
    for change in [None, Some((200, 3.0)), Some((late, 3.0))] {
        trace(from.clone(), to.clone(), 1.0, change).entry();
    }

    // A mixed value re-plans each component against its own distance: the
    // length, second in the value, decides the shared rest start at the new
    // ratio, while the opacity settles first within its fixed 0.001.
    let (hidden, shown) = (
        Fade {
            opacity: 0.0,
            width: 0.0,
        },
        Fade {
            opacity: 1.0,
            width: 3_000.0,
        },
    );
    let fade_targets = [shown.opacity, shown.width];
    for (initial, next) in [(1.0, 3.0), (3.0, 1.0)] {
        let steady = trace(hidden.clone(), shown.clone(), next, None);
        let changed = trace(hidden.clone(), shown.clone(), initial, Some((200, next)));
        assert!(changed.follows_the_spring_at(200), "no jump at the re-plan");
        let entry = changed.entry();
        assert_eq!(entry, steady.entry(), "{initial} to {next}");
        assert_eq!(changed.complete, steady.complete, "{initial} to {next}");
        let distance = REST_DEVICE_PIXELS / next;
        let [opacity, width] = changed.analytic_at(entry, &fade_targets)[..] else {
            panic!("two components");
        };
        assert!(opacity.0 <= 0.001, "{opacity:?}");
        assert!(width.0 <= distance, "{width:?}");
        let (displacement, speed) = changed.analytic_at(entry - 1, &fade_targets)[1];
        assert!(
            displacement > distance || speed > distance * OMEGA,
            "{initial} to {next}: the length decides the rest start, \
             {displacement} at {speed} per second"
        );
    }
}

#[test]
fn a_device_pixel_distance_that_does_not_resolve_at_every_ratio_is_refused() {
    #[derive(Clone)]
    struct Far<const DEVICE: u8>(f64);
    impl<const DEVICE: u8> Far<DEVICE> {
        /// The largest distance that stays finite at the smallest ratio; the
        /// largest `f64`, which does not; the smallest that stays positive at
        /// the largest ratio; and the smallest `f64`, which resolves to zero
        /// there while it is positive at a ratio of 1.
        const DISTANCE: f64 = match DEVICE {
            0 => f64::MAX / 32.0,
            1 => f64::MAX,
            2 => f64::MIN_POSITIVE,
            _ => f64::from_bits(1),
        };
    }
    impl<const DEVICE: u8> MotionValue for Far<DEVICE> {
        type Vector = [f64; 1];
        fn to_vector(&self) -> Self::Vector {
            [self.0]
        }
        fn from_vector([value]: Self::Vector) -> Self {
            Self(value)
        }
        fn rest_distances() -> [RestDistance; 1] {
            [RestDistance::DevicePixels(Self::DISTANCE)]
        }
    }

    /// A spring retargeted from a curve run in flight on `driver`: the
    /// spring's error, after checking that a refusal keeps the curve run.
    fn retarget<const DEVICE: u8>(driver: &AnimationRegistryDriver) -> Option<AnimationError> {
        let mut clock = MotionClock::new();
        let mut value = AnimatedValue::try_new(
            Far::<DEVICE>(0.0),
            MotionSpec::default(),
            Some(driver.animation_registry()),
        )
        .expect("finite value");
        let accepted = value.animate_to(Far(1.0)).expect("curve motion");
        driver.tick_all(&clock.frame(Duration::ZERO));
        driver.tick_all(&clock.frame(Duration::from_millis(50)));
        let seam = (value.value().0, value.velocity());
        let error = value
            .retarget(Far(2.0), MotionSpec::Spring(spring()))
            .err()?;
        assert!(accepted.is_pending(), "the refusal keeps the accepted run");
        assert_eq!((value.value().0, value.velocity()), seam);
        Some(error)
    }

    // At a ratio of 1, where every one of these distances is finite and
    // positive.
    let driver = AnimationRegistryDriver::new();
    assert!(
        retarget::<0>(&driver).is_none(),
        "a distance finite at the smallest ratio is admitted"
    );
    assert!(
        retarget::<2>(&driver).is_none(),
        "a distance positive at the largest ratio is admitted"
    );
    assert!(matches!(
        retarget::<1>(&driver),
        Some(AnimationError::ComponentSimulation {
            component: 0,
            source: SimulationError::Overflow,
        })
    ));
    assert!(matches!(
        retarget::<3>(&driver),
        Some(AnimationError::ComponentSimulation {
            component: 0,
            source: SimulationError::OutOfRange {
                parameter: SimulationParameter::Distance,
                value: 0.0,
            },
        })
    ));
}

#[test]
fn a_registry_reads_the_ratio_of_its_presentation() {
    let presentation = AnimationRegistryDriver::new();
    assert_eq!(
        presentation.animation_registry().device_pixel_ratio(),
        DevicePixelRatio::ONE,
        "a driver whose ratio was never set"
    );
    presentation.set_device_pixel_ratio(ratio(2.0));
    assert_eq!(
        presentation.animation_registry().device_pixel_ratio(),
        ratio(2.0)
    );

    let subtree = AnimationRegistry::new();
    let leaf = AnimationRegistry::new();
    assert_eq!(
        subtree.device_pixel_ratio(),
        DevicePixelRatio::ONE,
        "never attached"
    );
    let seat = presentation
        .animation_registry()
        .attach_child(&subtree)
        .expect("attach");
    subtree.attach_child(&leaf).expect("attach");
    assert_eq!(subtree.device_pixel_ratio(), ratio(2.0), "attached");
    assert_eq!(leaf.device_pixel_ratio(), ratio(2.0), "attached below");
    subtree.set_muted(true);
    presentation.animation_registry().set_muted(true);
    assert_eq!(leaf.device_pixel_ratio(), ratio(2.0), "muted");
    presentation.set_device_pixel_ratio(ratio(3.0));
    assert_eq!(
        leaf.device_pixel_ratio(),
        ratio(3.0),
        "a change reaches the subtree"
    );
    presentation.animation_registry().detach_child(&seat);
    assert_eq!(
        subtree.device_pixel_ratio(),
        DevicePixelRatio::ONE,
        "detached"
    );
    assert_eq!(
        leaf.device_pixel_ratio(),
        DevicePixelRatio::ONE,
        "detached above"
    );

    // A driver root under another registry answers its own presentation's.
    let host = AnimationRegistryDriver::new();
    host.set_device_pixel_ratio(ratio(2.0));
    let embedded = AnimationRegistryDriver::new();
    let unset = AnimationRegistryDriver::new();
    embedded.set_device_pixel_ratio(ratio(3.0));
    host.animation_registry()
        .attach_child(embedded.animation_registry())
        .expect("attach");
    host.animation_registry()
        .attach_child(unset.animation_registry())
        .expect("attach");
    assert_eq!(
        embedded.animation_registry().device_pixel_ratio(),
        ratio(3.0)
    );
    assert_eq!(
        unset.animation_registry().device_pixel_ratio(),
        DevicePixelRatio::ONE
    );

    // Closed: the registry and every attached descendant.
    let attached = AnimationRegistry::new();
    host.animation_registry()
        .attach_child(&attached)
        .expect("attach");
    assert_eq!(attached.device_pixel_ratio(), ratio(2.0));
    host.prepare_close().finish();
    assert_eq!(
        host.animation_registry().device_pixel_ratio(),
        DevicePixelRatio::ONE
    );
    assert_eq!(attached.device_pixel_ratio(), DevicePixelRatio::ONE);
}

#[test]
fn a_driver_reads_the_ratio_from_the_cell_it_shares() {
    let presentation = AnimationRegistryDriver::new();
    presentation.set_device_pixel_ratio(ratio(2.0));
    let store = std::rc::Rc::new(std::cell::Cell::new(ratio(3.0)));
    presentation.share_device_pixel_ratio(std::rc::Rc::clone(&store));
    assert_eq!(
        presentation.animation_registry().device_pixel_ratio(),
        ratio(3.0),
        "the shared cell's value, not the driver's own"
    );

    let subtree = AnimationRegistry::new();
    presentation
        .animation_registry()
        .attach_child(&subtree)
        .expect("attach");
    store.set(ratio(1.5));
    assert_eq!(
        subtree.device_pixel_ratio(),
        ratio(1.5),
        "a write to the cell by another owner reaches the registry"
    );

    presentation.set_device_pixel_ratio(ratio(2.5));
    assert_eq!(
        store.get(),
        ratio(2.5),
        "the driver writes the cell it shares"
    );
}
