//! Motion tracks are pure functions of time (ADR-0439): a spring's exact response, a cubic
//! Bézier easing, the layers that carry them and the scene's account of when they settle.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{RenderId, SurfaceGeneration};
use flui_layer::{
    BlurTrack, BoundaryContent, Chunk, CubicBezier, CubicBezierTrack, EffectLayer, MotionTrack,
    OpacityLayer, RepeatTrack, SceneOp, SceneOwner, Spring, SpringTrack, SurfaceKey, TrackError,
    TrackSample, TrackTime, TransformLayer, TransformMotion, TransformTrack,
};
use flui_painting::styling::Color;
use flui_painting::{Canvas, paint::Paint};

const SURFACE: SurfaceKey = SurfaceKey::new((800, 600), SurfaceGeneration::ZERO);

const START: TrackTime = TrackTime::from_nanos(5_000_000);

/// The settle time is kept in whole nanoseconds: within one of it the spring is within this
/// factor of its rest distance.
const NEAR: f64 = 1.000_001;

fn after(millis: f64) -> TrackTime {
    START.saturating_add(Duration::from_secs_f64(millis / 1_000.0))
}

/// A spring of mass 1 and stiffness 400 at each damping ratio the closed form splits on.
fn springs() -> [(&'static str, Spring); 3] {
    let at = |ratio: f64| Spring::try_with_damping_ratio(1.0, 400.0, ratio).expect("a spring");
    [
        ("under-damped", at(0.4)),
        ("critically damped", at(1.0)),
        ("over-damped", at(2.5)),
    ]
}

fn spring_track(spring: Spring, from: TrackSample, to: f64, rest: f64) -> SpringTrack {
    SpringTrack::try_released(spring, START, from, to, rest).expect("a spring track")
}

/// In each damping case the track starts at its value and velocity, its velocity is the slope
/// of its value, and value, velocity and acceleration satisfy `x'' + (c/m) x' + (k/m) x = 0`.
#[test]
fn a_spring_follows_its_equation_in_every_damping_case() {
    for (case, spring) in springs() {
        let ratio = match case {
            "under-damped" => 0.4,
            "critically damped" => 1.0,
            _ => 2.5,
        };
        let (stiffness, damping) = (400.0, ratio * 2.0 * 400.0_f64.sqrt());
        let from = TrackSample {
            value: 20.0,
            velocity: -300.0,
        };
        let track = spring_track(spring, from, 120.0, 1e-9);
        let first = track.evaluate(START);
        assert!((first.value - 20.0).abs() < 1e-9, "{case}: {first:?}");
        assert!((first.velocity + 300.0).abs() < 1e-9, "{case}: {first:?}");
        assert_eq!(
            track.evaluate(TrackTime::ZERO),
            TrackSample::resting(20.0),
            "{case}: before its start a track holds its first value"
        );
        for millis in [1.0, 7.0, 16.0, 40.0, 90.0, 180.0] {
            let step = Duration::from_micros(1);
            let at = after(millis);
            let (before, now, later) = (
                track.evaluate(TrackTime::from_nanos(at.as_nanos() - 1_000)),
                track.evaluate(at),
                track.evaluate(at.saturating_add(step)),
            );
            let slope = (later.value - before.value) / 2e-6;
            assert!(
                (slope - now.velocity).abs() < 1e-3,
                "{case} at {millis} ms: slope {slope}, velocity {}",
                now.velocity
            );
            let acceleration = (later.velocity - before.velocity) / 2e-6;
            let residual = acceleration + damping * now.velocity + stiffness * (now.value - 120.0);
            assert!(
                residual.abs() < 0.5,
                "{case} at {millis} ms: residual {residual}"
            );
        }
    }
}

/// From the time it settles a spring holds its resting value exactly, and the spring it
/// stands for is within the rest distance of that value from then on: half a device pixel at
/// each ratio (ADR-0415), sooner on a coarser display.
#[test]
fn a_spring_holds_its_rest_from_the_time_it_settles() {
    for (case, spring) in springs() {
        let mut settled_before = TrackTime::ZERO;
        for ratio in [1.0, 2.0, 3.0] {
            let rest = 0.5 / ratio;
            let track = spring_track(spring, TrackSample::resting(0.0), 300.0, rest);
            // The same spring followed far past the display's rest distance.
            let exact = spring_track(spring, TrackSample::resting(0.0), 300.0, 1e-9);
            let settles = track.settles_at();
            assert!(settles > START, "{case} at ratio {ratio}");
            assert!(
                settles > settled_before,
                "{case}: a finer display rests later"
            );
            settled_before = settles;
            assert_eq!(track.evaluate(settles), TrackSample::resting(300.0));
            assert_eq!(track.evaluate(TrackTime::REST), TrackSample::resting(300.0));
            let last = track.evaluate(TrackTime::from_nanos(settles.as_nanos() - 1));
            assert!(
                (last.value - 300.0).abs() <= rest * NEAR,
                "{case} at ratio {ratio}: the step at rest is {}",
                last.value - 300.0
            );
            for step in 0..400_u64 {
                let at = settles.saturating_add(Duration::from_micros(step * 500));
                let away = (exact.evaluate(at).value - 300.0).abs();
                assert!(
                    away <= rest * NEAR,
                    "{case} at ratio {ratio}: {away} from rest {step} steps after settling"
                );
            }
            assert!(MotionTrack::from(track).is_settled(settles));
            assert!(!MotionTrack::from(track).is_settled(START));
        }
    }
}

/// A motion that never leaves the rest distance is at rest from its start.
#[test]
fn a_spring_released_within_its_rest_distance_is_settled_at_once() {
    for (case, spring) in springs() {
        let track = spring_track(spring, TrackSample::resting(99.9), 100.0, 0.5);
        assert_eq!(track.settles_at(), START, "{case}");
        assert_eq!(track.evaluate(START), TrackSample::resting(100.0), "{case}");
        // A velocity that carries it out of the distance keeps it moving.
        let thrown = spring_track(
            spring,
            TrackSample {
                value: 99.9,
                velocity: 900.0,
            },
            100.0,
            0.5,
        );
        assert!(thrown.settles_at() > START, "{case}");
    }
}

/// A track that replaces another at a time starts from the other's value and velocity there,
/// for a spring and for a curve, and arrives at its own target.
#[test]
fn a_retargeted_track_keeps_value_and_velocity() {
    let switch = after(37.0);
    let mut tracks: Vec<(&str, MotionTrack)> = springs()
        .into_iter()
        .map(|(case, spring)| {
            (
                case,
                MotionTrack::from(spring_track(spring, TrackSample::resting(0.0), 200.0, 0.25)),
            )
        })
        .collect();
    for (case, curve) in [
        ("linear", CubicBezier::LINEAR),
        ("ease", CubicBezier::EASE),
        ("ease-in-out", CubicBezier::EASE_IN_OUT),
    ] {
        let track = CubicBezierTrack::try_new(curve, START, Duration::from_millis(120), 0.0, 200.0)
            .expect("a curve track");
        tracks.push((case, MotionTrack::from(track)));
    }
    for (case, track) in tracks {
        let old = track.evaluate(switch);
        assert!(old.velocity > 0.0, "{case}: moving at the switch");
        let next = track.try_retarget(switch, -50.0).expect("a retarget");
        let new = next.evaluate(switch);
        assert!(
            (new.value - old.value).abs() < 1e-9,
            "{case}: {old:?} {new:?}"
        );
        assert!(
            (new.velocity - old.velocity).abs() < 1e-6,
            "{case}: {old:?} {new:?}"
        );
        // The value's own slope just after the switch is the old velocity: no kink.
        let later = next.evaluate(switch.saturating_add(Duration::from_micros(2)));
        let slope = (later.value - new.value) / 2e-6;
        assert!(
            (slope - old.velocity).abs() < old.velocity.abs() * 0.01 + 0.5,
            "{case}: slope {slope} after a velocity of {}",
            old.velocity
        );
        assert_eq!(next.rest(), -50.0, "{case}");
        assert_eq!(
            next.evaluate(next.settles_at()),
            TrackSample::resting(-50.0),
            "{case}"
        );
        assert!(next.settles_at() > switch, "{case}");
    }
}

/// A spring is its stiffness and damping over its mass: one four times as heavy, stiff and damped moves alike.
#[test]
fn a_heavy_spring_moves_as_a_light_one_a_quarter_as_stiff() {
    let from = TrackSample {
        value: 20.0,
        velocity: -300.0,
    };
    for ratio in [0.4, 1.0, 2.5] {
        let [heavy, light] = [4.0, 1.0].map(|mass| {
            let damping = ratio * 2.0 * 10.0 * mass;
            let spring = Spring::try_new(mass, 100.0 * mass, damping).expect("a spring");
            spring_track(spring, from, 120.0, 0.5)
        });
        assert_eq!(heavy.settles_at(), light.settles_at(), "{ratio}");
        for millis in (0..1_000).step_by(50).map(f64::from) {
            let [heavy, light] = [heavy, light].map(|track| track.evaluate(after(millis)));
            let off = (heavy.value - light.value).abs() + (heavy.velocity - light.velocity).abs();
            assert!(off < 1e-9, "{ratio} at {millis}: {heavy:?} {light:?}");
        }
    }
}

/// A curve that goes on from a motion leaves at its velocity and arrives with none, whatever slopes its ends
/// have; what it takes over widens its extent by what it throws the value and no more.
#[test]
fn a_curve_that_goes_on_leaves_at_the_velocity_it_took_and_lands_at_rest() {
    let steep = CubicBezier::try_new(0.3, 0.6, 0.7, 0.4).expect("a curve");
    let length = Duration::from_millis(400);
    let going_on = |velocity, to| {
        let from = TrackSample {
            value: 10.0,
            velocity,
        };
        CubicBezierTrack::try_continuing_from(steep, START, length, from, to)
    };
    for velocity in [300.0, -300.0, 0.0] {
        let track = going_on(velocity, 90.0).expect("a track");
        let first = track.evaluate(START).velocity;
        assert!((first - velocity).abs() < 1e-9, "{first}");
        let last = track.evaluate(after(399.999)).velocity;
        assert!(last.abs() < 0.01, "{last} as it lands from {velocity}");
        // Its own slopes are 2 at both ends: 400 a second it does not leave at, and 160 of its way that it
        // does not land with.
        let most = 4.0 / 27.0 * ((velocity - 400.0_f64).abs() * 0.4 + 160.0);
        let (least, greatest) = track.extent();
        assert!(least >= 10.0 - most - 1e-9, "{least} from {velocity}");
        assert!(greatest <= 90.0 + most + 1e-9, "{greatest} from {velocity}");
    }
    // Thrown up from where it returns to: a third of the way there, by 4/27 of what the velocity covers.
    let (least, greatest) = going_on(300.0, 10.0).expect("a track").extent();
    assert_eq!(least, 10.0);
    assert!((greatest - 10.0 - 120.0 * 4.0 / 27.0).abs() < 1e-9);

    assert_eq!(going_on(f64::NAN, 90.0), Err(TrackError::NonFinite));
    assert_eq!(going_on(0.0, f64::NAN), Err(TrackError::NonFinite));
}

/// A motion scaled is every value and velocity times the factor, one that took a velocity over included.
#[test]
fn a_curve_that_goes_on_is_scaled_whole() {
    let steep = CubicBezier::try_new(0.3, 0.6, 0.7, 0.4).expect("a curve");
    let from = TrackSample {
        value: 10.0,
        velocity: -300.0,
    };
    let length = Duration::from_millis(400);
    let track = CubicBezierTrack::try_continuing_from(steep, START, length, from, 90.0);
    let track = MotionTrack::from(track.expect("a track"));
    let scaled = track.try_scaled(-2.5, 0.5).expect("a track");
    for millis in (0..=400).step_by(20).map(f64::from) {
        let [was, is] = [track, scaled].map(|track| track.evaluate(after(millis)));
        let off = (is.value + 2.5 * was.value).abs() + (is.velocity + 2.5 * was.velocity).abs();
        assert!(off < 1e-9, "at {millis}: {is:?} of {was:?}");
    }
    let spring = spring_track(springs()[0].1, from, 90.0, 0.5);
    let quarter = Duration::from_millis(250);
    let round = RepeatTrack::try_new(START, quarter * 4, 10.0, 90.0).expect("a round");
    let steps = NonZeroU32::new(5).expect("five");
    let round = round.advanced(quarter).advanced(quarter);
    assert_eq!(
        round.evaluate(START).value,
        50.0,
        "each goes on from the last"
    );
    for track in [spring.into(), round.into(), round.stepped(steps).into()] {
        let track: MotionTrack = track;
        let scaled = track.try_scaled(3.0, 1.5).expect("a track");
        for millis in (0..=400).step_by(20).map(f64::from) {
            let [was, is] = [track, scaled].map(|track| track.evaluate(after(millis)));
            let off = (is.value - 3.0 * was.value).abs() + (is.velocity - 3.0 * was.velocity).abs();
            assert!(off < 1e-9, "at {millis}: {is:?} of {was:?}");
        }
    }
    for factor in [f64::NAN, f64::INFINITY, 1e307] {
        assert_eq!(track.try_scaled(factor, 0.5), Err(TrackError::NonFinite));
    }
}

/// Each number is held to its own bound: one bad among good ones is refused.
#[test]
fn a_track_refuses_each_number_that_is_none() {
    let (bad, second) = (f64::INFINITY, Duration::from_secs(1));
    for at in 0..4 {
        let mut controls = [0.5; 4];
        controls[at] = bad;
        let [x1, y1, x2, y2] = controls;
        let curve = CubicBezier::try_new(x1, y1, x2, y2);
        assert_eq!(curve, Err(TrackError::NonFinite), "{controls:?}");
    }
    let outside = CubicBezier::try_new(0.5, 0.0, 1.1, 1.0);
    assert_eq!(outside, Err(TrackError::CurveControls));
    assert_eq!(
        CubicBezier::EASE.ease(f64::NAN),
        CubicBezier::EASE.ease(0.0)
    );

    let spring = Spring::try_new(1.0, 100.0, 20.0).expect("a spring");
    let huge = f64::MAX;
    for (from, to) in [(bad, 0.0), (0.0, bad), (-huge, huge)] {
        let curve = CubicBezierTrack::try_new(CubicBezier::EASE, START, second, from, to);
        assert_eq!(curve, Err(TrackError::NonFinite), "{from} to {to}");
        let round = RepeatTrack::try_new(START, second, from, to);
        assert_eq!(round, Err(TrackError::NonFinite), "{from} to {to}");
    }
    for (from, to) in [(bad, 0.0), (0.0, bad)] {
        let spring = SpringTrack::try_new(spring, START, from, to, 0.5);
        assert_eq!(spring, Err(TrackError::NonFinite), "{from} to {to}");
    }
    let never = SpringTrack::try_new(spring, START, 0.0, 1.0, bad);
    assert_eq!(never, Err(TrackError::RestDistance));
    assert_eq!(
        Spring::try_new(1.0, bad, 20.0),
        Err(TrackError::SpringParameters)
    );

    let late = TrackTime::from_nanos(u64::MAX - 5);
    let curve = CubicBezierTrack::try_new(CubicBezier::EASE, late, second, 0.0, 1.0);
    assert_eq!(curve, Err(TrackError::NeverRests));
    let fast = TrackSample {
        value: 0.0,
        velocity: 1e307,
    };
    let long = Duration::from_secs(100);
    let thrown = CubicBezierTrack::try_continuing_from(CubicBezier::EASE, START, long, fast, 1.0);
    assert_eq!(thrown, Err(TrackError::NonFinite));
}

/// A blur rests when its deviation does, and a time is counted from the clock's epoch up to the end of the
/// timeline.
#[test]
fn a_blur_rests_with_its_deviation() {
    let length = Duration::from_millis(200);
    let sigma = CubicBezierTrack::try_new(CubicBezier::EASE, START, length, 4.0, 0.0);
    let blur = BlurTrack::new(sigma.expect("a track").into());
    assert_eq!(blur.settles_at(), after(200.0));

    let late = TrackTime::since_epoch(Duration::from_millis(205));
    assert_eq!(late, after(200.0));
    assert_eq!(TrackTime::since_epoch(Duration::MAX).as_nanos(), u64::MAX);
}

/// Rounds longer than a second go so much slower.
#[test]
fn a_round_moves_as_fast_as_its_way_over_its_period() {
    let round = RepeatTrack::try_new(START, Duration::from_secs(4), 10.0, 90.0).expect("a round");
    let at = round.evaluate(after(1_000.0));
    assert_eq!((at.value, at.velocity), (30.0, 20.0));
}

/// Where both coordinates of a curve stand still at an end, a control point on the end point, the speed there
/// is that of the values beside it.
#[test]
fn the_velocity_of_a_curve_that_starts_or_ends_on_its_control_point() {
    let second = Duration::from_secs(1);
    let velocity = |[x1, y1, x2, y2]: [f64; 4], millis| {
        let curve = CubicBezier::try_new(x1, y1, x2, y2).expect("a curve");
        let track = CubicBezierTrack::try_new(curve, START, second, 0.0, 1.0).expect("a track");
        track.evaluate(after(millis)).velocity
    };
    let start = velocity([0.0, 0.0, 1.0, 0.5], 0.0);
    assert!((start - 0.5).abs() < 1e-6, "{start}");
    let start = velocity([0.0, 0.0, 0.5, 1.0], 0.0);
    assert!((start - 2.0).abs() < 1e-6, "{start}");
    let end = velocity([0.0, 0.5, 1.0, 1.0], 999.999_999);
    assert!((end - 0.5).abs() < 1e-3, "{end}");
}

/// The extent of a curve is what it reaches and no more, before its start and past its end.
#[test]
fn the_extent_of_a_curve_is_what_it_reaches() {
    let second = Duration::from_secs(1);
    for [y1, y2] in [[-0.6, 1.8], [1.7, 0.6], [0.3, -0.9], [0.2, 0.9], [2.0, 2.0]] {
        let curve = CubicBezier::try_new(0.3, y1, 0.7, y2).expect("a curve");
        let track = CubicBezierTrack::try_new(curve, START, second, 0.0, 100.0).expect("a track");
        let values = (0..=1000).map(|millis| track.evaluate(after(f64::from(millis))).value);
        let (least, greatest) = values.fold((0.0_f64, 100.0_f64), |(least, greatest), value| {
            (least.min(value), greatest.max(value))
        });
        let extent = track.extent();
        let off = (extent.0 - least).abs().max((extent.1 - greatest).abs());
        assert!(off < 0.01, "{y1}, {y2}: {extent:?} for {least}..{greatest}");
    }
}

/// The velocity a cubic answers is the rate its value changes at, also for one that took a velocity over
/// and whose curve ends steeply.
#[test]
fn the_velocity_of_a_cubic_is_the_rate_of_its_value() {
    let steep = CubicBezier::try_new(0.3, 0.6, 0.7, 0.4).expect("a curve");
    let from = TrackSample {
        value: 10.0,
        velocity: 300.0,
    };
    let track =
        CubicBezierTrack::try_continuing_from(steep, START, Duration::from_millis(400), from, 90.0)
            .expect("a track");
    let step = 0.01;
    for millis in (5..396).step_by(10).map(f64::from) {
        let [before, at, next] = [-step, 0.0, step].map(|off| track.evaluate(after(millis + off)));
        let rate = (next.value - before.value) / (2.0 * step / 1000.0);
        assert!(
            (at.velocity - rate).abs() < 0.1,
            "at {millis} ms: {} where the value changes by {rate} a second",
            at.velocity
        );
    }
}

/// The curve's `x` at parameter `s`, and its `y`.
fn bezier_point(controls: (f64, f64, f64, f64), s: f64) -> (f64, f64) {
    let (x1, y1, x2, y2) = controls;
    let blend = |p1: f64, p2: f64| {
        3.0 * (1.0 - s).powi(2) * s * p1 + 3.0 * (1.0 - s) * s * s * p2 + s.powi(3)
    };
    (blend(x1, x2), blend(y1, y2))
}

/// A curve's progress is found for every time, flat control points included, and a track on
/// it starts and ends on its values with the curve's own slope.
#[test]
fn a_bezier_track_follows_its_curve() {
    let curves = [
        (0.0, 0.0, 1.0, 1.0),
        (0.25, 0.1, 0.25, 1.0),
        (0.42, 0.0, 0.58, 1.0),
        (0.0, 0.9, 1.0, 0.1),
        (1.0, 0.0, 0.0, 1.0),
        (0.3, -0.6, 0.7, 1.6),
    ];
    for controls in curves {
        let (x1, y1, x2, y2) = controls;
        let curve = CubicBezier::try_new(x1, y1, x2, y2).expect("a curve");
        assert!(curve.ease(0.0).value.abs() < 1e-9, "{controls:?}");
        assert!((curve.ease(1.0).value - 1.0).abs() < 1e-9, "{controls:?}");
        for step in 1..200 {
            let time = f64::from(step) / 200.0;
            // The parameter by plain bisection: `x` never falls.
            let (mut low, mut high) = (0.0_f64, 1.0_f64);
            for _ in 0..200 {
                let middle = f64::midpoint(low, high);
                if bezier_point(controls, middle).0 < time {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            let expected = bezier_point(controls, f64::midpoint(low, high)).1;
            let eased = curve.ease(time).value;
            // A curve that stands on end at a time has every progress of the jump there.
            let tolerance = if controls == (1.0, 0.0, 0.0, 1.0) && step == 100 {
                1.0
            } else {
                1e-6
            };
            assert!(
                (eased - expected).abs() <= tolerance,
                "{controls:?} at {time}: {eased} for {expected}"
            );
        }
    }
    // Progress equal to time, slope one from the first instant to the last.
    for time in [0.0, 0.3, 1.0] {
        let eased = CubicBezier::LINEAR.ease(time);
        assert!((eased.value - time).abs() < 1e-12, "{eased:?}");
        assert!((eased.velocity - 1.0).abs() < 1e-9, "{eased:?}");
    }
    let track = CubicBezierTrack::try_new(
        CubicBezier::LINEAR,
        START,
        Duration::from_millis(200),
        10.0,
        50.0,
    )
    .expect("a curve track");
    let half = track.evaluate(after(100.0));
    assert!((half.value - 30.0).abs() < 1e-9, "{half:?}");
    assert!((half.velocity - 200.0).abs() < 1e-6, "{half:?}");
    assert_eq!(track.evaluate(START).value, 10.0);
    assert_eq!(track.settles_at(), after(200.0));
    assert_eq!(track.evaluate(after(200.0)), TrackSample::resting(50.0));
    assert_eq!(track.evaluate(TrackTime::ZERO), TrackSample::resting(10.0));
}

/// A track that could not be evaluated to a finite value at every time is refused.
#[test]
fn a_refused_track_names_its_reason() {
    assert_eq!(
        Spring::try_new(1.0, 100.0, 0.0),
        Err(TrackError::SpringParameters)
    );
    assert_eq!(
        Spring::try_new(0.0, 100.0, 10.0),
        Err(TrackError::SpringParameters)
    );
    assert_eq!(
        Spring::try_new(1.0, f64::NAN, 10.0),
        Err(TrackError::SpringParameters)
    );
    let spring = Spring::try_new(1.0, 100.0, 20.0).expect("a spring");
    assert_eq!(
        SpringTrack::try_new(spring, START, 0.0, f64::INFINITY, 0.5),
        Err(TrackError::NonFinite)
    );
    assert_eq!(
        SpringTrack::try_new(spring, START, 0.0, 1.0, 0.0),
        Err(TrackError::RestDistance)
    );
    assert_eq!(
        SpringTrack::try_new(spring, TrackTime::from_nanos(u64::MAX - 5), 0.0, 100.0, 0.5),
        Err(TrackError::NeverRests)
    );
    assert_eq!(
        CubicBezier::try_new(-0.1, 0.0, 1.0, 1.0),
        Err(TrackError::CurveControls)
    );
    assert_eq!(
        CubicBezier::try_new(0.0, f64::NAN, 1.0, 1.0),
        Err(TrackError::NonFinite)
    );
    assert_eq!(
        CubicBezierTrack::try_new(CubicBezier::EASE, START, Duration::ZERO, 0.0, 1.0),
        Err(TrackError::Duration)
    );
    assert_eq!(
        CubicBezierTrack::try_new(
            CubicBezier::EASE,
            START,
            Duration::from_secs(1),
            f64::NAN,
            1.0
        ),
        Err(TrackError::NonFinite)
    );
    let moving = MotionTrack::from(
        SpringTrack::try_new(spring, START, 0.0, 100.0, 0.5).expect("a spring track"),
    );
    assert_eq!(
        moving.try_retarget(after(10.0), f64::NAN),
        Err(TrackError::NonFinite)
    );
    // Every number of the scaled track is finite but what its velocity adds over four seconds.
    let fast = TrackSample {
        value: 0.0,
        velocity: 1.0,
    };
    let length = Duration::from_secs(4);
    let carried =
        CubicBezierTrack::try_continuing_from(CubicBezier::EASE, START, length, fast, 0.0);
    assert_eq!(
        MotionTrack::from(carried.expect("a curve track")).try_scaled(1e308, 0.5),
        Err(TrackError::NonFinite)
    );
}

fn slide(to: Offset<f64>) -> TransformTrack {
    let spring = Spring::try_with_damping_ratio(1.0, 400.0, 1.0).expect("a spring");
    let axis = |to: f64| {
        MotionTrack::from(SpringTrack::try_new(spring, START, 0.0, to, 0.25).expect("an axis"))
    };
    TransformTrack::translation(axis(to.dx), axis(to.dy))
}

/// A tracked transform layer states the matrix it rests at and answers the one it shows at a
/// time, moving until its track settles; a tracked opacity layer answers its alpha the same
/// way, held to its range.
#[test]
fn a_tracked_layer_samples_its_matrix_and_alpha() {
    let track = slide(Offset::new(300.0, 40.0));
    let base = Matrix4::scaling(2.0, 2.0, 1.0);
    let layer = TransformLayer::tracked(base, track.clone());
    assert_eq!(layer.motion(), TransformMotion::Moving);
    assert_eq!(layer.track(), Some(&track));
    assert_eq!(
        layer.transform(),
        Matrix4::translation(300.0, 40.0, 0.0) * base
    );

    let mid = after(40.0);
    let (matrix, motion) = layer.sample(mid);
    assert_eq!(motion, TransformMotion::Moving);
    let (dx, dy) = track.matrix_at(mid).transform_point(0.0, 0.0);
    assert!(dx > 1.0 && dx < 299.0, "{dx}");
    // The translation is in the parent's space: the base's scale does not scale it.
    let (x, y) = matrix.transform_point(10.0, 10.0);
    assert!((x - (20.0 + dx)).abs() < 1e-9, "{x}");
    assert!((y - (20.0 + dy)).abs() < 1e-9, "{y}");

    assert_eq!(layer.sample(START).1, TransformMotion::Moving);
    let (first, _) = layer.sample(START);
    assert_eq!(first.transform_point(0.0, 0.0), (0.0, 0.0));
    assert_eq!(
        layer.sample(track.settles_at()),
        (layer.transform(), TransformMotion::AtRest)
    );
    assert_eq!(
        layer.sample(TrackTime::REST),
        (layer.transform(), TransformMotion::AtRest)
    );
    // A layer that states its matrix alone answers it at every time.
    let fixed = TransformLayer::moving(base);
    assert_eq!(fixed.sample(mid), (base, TransformMotion::Moving));
    assert_eq!(fixed.track(), None);

    // An under-damped spring from 0 to 1 overshoots 1: the alpha is held to its range.
    let bouncy = Spring::try_with_damping_ratio(1.0, 900.0, 0.2).expect("a spring");
    let fade = MotionTrack::from(
        SpringTrack::try_new(bouncy, START, 0.0, 1.0, 1.0 / 512.0).expect("a fade"),
    );
    let opacity = OpacityLayer::tracked(fade, Offset::ZERO);
    assert_eq!(opacity.alpha(), 1.0);
    assert_eq!(opacity.track(), Some(&fade));
    assert_eq!(opacity.composite_at(START).alpha(), 0.0);
    let rising = opacity.composite_at(after(20.0)).alpha();
    assert!(rising > 0.0 && rising < 1.0, "{rising}");
    let peak = after(105.0);
    assert!(fade.evaluate(peak).value > 1.0, "{:?}", fade.evaluate(peak));
    assert_eq!(opacity.composite_at(peak).alpha(), 1.0);
    assert_eq!(opacity.composite_at(fade.settles_at()).alpha(), 1.0);
    assert_eq!(OpacityLayer::new(0.3).composite_at(START).alpha(), 0.3);
}

fn chunk(owner: usize, version: flui_layer::ContentVersion) -> Arc<Chunk> {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 40.0, 40.0),
        &Paint::fill(Color::RED),
    );
    Arc::new(Chunk::new(
        RenderId::new(owner),
        0,
        version,
        canvas.finish(),
    ))
}

/// A scene answers the last time a track of it settles at, from the nodes that state one:
/// stating a track, replacing it by a layer at rest and removing its boundary each move the
/// answer, and stating one damages everything its clips allow.
#[test]
fn a_scene_reports_when_its_last_track_settles() {
    let mut owner = SceneOwner::new();
    assert_eq!(owner.current().tracks_settle_at(), None);

    let moved = slide(Offset::new(300.0, 0.0));
    let fade = MotionTrack::from(
        CubicBezierTrack::try_new(CubicBezier::EASE, START, Duration::from_secs(4), 0.0, 1.0)
            .expect("a fade"),
    );
    let build = |effects: &[EffectLayer], version| {
        let mut content = BoundaryContent::builder();
        for effect in effects {
            content.push_effect(effect.clone(), RenderId::new(2), 0);
        }
        content.chunk(chunk(3, version));
        Arc::new(content.finish())
    };

    // A boundary at rest under the root.
    let mut writer = owner.writer();
    let node = writer.mint_node();
    let version = writer.next_content_version().expect("a version");
    let resting = build(&[EffectLayer::from(TransformLayer::identity())], version);
    assert_eq!(resting.tracks_settle_at(), None);
    writer.push(SceneOp::Publish {
        node,
        content: Arc::clone(&resting),
    });
    let root = writer.current().root();
    let mut top = BoundaryContent::builder();
    top.slot(node);
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(top.finish()),
    });
    owner.apply(SURFACE).expect("a root over one boundary");
    assert_eq!(owner.current().tracks_settle_at(), None);

    // The transform is stated as a track: the scene settles when it does.
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let tracked = build(
        &[EffectLayer::from(TransformLayer::tracked(
            Matrix4::IDENTITY,
            moved.clone(),
        ))],
        version,
    );
    assert_eq!(tracked.tracks_settle_at(), Some(moved.settles_at()));
    writer.push(SceneOp::Publish {
        node,
        content: tracked,
    });
    owner.apply(SURFACE).expect("the transform is tracked");
    assert_eq!(owner.current().tracks_settle_at(), Some(moved.settles_at()));

    // A second track that settles later is the scene's last.
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let both = build(
        &[
            EffectLayer::from(TransformLayer::tracked(Matrix4::IDENTITY, moved.clone())),
            EffectLayer::from(OpacityLayer::tracked(fade, Offset::ZERO)),
        ],
        version,
    );
    writer.push(SceneOp::Publish {
        node,
        content: both,
    });
    owner.apply(SURFACE).expect("an opacity track joins");
    assert!(fade.settles_at() > moved.settles_at());
    let scene = owner.current().clone();
    assert_eq!(scene.tracks_settle_at(), Some(fade.settles_at()));

    // Back at rest: no track is left, and the version read before still holds its own.
    let mut writer = owner.writer();
    writer.push(SceneOp::Publish {
        node,
        content: resting,
    });
    owner.apply(SURFACE).expect("the boundary rests");
    assert_eq!(owner.current().tracks_settle_at(), None);
    assert_eq!(scene.tracks_settle_at(), Some(fade.settles_at()));
}

/// Reading a track, a tracked layer and a scene's settle time asks nothing of the heap: the
/// raster side does all three at every tick.
pub(crate) fn sampling_a_track_allocates_nothing() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    let moved = slide(Offset::new(300.0, -80.0));
    let layer = TransformLayer::tracked(Matrix4::IDENTITY, moved);
    let spring = Spring::try_with_damping_ratio(1.0, 250.0, 2.0).expect("a spring");
    let fade = MotionTrack::from(
        SpringTrack::try_new(spring, START, 1.0, 0.0, 1.0 / 512.0).expect("a fade"),
    );
    let opacity = OpacityLayer::tracked(fade, Offset::ZERO);
    let curve = MotionTrack::from(
        CubicBezierTrack::try_new(
            CubicBezier::EASE_IN_OUT,
            START,
            Duration::from_millis(300),
            0.0,
            1.0,
        )
        .expect("a curve track"),
    );

    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let root = writer.current().root();
    let mut content = BoundaryContent::builder();
    content.push_effect(EffectLayer::from(layer.clone()), RenderId::new(2), 0);
    content.push_effect(EffectLayer::from(opacity.clone()), RenderId::new(3), 0);
    content.chunk(chunk(4, version));
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
    owner.apply(SURFACE).expect("a tracked root");
    let scene = owner.current().clone();

    let (heap, sum) = HeapCounts::during(|| {
        let mut sum = 0.0;
        for tick in 0..120_u64 {
            let at = START.saturating_add(Duration::from_nanos(tick * 8_333_333));
            let (matrix, _motion) = layer.sample(at);
            sum += matrix.transform_point(0.0, 0.0).0;
            sum += opacity.composite_at(at).alpha();
            sum += curve.evaluate(at).value;
            sum += f64::from(u8::from(scene.tracks_settle_at() > Some(at)));
        }
        sum
    });
    assert!(sum.is_finite() && sum != 0.0, "{sum}");
    assert_eq!(
        (heap.allocations, heap.reallocations),
        (0, 0),
        "120 ticks of sampling: {heap:?}"
    );
}

/// A track scaled into another unit draws its motion times the factor at every time: a
/// spring's settle time follows the rest distance it is given in the new unit, and a curve,
/// its carried velocity included, keeps its duration.
#[test]
fn a_scaled_track_draws_its_motion_in_the_new_unit() {
    let spring = Spring::try_with_damping_ratio(1.0, 400.0, 0.4).expect("a spring");
    let from = TrackSample {
        value: -1.0,
        velocity: 3.0,
    };
    let fraction = MotionTrack::from(spring_track(spring, from, 0.0, 1e-4));
    let pixels = fraction.try_scaled(240.0, 0.25).expect("scaled");
    for millis in [0.0, 12.0, 40.0, 95.0, 150.0] {
        let (at, scaled) = (
            fraction.evaluate(after(millis)),
            pixels.evaluate(after(millis)),
        );
        assert!(
            (scaled.value - at.value * 240.0).abs() < 1e-9,
            "{millis} ms"
        );
        assert!(
            (scaled.velocity - at.velocity * 240.0).abs() < 1e-6,
            "{millis} ms"
        );
    }
    // Half a pixel at 240 px a unit is far coarser than 1e-4 of a unit: the pixel track rests
    // first, and within its own rest distance from then on.
    assert!(pixels.settles_at() < fraction.settles_at());
    let late = fraction.evaluate(pixels.settles_at()).value * 240.0;
    assert!(late.abs() <= 0.25 * NEAR, "{late}");

    let curve = CubicBezierTrack::try_continuing_from(
        CubicBezier::try_new(0.25, 0.1, 0.25, 1.0).expect("a curve"),
        START,
        Duration::from_millis(200),
        TrackSample {
            value: 0.5,
            velocity: -4.0,
        },
        0.0,
    )
    .map(MotionTrack::from)
    .expect("a curve track");
    let doubled = curve.try_scaled(2.0, 0.25).expect("scaled");
    assert_eq!(doubled.settles_at(), curve.settles_at());
    for millis in [0.0, 50.0, 120.0] {
        let (at, scaled) = (
            curve.evaluate(after(millis)),
            doubled.evaluate(after(millis)),
        );
        assert!((scaled.value - at.value * 2.0).abs() < 1e-9, "{millis} ms");
        assert!(
            (scaled.velocity - at.velocity * 2.0).abs() < 1e-9,
            "{millis} ms"
        );
    }

    assert_eq!(
        curve.try_scaled(f64::INFINITY, 0.25),
        Err(TrackError::NonFinite)
    );
    assert_eq!(
        fraction.try_scaled(240.0, 0.0),
        Err(TrackError::RestDistance)
    );
}

/// A track of a scale or a turn moves the plane about its point, over the layer's own matrix;
/// a scale that rests at nothing leaves the matrix it had before that; one stated in a space is
/// the same motion where that space's origin stands elsewhere.
#[test]
fn a_scale_and_a_turn_go_about_their_point() {
    let linear = |from: f64, to: f64| {
        let length = Duration::from_millis(100);
        CubicBezierTrack::try_new(CubicBezier::LINEAR, START, length, from, to)
            .map(MotionTrack::from)
            .expect("a curve track")
    };
    let near = |(x, y): (f64, f64), at: (f64, f64)| {
        assert!(
            (x - at.0).abs() < 1e-9 && (y - at.1).abs() < 1e-9,
            "({x}, {y}), not {at:?}"
        );
    };
    let about = Point::new(20.0, 10.0);
    let base = Matrix4::translation(5.0, 0.0, 0.0);

    let shrink = TransformLayer::tracked(base, TransformTrack::scale(linear(2.0, 0.0), about));
    let (half, motion) = shrink.sample(after(75.0));
    assert_eq!(motion, TransformMotion::Moving);
    near(half.transform_point(15.0, 10.0), (20.0, 10.0));
    near(half.transform_point(35.0, 30.0), (30.0, 20.0));
    near(shrink.transform().transform_point(35.0, 30.0), (20.0, 10.0));
    let aside = Matrix4::translation(100.0, 0.0, 0.0);
    let elsewhere = TransformLayer::tracked(aside, shrink.track().expect("a track").clone());
    assert_eq!(shrink.transform(), elsewhere.transform());
    assert_ne!(shrink, elsewhere, "one place at rest, another on the way");

    // Ten turns and a quarter: a whole one is none.
    let turn = TransformTrack::rotation(linear(10.0, 10.5), about);
    near(
        turn.matrix_at(START).transform_point(30.0, 10.0),
        (30.0, 10.0),
    );
    near(
        turn.matrix_at(after(50.0)).transform_point(30.0, 10.0),
        (20.0, 20.0),
    );
    near(
        turn.matrix_at(TrackTime::REST).transform_point(30.0, 10.0),
        (10.0, 10.0),
    );
    assert_eq!(turn.settles_at(), after(100.0));

    let origin = Offset::new(100.0, 200.0);
    for track in [
        turn,
        TransformTrack::scale(linear(2.0, 0.0), about),
        TransformTrack::translation(linear(0.0, 9.0), linear(3.0, 0.0)),
    ] {
        let placed = Arc::new(track.clone()).placed_at(origin);
        let (x, y) = track.matrix_at(after(30.0)).transform_point(7.0, 8.0);
        near(
            placed.matrix_at(after(30.0)).transform_point(107.0, 208.0),
            (x + 100.0, y + 200.0),
        );
    }
}

fn sweep(period: Duration, from: f64, to: f64) -> RepeatTrack {
    RepeatTrack::try_new(START, period, from, to).expect("a repeating track")
}

/// A repeating motion starts each round at the end it began from, is as even after a year of
/// rounds as in the first, and stands at that end before its start and where no time is named.
///
/// Red-check: take the place in the round from seconds since the start as `f64`, and the year
/// moves it.
/// ```diff
/// src/track/repeat.rs
/// -        let passed = u64::try_from(passed).expect("BUG: a remainder is less than its period");
/// +        let since = Duration::from_nanos(ran + self.into).as_secs_f64();
/// +        let passed = (since % self.period().as_secs_f64() * 1e9) as u64;
/// ```
#[test]
fn a_repeating_track_is_even_however_long_it_runs() {
    let period = Duration::from_nanos(1_500_000_007);
    let track = sweep(period, 20.0, -40.0);
    let year = period * 21_000_000;
    let nanos = |nanos| Duration::from_nanos(nanos);
    for into in [nanos(0), nanos(1), nanos(375_000_000), nanos(1_500_000_006)] {
        let first = track.evaluate(START.saturating_add(into));
        let share = into.as_secs_f64() / period.as_secs_f64();
        assert!((first.value - (20.0 - 60.0 * share)).abs() < 1e-9);
        assert_eq!(first.velocity, -60.0 / period.as_secs_f64());
        let late = track.evaluate(START.saturating_add(year + into));
        assert_eq!(late, first, "{into:?} into a round a year on");
    }
    assert_eq!(track.evaluate(TrackTime::ZERO), TrackSample::resting(20.0));
    assert_eq!(track.evaluate(TrackTime::REST), TrackSample::resting(20.0));

    // One that goes on from inside a round is the same motion, begun that much earlier.
    let on = track.advanced(period * 3 + nanos(400_000_000));
    for into in [nanos(0), nanos(700_000_000), nanos(1_200_000_000)] {
        let begun_earlier = track.evaluate(START.saturating_add(nanos(400_000_000) + into));
        assert_eq!(on.evaluate(START.saturating_add(into)), begun_earlier);
    }
    let first = on.evaluate(START);
    assert_eq!(
        on.evaluate(TrackTime::ZERO),
        TrackSample::resting(first.value)
    );

    let motion = MotionTrack::from(track);
    assert_eq!(motion.settles_at(), TrackTime::REST, "it never settles");
    assert_eq!((motion.rest(), motion.extent()), (20.0, (-40.0, 20.0)));
}

/// A stepped motion holds each place for its share of the round and changes on the nanosecond the
/// share ends; it never stands at the far end.
#[test]
fn a_stepped_track_changes_on_the_nanosecond() {
    let period = Duration::from_secs(1);
    let steps = NonZeroU32::new(8).expect("not zero");
    let track = sweep(period, 0.0, 1.0).stepped(steps);
    let at = |nanos: u64| {
        let sample = track.evaluate(START.saturating_add(Duration::from_nanos(nanos)));
        assert_eq!(sample.velocity, 0.0, "a stepped motion stands");
        sample.value
    };
    for step in 0..8_u32 {
        let begins = u64::from(step) * 125_000_000;
        let place = f64::from(step) / 8.0;
        assert_eq!((at(begins), at(begins + 124_999_999)), (place, place));
    }
    assert_eq!(at(1_000_000_000), 0.0, "the next round");

    // A round that the steps do not divide begins a step on the first nanosecond past its share.
    let odd = sweep(Duration::from_nanos(10), 0.0, 3.0).stepped(NonZeroU32::new(3).expect("3"));
    let places: Vec<f64> = (0..10)
        .map(|nanos| {
            odd.evaluate(START.saturating_add(Duration::from_nanos(nanos)))
                .value
        })
        .collect();
    assert_eq!(places, [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0]);
}

/// A repeating track is refused where it has no period or no finite speed, keeps its steps when it
/// is scaled, and hands its place over to the motion that ends it.
#[test]
fn a_repeating_track_is_refused_scaled_and_ended() {
    let new = |period, from, to| RepeatTrack::try_new(START, period, from, to);
    let second = Duration::from_secs(1);
    assert_eq!(new(Duration::ZERO, 0.0, 1.0), Err(TrackError::Duration));
    assert_eq!(new(Duration::MAX, 0.0, 1.0), Err(TrackError::Duration));
    assert_eq!(new(second, f64::NAN, 1.0), Err(TrackError::NonFinite));
    assert_eq!(new(second, 0.0, f64::INFINITY), Err(TrackError::NonFinite));
    assert_eq!(
        new(second, f64::MIN, f64::MAX),
        Err(TrackError::NonFinite),
        "the way is past what a number holds"
    );

    let steps = NonZeroU32::new(4).expect("not zero");
    let ticks = MotionTrack::from(sweep(second, 0.0, 1.0).stepped(steps));
    let scaled = ticks.try_scaled(10.0, 0.5).expect("scaled");
    assert_eq!(scaled.evaluate(after(300.0)).value, 2.5);

    let even = MotionTrack::from(sweep(second, 0.0, 1.0));
    let ended = even.try_retarget(after(250.0), 2.0).expect("ended");
    assert_eq!(ended.evaluate(after(250.0)).value, 0.25);
    assert_eq!(ended.settles_at(), after(1_250.0));
    assert_eq!(ended.rest(), 2.0);
}

/// Beside a motion without end a scene still tells when the last of its other tracks rests.
#[test]
fn a_scene_tells_when_all_but_the_endless_rest() {
    let endless = MotionTrack::from(sweep(Duration::from_secs(1), 0.0, 1.0));
    let fade = |millis| {
        let length = Duration::from_millis(millis);
        MotionTrack::from(
            CubicBezierTrack::try_new(CubicBezier::EASE, START, length, 0.0, 1.0).expect("a fade"),
        )
    };
    let mut owner = SceneOwner::new();
    let mut show = |tracks: &[MotionTrack]| {
        let mut writer = owner.writer();
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        for track in tracks {
            let layer = OpacityLayer::tracked(*track, Offset::ZERO);
            content.push_effect(EffectLayer::from(layer), RenderId::new(2), 0);
        }
        content.chunk(chunk(3, version));
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("a scene");
        owner.current().clone()
    };
    let scene = show(&[fade(200), endless, fade(100)]);
    assert_eq!(scene.tracks_rest_at(), Some(after(200.0)));
    assert_eq!(scene.tracks_settle_at(), Some(TrackTime::REST));

    assert_eq!(show(&[endless]).tracks_rest_at(), None);
    assert_eq!(show(&[fade(100)]).tracks_rest_at(), Some(after(100.0)));
    assert_eq!(show(&[]).tracks_rest_at(), None);
}

mod mesh {
    use std::time::Duration;

    use flui_foundation::geometry::{Offset, Point};
    use flui_layer::{
        CubicBezier, CubicBezierTrack, MeshTrack, MotionTrack, RepeatTrack, Spring, SpringTrack,
        TrackError, TrackTime,
    };
    use flui_painting::styling::{Color, MeshGradient, MeshHandles, MeshPoint};

    const SECOND: Duration = Duration::from_secs(1);

    fn after(millis: u64) -> TrackTime {
        TrackTime::ZERO.saturating_add(Duration::from_millis(millis))
    }

    /// Three by three of one colour, its middle at `middle`.
    fn mesh(color: Color, middle: Point<f64>) -> MeshGradient {
        MeshGradient::try_even(3, [color; 9])
            .expect("three rows of three")
            .with_point_at(1, 1, middle)
    }

    fn fade(start: TrackTime) -> CubicBezierTrack {
        CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, start, SECOND, 1.0, 0.0)
            .expect("a second from one to zero")
    }

    /// Rounds of so many seconds.
    fn rounds(seconds: u32) -> RepeatTrack {
        RepeatTrack::try_new(after(0), SECOND * seconds, 0.0, 1.0).expect("some seconds")
    }

    fn middle(track: &MeshTrack, at: TrackTime) -> Point<f64> {
        track.mesh_at(at).points()[4].at
    }

    /// The speed of the middle at `at`, by the place a little before and after it.
    fn speed(track: &MeshTrack, at: u64) -> f64 {
        (middle(track, after(at + 1)).x - middle(track, after(at - 1)).x) / 0.002
    }

    #[test]
    fn a_mesh_sent_elsewhere_midway_keeps_its_place_and_speed() {
        let first = MeshTrack::still(mesh(Color::RED, Point::new(0.2, 0.5)))
            .try_sent(
                mesh(Color::RED, Point::new(0.8, 0.5)),
                after(0),
                fade(after(0)),
            )
            .expect("one grid");
        let second = first
            .try_sent(
                mesh(Color::RED, Point::new(0.5, 0.9)),
                after(500),
                fade(after(500)),
            )
            .expect("one grid");

        let (was, is) = (middle(&first, after(500)), middle(&second, after(500)));
        assert!(
            (was.x - is.x).abs() < 1e-9 && (was.y - is.y).abs() < 1e-9,
            "{was:?} {is:?}"
        );
        assert!(speed(&first, 500) > 0.5, "it is under way");
        let ahead = (middle(&second, after(502)).x - is.x) / 0.002;
        assert!((ahead - speed(&first, 500)).abs() < 0.02, "{ahead}");
        assert_eq!(second.settles_at(), after(1500));
        assert_eq!(&second.mesh_at(after(1500)), second.rest());
        assert_eq!(second.rest(), &mesh(Color::RED, Point::new(0.5, 0.9)));
    }

    #[test]
    fn colours_go_between_the_meshes_in_oklab() {
        let centre = Point::new(0.5, 0.5);
        let track = MeshTrack::still(mesh(Color::RED, centre))
            .try_sent(mesh(Color::BLUE, centre), after(0), fade(after(0)))
            .expect("one grid");
        for (at, share) in [(0, 0.0), (500, 0.5), (1000, 1.0)] {
            let is = track.mesh_at(after(at)).points()[0].color;
            let wanted = Color::lerp(Color::RED, Color::BLUE, share);
            // The way to Oklab and back rounds in `f32`.
            let (is, wanted) = (is.to_premultiplied_oklab(), wanted.to_premultiplied_oklab());
            let off = [
                is.l - wanted.l,
                is.a - wanted.a,
                is.b - wanted.b,
                is.alpha - wanted.alpha,
            ];
            assert!(
                off.iter().all(|off| off.abs() < 1e-5),
                "at {at}: {is:?}, {wanted:?}"
            );
        }
    }

    #[test]
    fn a_sway_goes_there_and_back_without_end() {
        let still = mesh(Color::RED, Point::new(0.5, 0.5));
        let track = MeshTrack::still(still.clone())
            .try_swaying(&mesh(Color::RED, Point::new(0.7, 0.5)), rounds(1))
            .expect("a second");
        for (at, x) in [(0, 0.5), (250, 0.6), (500, 0.7), (1000, 0.5), (60_500, 0.7)] {
            assert!((middle(&track, after(at)).x - x).abs() < 1e-9, "at {at}");
        }
        assert!(speed(&track, 500).abs() < 1e-6, "it turns without a jerk");
        assert_eq!(track.settles_at(), TrackTime::REST);
        assert_eq!(track.mesh_at(TrackTime::REST), still);
    }

    /// A mesh whose middle, at `middle`, has handles `out` long, or none of its own.
    fn bent(middle: Point<f64>, out: Option<f64>) -> MeshGradient {
        let points = mesh(Color::RED, middle).points().to_vec().into_iter();
        let points = points.enumerate().map(|(index, point)| MeshPoint {
            handles: out.filter(|_| index == 4).map(|out| MeshHandles {
                left: Offset::new(-out, 0.0),
                top: Offset::new(0.0, -out),
                right: Offset::new(out, 0.0),
                bottom: Offset::new(0.0, out),
            }),
            ..point
        });
        MeshGradient::try_new(3, points).expect("three rows of three")
    }

    /// Handles of its own and those of a smooth curve take each other's place without a jump, at a
    /// turn midway and as each run ends.
    #[test]
    fn the_curves_of_a_mesh_sent_elsewhere_do_not_jump() {
        let [left, right, down] =
            [(0.2, 0.5), (0.8, 0.5), (0.5, 0.9)].map(|(x, y)| Point::new(x, y));
        for [from, to, on] in [
            [None, None, Some(0.4)],
            [Some(0.4), None, None],
            [None, Some(0.4), None],
            [Some(0.1), Some(0.4), Some(0.2)],
        ] {
            let first = MeshTrack::still(bent(left, from))
                .try_sent(bent(right, to), after(0), fade(after(0)))
                .expect("one grid");
            let second = first
                .try_sent(bent(down, on), after(400), fade(after(400)))
                .expect("one grid");
            let handles = |track: &MeshTrack, at| {
                let held = track.mesh_at(after(at)).handles(1, 1);
                [held.left, held.top, held.right, held.bottom]
            };
            let near = |was: [Offset<f64>; 4], is: [Offset<f64>; 4], most: f64| {
                let furthest = std::iter::zip(was, is)
                    .map(|(was, is)| (was - is).distance())
                    .fold(0.0, f64::max);
                assert!(furthest <= most, "{from:?} {to:?} {on:?}: {was:?} {is:?}");
            };
            near(handles(&first, 400), handles(&second, 400), 1e-9);
            for at in 400..1_500 {
                near(handles(&second, at), handles(&second, at + 1), 0.01);
            }
            assert_eq!(&second.mesh_at(after(1_400)), second.rest());
        }
    }

    /// It moves while any run does, one that came to rest beside it or not.
    #[test]
    fn a_mesh_moves_while_one_of_its_runs_does() {
        let to = |x| mesh(Color::RED, Point::new(x, 0.5));
        let quick = CubicBezierTrack::try_new(CubicBezier::EASE, after(0), SECOND / 4, 1.0, 0.0);
        let track = MeshTrack::still(to(0.2))
            .try_sent(to(0.4), after(0), quick.expect("a fade"))
            .and_then(|track| track.try_sent(to(0.8), after(100), fade(after(100))))
            .expect("one grid");
        assert!(track.moves_between(after(150), after(200)));
        assert!(track.moves_between(after(600), after(700)));
        assert!(!track.moves_between(after(1_100), after(1_200)));
        assert!(!track.is_still() && MeshTrack::still(to(0.2)).is_still());
    }

    /// Each point is bent by its own curve and not by that of the point its column and row name swapped.
    #[test]
    fn a_side_of_a_mesh_starts_from_the_curve_it_had() {
        let smooth = mesh(Color::RED, Point::new(0.3, 0.6));
        let side = 5;
        let own = MeshHandles {
            left: Offset::new(-0.1, 0.05),
            top: Offset::new(0.0, -0.2),
            right: Offset::new(0.1, 0.0),
            bottom: Offset::new(0.05, 0.2),
        };
        let points = smooth.points().iter().enumerate();
        let points = points.map(|(index, point)| MeshPoint {
            handles: (index == side).then_some(own),
            ..*point
        });
        let bent = MeshGradient::try_new(3, points).expect("three rows of three");
        let track = MeshTrack::still(smooth.clone())
            .try_sent(bent, after(0), fade(after(0)))
            .expect("one grid");
        let (had, has) = (smooth.handles(2, 1), track.mesh_at(after(0)).handles(2, 1));
        for (had, has) in [
            (had.left, has.left),
            (had.top, has.top),
            (had.right, has.right),
            (had.bottom, has.bottom),
        ] {
            assert!((had - has).distance() < 1e-9, "{had:?} {has:?}");
        }
    }

    /// What is left of an earlier run ends with the new one, or sooner where it would have, and a mesh
    /// that is sent elsewhere each frame costs no more for it.
    #[test]
    fn a_mesh_sent_elsewhere_arrives_with_the_last_run() {
        let to = |x| mesh(Color::RED, Point::new(x, 0.5));
        let sent = |track: &MeshTrack, x, at, millis| {
            let length = Duration::from_millis(millis);
            let fade = CubicBezierTrack::try_new(CubicBezier::EASE, after(at), length, 1.0, 0.0);
            track
                .try_sent(to(x), after(at), fade.expect("a fade"))
                .expect("one grid")
        };
        let slow = sent(&MeshTrack::still(to(0.0)), 1.0, 0, 5_000);
        let quick = sent(&slow, 0.2, 1_000, 100);
        assert_eq!(quick.settles_at(), after(1_100));
        assert_eq!(quick.mesh_at(after(1_100)), to(0.2));
        let last = middle(&quick, after(1_099)).x - 0.2;
        assert!(last.abs() < 1e-3, "it comes to rest softly: {last}");

        let quick = sent(&MeshTrack::still(to(0.0)), 1.0, 0, 200);
        let slow = sent(&quick, 1.2, 100, 5_000);
        let furthest = (100..5_100)
            .map(|at| middle(&slow, after(at)).x)
            .fold(0.0, f64::max);
        assert!(furthest < 1.3, "it does not go far past: {furthest}");

        let mut follows = MeshTrack::still(to(0.0));
        let mut runs = 0;
        for frame in 0..200_u32 {
            let was = middle(&follows, after(u64::from(frame) * 8)).x;
            follows = sent(
                &follows,
                f64::from(frame) / 200.0,
                u64::from(frame) * 8,
                5_000,
            );
            let is = middle(&follows, after(u64::from(frame) * 8)).x;
            assert!((was - is).abs() < 1e-9, "frame {frame}");
            runs = runs.max(format!("{follows:?}").matches("Run {").count());
        }
        assert_eq!(runs, 8);
    }

    /// Quick and slow runs and springs that turn each other back never throw the mesh far past its
    /// targets, but for the bounce a spring has by itself, and each turn keeps the speed.
    #[test]
    fn a_mesh_sent_elsewhere_again_and_again_does_not_fly_off() {
        let to = |x| mesh(Color::RED, Point::new(x, 0.5));
        let eased = |at, millis| {
            let length = Duration::from_millis(millis);
            MotionTrack::from(
                CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, after(at), length, 1.0, 0.0)
                    .expect("a fade"),
            )
        };
        let sprung = |at| {
            let spring = Spring::try_new(1.0, 100.0, 10.0).expect("a spring of half damping");
            MotionTrack::from(
                SpringTrack::try_new(spring, after(at), 1.0, 0.0, 1e-4).expect("a fade"),
            )
        };
        let play = |name: &str, sends: &[(u64, f64, MotionTrack)], most: f64| {
            let mut track = MeshTrack::still(to(0.0));
            let (mut least, mut furthest) = (0.0_f64, 0.0_f64);
            for (turn, (at, x, fade)) in sends.iter().enumerate() {
                let before = track.clone();
                track = track.try_sent(to(*x), after(*at), *fade).expect("one grid");
                let place = |track: &MeshTrack, at: f64| {
                    let at = TrackTime::ZERO.saturating_add(Duration::from_secs_f64(at));
                    middle(track, at).x
                };
                let now = Duration::from_millis(*at).as_secs_f64();
                assert!(
                    (place(&before, now) - place(&track, now)).abs() < 1e-9,
                    "{name}, {turn}"
                );
                let ahead = |track| (place(track, now + 1e-5) - place(track, now)) / 1e-5;
                let (was, is) = (ahead(&before), ahead(&track));
                assert!((was - is).abs() < 0.05, "{name}, {turn}: {was}, {is}");
                let until = sends.get(turn + 1).map_or(at + 6_000, |next| next.0);
                for at in *at..until {
                    let x = middle(&track, after(at)).x;
                    (least, furthest) = (least.min(x), furthest.max(x));
                }
            }
            assert!(
                least > -0.2 && furthest < most,
                "{name}: {least}, {furthest}"
            );
        };
        play(
            "a quick run and two slow ones",
            &[
                (0, 1.0, eased(0, 200)),
                (100, 1.2, eased(100, 5_000)),
                (120, 1.3, eased(120, 5_000)),
            ],
            1.301,
        );
        play(
            "a bouncy spring turned back",
            &[(0, 1.0, sprung(0)), (140, 0.0, sprung(140))],
            0.8,
        );
        play(
            "a bouncy spring cut short",
            &[(0, 1.0, sprung(0)), (140, 0.0, eased(140, 600))],
            0.9,
        );
        let mixed: Vec<_> = (0..40_u32)
            .map(|turn| {
                let at = u64::from(turn) * 20;
                let fade = match turn % 3 {
                    0 => eased(at, 200),
                    1 => eased(at, 2_000),
                    _ => sprung(at),
                };
                (at, f64::from(turn % 2), fade)
            })
            .collect();
        play("many of each", &mixed, 1.1);
    }

    /// Numbers a track may hold and a mesh may not: it shows some mesh, and none of NaN.
    #[test]
    fn a_mesh_moved_by_huge_numbers_is_a_mesh() {
        let moved = mesh(Color::BLUE, Point::new(0.7, 0.5));
        let still = MeshTrack::still(mesh(Color::RED, Point::new(0.2, 0.5)));
        let huge = RepeatTrack::try_new(after(0), SECOND, 0.0, 1e308).expect("a finite way");
        let sways = still.try_swaying(&moved, huge).expect("one grid");
        let _ = sways.mesh_at(after(500));

        let steep = |out| {
            let curve = CubicBezier::try_new(0.3, out, 0.6, -out).expect("finite controls");
            let fade = CubicBezierTrack::try_new(curve, after(0), SECOND, 1.0, 0.0);
            still.try_sent(moved.clone(), after(0), fade.expect("a fade"))
        };
        assert_eq!(steep(1e308), Err(TrackError::Fade), "no value at its start");
        let sent = steep(1e300).expect("one grid");
        for at in [100, 500, 900] {
            let _ = sent.mesh_at(after(at));
            let short =
                CubicBezierTrack::try_new(CubicBezier::LINEAR, after(at), SECOND / 20, 1.0, 0.0);
            let turned = sent
                .try_sent(still.rest().clone(), after(at), short.expect("a fade"))
                .expect("one grid");
            let _ = turned.mesh_at(after(at + 25));
            assert_eq!(turned.mesh_at(after(at + 50)), *still.rest());
        }
        // One that is under way already would jump.
        assert_eq!(
            still.try_sent(moved, after(500), self::fade(after(0))),
            Err(TrackError::Fade)
        );
    }

    #[test]
    fn a_run_between_other_grids_or_without_an_end_is_refused() {
        let still = MeshTrack::still(mesh(Color::RED, Point::new(0.5, 0.5)));
        let wide = MeshGradient::try_even(4, [Color::RED; 8]).expect("two rows of four");
        assert_eq!(
            still.try_sent(wide.clone(), after(0), fade(after(0))),
            Err(TrackError::Grid)
        );
        assert_eq!(still.try_swaying(&wide, rounds(1)), Err(TrackError::Grid));
        let moved = || mesh(Color::RED, Point::new(0.6, 0.5));
        let endless = RepeatTrack::try_new(after(0), SECOND, 1.0, 0.0).expect("a second");
        let back = CubicBezierTrack::try_new(CubicBezier::LINEAR, after(0), SECOND, 0.0, 1.0)
            .expect("a second");
        assert_eq!(
            still.try_sent(moved(), after(0), endless),
            Err(TrackError::Fade)
        );
        assert_eq!(
            still.try_sent(moved(), after(0), back),
            Err(TrackError::Fade)
        );
        let short = CubicBezierTrack::try_new(CubicBezier::LINEAR, after(0), SECOND, 1.0, 0.5)
            .expect("a second");
        assert_eq!(
            still.try_sent(moved(), after(0), short),
            Err(TrackError::Fade)
        );
    }
}

mod lens {
    use std::f64::consts::TAU;
    use std::time::Duration;

    use flui_foundation::geometry::{Corners, Lerp, Radius, Rect};
    use flui_layer::{
        BackdropFilterLayer, CubicBezier, CubicBezierTrack, Layer, LensMix, LensTrack, Spring,
        SpringTrack, TrackSample, TrackTime,
    };
    use flui_painting::paint::{
        BlendMode, CornerCurve, FilterLength, GlassLens, ImageFilter, RimLight, UnitAmount,
    };

    const SECOND: Duration = Duration::from_secs(1);
    /// A pane whose own bevel is 8 wide and 14.4 deep.
    fn pane() -> Rect<f64> {
        Rect::from_xywh(0.0, 0.0, 200.0, 40.0)
    }

    fn after(millis: u64) -> TrackTime {
        TrackTime::ZERO.saturating_add(Duration::from_millis(millis))
    }

    fn fade(start: u64) -> CubicBezierTrack {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, after(start), SECOND, 1.0, 0.0)
            .expect("a second from one to zero")
    }

    /// Radii along x and y, bevel, depth, dispersion, angle, strength and width.
    fn numbers(track: &LensTrack, at: u64) -> [f64; 8] {
        let parts = track.mix_at(after(at)).over(pane()).parts();
        let (angle, strength, width) = parts.light.parts();
        [
            parts.corners.bottom_right.x,
            parts.corners.bottom_right.y,
            parts.bevel.expect("stated").get(),
            parts.depth.expect("stated").get(),
            f64::from(parts.dispersion.get()),
            angle,
            f64::from(strength.get()),
            width.get(),
        ]
    }

    fn assert_near(is: [f64; 8], wanted: [f64; 8]) {
        let near = std::iter::zip(is, wanted).all(|(is, wanted)| (is - wanted).abs() < 1e-6);
        assert!(near, "{is:?}, not {wanted:?}");
    }

    fn lit(angle: f64, strength: f32, width: f64) -> RimLight {
        RimLight::DEFAULT
            .from_angle(angle)
            .strength(UnitAmount::new(strength))
            .width(FilterLength::new(width))
    }

    /// Every number goes its own way; those a lens leaves to its pane blend with stated ones, and the
    /// light turns the short way round.
    #[test]
    fn the_numbers_of_a_lens_go_between_two() {
        let plain = GlassLens::new(f64::INFINITY)
            .dispersion(UnitAmount::ZERO)
            .light(lit(3.0, 0.0, 1.0));
        let stated = GlassLens::new(4.0)
            .bevel(FilterLength::new(16.0))
            .depth(FilterLength::new(0.0))
            .dispersion(UnitAmount::new(0.5))
            .light(lit(-3.0, 1.0, 3.0))
            .curve(CornerCurve::Circular);
        let track = LensTrack::still(plain)
            .try_sent(stated, after(0), fade(0))
            .expect("a run");
        assert_near(
            numbers(&track, 0),
            [20.0, 20.0, 8.0, 14.4, 0.0, 3.0 - TAU, 0.0, 1.0],
        );
        let short = std::f64::consts::PI - 3.0;
        // The share of the depth left is of the bevel at that time, 12.
        assert_near(
            numbers(&track, 500),
            [12.0, 12.0, 12.0, 10.8, 0.25, -3.0 - short, 0.5, 2.0],
        );
        assert_eq!(track.mix_at(after(1_000)), LensMix::from(stated));
        let curve = track.mix_at(after(1)).over(pane()).parts().curve;
        assert_eq!(curve, CornerCurve::Circular, "at once");

        let near = |angle| GlassLens::new(4.0).light(lit(angle, 1.0, 1.0));
        let ahead = LensTrack::still(near(0.25))
            .try_sent(near(0.75), after(0), fade(0))
            .expect("a run");
        let angle = ahead
            .mix_at(after(500))
            .over(pane())
            .parts()
            .light
            .parts()
            .0;
        assert!(
            (angle - 0.5).abs() < 1e-9,
            "a small turn is the short way: {angle}"
        );

        let between = LensMix::from(plain).lerp_to(&LensMix::from(stated), 0.5);
        let mut shown = numbers(&LensTrack::still(between), 0);
        shown[5] -= if shown[5] > 0.0 { TAU } else { 0.0 };
        assert_near(shown, numbers(&track, 500));
        assert_eq!(
            LensTrack::from(plain)
                .mix_at(after(7))
                .over(pane())
                .parts()
                .corners
                .top_left
                .x,
            20.0
        );
    }

    /// Turned midway, each number keeps its value and its speed, and no angle takes a round.
    #[test]
    fn a_lens_sent_elsewhere_midway_goes_on() {
        // In the order of `numbers`, the radius for both of its axes.
        let ends = [
            [2.0, 2.0, 6.0, 10.0, 0.25, 3.0, 0.25, 1.0],
            [12.0, 12.0, 20.0, 4.0, 1.0, -3.0, 0.75, 5.0],
            [5.0, 5.0, 9.0, 30.0, 0.5, 0.5, 0.0, 2.0],
        ];
        let [start, away, end] =
            ends.map(|[radius, _, bevel, depth, parts, angle, strength, width]| {
                GlassLens::new(radius)
                    .bevel(FilterLength::new(bevel))
                    .depth(FilterLength::new(depth))
                    .dispersion(UnitAmount::new(parts as f32))
                    .light(lit(angle, strength as f32, width))
            });
        let first = LensTrack::still(start)
            .try_sent(away, after(0), fade(0))
            .expect("a run");
        let second = first.try_sent(end, after(400), fade(400)).expect("a run");
        let turned = |mut numbers: [f64; 8]| {
            numbers[5] = numbers[5].rem_euclid(TAU);
            numbers
        };
        assert_near(turned(numbers(&first, 400)), turned(numbers(&second, 400)));
        let speeds = |track: &LensTrack| {
            let (was, is) = (numbers(track, 400), numbers(track, 401));
            std::array::from_fn(|n| is[n] - was[n])
        };
        // The new run is linear: it adds its own even speed to that of the first, and the light goes from
        // -3.0 to 0.5 the short way, back past the left.
        let was: [f64; 8] = speeds(&first);
        let added: [f64; 8] = std::array::from_fn(|n| {
            let way = ends[2][n] - ends[1][n];
            was[n] + if n == 5 { way - TAU } else { way } / 1_000.0
        });
        assert_near(speeds(&second), added);
        assert_eq!(*second.rest(), second.mix_at(after(1_400)));
        assert_eq!(second.settles_at(), after(1_400));
    }

    /// The layer of a moving lens tells when it moves and when it rests; that of a still one states no
    /// motion.
    #[test]
    fn a_layer_moves_with_its_lens() {
        let clear = ImageFilter::blur(FilterLength::ZERO);
        let layer = |lens: LensTrack| {
            BackdropFilterLayer::new(clear.clone(), BlendMode::SrcOver, pane())
                .with_lens(Some(lens))
        };
        let still = LensTrack::from(GlassLens::new(4.0));
        assert_eq!(Layer::from(layer(still.clone())).track_settles_at(), None);
        let moving = still
            .try_sent(GlassLens::new(9.0), after(0), fade(0))
            .expect("a run");
        let moving = layer(moving);
        assert_eq!(moving.settles_at(), Some(after(1_000)));
        assert!(moving.moves_between(after(100), after(200)));
        assert!(!moving.moves_between(after(1_000), after(1_200)));
        let radius = |at| {
            moving
                .lens_at(after(at))
                .expect("a lens")
                .parts()
                .corners
                .top_left
                .x
        };
        assert!((radius(400) - 6.0).abs() < 1e-9);
    }

    /// A spring damped past the critical rounds at its start, and is a fade all the same.
    #[test]
    fn a_lens_is_sent_by_springs_of_any_damping() {
        let whole = TrackSample {
            value: 1.0,
            velocity: 0.0,
        };
        for stiffness in [100.0, 170.0, 300.0, 400.0] {
            for damping in [0.4, 1.0, 1.05, 1.2, 1.5, 2.0] {
                let spring = Spring::try_with_damping_ratio(1.0, stiffness, damping);
                let spring = spring.expect("a spring");
                let fade = SpringTrack::try_released(spring, after(300), whole, 0.0, 1e-4);
                let sent = LensTrack::still(GlassLens::new(4.0)).try_sent(
                    GlassLens::new(8.0),
                    after(300),
                    fade.expect("a spring track"),
                );
                assert!(sent.is_ok(), "{stiffness}, {damping}");
            }
        }
    }

    /// Numbers near the end of their range stay long, and a corner endless one way alone is cut as it
    /// is where nothing moves.
    #[test]
    fn a_lens_of_huge_numbers_is_a_lens() {
        let huge = GlassLens::new(4.0)
            .bevel(FilterLength::new(1e308))
            .light(lit(f64::MAX, 1.0, 1e308));
        let over = |lens: GlassLens| LensTrack::still(lens).mix_at(after(0)).over(pane()).parts();
        assert!(over(huge).depth.expect("stated").get() > 1e17);
        let sent = LensTrack::still(huge)
            .try_sent(huge.light(lit(f64::MIN, 1.0, 1.0)), after(0), fade(0))
            .expect("a run");
        assert!(numbers(&sent, 500).iter().all(|number| number.is_finite()));
        assert!(numbers(&sent, 500)[3] > 1e17);
        assert_eq!(sent, sent.clone(), "no way that is no number");

        let wide = Corners::all(Radius::elliptical(f64::INFINITY, 10.0));
        let corner = over(GlassLens::with_corners(wide)).corners.top_left;
        assert!(corner.x > 1e9 && corner.y == 10.0, "{corner:?}");
        let tall = Corners::all(Radius::elliptical(10.0, f64::INFINITY));
        let corner = over(GlassLens::with_corners(tall)).corners.top_left;
        assert!(corner.x == 10.0 && corner.y > 1e9, "{corner:?}");

        let [top_left, top_right, bottom_right, bottom_left] =
            [1.0, 2.0, 3.0, 4.0].map(Radius::circular);
        let each = Corners {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        };
        assert_eq!(over(GlassLens::with_corners(each)).corners, each);
    }
}

mod decoration {
    use std::f64::consts::TAU;
    use std::time::Duration;

    use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
    use flui_layer::{
        CubicBezier, CubicBezierTrack, DecorationTrack, PictureMotionLayer, RepeatTrack,
        TrackError, TrackTime,
    };
    use flui_painting::BoxShape;
    use flui_painting::styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
        Color, Gradient, LinearGradient, RadialGradient, SweepGradient,
    };

    const SECOND: Duration = Duration::from_secs(1);

    fn after(millis: u64) -> TrackTime {
        TrackTime::ZERO.saturating_add(Duration::from_millis(millis))
    }

    fn fade(start: TrackTime, curve: CubicBezier) -> CubicBezierTrack {
        CubicBezierTrack::try_new(curve, start, SECOND, 1.0, 0.0).expect("from one to zero")
    }

    /// White in corners of `radius`.
    fn rounded(radius: f64) -> BoxDecoration {
        BoxDecoration::with_color(Color::WHITE)
            .set_border_radius(Some(BorderRadius::circular(radius)))
    }

    fn radius(track: &DecorationTrack, at: TrackTime) -> f64 {
        let shown = track.decoration_at(at).border_radius;
        shown.expect("it is rounded all the way").top_left.x
    }

    #[test]
    fn a_decoration_shows_what_the_tree_would() {
        let (from, to) = decorations();
        let track = DecorationTrack::still(from.clone())
            .try_sent(to.clone(), after(0), fade(after(0), CubicBezier::LINEAR))
            .expect("a fade");
        for (at, share) in [(0, 0.0), (250, 0.25), (500, 0.5), (1000, 1.0)] {
            let wanted = BoxDecoration::lerp(&from, &to, share);
            assert_eq!(track.decoration_at(after(at)), wanted, "at {at}");
        }
        assert_eq!((track.rest(), track.settles_at()), (&to, after(1000)));
        assert!(!track.is_still() && DecorationTrack::still(to).is_still());
        assert!(track.moves_between(after(250), after(251)));
        assert!(track.moves_between(after(999), TrackTime::REST));
        assert!(!track.moves_between(after(1000), TrackTime::REST));
    }

    #[test]
    fn a_decoration_sent_elsewhere_midway_keeps_its_place_and_speed() {
        let ease = CubicBezier::EASE_IN_OUT;
        let first = DecorationTrack::still(rounded(10.0))
            .try_sent(rounded(50.0), after(0), fade(after(0), ease))
            .expect("a fade");
        let second = first
            .try_sent(rounded(20.0), after(500), fade(after(500), ease))
            .expect("a fade");
        let speed = (radius(&first, after(501)) - radius(&first, after(499))) / 0.002;
        let is = radius(&second, after(500));
        assert!((is - radius(&first, after(500))).abs() < 1e-9, "{is}");
        let ahead = (radius(&second, after(502)) - is) / 0.002;
        assert!(speed > 40.0, "it is under way: {speed}");
        assert!((ahead - speed).abs() < 0.03 * speed, "{ahead}, {speed}");
        assert_eq!(second.settles_at(), after(1500));
        assert_eq!(second.decoration_at(after(1500)), rounded(20.0));
    }

    /// Sent on again and again it holds a few decorations, and none of the changes of mind shows.
    #[test]
    fn a_decoration_sent_often_stays_small_and_in_place() {
        let ease = CubicBezier::EASE_IN_OUT;
        let mut track = DecorationTrack::still(rounded(10.0));
        for turn in 0..40_u32 {
            let at = after(u64::from(turn) * 30);
            let to = rounded(if turn % 2 == 0 { 50.0 } else { 10.0 });
            let next = track.try_sent(to, at, fade(at, ease)).expect("a fade");
            let (was, is) = (radius(&track, at), radius(&next, at));
            assert!((was - is).abs() < 1e-9, "turn {turn}: {was}, {is}");
            track = next;
        }
        let held = format!("{track:?}").matches("Run {").count();
        assert_eq!(held, 6, "the last decorations alone are blended");
        // One that has come to rest is let go of.
        let late = track
            .try_sent(rounded(0.0), after(9_000), fade(after(9_000), ease))
            .expect("a fade");
        assert_eq!(format!("{late:?}").matches("Run {").count(), 1);
        assert_eq!(late.decoration_at(after(9_000)), rounded(10.0));
    }

    /// A decoration that would switch something on the way is reached from a picture that stands: neither a
    /// motion without end nor runs under way go on beneath it.
    #[test]
    fn a_decoration_of_another_kind_is_reached_from_one_that_stands() {
        let linear = CubicBezier::LINEAR;
        let round = || rounded(50.0).set_shape(BoxShape::Circle);
        let runs = |track: &DecorationTrack| format!("{track:?}").matches("Run {").count();
        let sent = |track: &DecorationTrack, to, at| {
            track
                .try_sent(to, after(at), fade(after(at), linear))
                .expect("a fade")
        };
        let still = DecorationTrack::still(rounded(10.0));
        assert_eq!(
            runs(&sent(&sent(&still, rounded(50.0), 0), rounded(5.0), 500)),
            2
        );
        // The runs under way alone are of another kind, then what they started from alone.
        assert_eq!(runs(&sent(&sent(&still, round(), 0), rounded(5.0), 500)), 1);
        assert_eq!(runs(&sent(&sent(&still, round(), 0), round(), 500)), 1);

        let rounds = RepeatTrack::try_new(after(0), SECOND, 0.0, 1.0).expect("a second");
        let endless = DecorationTrack::repeating(rounded(10.0), round(), rounds);
        let stands = |track: &DecorationTrack| !format!("{track:?}").contains("Endless {");
        assert!(stands(&sent(&endless, rounded(5.0), 500)));
        assert!(stands(&sent(&endless, round(), 500)));
        let endless = DecorationTrack::repeating(rounded(10.0), rounded(20.0), rounds);
        assert!(
            !stands(&sent(&endless, rounded(5.0), 500)),
            "one kind goes on"
        );
    }

    #[test]
    fn a_decoration_refuses_a_fade_that_would_jump() {
        let still = DecorationTrack::still(rounded(10.0));
        let half =
            CubicBezierTrack::try_new(CubicBezier::LINEAR, after(0), SECOND, 0.5, 0.0).expect("");
        assert_eq!(
            still.try_sent(rounded(1.0), after(0), half),
            Err(TrackError::Fade)
        );
        let late = fade(after(0), CubicBezier::LINEAR);
        assert_eq!(
            still.try_sent(rounded(1.0), after(500), late),
            Err(TrackError::Fade)
        );
    }

    #[test]
    fn a_decoration_goes_round_or_there_and_back_without_end() {
        let rounds = RepeatTrack::try_new(after(0), SECOND, 0.0, 1.0).expect("a second");
        let round = DecorationTrack::repeating(rounded(10.0), rounded(50.0), rounds);
        let sway = DecorationTrack::swaying(rounded(10.0), rounded(50.0), rounds);
        for (at, turned, swayed) in [
            (0, 10.0, 10.0),
            (250, 20.0, 30.0),
            (500, 30.0, 50.0),
            (60_750, 40.0, 30.0),
        ] {
            assert!((radius(&round, after(at)) - turned).abs() < 1e-9, "at {at}");
            assert!((radius(&sway, after(at)) - swayed).abs() < 1e-9, "at {at}");
        }
        for track in [&round, &sway] {
            assert_eq!(track.settles_at(), TrackTime::REST);
            assert_eq!(track.decoration_at(TrackTime::REST), rounded(10.0));
            assert!(track.moves_between(after(100), after(101)));
        }
        // Sent elsewhere it ends, from the place it had.
        let ends = sway
            .try_sent(
                rounded(0.0),
                after(500),
                fade(after(500), CubicBezier::LINEAR),
            )
            .expect("a fade");
        assert!((radius(&ends, after(500)) - 50.0).abs() < 1e-9);
        assert_eq!(ends.settles_at(), after(1500));
        assert_eq!(ends.decoration_at(after(1500)), rounded(0.0));
    }

    /// All that a decoration is drawn from, as numbers: what is not there is the same as what does not
    /// show.
    fn look(shown: &BoxDecoration) -> Vec<f64> {
        let premultiplied = |color: Color, share: f64| -> [f64; 4] {
            let alpha = f64::from(color.opacity()) * share;
            let [red, green, blue] = [color.red_f32(), color.green_f32(), color.blue_f32()]
                .map(|part| f64::from(part) * alpha);
            [red, green, blue, alpha]
        };
        let clear = [0.0_f64; 4];
        // The fill at three points of a box from -1 to 1 either way.
        let fill = [(-0.7, 0.2), (0.4, -0.8), (0.6, 0.5)].map(|(x, y): (f64, f64)| {
            let color = match shown.gradient.as_deref() {
                Some(Gradient::Linear(linear)) => {
                    let (begin, end) = (linear.begin, linear.end);
                    let (across, down) = (end.x - begin.x, end.y - begin.y);
                    let along = (x - begin.x) * across + (y - begin.y) * down;
                    linear.ramp.color_at(along / across.hypot(down).powi(2))
                }
                Some(Gradient::Sweep(sweep)) => {
                    let turned = y.atan2(x).rem_euclid(TAU) - sweep.start_angle;
                    sweep
                        .ramp
                        .color_at(turned / (sweep.end_angle - sweep.start_angle))
                }
                Some(other) => panic!("not among them: {other:?}"),
                None => return shown.color.map_or(clear, |color| premultiplied(color, 1.0)),
            };
            premultiplied(color, 1.0)
        });
        let side = shown.border.and_then(|border| border.top);
        let width = side.map_or(0.0, |side| side.width);
        let edge = side.map_or(clear, |side| premultiplied(side.color, width.min(1.0)));
        let corner = shown.border_radius.map_or(0.0, |radius| radius.top_left.x);
        let shadow = shown.box_shadow.iter().flatten().next();
        let fall = shadow.map_or([0.0; 3], |shadow| {
            let seen = (shadow.offset.dy / 9.0).min(1.0);
            let inner = if shadow.inset { seen } else { 0.0 };
            [shadow.offset.dy, shadow.spread_radius, inner]
        });
        let is_round = f64::from(u8::from(shown.shape == BoxShape::Circle));
        [is_round, width, corner]
            .into_iter()
            .chain(fill.into_iter().flatten())
            .chain(edge)
            .chain(fall)
            .collect()
    }

    /// The most the look of `track` changes from one millisecond to the next within `span`.
    fn widest_step(track: &DecorationTrack, span: std::ops::Range<u64>) -> f64 {
        let looks = span.map(|at| look(&track.decoration_at(after(at))));
        let looks: Vec<_> = looks.collect();
        let steps = looks.windows(2).map(|pair| {
            let far = pair[0]
                .iter()
                .zip(&pair[1])
                .map(|(one, other)| (one - other).abs());
            far.fold(0.0, f64::max)
        });
        steps.fold(0.0, f64::max)
    }

    /// Turned midway, a motion among decorations that have nothing in common switches what a motion to
    /// the last of them switches, at half of it, and nothing as the one that was called off passes its
    /// half or its end.
    #[test]
    fn a_decoration_called_off_midway_switches_nothing_later() {
        let bordered = |color| {
            let side = BorderSide::new(color, 8.0, BorderStyle::Solid);
            BoxDecoration::new().set_border(Some(Border::all(side)))
        };
        let shadowed =
            |shadow| BoxDecoration::with_color(Color::WHITE).set_box_shadow(Some(vec![shadow]));
        let white = BoxDecoration::with_color(Color::WHITE);
        let across = LinearGradient::horizontal([Color::RED, Color::BLUE]);
        let down = LinearGradient::vertical([Color::BLUE, Color::GREEN]);
        let sweep = SweepGradient::centered([Color::RED, Color::BLUE]);
        let fall = Offset::new(0.0, 9.0);
        let all = [
            white.clone(),
            white.set_shape(BoxShape::Circle),
            BoxDecoration::with_gradient(Gradient::Linear(across)),
            BoxDecoration::with_gradient(Gradient::Linear(down)),
            BoxDecoration::with_gradient(Gradient::Sweep(sweep)),
            bordered(Color::RED),
            bordered(Color::BLUE),
            shadowed(BoxShadow::new(Color::BLACK, fall, 4.0, 5.0)),
            shadowed(BoxShadow::inner(Color::BLACK, fall, 4.0, 5.0)),
        ];
        let line = CubicBezier::LINEAR;
        for first in 0..all.len() {
            for second in 0..all.len() {
                for third in 0..all.len() {
                    let called_off = DecorationTrack::still(all[first].clone())
                        .try_sent(all[second].clone(), after(0), fade(after(0), line))
                        .expect("a fade");
                    let track = called_off
                        .try_sent(all[third].clone(), after(300), fade(after(300), line))
                        .expect("a fade");
                    let [was, is] =
                        [&called_off, &track].map(|track| look(&track.decoration_at(after(300))));
                    assert_eq!(was, is, "{first} {second} {third} as it turns");
                    // The half of the motion called off is at 500 and its end at 1000, the half of the
                    // other at 800.
                    for span in [300..790, 810..1298] {
                        let step = widest_step(&track, span.clone());
                        assert!(step < 0.05, "{first} {second} {third} in {span:?}: {step}");
                    }
                }
            }
        }
    }

    /// Two that share no field, or each in its own way.
    fn decorations() -> (BoxDecoration, BoxDecoration) {
        let side = |width, outside| {
            BorderSide::new(Color::BLACK, width, BorderStyle::Solid).with_stroke_align(outside)
        };
        let from = rounded(4.0)
            .set_border(Some(Border::all(side(9.0, 0.0))))
            .set_box_shadow(Some(vec![BoxShadow::new(
                Color::BLACK,
                Offset::new(-30.0, 4.0),
                2.0,
                40.0,
            )]))
            .set_shape(BoxShape::Rectangle);
        let sweep = SweepGradient::centered([Color::RED, Color::BLUE]);
        let to = BoxDecoration::with_gradient(Gradient::Sweep(sweep))
            .set_border(Some(Border::all(side(1.0, 1.0))))
            .set_box_shadow(Some(vec![
                BoxShadow::new(Color::RED, Offset::new(0.0, 60.0), 20.0, 0.0),
                BoxShadow::inner(Color::RED, Offset::new(5.0, 5.0), 3.0, 1.0),
            ]))
            .set_shape(BoxShape::Circle);
        (from, to)
    }

    /// Nothing between any of the decorations of a motion is drawn past what the layer tells of
    /// itself, a border that turns outwards as it thins and a shadow whose box becomes a circle among
    /// them.
    #[test]
    fn a_moving_decoration_stays_in_its_reach() {
        let (from, to) = decorations();
        let linear = LinearGradient::horizontal([Color::RED, Color::BLUE]);
        let radial = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
        let spread = BoxShadow::new(Color::BLACK, Offset::ZERO, 0.0, 90.0);
        let inner = BoxShadow::inner(Color::BLACK, Offset::new(0.0, 400.0), 4.0, 0.0);
        let all = [
            from,
            to,
            BoxDecoration::new(),
            BoxDecoration::with_gradient(Gradient::Linear(linear)),
            BoxDecoration::with_gradient(Gradient::Radial(radial))
                .set_box_shadow(Some(vec![spread]))
                .set_shape(BoxShape::Circle),
            BoxDecoration::new().set_box_shadow(Some(vec![inner])),
        ];
        let rect = Rect::from_xywh(10.3, 20.6, 300.0, 40.0);
        for ratio in [1.0, 1.5] {
            let ratio = DevicePixelRatio::try_new(ratio).expect("a ratio");
            for (first, second, third) in [
                (0, 1, 2),
                (4, 0, 3),
                (2, 4, 1),
                (1, 0, 4),
                (3, 4, 0),
                (0, 5, 2),
            ] {
                let line = CubicBezier::LINEAR;
                let track = DecorationTrack::still(all[first].clone())
                    .try_sent(all[second].clone(), after(0), fade(after(0), line))
                    .and_then(|sent| {
                        sent.try_sent(all[third].clone(), after(300), fade(after(300), line))
                    })
                    .expect("fades");
                let layer = PictureMotionLayer::decoration(track, rect, ratio);
                let reach = layer.reach();
                for at in (0..1_400).step_by(25) {
                    let Some(drawn) = layer.picture_at(after(at)).bounds() else {
                        continue;
                    };
                    let held = reach.union(&drawn);
                    assert_eq!(held, reach, "{first} {second} {third} at {at}: {drawn:?}");
                }
            }
        }
    }
}

mod lines {
    use std::f64::consts::TAU;
    use std::time::Duration;

    use flui_foundation::geometry::{Offset, Point, Rect};
    use flui_layer::{
        CubicBezier, LineFigure, LineTrack, LitLine, LitPart, PhaseKeys, PhaseLeg,
        PictureMotionLayer, RepeatTrack, TrackError, TrackTime,
    };
    use flui_painting::DrawOp;
    use flui_painting::styling::Color;

    fn keys(start: f64, legs: impl IntoIterator<Item = PhaseLeg>) -> PhaseKeys {
        PhaseKeys::try_new(start, legs).expect("keys")
    }

    fn constant(value: f64) -> PhaseKeys {
        PhaseKeys::try_constant(value).expect("finite")
    }

    fn phases() -> impl Iterator<Item = f64> {
        (0..=1000).map(|step| f64::from(step) / 1000.0)
    }

    /// Each leg goes by its curve, a rest stays to the last bit, and a jump shows the value after it.
    #[test]
    fn keys_go_by_the_curve_of_each_leg() {
        let ease = CubicBezier::try_new(0.05, 0.7, 0.1, 1.0).expect("a curve");
        let value = keys(
            0.3,
            [
                PhaseLeg::to(0.25, 2.3, ease),
                PhaseLeg::rest(0.5),
                PhaseLeg::to(0.5, -1.0, ease),
                PhaseLeg::to(0.75, 1.0, CubicBezier::LINEAR),
            ],
        );
        for phase in phases() {
            let wanted = match phase {
                0.0..0.25 => 0.3 + 2.0 * ease.ease(phase / 0.25).value,
                0.25..0.5 => 2.3,
                0.5..0.75 => -1.0 + 2.0 * (phase - 0.5) / 0.25,
                _ => 1.0,
            };
            let found = value.value_at(phase);
            assert!((found - wanted).abs() < 1e-9, "{phase}: {found} {wanted}");
        }
        assert_eq!(value.value_at(0.4), 2.3);
        assert_eq!(value.value_at(0.5), -1.0);
        assert_eq!((value.value_at(-1.0), value.value_at(2.0)), (0.3, 1.0));
        assert_eq!(value.value_at(f64::NAN), 0.3);
    }

    /// Past the last key its value stays, and an even motion goes on from there, also where the curve that led
    /// to it ends at speed.
    #[test]
    fn keys_that_end_early_rest_at_the_last_value() {
        let steep = CubicBezier::try_new(0.3, 0.2, 0.7, 0.4).expect("a curve");
        let value = keys(0.0, [PhaseLeg::to(0.5, 8.0, steep)]);
        assert_eq!(value.value_at(0.75), 8.0);
        let sum = value.try_with_even(4.0).expect("finite");
        assert!((sum.value_at(0.75) - 11.0).abs() < 1e-9);
        // The shift of a line is read at the phase of its parts.
        let level = LineFigure::Level {
            y: 0.0,
            from: 0.0,
            to: 1.0,
        };
        let part = LitPart::new(constant(0.0), constant(0.25));
        let line = LitLine::try_new(level, 1.0, Color::RED, [part]).expect("a line");
        let line = line.shifted(constant(0.0).try_with_even(1.0).expect("finite"));
        assert_eq!(line.lit_at(0.5).collect::<Vec<_>>(), [(0.5, 0.75)]);
    }

    /// An even motion added is the sum of both at every phase, also where it takes back what a leg gains and
    /// past the last key.
    #[test]
    fn an_even_motion_added_to_keys_is_their_sum() {
        let ease = CubicBezier::try_new(0.05, 0.7, 0.1, 1.0).expect("a curve");
        let jerks = keys(
            0.0,
            [
                PhaseLeg::to(0.2, 0.25, ease),
                PhaseLeg::rest(0.5),
                PhaseLeg::to(0.7, 0.5, ease),
            ],
        );
        for total in [3.0, -1.25, 0.0] {
            let sum = jerks.try_with_even(total).expect("finite");
            for phase in phases() {
                let wanted = jerks.value_at(phase) + total * phase;
                let found = sum.value_at(phase);
                assert!(
                    (found - wanted).abs() < 1e-9,
                    "{total} at {phase}: {found} {wanted}"
                );
            }
        }
        let even = constant(1.0).try_with_even(2.0).expect("finite");
        assert!((even.value_at(0.25) - 1.5).abs() < 1e-12);
    }

    #[test]
    fn keys_out_of_order_and_lines_of_no_size_are_refused() {
        let line = CubicBezier::LINEAR;
        for until in [[0.5, 0.4], [0.5, 1.1], [-0.1, 0.5], [f64::NAN, 1.0]] {
            let legs = until.map(|until| PhaseLeg::to(until, 1.0, line));
            assert_eq!(
                PhaseKeys::try_new(0.0, legs),
                Err(TrackError::Keys),
                "{until:?}"
            );
        }
        let many = |count: u32| PhaseKeys::try_new(0.0, (0..count).map(|_| PhaseLeg::rest(1.0)));
        assert!(many(16).is_ok());
        assert_eq!(many(17), Err(TrackError::Keys));
        let endless = PhaseLeg::to(1.0, f64::INFINITY, line);
        assert_eq!(
            PhaseKeys::try_new(0.0, [endless]),
            Err(TrackError::NonFinite)
        );
        assert_eq!(
            PhaseKeys::try_constant(f64::NAN),
            Err(TrackError::NonFinite)
        );
        assert_eq!(
            constant(1.0).try_with_even(f64::INFINITY),
            Err(TrackError::NonFinite)
        );

        let part = || LitPart::new(constant(0.0), constant(1.0));
        let level = |to: f64| LineFigure::Level {
            y: 0.0,
            from: 5.0,
            to,
        };
        let of = |figure, width, parts: usize| {
            LitLine::try_new(figure, width, Color::RED, (0..parts).map(|_| part())).map(drop)
        };
        assert_eq!(of(level(9.0), 4.0, 2), Ok(()));
        assert_eq!(
            of(level(5.5), 0.5, 1),
            Ok(()),
            "a hairline, and a short one"
        );
        for (figure, width, parts) in [
            (level(5.0), 4.0, 1),
            (level(9.0), 0.0, 1),
            (level(9.0), 4.0, 0),
            (level(9.0), 4.0, 3),
        ] {
            assert_eq!(of(figure, width, parts), Err(TrackError::Line));
        }
        let circle = |x, radius, angle| LineFigure::Circle {
            center: Point::new(x, 0.0),
            radius,
            angle,
        };
        let below = LineFigure::Level {
            y: f64::NAN,
            from: 0.0,
            to: 9.0,
        };
        for (figure, width) in [
            (level(f64::NAN), 4.0),
            (level(9.0), f64::INFINITY),
            (below, 4.0),
            (circle(f64::NAN, 9.0, 0.0), 4.0),
            (circle(0.0, f64::INFINITY, 0.0), 4.0),
            (circle(0.0, 9.0, f64::NAN), 4.0),
        ] {
            assert_eq!(of(figure, width, 1), Err(TrackError::NonFinite));
        }
    }

    /// The rest of a line leaves a gap at both sides of each part, no wider than the part, whatever the order of
    /// the parts.
    #[test]
    fn the_rest_of_a_line_leaves_gaps_beside_its_parts() {
        let unlit = |one, other| LitLine::unlit([one, other], 0.125).collect::<Vec<_>>();
        let none = (0.0, 0.0);
        assert_eq!(unlit(none, none), [(0.0, 1.0)]);
        assert_eq!(unlit((0.25, 0.5), none), [(0.0, 0.125), (0.625, 1.0)]);
        let both = [(0.0, 0.0625), (0.4375, 0.5625)];
        assert_eq!(unlit((0.6875, 1.0), (0.1875, 0.3125)), both);
        assert_eq!(unlit((0.1875, 0.3125), (0.6875, 1.0)), both);
        assert_eq!(unlit((0.5, 0.5), none), [(0.0, 1.0)]);
        // A gap is no wider than the part it is beside.
        assert_eq!(unlit((0.5, 0.5625), none), [(0.0, 0.4375), (0.625, 1.0)]);
        assert_eq!(unlit((0.0, 1.0), none), []);
    }

    /// Read at each tick of an indicator, on the thread that draws.
    #[test]
    fn the_rest_of_a_line_asks_the_heap_for_nothing() {
        use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
        assert!(CountingAllocator::is_installed());
        let (heap, pieces) = HeapCounts::during(|| {
            LitLine::unlit([(0.5, 0.75), (0.0, 0.25)], 0.05)
                .map(|(from, to)| to - from)
                .sum::<f64>()
        });
        assert!((pieces - 0.35).abs() < 1e-12, "{pieces}");
        assert_eq!(heap.allocations, 0, "{heap:?}");
    }

    /// A circle's part is at most once round, a level line's is cut to it, and one that runs backward is not shown.
    #[test]
    fn the_parts_of_a_line_keep_to_it() {
        let lit = |figure, start: f64, end: f64, shift: f64| {
            let part = LitPart::new(constant(start), constant(end));
            let line = LitLine::try_new(figure, 4.0, Color::RED, [part]).expect("a line");
            line.shifted(constant(shift))
                .lit_at(0.5)
                .collect::<Vec<_>>()
        };
        let level = LineFigure::Level {
            y: 0.0,
            from: 0.0,
            to: 9.0,
        };
        let circle = LineFigure::Circle {
            center: Point::ZERO,
            radius: 9.0,
            angle: 0.0,
        };
        assert_eq!(lit(level, 0.5, 1.5, 0.25), [(0.75, 1.0)]);
        assert_eq!(lit(level, 0.5, 0.75, 1.0), []);
        assert_eq!(lit(circle, 0.5, 0.75, 1.0), [(1.5, 1.75)]);
        assert_eq!(lit(circle, 0.5, 2.0, 0.0), [(0.5, 1.5)]);
        assert_eq!(lit(circle, 0.5, 0.25, 0.0), []);
    }

    /// The pieces drawn, in order: the rest with its gaps, then the parts lit, from either end and where the
    /// layer stands; and a round goes over into the next without a step.
    #[test]
    fn a_line_is_drawn_as_its_rest_and_its_parts() {
        let start = TrackTime::from_nanos(0);
        let round = RepeatTrack::try_new(start, Duration::from_secs(1), 0.0, 1.0).expect("a round");
        let level = |from, to| LineFigure::Level { y: 2.0, from, to };
        let line = |figure, parts: Vec<LitPart>| {
            LitLine::try_new(figure, 4.0, Color::RED, parts).expect("a line")
        };
        let still = |from, to| LitPart::new(constant(from), constant(to));
        let rows = [
            (
                level(0.0, 100.0),
                [
                    (0.0, 15.0),
                    (30.0, 55.0),
                    (80.0, 100.0),
                    (60.0, 75.0),
                    (20.0, 25.0),
                ],
            ),
            (
                level(100.0, 0.0),
                [
                    (85.0, 100.0),
                    (45.0, 70.0),
                    (0.0, 20.0),
                    (25.0, 40.0),
                    (75.0, 80.0),
                ],
            ),
        ];
        for (figure, wanted) in rows {
            let line = line(figure, vec![still(0.6, 0.75), still(0.2, 0.25)]);
            let line = line.try_with_rest(Color::BLUE, 5.0).expect("a rest");
            let layer = PictureMotionLayer::line(LineTrack::new(line, round))
                .translated(Offset::new(7.0, 9.0));
            let picture = layer.picture_at(start);
            let drawn: Vec<_> = picture
                .iter()
                .map(|command| match command.op {
                    DrawOp::RRect { rrect, paint } => {
                        let bar = *command.payload(*rrect);
                        assert_eq!(bar.top_left.x, 2.0, "its ends are round");
                        (bar.rect, paint.color)
                    }
                    _ => panic!("a level line is bars: {command:?}"),
                })
                .collect();
            let wanted = wanted.iter().enumerate().map(|(at, (from, to))| {
                let color = if at < 3 { Color::BLUE } else { Color::RED };
                (Rect::from_ltwh(7.0 + from, 9.0, to - from, 4.0), color)
            });
            assert_eq!(drawn.len(), 5, "{figure:?}");
            for ((rect, color), (wanted, tint)) in drawn.into_iter().zip(wanted) {
                let off = [rect.left() - wanted.left(), rect.right() - wanted.right()];
                assert!(
                    off.iter().all(|off| off.abs() < 1e-9),
                    "{figure:?}: {rect:?} {wanted:?}"
                );
                assert_eq!((rect.top(), rect.bottom(), color), (9.0, 13.0, tint));
            }
        }
        let gap = |figure, gap| {
            let line = line(figure, vec![still(0.0, 1.0)]);
            line.try_with_rest(Color::BLUE, gap).map(drop)
        };
        assert_eq!(gap(level(0.0, 9.0), 0.0), Ok(()));
        assert_eq!(gap(level(0.0, 9.0), -1.0), Err(TrackError::Line));
        assert_eq!(gap(level(0.0, 9.0), f64::NAN), Err(TrackError::NonFinite));
        let circle = LineFigure::Circle {
            center: Point::new(20.0, 20.0),
            radius: 18.0,
            angle: 0.0,
        };
        assert_eq!(gap(circle, 1.0), Err(TrackError::Line));

        let turned = LineFigure::Circle {
            center: Point::new(20.0, 30.0),
            radius: 18.0,
            angle: 0.5,
        };
        let part = line(turned, vec![still(0.25, 0.75)]);
        let layer =
            PictureMotionLayer::line(LineTrack::new(part, round)).translated(Offset::new(7.0, 9.0));
        let picture = layer.picture_at(start);
        let ops: Vec<_> = picture.iter().map(|command| command.op).collect();
        let [
            DrawOp::Arc {
                rect,
                start_angle,
                sweep_angle,
                use_center,
                ..
            },
        ] = ops[..]
        else {
            panic!("a part of a circle is an arc: {ops:?}");
        };
        assert_eq!(*rect, Rect::from_ltwh(9.0, 21.0, 36.0, 36.0));
        let (from, sweep) = (0.5 + TAU / 4.0, TAU / 2.0);
        assert!((start_angle - from).abs() < 1e-9 && (sweep_angle - sweep).abs() < 1e-9);
        assert!(!use_center, "an arc and no sector");

        let turn = constant(0.0).try_with_even(2.0).expect("finite");
        let line = line(circle, vec![still(0.0, 0.25)]).shifted(turn);
        let layer = PictureMotionLayer::line(LineTrack::new(line, round));
        let angle_at = |nanos| {
            let picture = layer.picture_at(TrackTime::from_nanos(nanos));
            let command = picture.iter().next().expect("an arc");
            let DrawOp::Arc {
                start_angle,
                sweep_angle,
                ..
            } = command.op
            else {
                panic!("a circle is an arc");
            };
            assert!((sweep_angle - TAU / 4.0).abs() < 1e-9);
            *start_angle
        };
        let (last, first) = (angle_at(999_999_999), angle_at(1_000_000_000));
        let step = (first - last).rem_euclid(TAU);
        assert!(step < 1e-6, "{last} goes on as {first}");
    }

    /// The layer draws within its reach at every time of a round, wherever it stands, right to left too, and moves
    /// where the parts do and not while they rest.
    #[test]
    fn a_moving_line_is_drawn_within_its_reach() {
        let head = keys(
            0.0,
            [
                PhaseLeg::to(0.5, 1.0, CubicBezier::EASE),
                PhaseLeg::rest(0.75),
            ],
        );
        let tail = keys(
            0.0,
            [
                PhaseLeg::rest(0.25),
                PhaseLeg::to(0.5, 1.0, CubicBezier::EASE),
            ],
        );
        let start = TrackTime::from_nanos(0);
        let round = RepeatTrack::try_new(start, Duration::from_secs(1), 0.0, 1.0).expect("a round");
        let after = |millis| start.saturating_add(Duration::from_millis(millis));
        let turn = constant(0.0).try_with_even(1.0).expect("finite");
        for figure in [
            LineFigure::Level {
                y: 2.0,
                from: 0.0,
                to: 100.0,
            },
            LineFigure::Level {
                y: 2.0,
                from: 100.0,
                to: 0.0,
            },
            LineFigure::Circle {
                center: Point::new(20.0, 20.0),
                radius: 18.0,
                angle: -TAU / 4.0,
            },
        ] {
            let part = LitPart::new(tail.clone(), head.clone());
            let line = LitLine::try_new(figure, 4.0, Color::RED, [part]).expect("a line");
            let is_level = matches!(figure, LineFigure::Level { .. });
            let line = if is_level {
                line
            } else {
                line.shifted(turn.clone())
            };
            let layer = PictureMotionLayer::line(LineTrack::new(line, round))
                .translated(Offset::new(7.0, 9.0));
            let reach = layer.reach();
            for at in (0..1000).step_by(10) {
                if let Some(drawn) = layer.picture_at(after(at)).bounds() {
                    assert_eq!(reach.union(&drawn), reach, "{figure:?} at {at}: {drawn:?}");
                }
            }
            // And no wider than the whole line: a tick would repaint what never moves.
            let whole = if is_level {
                Rect::from_ltwh(7.0, 9.0, 100.0, 4.0)
            } else {
                Rect::from_ltwh(7.0, 9.0, 40.0, 40.0)
            };
            assert_eq!(reach, whole, "{figure:?}");
            assert!(layer.moves_between(after(100), after(200)));
            assert!(!layer.moves_between(after(100), after(1100)));
            assert!(!layer.moves_between(after(800), after(900)));
            assert_eq!(layer.settles_at(), TrackTime::REST);
        }
        // Right to left, the head is at the left.
        let figure = LineFigure::Level {
            y: 2.0,
            from: 100.0,
            to: 0.0,
        };
        let line = LitLine::try_new(
            figure,
            4.0,
            Color::RED,
            [LitPart::new(constant(0.25), constant(0.5))],
        );
        let layer = PictureMotionLayer::line(LineTrack::new(line.expect("a line"), round));
        assert_eq!(
            layer.picture_at(start).bounds(),
            Some(Rect::from_ltwh(50.0, 0.0, 25.0, 4.0))
        );
    }
}

/// An unattached node that holds a track (finite or repeating) is not reachable
/// from the root, so `tracks_settle_at` and `tracks_rest_at` must ignore it
/// until it is slotted into the attached tree.
#[test]
fn unattached_tracks_do_not_report_settle_or_rest_times() {
    let mut owner = flui_layer::SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let orphan_finite = writer.mint_node();
    let orphan_repeat = writer.mint_node();

    let finite: MotionTrack = CubicBezierTrack::try_new(
        CubicBezier::EASE,
        START,
        Duration::from_millis(200),
        0.0,
        10.0,
    )
    .expect("finite track")
    .into();
    let repeat: MotionTrack = RepeatTrack::try_new(START, Duration::from_millis(100), 0.0, 10.0)
        .expect("repeat track")
        .into();

    let mut b_finite = flui_layer::BoundaryContent::builder();
    b_finite.push_effect(
        flui_layer::TransformLayer::tracked(
            flui_foundation::geometry::Matrix4::IDENTITY,
            flui_layer::TransformTrack::translation(finite, finite),
        ),
        flui_foundation::RenderId::new(1),
        0,
    );
    b_finite.pop_effect();

    let mut b_repeat = flui_layer::BoundaryContent::builder();
    b_repeat.push_effect(
        flui_layer::TransformLayer::tracked(
            flui_foundation::geometry::Matrix4::IDENTITY,
            flui_layer::TransformTrack::translation(repeat, repeat),
        ),
        flui_foundation::RenderId::new(2),
        0,
    );
    b_repeat.pop_effect();

    writer.push(flui_layer::SceneOp::Publish {
        node: orphan_finite,
        content: Arc::new(b_finite.finish()),
    });
    writer.push(flui_layer::SceneOp::Publish {
        node: orphan_repeat,
        content: Arc::new(b_repeat.finish()),
    });
    owner.apply(SURFACE).expect("orphans apply");

    let unattached = owner.current();
    assert_eq!(
        unattached.tracks_settle_at(),
        None,
        "unattached tracks must not report settle time"
    );
    assert_eq!(
        unattached.tracks_rest_at(),
        None,
        "unattached tracks must not report rest time"
    );

    // Once slotted under root, both settle and rest times are reported.
    let mut root_builder = flui_layer::BoundaryContent::builder();
    root_builder.slot(orphan_finite);
    root_builder.slot(orphan_repeat);
    owner.writer().push(flui_layer::SceneOp::Publish {
        node: root,
        content: Arc::new(root_builder.finish()),
    });
    owner.apply(SURFACE).expect("attached applies");

    let attached = owner.current();
    assert_eq!(attached.tracks_settle_at(), Some(TrackTime::REST));
    assert_eq!(attached.tracks_rest_at(), Some(after(200.0)));
}
