//! Numerical contracts of the velocity estimates: they are finite and bounded,
//! the "pointer stopped" gate reads the sample timeline, and fling clamping
//! keeps direction.

use std::{cell::RefCell, rc::Rc, time::Duration};

use flui_foundation::geometry::Offset;
use flui_interaction::events::{PointerEvent, PointerKind, PointerPosition, PointerSource};
use flui_interaction::gesture::{GestureValues, VelocityEstimator, VelocityTracker};
use flui_interaction::{
    binding::GestureBinding,
    gesture::{
        DEFAULT_MAX_FLING_VELOCITY, GestureSettings, GestureSettingsError, Velocity,
        VelocityEstimate,
    },
    ids::PointerId,
    pointer::HitTestResult,
};
use proptest::prelude::*;
use web_time::Instant;

// ----------------------------------------------------------------------------
// Shared fixtures
// ----------------------------------------------------------------------------

/// A fixed origin far enough from the process start that negative offsets
/// stay representable.
fn origin() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn ms(value: f64) -> Duration {
    Duration::from_secs_f64(value / 1000.0)
}

/// Holds the estimate of a tracker that has samples: it is there, finite and within the fling bound.
fn assert_bounded(estimate: Option<VelocityEstimate>, what: &str) {
    let estimate = estimate.unwrap_or_else(|| panic!("{what}: no estimate of its samples"));
    assert!(
        estimate.is_valid(),
        "{what}: estimate must be finite with confidence in [0, 1]: {estimate:?}"
    );
    assert!(
        estimate.magnitude() <= DEFAULT_MAX_FLING_VELOCITY * (1.0 + 1e-9),
        "{what}: speed {} exceeds the fling bound",
        estimate.magnitude()
    );
}

fn contact() -> PointerId {
    PointerId::new(std::num::NonZeroU64::new(7).expect("non-zero pointer id"))
}

// ----------------------------------------------------------------------------
// Velocity estimation
// ----------------------------------------------------------------------------

/// Moves drained in one frame share a timestamp: the samples carry only two
/// distinct times, so a quadratic is rank-deficient. A straight line still
/// fits, and a moving pointer must not report zero velocity.
#[test]
fn two_distinct_timestamps_still_measure_motion() {
    let t0 = origin();
    let mut tracker = VelocityTracker::new();
    for i in 0..4 {
        tracker.add_position(t0, Offset::new(f64::from(i), 0.0));
    }
    for i in 4..20 {
        tracker.add_position(t0 + ms(16.0), Offset::new(f64::from(i), 0.0));
    }
    let velocity = tracker.velocity_at(t0 + ms(16.0));
    assert!(
        velocity.dx() > 100.0,
        "a pointer that moved 16 px over 16 ms must fling, got {velocity:?}"
    );
    assert_eq!(velocity.dy(), 0.0);
}

/// Moves drained in one frame share a timestamp. The weighted estimators take
/// their intervals between distinct instants, so a steady 1 px/ms batched in
/// pairs reads 1000 px/s, not the fraction a zero-length interval leaves.
#[test]
fn weighted_estimators_collapse_batched_timestamps() {
    for estimator in [VelocityEstimator::Ios, VelocityEstimator::Macos] {
        let t0 = origin();
        let mut tracker = VelocityTracker::with_estimator(PointerKind::Touch, estimator);
        for frame in 0..4_u32 {
            let at = t0 + ms(16.0 * f64::from(frame));
            for _ in 0..2 {
                tracker.add_position(at, Offset::new(16.0 * f64::from(frame), 0.0));
            }
        }
        let velocity = tracker.velocity_at(t0 + ms(48.0));
        assert!(
            (velocity.dx() - 1000.0).abs() < 1e-6,
            "{estimator:?}: batched moves read {velocity:?}"
        );
    }
}

/// The stop gate measures the gap between the last sample and the query on
/// the samples' own clock, so a virtual pause stops the fling and a virtual
/// release right after the last move does not, whatever the wall clock did.
#[test]
fn stop_gate_reads_the_sample_timeline() {
    let t0 = origin();
    let mut tracker = VelocityTracker::new();
    for i in 0..6 {
        tracker.add_position(
            t0 + ms(8.0 * f64::from(i)),
            Offset::new(8.0 * f64::from(i), 0.0),
        );
    }
    let last = t0 + ms(40.0);
    let moving = tracker.velocity_at(last + ms(5.0));
    assert!(
        (moving.dx() - 1000.0).abs() < 1.0,
        "a release 5 ms after the last move keeps the 1000 px/s swipe, got {moving:?}"
    );
    let paused = tracker.velocity_at(last + ms(100.0));
    assert_eq!(
        paused,
        Velocity::ZERO,
        "a 100 ms pause on the sample clock means the pointer stopped"
    );
}

/// Sub-millisecond spacing makes the slope astronomically large; the
/// published estimate keeps its direction and stops at the fling bound.
#[test]
fn sub_millisecond_spacing_is_bounded() {
    let t0 = origin();
    let mut tracker = VelocityTracker::new();
    for i in 0..3 {
        tracker.add_position(
            t0 + ms(0.1 * f64::from(i)),
            Offset::new(10.0 * f64::from(i), 0.0),
        );
    }
    let velocity = tracker.velocity_at(t0 + ms(0.2));
    assert!(
        (velocity.magnitude() - DEFAULT_MAX_FLING_VELOCITY).abs() < 1e-6,
        "a 100 000 px/s slope is clamped to the bound, got {velocity:?}"
    );
    assert!(velocity.dx() > 0.0, "clamping keeps the direction");
}

/// Coordinates near the top of the f64 range must not overflow the fit.
#[test]
fn huge_coordinates_stay_finite() {
    let t0 = origin();
    let mut lsq = VelocityTracker::new();
    let mut impulse =
        VelocityTracker::with_estimator(PointerKind::Touch, VelocityEstimator::Impulse);
    let mut ios = VelocityTracker::with_estimator(PointerKind::Touch, VelocityEstimator::Ios);
    let mut macos = VelocityTracker::with_estimator(PointerKind::Touch, VelocityEstimator::Macos);
    for i in 0..8 {
        let x = if i % 2 == 0 { 1e300 } else { -1e300 };
        let at = t0 + ms(f64::from(i));
        let position = Offset::new(x, -x);
        lsq.add_position(at, position);
        impulse.add_position(at, position);
        ios.add_position(at, position);
        macos.add_position(at, position);
    }
    assert_bounded(lsq.estimate_at(t0 + ms(7.0)), "lsq");
    assert_bounded(impulse.estimate_at(t0 + ms(7.0)), "impulse");
    assert_bounded(ios.estimate_at(t0 + ms(7.0)), "ios");
    assert_bounded(macos.estimate_at(t0 + ms(7.0)), "macos");
}

#[test]
fn selected_estimators_use_the_sample_clock_and_recover() {
    for (estimator, expected) in [
        (VelocityEstimator::LeastSquares, 500.0),
        (VelocityEstimator::Impulse, 1_589.925_798_583_198_2),
        (VelocityEstimator::Ios, 2550.0),
        (VelocityEstimator::Macos, 1950.0),
    ] {
        let t0 = origin();
        let mut tracker = VelocityTracker::with_estimator(PointerKind::Touch, estimator);
        assert!(tracker.estimate_at(t0).is_none());
        for sign in [1.0, -1.0] {
            for (millis, x) in [(0, 10.0), (10, 40.0), (20, 60.0), (30, 70.0)] {
                tracker.add_position(
                    t0 + Duration::from_millis(millis),
                    Offset::new(sign * x, 0.0),
                );
            }
            // The sample origin is in the future of the process clock. Both
            // an earlier query and repeated queries use sample time, not wall
            // elapsed time; the repeated query also exercises the fit cache.
            for query in [t0, t0 + ms(30.0), t0 + ms(30.0)] {
                let velocity = tracker.velocity_at(query);
                assert!(
                    (velocity.dx() - sign * expected).abs() < 1e-6,
                    "{estimator:?}: {velocity:?}"
                );
            }
            assert_eq!(
                tracker.velocity_at(t0 + ms(70.0)),
                Velocity::ZERO,
                "{estimator:?} stop gate"
            );
            tracker.reset();
            assert!(tracker.estimate_at(t0).is_none());
        }
    }
}

#[test]
fn impulse_recovers_constant_velocity_exactly() {
    let t0 = origin();
    let mut tracker =
        VelocityTracker::with_estimator(PointerKind::Touch, VelocityEstimator::Impulse);
    for i in 0..10 {
        tracker.add_position(
            t0 + Duration::from_millis(i * 9),
            Offset::new(i as f64 * 9.0, 0.0),
        );
    }
    let velocity = tracker.velocity_at(t0 + ms(81.0));
    assert!(
        (velocity.dx() - 1000.0).abs() < 10.0,
        "constant 1000 px/s must be recovered exactly: {velocity:?}"
    );
}

fn long_pause_matches_an_independent_fresh_tail(estimator: VelocityEstimator) {
    let t0 = origin();
    let mut prefixed = VelocityTracker::with_estimator(PointerKind::Touch, estimator);
    let mut fresh = VelocityTracker::with_estimator(PointerKind::Touch, estimator);
    for (millis, x) in [(0, 0.0), (10, 80.0), (20, 160.0)] {
        prefixed.add_position(t0 + Duration::from_millis(millis), Offset::new(x, 0.0));
    }
    assert!(prefixed.velocity_at(t0 + ms(20.0)).dx() > 0.0);
    assert_eq!(prefixed.velocity_at(t0 + ms(1000.0)), Velocity::ZERO);

    // The pointer resumes after a long stationary interval. Three fresh
    // positions travel at 100 px/s and also determine an LSQ fit. The gap's
    // displacement is not an interval of the resumed movement. An independent
    // tracker receives exactly this same tail, without the old fast stroke.
    let tail = [(1000, 500.0), (1010, 501.0), (1020, 502.0)];
    for (millis, x) in tail {
        let time = t0 + Duration::from_millis(millis);
        prefixed.add_position(time, Offset::new(x, 0.0));
        fresh.add_position(time, Offset::new(x, 0.0));
    }
    let terminal = t0 + ms(1020.0);
    let expected = fresh.estimate_at(terminal).expect("fresh moving tail");
    assert!(expected.is_valid() && expected.pixels_per_second.dx > 0.0);
    for _ in 0..2 {
        assert_eq!(
            prefixed.estimate_at(terminal),
            Some(expected),
            "{estimator:?}: stale prefix must not affect resumed velocity or span"
        );
    }
    assert_eq!(prefixed.velocity_at(t0 + ms(1060.0)), Velocity::ZERO);
    assert_eq!(fresh.velocity_at(t0 + ms(1060.0)), Velocity::ZERO);

    // Reuse both handles after reset; the stopped query must neither poison
    // the fit cache nor change the selected policy for the next stroke.
    prefixed.reset();
    fresh.reset();
    for (millis, x) in tail {
        let time = t0 + Duration::from_millis(millis);
        prefixed.add_position(time, Offset::new(-x, 0.0));
        fresh.add_position(time, Offset::new(-x, 0.0));
    }
    assert!(fresh.velocity_at(terminal).dx() < 0.0);
    assert_eq!(prefixed.estimate_at(terminal), fresh.estimate_at(terminal));
}

#[test]
fn lsq_recovers_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::LeastSquares);
}

#[test]
fn impulse_recovers_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::Impulse);
}

#[test]
fn ios_weights_recover_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::Ios);
}

#[test]
fn macos_weights_recover_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::Macos);
}

fn time_offset() -> impl Strategy<Value = i64> {
    prop_oneof![
        // A handful of shared instants, so duplicates are common.
        (0_i64..4).prop_map(|k| k * 8_000_000),
        // Anywhere in a ±150 ms window, out of order included.
        -150_000_000_i64..150_000_000,
        // Sub-microsecond neighbours.
        (0_i64..1000),
    ]
}

fn coordinate() -> impl Strategy<Value = f64> {
    prop_oneof![
        -1e300..1e300_f64,
        -2000.0..2000.0_f64,
        Just(0.0),
        (-1e3..1e3_f64).prop_map(|v| v * 1e297),
    ]
}

proptest! {
    /// Red-check: have no estimate of samples that lie far apart.
    /// ```diff
    /// src/gesture/velocity_tracker.rs
    /// -            VelocityEstimator::LeastSquares => self.compute_estimate(),
    /// +            VelocityEstimator::LeastSquares => self.compute_estimate().filter(|fit| fit.magnitude() < 1.0),
    /// ```
    #[test]
    fn any_finite_samples_give_a_finite_bounded_velocity(
        samples in prop::collection::vec((time_offset(), coordinate(), coordinate()), 1..40),
        query_after_ns in 0_u64..60_000_000,
    ) {
        let t0 = origin();
        let at = |offset: i64| {
            if offset >= 0 {
                t0 + Duration::from_nanos(offset.unsigned_abs())
            } else {
                t0.checked_sub(Duration::from_nanos(offset.unsigned_abs()))
                    .expect("the origin is a minute ahead of the process clock")
            }
        };
        let mut lsq = VelocityTracker::new();
        let mut impulse = VelocityTracker::with_estimator(PointerKind::Touch, VelocityEstimator::Impulse);
        let mut ios = VelocityTracker::with_estimator(PointerKind::Touch, VelocityEstimator::Ios);
        let mut macos = VelocityTracker::with_estimator(PointerKind::Touch, VelocityEstimator::Macos);
        let mut last = t0;
        for (offset, x, y) in &samples {
            last = at(*offset);
            let position = Offset::new(*x, *y);
            lsq.add_position(last, position);
            impulse.add_position(last, position);
            ios.add_position(last, position);
            macos.add_position(last, position);
        }
        let query = last + Duration::from_nanos(query_after_ns);
        assert_bounded(lsq.estimate_at(query), "lsq");
        let fling = lsq.velocity_at(query);
        prop_assert!(fling.is_finite());
        prop_assert!(fling.magnitude() <= DEFAULT_MAX_FLING_VELOCITY * (1.0 + 1e-9));
        assert_bounded(impulse.estimate_at(query), "impulse");
        assert_bounded(ios.estimate_at(query), "ios");
        assert_bounded(macos.estimate_at(query), "macos");
    }
}

// ----------------------------------------------------------------------------
// Fling clamping and settings validation
// ----------------------------------------------------------------------------

#[test]
fn fling_clamp_keeps_sign_and_rejects_nan() {
    let settings = GestureSettings::default();
    assert_eq!(
        settings.clamp_fling_velocity(-500.0),
        -500.0,
        "an in-range release keeps its sign"
    );
    assert_eq!(
        settings.clamp_fling_velocity(-1e9),
        -DEFAULT_MAX_FLING_VELOCITY
    );
    assert_eq!(
        settings.clamp_fling_velocity(1e9),
        DEFAULT_MAX_FLING_VELOCITY
    );
    assert_eq!(
        settings.clamp_fling_velocity(f64::NEG_INFINITY),
        -DEFAULT_MAX_FLING_VELOCITY
    );
    assert_eq!(
        settings.clamp_fling_velocity(f64::NAN),
        0.0,
        "NaN is no velocity"
    );
}

#[test]
fn inverted_fling_range_is_rejected() {
    assert_eq!(
        GestureSettings::default().try_with_fling_velocity(9000.0, 8000.0),
        Err(GestureSettingsError::InvertedFlingRange {
            min: 9000.0,
            max: 8000.0
        }),
        "a minimum above the maximum cannot be configured"
    );
    let raised = GestureSettings::default()
        .try_with_fling_velocity(9000.0, 12_000.0)
        .expect("an ordered range is accepted");
    assert_eq!(raised.clamp_fling_velocity(-20_000.0), -12_000.0);
    let clamped = Velocity::from_components(30_000.0, 40_000.0).clamp_magnitude(9000.0, 8000.0);
    assert!(
        (clamped.magnitude() - 9000.0).abs() < 1e-6,
        "inverted bounds resolve to the larger"
    );
    let nan_bounds = Velocity::from_components(3.0, 4.0).clamp_magnitude(f64::NAN, f64::NAN);
    assert_eq!(nan_bounds.magnitude(), 5.0, "NaN bounds are absent bounds");
    let nan_velocity = Velocity::from_components(f64::NAN, 1.0).clamp_magnitude(0.0, 10.0);
    assert_eq!(nan_velocity, Velocity::ZERO);
    let infinite_min = Velocity::from_components(1.0, 0.0).clamp_magnitude(f64::INFINITY, 10.0);
    assert_eq!(
        infinite_min.pixels_per_second.dy, 0.0,
        "an infinite minimum leaves the zero axis zero, not NaN"
    );
    assert!(infinite_min.pixels_per_second.dx > 0.0);
}

#[test]
fn invalid_settings_are_rejected() {
    let base = || {
        GestureSettings::preset(
            flui_platform::TargetPlatform::Unknown,
            flui_platform::input::pointer::PointerKind::Mouse,
        )
    };
    let invalid = |field, value| Err(GestureSettingsError::InvalidValue { field, value });
    assert_eq!(
        base().try_with_touch_slop(-1.0),
        invalid("touch_slop", -1.0)
    );
    assert_eq!(base().try_with_pan_slop(-4.0), invalid("pan_slop", -4.0));
    assert_eq!(
        base().try_with_scale_slop(f64::INFINITY),
        invalid("scale_slop", f64::INFINITY)
    );
    assert!(base().try_with_double_tap_slop(f64::NAN).is_err());
    assert!(base().try_with_pan_slop_vertical(f64::NAN).is_err());
    assert!(base().try_with_pan_slop_horizontal(-0.5).is_err());
    assert_eq!(
        base().try_with_fling_velocity(-1.0, 10.0),
        invalid("min_fling_velocity", -1.0)
    );
    assert!(base().try_with_fling_velocity(50.0, f64::NAN).is_err());
    let built = GestureSettings::try_from_values(GestureSettings::default().values());
    assert_eq!(built, Ok(GestureSettings::default()));
    let rejected = GestureSettings::try_from_values(GestureValues {
        min_fling_velocity: 9000.0,
        max_fling_velocity: 8000.0,
        ..GestureSettings::default().values()
    });
    assert!(matches!(
        rejected,
        Err(GestureSettingsError::InvertedFlingRange { .. })
    ));
}

// ----------------------------------------------------------------------------
// Checked pan/zoom transport
// ----------------------------------------------------------------------------

#[test]
fn pinch_scale_is_finite_and_positive() {
    use flui_interaction::events::{PanZoomEvent, PanZoomPhase, PanZoomTransform};
    use flui_interaction::pointer::{EventPropagation, HitTestEntry, InteractionLane};

    // The old upstream pinch fractions NaN/-1/-3/inf imply these invalid
    // cumulative scales. Checked transport refuses them before routing.
    for scale in [f64::NAN, 0.0, -2.0, f64::INFINITY] {
        assert!(
            PanZoomTransform::try_new(scale, 0.0).is_err(),
            "invalid cumulative scale {scale}"
        );
    }
    let lane = InteractionLane::try_new().expect("panzoom owner");
    let handle = lane.dispatch_handle();
    let observed = Rc::new(RefCell::new(Vec::new()));
    lane.enter(|| {
        let sink = observed.clone();
        let target = handle
            .register_pan_zoom(move |dispatch| {
                let event = dispatch.local;
                if let PanZoomPhase::Update(transform) = event.phase {
                    sink.borrow_mut()
                        .push((transform.scale(), transform.rotation()));
                }
                EventPropagation::Continue
            })
            .expect("panzoom target");
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(flui_foundation::RenderId::new(1)).pan_zoom_target(target));
        let event = PointerEvent::PanZoom(PanZoomEvent::new(
            PointerSource::new(contact(), PointerKind::Trackpad),
            flui_platform::EventTime::from_nanos(1_000),
            PointerPosition::try_new(flui_foundation::geometry::Point::ZERO)
                .expect("finite focal position"),
            PanZoomPhase::Update(PanZoomTransform::try_new(1.25, 0.0).expect("valid zoom")),
        ));
        GestureBinding::new().handle_hit_tested_pointer_event(&event, &path);
    });
    assert_eq!(
        &*observed.borrow(),
        &[(1.25, 0.0)],
        "checked cumulative pinch reaches its actual target"
    );
}
