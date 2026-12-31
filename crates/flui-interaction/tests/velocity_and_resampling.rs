//! Numerical contracts of the input-processing layer: velocity estimates are
//! finite and bounded, the "pointer stopped" gate reads the sample timeline,
//! fling clamping keeps direction, and the resampler keeps every terminal
//! event, interpolates at the right factor and stamps events with their own
//! time.

use std::{cell::RefCell, rc::Rc, time::Duration};

use flui_foundation::geometry::Offset;
use flui_foundation::testing::goals::Goals;
use flui_interaction::events::{
    PointerEvent, PointerKind, PointerPosition, PointerSource, ScrollDelta, ScrollEvent,
    make_cancel_event_for_id, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    pointer::ScrollUnit,
};
use flui_interaction::gesture::{GestureValues, VelocityEstimator, VelocityTracker};
use flui_interaction::pointer::{DEFAULT_SAMPLE_PERIOD, PointerEventResampler};
use flui_interaction::{
    binding::GestureBinding,
    gesture::{
        DEFAULT_MAX_FLING_VELOCITY, GestureSettings, GestureSettingsError, Velocity,
        VelocityEstimate,
    },
    ids::PointerId,
    pointer::{HitTestResult, PointerRouteHandler},
};
use proptest::prelude::*;
use web_time::Instant;

// ----------------------------------------------------------------------------
// Shared fixtures
// ----------------------------------------------------------------------------

/// Run each named case, collecting every failure (with its message) before
/// failing once, so one broken row does not hide the others.
fn run_rows(family: &str, rows: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for (name, row) in rows {
        if let Err(payload) = flui_foundation::panic::catch(*row) {
            let message = payload
                .payload()
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload
                        .payload()
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_owned())
                })
                .unwrap_or_default();
            failures.push(format!("{name}: {message}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{family} rows failed:\n{}",
        failures.join("\n")
    );
}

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

fn with_time(mut event: PointerEvent, nanos: u64) -> PointerEvent {
    match &mut event {
        PointerEvent::Down(button) => {
            button.sample.time = flui_platform::EventTime::from_nanos(nanos);
        }
        PointerEvent::Up(button) => {
            button.sample.time = flui_platform::EventTime::from_nanos(nanos);
        }
        PointerEvent::Move(update) => {
            let mut sample = *update.current();
            sample.time = flui_platform::EventTime::from_nanos(nanos);
            *update =
                flui_interaction::events::PointerMove::new(update.pointer, update.buttons, sample)
                    .with_modifiers(update.modifiers)
                    .with_coalesced(update.coalesced().to_vec())
                    .with_predicted(update.predicted().to_vec());
        }
        _ => {}
    }
    event
}

fn move_to(x: f64) -> PointerEvent {
    make_move_event_for_id(contact(), Offset::new(x, 0.0), PointerKind::Touch)
        .expect("valid fixture sample")
}

fn event_time(event: &PointerEvent) -> Option<u64> {
    match event {
        PointerEvent::Down(button) => Some(button.sample.time.as_nanos()),
        PointerEvent::Up(button) => Some(button.sample.time.as_nanos()),
        PointerEvent::Move(update) => Some(update.current().time.as_nanos()),
        _ => None,
    }
}

fn event_x(event: &PointerEvent) -> Option<f64> {
    match event {
        PointerEvent::Down(button) => Some(button.sample.position.get().x),
        PointerEvent::Up(button) => Some(button.sample.position.get().x),
        PointerEvent::Move(update) => Some(update.current().position.get().x),
        _ => None,
    }
}

fn sample_all(resampler: &PointerEventResampler, at: Instant) -> Vec<PointerEvent> {
    let mut out = Vec::new();
    resampler.sample(at, at + ms(16.0), |event| out.push(event));
    out
}

// ----------------------------------------------------------------------------
// Velocity estimation
// ----------------------------------------------------------------------------

/// Moves drained in one frame share a timestamp: the samples carry only two
/// distinct times, so a quadratic is rank-deficient. A straight line still
/// fits, and a moving pointer must not report zero velocity.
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

fn lsq_recovers_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::LeastSquares);
}

fn impulse_recovers_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::Impulse);
}

fn ios_weights_recover_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::Ios);
}

fn macos_weights_recover_from_a_long_pause() {
    long_pause_matches_an_independent_fresh_tail(VelocityEstimator::Macos);
}

fn selected_estimators_recover_from_a_long_pause() {
    run_rows(
        "long-pause recovery",
        &[
            ("least squares", lsq_recovers_from_a_long_pause),
            ("impulse", impulse_recovers_from_a_long_pause),
            ("iOS weights", ios_weights_recover_from_a_long_pause),
            ("macOS weights", macos_weights_recover_from_a_long_pause),
        ],
    );
}

#[test]
fn velocity_estimates_are_finite_bounded_and_on_the_sample_clock() {
    run_rows(
        "velocity",
        &[
            (
                "two distinct timestamps",
                two_distinct_timestamps_still_measure_motion,
            ),
            (
                "weighted estimators collapse batched timestamps",
                weighted_estimators_collapse_batched_timestamps,
            ),
            (
                "stop gate on the sample clock",
                stop_gate_reads_the_sample_timeline,
            ),
            (
                "sub-millisecond spacing",
                sub_millisecond_spacing_is_bounded,
            ),
            ("huge coordinates", huge_coordinates_stay_finite),
            (
                "selected estimators on sample clock",
                selected_estimators_use_the_sample_clock_and_recover,
            ),
            (
                "constant impulse motion",
                impulse_recovers_constant_velocity_exactly,
            ),
            (
                "long-pause recovery",
                selected_estimators_recover_from_a_long_pause,
            ),
        ],
    );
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

#[test]
fn fling_clamp_and_settings_never_panic_or_flip_sign() {
    run_rows(
        "settings",
        &[
            ("clamp keeps sign", fling_clamp_keeps_sign_and_rejects_nan),
            ("inverted range", inverted_fling_range_is_rejected),
            ("invalid values", invalid_settings_are_rejected),
        ],
    );
}

// ----------------------------------------------------------------------------
// Resampler
// ----------------------------------------------------------------------------

/// Last real sample at 0 ms, next at 11 ms, frame at 10 ms: the resampled
/// position is 10/11 of the way, not the next event's position.
fn interpolation_uses_the_bracketing_samples() {
    let t0 = origin();
    let resampler = PointerEventResampler::new(contact());
    resampler.start_tracking();
    resampler.add_event_at(with_time(move_to(0.0), 1_000), t0);
    resampler.add_event_at(with_time(move_to(110.0), 1_000 + 11_000_000), t0 + ms(11.0));
    let emitted = sample_all(&resampler, t0 + ms(10.0));
    let xs: Vec<_> = emitted.iter().filter_map(event_x).collect();
    assert_eq!(
        xs.len(),
        2,
        "the real sample and one resampled move: {xs:?}"
    );
    assert_eq!(xs[0], 0.0);
    assert!(
        (xs[1] - 100.0).abs() < 1e-9,
        "resampled at 10/11 of the way, got {}",
        xs[1]
    );
    let times: Vec<_> = emitted.iter().filter_map(event_time).collect();
    assert_eq!(
        times[1],
        1_000 + 10_000_000,
        "the resampled move is stamped at the sample time"
    );
}

fn interpolation_does_not_publish_future_sensor_readings() {
    use flui_interaction::events::{PointerButtons, PointerMove, PointerSample};
    use flui_platform::{EventTime, input::pointer::Pressure};

    for (previous, next) in [(Some(0.2), Some(0.9)), (None, Some(0.9)), (Some(0.2), None)] {
        let at = origin();
        let resampler = PointerEventResampler::new(contact());
        let pointer = match move_to(0.0) {
            PointerEvent::Move(movement) => movement.pointer,
            _ => unreachable!("Move fixture"),
        };
        let reading = |x, nanos, pressure: Option<f32>| {
            let mut sample = PointerSample::new(
                EventTime::from_nanos(nanos),
                PointerPosition::try_new(flui_foundation::geometry::Point::new(x, 0.0))
                    .expect("finite fixture"),
            );
            sample.pressure = pressure.map(|value| Pressure::try_new(value).expect("pressure"));
            PointerEvent::Move(PointerMove::new(pointer, PointerButtons::default(), sample))
        };
        resampler.start_tracking();
        resampler.add_event_at(reading(0.0, 0, previous), at);
        resampler.add_event_at(reading(10.0, 10_000_000, next), at + ms(10.0));
        let output = sample_all(&resampler, at + ms(5.0));
        let PointerEvent::Move(interpolated) = output.last().expect("interpolated output") else {
            panic!("expected Move");
        };
        assert_eq!(event_x(output.last().expect("output")), Some(5.0));
        assert_eq!(
            interpolated.current().pressure.map(Pressure::get),
            previous,
            "intermediate geometry must not publish a later hardware sensor reading"
        );
        let measured = sample_all(&resampler, at + ms(10.0));
        let PointerEvent::Move(measured) = measured.last().expect("later measured output") else {
            panic!("expected measured Move");
        };
        assert_eq!(measured.current().pressure.map(Pressure::get), next);
    }
}

fn queued_leave_does_not_starve_accepted_boundaries() {
    use flui_platform::{EventTime, input::pointer::PointerSignal};
    for contact_sequence in [false, true] {
        let at = origin();
        let resampler = PointerEventResampler::new(contact());
        let pointer = match move_to(0.0) {
            PointerEvent::Move(movement) => movement.pointer,
            _ => unreachable!("Move fixture"),
        };
        let signal = PointerSignal::new(pointer, EventTime::from_nanos(3));
        let mut admitted = vec![PointerEvent::Enter(PointerSignal::new(
            pointer,
            EventTime::from_nanos(0),
        ))];
        if contact_sequence {
            admitted.push(with_time(
                make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch).expect("Down"),
                1,
            ));
            admitted.push(with_time(
                make_up_event_for_id(contact(), Offset::ZERO, PointerKind::Touch).expect("Up"),
                2,
            ));
        }
        admitted.push(PointerEvent::Leave(signal));
        for event in &admitted {
            resampler.add_event_at(event.clone(), at);
        }
        let delivered = sample_all(&resampler, at + ms(1.0));
        assert_eq!(
            delivered, admitted,
            "sampling must deliver accepted Enter/contact/Leave in order"
        );
        assert!(!resampler.has_pending_events());
        resampler.add_event_at(move_to(9.0), at + ms(2.0));
        assert_eq!(
            sample_all(&resampler, at + ms(2.0)).len(),
            1,
            "standalone sampling also delivers an admitted hover Move without a Down"
        );
    }
}

/// Events delivered in one burst keep their own spacing: the later event
/// lies in the future of a sample taken between them.
fn burst_keeps_event_time_spacing() {
    let resampler = PointerEventResampler::new(contact());
    resampler.start_tracking();
    let base = 5_000_000_000_u64;
    resampler.add_event(with_time(move_to(0.0), base));
    resampler.add_event(with_time(move_to(100.0), base + 1_000_000_000));
    let after = Instant::now();
    let sample_time = after
        .checked_sub(ms(500.0))
        .expect("the process clock has run for 500 ms");
    let emitted = sample_all(&resampler, sample_time);
    let xs: Vec<_> = emitted.iter().filter_map(event_x).collect();
    assert_eq!(xs.first(), Some(&0.0), "the earlier event is due: {xs:?}");
    assert!(
        xs.len() == 2 && xs[1] > 0.0 && xs[1] < 100.0,
        "the later event is a second in the future of the sample, so only an interpolated move is due: {xs:?}"
    );
    assert!(
        resampler.has_pending_events(),
        "the later event stays queued"
    );
}

/// A full queue coalesces moves; the terminal event and the newest position
/// survive.
fn overflow_keeps_terminals_and_the_newest_move() {
    let t0 = origin();
    let resampler = PointerEventResampler::new(contact());
    resampler.add_event_at(
        with_time(
            make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                .expect("valid fixture sample"),
            1,
        ),
        t0,
    );
    for i in 1..=150_u32 {
        resampler.add_event_at(
            with_time(move_to(f64::from(i)), u64::from(i) * 1_000_000),
            t0 + ms(f64::from(i)),
        );
    }
    resampler.add_event_at(
        with_time(
            make_up_event_for_id(contact(), Offset::new(150.0, 0.0), PointerKind::Touch)
                .expect("valid fixture sample"),
            151_000_000,
        ),
        t0 + ms(151.0),
    );
    let emitted = sample_all(&resampler, t0 + ms(200.0));
    assert!(matches!(emitted.first(), Some(PointerEvent::Down(_))));
    assert!(
        matches!(emitted.last(), Some(PointerEvent::Up(_))),
        "the Up survives a full queue"
    );
    let last_move = emitted
        .iter()
        .rev()
        .find(|event| matches!(event, PointerEvent::Move(_)))
        .and_then(event_x);
    assert_eq!(
        last_move,
        Some(150.0),
        "the newest move survives coalescing"
    );
    assert!(
        emitted.len() <= 102,
        "the queue stays bounded: {}",
        emitted.len()
    );
}

/// Boundary preservation takes precedence over pressure coalescing, even
/// when many complete contacts reuse one identity before the caller samples.
fn boundary_pressure_preserves_reused_contacts_and_shared_delivery() {
    let t0 = origin();
    let resampler = PointerEventResampler::new(contact());
    let producer = resampler.clone();
    let independent = PointerEventResampler::new(contact());
    let mut expected = Vec::new();
    for sequence in 0..80_u32 {
        let x = f64::from(sequence);
        producer.add_event_at(
            make_down_event_for_id(contact(), Offset::new(x, 0.0), PointerKind::Touch)
                .expect("finite down"),
            t0 + ms(x * 3.0),
        );
        producer.add_event_at(move_to(x + 0.5), t0 + ms(x * 3.0 + 1.0));
        producer.add_event_at(
            make_up_event_for_id(contact(), Offset::new(x + 1.0, 0.0), PointerKind::Touch)
                .expect("finite up"),
            t0 + ms(x * 3.0 + 2.0),
        );
        expected.extend([('D', x), ('U', x + 1.0)]);
    }
    for event in [
        make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
            .expect("independent down"),
        move_to(999.0),
        make_up_event_for_id(contact(), Offset::new(999.0, 0.0), PointerKind::Touch)
            .expect("independent up"),
    ] {
        independent.add_event_at(event, t0);
    }
    let emitted = sample_all(&resampler, t0 + ms(300.0));
    let boundaries: Vec<_> = emitted
        .iter()
        .filter_map(|event| match event {
            PointerEvent::Down(_) => Some(('D', event_x(event).expect("down position"))),
            PointerEvent::Up(_) => Some(('U', event_x(event).expect("up position"))),
            _ => None,
        })
        .collect();
    assert_eq!(
        boundaries, expected,
        "every accepted contact boundary survives pressure"
    );
    assert!(
        !producer.has_pending_events(),
        "sampling drains the shared queue"
    );
    assert!(
        independent.has_pending_events(),
        "same identity does not share storage"
    );
    assert_eq!(
        sample_all(&independent, t0 + ms(300.0))
            .last()
            .and_then(event_x),
        Some(999.0)
    );
    for event in [
        make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch).expect("fresh down"),
        move_to(42.0),
        make_up_event_for_id(contact(), Offset::new(42.0, 0.0), PointerKind::Touch)
            .expect("fresh up"),
    ] {
        producer.add_event_at(event, t0 + ms(320.0));
    }
    assert_eq!(
        sample_all(&resampler, t0 + ms(340.0))
            .last()
            .and_then(event_x),
        Some(42.0)
    );
}

/// A sample period set on the binding paces moves frame by frame instead of holding them until the
/// pointer lifts, and a period of zero, which has no later sample to look to, is the default one.
fn a_set_sample_period_paces_moves_frame_by_frame() {
    for (set, read) in [
        (Duration::from_millis(8), Duration::from_millis(8)),
        (Duration::ZERO, DEFAULT_SAMPLE_PERIOD),
    ] {
        moves_are_paced_by(set, read);
    }
}

fn moves_are_paced_by(set: Duration, read: Duration) {
    let binding = Rc::new(GestureBinding::new());
    binding
        .set_resampling_enabled(true)
        .expect("no active pointers");
    binding.set_sample_period(set);
    assert_eq!(binding.sample_period(), read);
    let moves = Rc::new(RefCell::new(0_u32));
    let seen = Rc::clone(&moves);
    let handler: PointerRouteHandler = Rc::new(move |event| {
        if matches!(event, PointerEvent::Move(_)) {
            *seen.borrow_mut() += 1;
        }
    });
    binding
        .pointer_router()
        .add_route(contact(), Rc::clone(&handler));
    let down = make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
        .expect("valid fixture sample");
    binding.handle_pointer_event(&down, |_| HitTestResult::new());
    binding.handle_pointer_event(&move_to(10.0), |_| HitTestResult::new());
    assert_eq!(
        binding.flush_pending_moves(),
        1,
        "the frame flushes the queued move"
    );
    assert_eq!(*moves.borrow(), 1);
    let up = make_up_event_for_id(contact(), Offset::new(10.0, 0.0), PointerKind::Touch)
        .expect("valid fixture sample");
    binding.handle_pointer_event(&up, |_| HitTestResult::new());
    binding.pointer_router().remove_route(contact(), &handler);
}

/// Moves interleaved with scrolls never sit next to each other, so folding
/// moves cannot make room; the queue still stays bounded and keeps the
/// sequence boundaries.
fn interleaved_non_moves_stay_bounded() {
    let t0 = origin();
    let resampler = PointerEventResampler::new(contact());
    resampler.add_event_at(
        make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
            .expect("valid fixture sample"),
        t0,
    );
    for i in 1..=500_u32 {
        let x = f64::from(i);
        resampler.add_event_at(
            PointerEvent::Scroll(ScrollEvent::new(
                PointerSource::new(contact(), PointerKind::Mouse),
                flui_platform::EventTime::from_nanos(0),
                PointerPosition::try_new(flui_foundation::geometry::Point::new(x, 0.0))
                    .expect("finite scroll position"),
                ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, 1.0).expect("finite scroll delta"),
            )),
            t0 + ms(x),
        );
        resampler.add_event_at(move_to(x), t0 + ms(x));
    }
    resampler.add_event_at(
        make_up_event_for_id(contact(), Offset::new(500.0, 0.0), PointerKind::Touch)
            .expect("valid fixture sample"),
        t0 + ms(501.0),
    );
    assert!(
        resampler.pending_event_count() <= 102,
        "an unsampled queue stays bounded: {}",
        resampler.pending_event_count()
    );
    let emitted = sample_all(&resampler, t0 + ms(600.0));
    assert!(matches!(emitted.first(), Some(PointerEvent::Down(_))));
    assert!(matches!(emitted.last(), Some(PointerEvent::Up(_))));
}

#[test]
fn resampler_interpolates_on_event_time_and_never_drops_terminals() {
    run_rows(
        "resampler",
        &[
            (
                "binding keeps all measured packets",
                binding_keeps_all_measured_packets_and_only_latest_predictions,
            ),
            (
                "interpolation factor",
                interpolation_uses_the_bracketing_samples,
            ),
            (
                "sensor readings never come from the future",
                interpolation_does_not_publish_future_sensor_readings,
            ),
            (
                "Leave does not starve accepted boundaries",
                queued_leave_does_not_starve_accepted_boundaries,
            ),
            ("burst keeps event spacing", burst_keeps_event_time_spacing),
            (
                "overflow keeps terminals",
                overflow_keeps_terminals_and_the_newest_move,
            ),
            (
                "set sample period",
                a_set_sample_period_paces_moves_frame_by_frame,
            ),
            (
                "failed delivery preserves accepted terminal debt",
                failed_delivery_preserves_accepted_terminal_debt,
            ),
            (
                "reentrant driving preserves the admitted round",
                reentrant_driving_preserves_the_admitted_round,
            ),
            (
                "binding reentry orders motion before observing input",
                binding_reentry_orders_motion_before_observing_input,
            ),
            (
                "binding terminal withdrawal cancels prepared contact output",
                binding_terminal_withdrawal_cancels_prepared_contact_output,
            ),
            (
                "boundary pressure, shared handles and independent recovery",
                boundary_pressure_preserves_reused_contacts_and_shared_delivery,
            ),
            (
                "interleaved non-moves stay bounded",
                interleaved_non_moves_stay_bounded,
            ),
            (
                "queue diagnostic permits inspection",
                queue_diagnostic_permits_inspection,
            ),
        ],
    );
}

fn failed_delivery_preserves_accepted_terminal_debt() {
    for (sample_first, stop_recovery) in
        [(false, false), (false, true), (true, false), (true, true)]
    {
        for cancel in [false, true] {
            for shared_recovery in [false, true] {
                let at = origin();
                let resampler = PointerEventResampler::new(contact());
                let shared = resampler.clone();
                let independent = PointerEventResampler::new(contact());
                let terminal = if cancel {
                    make_cancel_event_for_id(contact(), PointerKind::Touch)
                } else {
                    make_up_event_for_id(contact(), Offset::new(2.0, 0.0), PointerKind::Touch)
                        .expect("terminal")
                };
                for (index, event) in [
                    make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                        .expect("down"),
                    move_to(1.0),
                    terminal,
                ]
                .into_iter()
                .enumerate()
                {
                    resampler.add_event_at(event, at + Duration::from_millis(index as u64));
                }
                let mut observed = Vec::new();
                let failed = flui_foundation::panic::catch(|| {
                    let callback = |event| {
                        observed.push(event);
                        std::panic::panic_any("first delivery failure");
                    };
                    if sample_first {
                        resampler.sample(at + ms(4.0), at + ms(20.0), callback);
                    } else {
                        resampler.stop(callback);
                    }
                })
                .expect_err("delivery failure");
                assert_eq!(
                    failed.payload().downcast_ref::<&str>(),
                    Some(&"first delivery failure")
                );
                assert!(matches!(observed.as_slice(), [PointerEvent::Down(_)]));
                let owed = (
                    resampler.has_pending_events(),
                    resampler.pending_event_count(),
                );
                assert!(!independent.has_pending_events());
                let recover = if shared_recovery { &shared } else { &resampler };
                if stop_recovery {
                    recover.stop(|event| observed.push(event));
                } else {
                    recover.sample(at + ms(4.0), at + ms(20.0), |event| observed.push(event));
                }
                assert_eq!(observed.len(), 3, "accepted tail survives the failed hook");
                assert_eq!(
                    owed,
                    (true, 2),
                    "accepted output is visible as delivery debt"
                );
                assert!(matches!(observed[1], PointerEvent::Move(_)));
                assert!(if cancel {
                    matches!(observed[2], PointerEvent::Cancel(_))
                } else {
                    matches!(observed[2], PointerEvent::Up(_))
                });
                recover.stop(|event| observed.push(event));
                assert_eq!(observed.len(), 3, "terminal is delivered exactly once");
                for driver in [&resampler, &independent] {
                    driver.add_event_at(
                        make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                            .expect("fresh down"),
                        at + ms(30.0),
                    );
                    driver.add_event_at(
                        make_up_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                            .expect("fresh up"),
                        at + ms(31.0),
                    );
                    let mut fresh = Vec::new();
                    driver.stop(|event| fresh.push(event));
                    assert!(matches!(
                        fresh.as_slice(),
                        [PointerEvent::Down(_), PointerEvent::Up(_)]
                    ));
                }
            }
        }
    }
}

fn reentrant_driving_preserves_the_admitted_round() {
    for (clear, nested_drive) in [(false, false), (false, true), (true, false), (true, true)] {
        let at = origin();
        let driver = PointerEventResampler::new(contact());
        let shared = driver.clone();
        let enqueue = |resampler: &PointerEventResampler, position: f64| {
            resampler.add_event_at(
                make_down_event_for_id(contact(), Offset::new(position, 0.0), PointerKind::Touch)
                    .expect("down"),
                at,
            );
            resampler.add_event_at(
                make_up_event_for_id(contact(), Offset::new(position, 0.0), PointerKind::Touch)
                    .expect("up"),
                at + ms(1.0),
            );
        };
        enqueue(&driver, 1.0);
        let observed = Rc::new(RefCell::new(Vec::new()));
        driver.stop(|event| {
            let starts = matches!(event, PointerEvent::Down(_));
            observed.borrow_mut().push(event);
            if starts {
                if clear {
                    shared.clear();
                }
                enqueue(&shared, 2.0);
                if nested_drive {
                    shared.stop(|event| observed.borrow_mut().push(event));
                }
            }
        });
        let older = if clear { 1 } else { 2 };
        assert_eq!(
            observed.borrow().len(),
            older + if nested_drive { 2 } else { 0 }
        );
        let positions: Vec<_> = observed.borrow().iter().map(event_x).collect();
        let mut expected = vec![Some(1.0); older];
        if nested_drive {
            expected.extend([Some(2.0), Some(2.0)]);
        }
        assert_eq!(
            positions, expected,
            "older debt precedes nested fresh contact"
        );
        let mut newer = Vec::new();
        shared.stop(|event| newer.push(event));
        if nested_drive {
            assert!(
                newer.is_empty(),
                "nested driving consumed its prefix exactly once"
            );
        } else {
            assert!(matches!(
                newer.as_slice(),
                [PointerEvent::Down(_), PointerEvent::Up(_)]
            ));
            assert!(newer.iter().all(|event| event_x(event) == Some(2.0)));
        }
        assert!(!driver.has_pending_events());
    }
}

fn binding_terminal_withdrawal_cancels_prepared_contact_output() {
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
                    if x == 10.0 {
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
                    binding
                        .flush_pending_moves_at(sample, sample + ms(16.0))
                        .expect("frame")
                };
                assert_eq!(delivered, 1);
                assert_eq!(
                    observed.borrow().as_slice(),
                    [10.0],
                    "withdrawn contact output is cancelled"
                );
                assert_eq!(
                    binding.pending_move_count(),
                    1,
                    "replacement retains its own next-frame work"
                );
                let sample = clock.now() + ms(60.0);
                binding
                    .flush_pending_moves_at(sample, sample + ms(16.0))
                    .expect("replacement frame");
                assert_eq!(observed.borrow().as_slice(), [10.0, 99.0]);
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
                    if time == 10_000_000 {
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
            binding
                .flush_pending_moves_at(sample, sample + ms(16.0))
                .expect("frame");
            assert_eq!(
                observed.borrow().as_slice(),
                [10_000_000, 15_000_000, 20_000_000]
            );
            binding.handle_pointer_event(
                &make_cancel_event_for_id(contact(), PointerKind::Mouse),
                |_| HitTestResult::new(),
            );
        });
    }
}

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
/// The subscriber reads the public handle while the resampler reports: a
/// borrow still held there panics at the read instead of passing.
fn queue_diagnostic_permits_inspection() {
    use std::cell::RefCell;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    thread_local! {
        // A subscriber is `Send + Sync`; the owner-thread resampler it reads
        // waits here, on the thread that emits the event.
        static INSPECTED: RefCell<Option<PointerEventResampler>> = const { RefCell::new(None) };
    }
    struct InspectQueue {
        observed: Arc<AtomicUsize>,
        fail: bool,
    }
    impl tracing::Subscriber for InspectQueue {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.target().ends_with("resampler")
                && matches!(
                    *metadata.level(),
                    tracing::Level::DEBUG | tracing::Level::WARN
                )
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {
            let count = INSPECTED.with(|inspected| {
                inspected
                    .borrow()
                    .as_ref()
                    .expect("the test installs the resampler it reads")
                    .pending_event_count()
            });
            self.observed.store(count, Ordering::Relaxed);
            assert!(!self.fail, "sampling diagnostic failure");
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    for explicit in [false, true] {
        let resampler = PointerEventResampler::new(contact());
        let t0 = origin();
        let enqueue = |event| {
            if explicit {
                resampler.add_event_at(event, t0);
            } else {
                resampler.add_event(event);
            }
        };
        for _ in 0..50 {
            enqueue(
                make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                    .expect("valid fixture sample"),
            );
            enqueue(
                make_up_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                    .expect("valid fixture sample"),
            );
        }
        enqueue(
            make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
                .expect("valid fixture sample"),
        );
        let observed = Arc::new(AtomicUsize::new(0));
        INSPECTED.with(|inspected| *inspected.borrow_mut() = Some(resampler.clone()));
        flui_testing::log_capture::disarm_interest_cache();
        tracing::subscriber::with_default(
            InspectQueue {
                observed: Arc::clone(&observed),
                fail: false,
            },
            || enqueue(move_to(1.0)),
        );
        INSPECTED.with(|inspected| *inspected.borrow_mut() = None);
        assert_eq!(
            observed.load(Ordering::Relaxed),
            102,
            "the diagnostic can inspect the committed event, explicit={explicit}"
        );
    }
    for fail in [false, true] {
        let resampler = PointerEventResampler::new(contact());
        let t0 = origin();
        let down = make_down_event_for_id(contact(), Offset::ZERO, PointerKind::Touch)
            .expect("finite Down");
        resampler.add_event_at(down, t0);
        resampler.add_event_at(move_to(100.0), t0 + ms(100.0));
        resampler.sample(t0 + ms(50.0), t0 + ms(60.0), |_| {});
        let observed = Arc::new(AtomicUsize::new(0));
        INSPECTED.with(|inspected| *inspected.borrow_mut() = Some(resampler.clone()));
        flui_testing::log_capture::disarm_interest_cache();
        let result = flui_foundation::panic::catch(|| {
            tracing::subscriber::with_default(
                InspectQueue {
                    observed: observed.clone(),
                    fail,
                },
                || {
                    resampler.sample(t0 + ms(25.0), t0 + ms(35.0), |_| {
                        panic!("regressed sampling must deliver nothing");
                    });
                },
            );
        });
        INSPECTED.with(|inspected| *inspected.borrow_mut() = None);
        assert_eq!(
            observed.load(Ordering::Relaxed),
            1,
            "WARN subscriber can inspect accepted future Move before failure"
        );
        if fail {
            let payload = result.expect_err("subscriber failure propagates");
            assert_eq!(
                payload.payload().downcast_ref::<&str>(),
                Some(&"sampling diagnostic failure")
            );
        } else {
            result.expect("regressed sampling inspection finds the resampler free");
        }
        let mut delivered = Vec::new();
        resampler.sample(t0 + ms(150.0), t0 + ms(160.0), |event| {
            delivered.push(event);
        });
        assert_eq!(
            delivered.len(),
            1,
            "future Move remains deliverable after diagnostic failure"
        );
        assert_eq!(event_x(&delivered[0]), Some(100.0));
    }
}

#[derive(Debug, Clone)]
enum Op {
    Down(i64),
    Move(i64, f64),
    Up(i64),
    Cancel,
    Sample(u64),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        1 => (-20_i64..200).prop_map(Op::Down),
        8 => ((-20_i64..200), -1e6..1e6_f64).prop_map(|(t, x)| Op::Move(t, x)),
        1 => (-20_i64..200).prop_map(Op::Up),
        1 => Just(Op::Cancel),
        2 => (0_u64..40).prop_map(Op::Sample),
    ]
}

fn terminal_tag(event: &PointerEvent) -> Option<(char, u64)> {
    match event {
        PointerEvent::Down(button) => Some(('d', button.sample.position.get().y.to_bits())),
        PointerEvent::Up(button) => Some(('u', button.sample.position.get().y.to_bits())),
        PointerEvent::Cancel(_) => Some(('c', 0)),
        _ => None,
    }
}

#[test]
fn resampler_keeps_terminals_in_order_with_monotonic_time() {
    let goals = Goals::new();
    let ended = goals.must("more than one contact ended");
    let made = goals.must("a move was made between two that came");
    proptest!(|(
        ops in prop::collection::vec(op(), 1..260),
        explicit_time in any::<bool>(),
    )| {
        let mut came = Vec::new();
        let t0 = origin();
        let resampler = PointerEventResampler::new(contact());
        resampler.start_tracking();
        let mut expected = Vec::new();
        let mut emitted = Vec::new();
        let mut frame = t0;
        let mut serial = 0_u32;
        let stamp = |ms_offset: i64| {
            let nanos = (1_000_i64 + ms_offset) * 1_000_000;
            let at = (t0 + Duration::from_millis(u64::try_from(1_000 + ms_offset).expect("positive")))
                .checked_sub(Duration::from_secs(1))
                .expect("the origin is a minute ahead of the process clock");
            (u64::try_from(nanos).expect("positive"), at)
        };
        for op in &ops {
            serial += 1;
            // The y coordinate tags each terminal event uniquely.
            let tag = f64::from(serial);
            let (event, at) = match *op {
                Op::Down(t) => {
                    let (ns, at) = stamp(t);
                    (with_time(make_down_event_for_id(contact(), Offset::new(0.0, tag), PointerKind::Touch).expect("finite fixture"), ns), at)
                }
                Op::Move(t, x) => {
                    came.push(x.to_bits());
                    let (ns, at) = stamp(t);
                    (with_time(make_move_event_for_id(contact(), Offset::new(x, 0.0), PointerKind::Touch).expect("finite fixture"), ns), at)
                }
                Op::Up(t) => {
                    let (ns, at) = stamp(t);
                    (with_time(make_up_event_for_id(contact(), Offset::new(0.0, tag), PointerKind::Touch).expect("finite fixture"), ns), at)
                }
                Op::Cancel => (make_cancel_event_for_id(contact(), PointerKind::Touch), t0),
                Op::Sample(step) => {
                    frame += Duration::from_millis(step);
                    resampler.sample(frame, frame + ms(16.0), |event| emitted.push(event));
                    continue;
                }
            };
            if let Some(tag) = terminal_tag(&event) {
                expected.push(tag);
            }
            if explicit_time {
                resampler.add_event_at(event, at);
            } else {
                resampler.add_event(event);
            }
        }
        resampler.stop(|event| emitted.push(event));

        let terminals: Vec<_> = emitted.iter().filter_map(terminal_tag).collect();
        prop_assert_eq!(&terminals, &expected, "every Down/Up/Cancel exactly once, in order");
        let times: Vec<_> = emitted.iter().filter_map(event_time).collect();
        prop_assert!(times.windows(2).all(|w| w[0] <= w[1]), "emitted times are monotonic: {:?}", times);
        prop_assert!(!resampler.has_pending_events());
        ended.reach_if(terminals.len() > 1);
        let is_made = |event: &PointerEvent| {
            matches!(event, PointerEvent::Move(moved)
                if !came.contains(&moved.current().position.get().x.to_bits()))
        };
        made.reach_if(emitted.iter().any(is_made));
    });
}

// ----------------------------------------------------------------------------
// Checked pan/zoom transport
// ----------------------------------------------------------------------------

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
        GestureBinding::new().handle_pointer_event_with_result(&event, &path);
    });
    assert_eq!(
        &*observed.borrow(),
        &[(1.25, 0.0)],
        "checked cumulative pinch reaches its actual target"
    );
}

#[test]
fn checked_pan_zoom_reaches_its_actual_target() {
    run_rows(
        "processing",
        &[("pinch scale", pinch_scale_is_finite_and_positive)],
    );
}
