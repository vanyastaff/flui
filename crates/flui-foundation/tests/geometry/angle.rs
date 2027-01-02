//! `Angle`: numeric interpolation keeps whole turns; `nearest_equivalent` picks the
//! representative within half a turn of a reference.

use flui_foundation::geometry::{Angle, Lerp, QuarterTurns};

fn assert_degrees(actual: Angle, expected: f64, what: &str) {
    assert!(
        (actual.degrees() - expected).abs() < 1e-9,
        "{what}: {}°, expected {expected}°",
        actual.degrees()
    );
}

#[test]
fn three_quarters_back_is_a_quarter_forward() {
    let shorter = Angle::from_degrees(270.0).nearest_equivalent(Angle::ZERO);
    assert_degrees(shorter, -90.0, "270° from 0°");
}

#[test]
fn crossing_zero_continues_past_a_full_turn() {
    let shorter = Angle::from_degrees(10.0).nearest_equivalent(Angle::from_degrees(350.0));
    assert_degrees(shorter, 370.0, "10° from 350°");
}

#[test]
fn an_exact_half_turn_resolves_toward_increasing_angle() {
    let reference = Angle::from_radians(-0.001);
    let target = Angle::from_radians(reference.radians() + std::f64::consts::PI);
    assert_eq!(target.nearest_equivalent(reference), target);
    let half = Angle::from_turns(0.5);
    assert_eq!(half.nearest_equivalent(Angle::ZERO), half);
    let back = Angle::from_turns(-0.5).nearest_equivalent(Angle::ZERO);
    assert_eq!(back, half, "-½ turn from 0 resolves to +½");
}

#[test]
fn whole_turns_are_dropped() {
    let shorter = Angle::from_degrees(750.0).nearest_equivalent(Angle::ZERO);
    assert_degrees(shorter, 30.0, "750° from 0°");
}

#[test]
fn nan_stays_nan() {
    assert!(
        Angle::from_radians(f64::NAN)
            .nearest_equivalent(Angle::ZERO)
            .radians()
            .is_nan()
    );
    assert!(
        Angle::ZERO
            .nearest_equivalent(Angle::from_radians(f64::NAN))
            .radians()
            .is_nan()
    );
}

#[test]
fn opposite_extreme_angles_stay_finite() {
    let reference = Angle::from_radians(-f64::MAX);
    let result = Angle::from_radians(f64::MAX).nearest_equivalent(reference);
    assert!(result.radians().is_finite(), "{result:?}");
    // Within half a turn of the reference, which is all f64 can resolve at MAX.
    assert_eq!(result.radians(), reference.radians());
}

#[test]
fn numeric_interpolation_keeps_whole_turns() {
    // CSS Transforms 1 §10: rotate(45deg) -> rotate(1215deg) spins 3.25 turns.
    let begin = Angle::from_degrees(45.0);
    let end = Angle::from_degrees(1215.0);
    assert_degrees(begin.lerp_to(&end, 0.5), 630.0, "midpoint");
    assert_degrees(begin.lerp_to(&end, 1.5), 1800.0, "extrapolated");
}

#[test]
fn quarter_turns_convert_exactly() {
    assert_eq!(Angle::from(QuarterTurns::Two), Angle::from_turns(0.5));
    assert_degrees(Angle::from(QuarterTurns::Three), 270.0, "three quarters");
}

#[test]
fn quarter_turns_from_int_normalises_in_const() {
    const TURNS: [QuarterTurns; 6] = [
        QuarterTurns::from_int(-5),
        QuarterTurns::from_int(-1),
        QuarterTurns::from_int(0),
        QuarterTurns::from_int(1),
        QuarterTurns::from_int(2),
        QuarterTurns::from_int(7),
    ];
    assert_eq!(
        TURNS,
        [
            QuarterTurns::Three,
            QuarterTurns::Three,
            QuarterTurns::Zero,
            QuarterTurns::One,
            QuarterTurns::Two,
            QuarterTurns::Three,
        ]
    );
}
