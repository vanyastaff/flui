//! `#[derive(MotionValue)]` as a downstream crate uses it.
//!
//! This lives in `tests/` (a separate crate that depends on flui-animation) so
//! the derive's `::flui_animation::MotionValue` path resolves the same way
//! it does for a real downstream user.

// Scalar round-trip assertions use exactly representable f64 values.
// Color conversion has its own representation and precision contract.

use flui_animation::__runtime::VsyncDriver;
use flui_animation::{Keyframes, Linear, MotionValue};
use flui_foundation::geometry::Lerp;
use flui_foundation::geometry::Offset;
use flui_painting::styling::Color;

#[derive(Clone, Lerp, MotionValue)]
struct Translation {
    #[motion(length)]
    x: f64,
    #[motion(length)]
    y: f64,
    #[motion(length)]
    z: f64,
}

#[derive(Clone, Lerp, MotionValue)]
struct Pair(#[motion(fraction)] f64, #[motion(fraction)] f64);

#[derive(Clone, Lerp, MotionValue)]
struct Appearance {
    position: Offset<f64>,
    color: Color,
}

#[derive(Clone, Lerp, MotionValue)]
struct NestedAppearance(Appearance, #[motion(fraction)] f64);

// The derive is written in a `macro_rules!` body and the fields and their types
// come from its caller: two hygiene contexts, which the generated `self` bridges.
macro_rules! converter {
    ($name:ident { $($field:ident : $ty:ident),* }) => {
        #[derive(Clone, Lerp, MotionValue)]
        struct $name {
            $(#[motion(fraction)] $field: $ty),*
        }
    };
}

converter!(FromAMacro { u: f64, v: f64 });

fn a_type_from_a_macro_round_trips_and_lerps() {
    let a = FromAMacro { u: 1.0, v: 2.0 };
    assert_eq!(a.to_vector(), [1.0, 2.0]);
    let mid = a.lerp_to(&FromAMacro { u: 3.0, v: 4.0 }, 0.5);
    assert_eq!((mid.u, mid.v), (2.0, 3.0));
}

fn nested_fields_keep_their_interpolation_contracts() {
    let begin = NestedAppearance(
        Appearance {
            position: Offset::ZERO,
            color: Color::rgb(255, 0, 0),
        },
        2.0,
    );
    let end = NestedAppearance(
        Appearance {
            position: Offset::new(20.0, 40.0),
            color: Color::rgba(0, 0, 255, 0),
        },
        6.0,
    );
    let middle = begin.lerp_to(&end, 0.5);
    assert_eq!(middle.0.position, Offset::new(10.0, 20.0));
    assert_eq!(middle.1, 4.0);
    assert!(
        middle.0.color.red_f32() >= 254.0 / 255.0
            && middle.0.color.green_f32() <= 1.0 / 255.0
            && middle.0.color.blue_f32() <= 1.0 / 255.0,
        "transparent blue cannot muddy the red fade: {:?}",
        middle.0.color
    );
    assert!((middle.0.color.opacity() - 0.5).abs() < 1e-6);
    let rebuilt = NestedAppearance::from_vector([2.0, -4.0, 0.0, 0.0, 0.0, 0.0, 0.75]);
    assert_eq!(rebuilt.0.position, Offset::new(2.0, -4.0));
    assert_eq!(rebuilt.0.color, Color::TRANSPARENT);
    assert_eq!(rebuilt.1, 0.75);
}

fn nested_values_retarget_on_one_registered_motion() {
    use flui_animation::{AnimatedValue, MotionClock, MotionSpec, SharedCurve};
    use std::time::Duration;

    let driver = VsyncDriver::new();
    let vsync = driver.vsync().clone();
    let mut clock = MotionClock::new();
    let mut owner = AnimatedValue::try_new(
        NestedAppearance(
            Appearance {
                position: Offset::ZERO,
                color: Color::rgb(255, 0, 0),
            },
            0.0,
        ),
        MotionSpec::Curve {
            duration: Duration::from_secs(1),
            curve: SharedCurve::new(Linear),
        },
        Some(&vsync),
    )
    .expect("finite nested value");
    let first = owner
        .animate_to(NestedAppearance(
            Appearance {
                position: Offset::new(20.0, 40.0),
                color: Color::rgba(0, 0, 255, 0),
            },
            1.0,
        ))
        .expect("first nested motion");
    driver.tick_all(&clock.frame(Duration::ZERO));
    driver.tick_all(&clock.frame(Duration::from_millis(500)));
    let seam = (owner.value(), owner.velocity());
    assert!(seam.0.0.position.dx > 0.0 && seam.0.0.position.dy > 0.0);
    assert!(seam.0.0.color.red_f32() >= 253.0 / 255.0 && seam.0.0.color.blue_f32() <= 2.0 / 255.0);
    assert!(seam.0.0.color.opacity() > 0.0 && seam.0.0.color.opacity() < 1.0);
    let second = owner
        .animate_to(NestedAppearance(
            Appearance {
                position: Offset::new(-20.0, -40.0),
                color: Color::rgb(0, 255, 0),
            },
            2.0,
        ))
        .expect("nested interruption");
    assert!(first.is_canceled() && second.is_pending());
    assert_eq!(owner.value().0.position, seam.0.0.position);
    assert_eq!(owner.value().0.color, seam.0.0.color);
    assert_eq!(owner.velocity(), seam.1);
    // A one-microsecond difference isolates the inherited derivative from
    // the new segment's acceleration toward its opposite target.
    driver.tick_all(&clock.frame(Duration::from_micros(500_001)));
    let next = owner.value();
    for (delta, velocity) in [
        (next.0.position.dx - seam.0.0.position.dx, seam.1[0]),
        (next.0.position.dy - seam.0.0.position.dy, seam.1[1]),
    ] {
        assert!(
            (delta / 1e-6 - velocity).abs() < 0.001,
            "incoming velocity {velocity}, next finite difference {}",
            delta / 1e-6
        );
    }
    driver.tick_all(&clock.frame(Duration::from_secs(10)));
    assert!(second.is_complete());
    let settled = owner.value();
    assert_eq!(settled.0.position, Offset::new(-20.0, -40.0));
    assert_eq!(settled.0.color, Color::rgb(0, 255, 0));
    assert_eq!(settled.1, 2.0);
}

fn nested_springs_keep_each_fields_rest_units() {
    use flui_animation::{AnimatedValue, MotionClock, MotionSpec, SpringDescription};
    use std::time::Duration;

    let driver = VsyncDriver::new();
    let registry = driver.vsync().clone();
    let mut clock = MotionClock::new();
    let motion = MotionSpec::Spring(
        SpringDescription::with_damping_ratio(1.0, 100.0, 1.0).expect("admitted spring"),
    );
    let mut owner = AnimatedValue::try_new(
        NestedAppearance(
            Appearance {
                position: Offset::ZERO,
                color: Color::BLACK,
            },
            0.0,
        ),
        motion.clone(),
        Some(&registry),
    )
    .expect("finite nested value");
    let goal = Offset::new(100.0, -100.0);
    let mut geometry =
        AnimatedValue::try_new(Offset::ZERO, motion, Some(&registry)).expect("finite geometry");
    let geometry_run = geometry.animate_to(goal).expect("finite geometry goal");
    let run = owner
        .animate_to(NestedAppearance(
            Appearance {
                position: goal,
                color: Color::BLACK,
            },
            0.005,
        ))
        .expect("finite target");
    driver.tick_all(&clock.frame(Duration::ZERO));
    for millis in (10..=5000).step_by(10) {
        driver.tick_all(&clock.frame(Duration::from_millis(millis)));
        if geometry_run.is_complete() {
            assert!(
                run.is_complete(),
                "nested geometry retains the field's threshold rather than the scalar threshold"
            );
            assert_eq!(owner.value().0.position, goal);
            assert_eq!(owner.value().1, 0.005);
            assert_eq!(owner.velocity(), [0.0; 7]);
            return;
        }
    }
    panic!("nested geometry must settle in the observed interval");
}

fn named_struct_round_trips_through_vector() {
    let t = Translation {
        x: 1.0,
        y: 2.0,
        z: 3.0,
    };
    assert_eq!(t.to_vector(), [1.0, 2.0, 3.0]);

    let back = Translation::from_vector([4.0, 5.0, 6.0]);
    assert_eq!((back.x, back.y, back.z), (4.0, 5.0, 6.0));
}

fn derived_lerp_is_componentwise() {
    let a = Translation {
        x: 0.0,
        y: 10.0,
        z: -4.0,
    };
    let b = Translation {
        x: 2.0,
        y: 20.0,
        z: 4.0,
    };
    let mid = a.lerp_to(&b, 0.5);
    assert_eq!((mid.x, mid.y, mid.z), (1.0, 15.0, 0.0));
    let past = Pair(0.0, 1.0).lerp_to(&Pair(1.0, 3.0), 1.5);
    assert_eq!((past.0, past.1), (1.5, 4.0), "extrapolates past 1");
}

fn derived_type_is_a_keyframe_value() {
    let ms = std::time::Duration::from_millis;
    let track = Keyframes::builder(Pair(0.0, 0.0), ms(100))
        .to(Pair(10.0, -10.0), ms(100), Linear)
        .build()
        .expect("fits");
    let half = track.value_at(ms(50));
    assert_eq!((half.0, half.1), (5.0, -5.0));
}

/// A step value: it interpolates by holding its start until the end, its own
/// rule, and still derives its motion vector.
#[derive(Clone, Debug, PartialEq, MotionValue)]
struct Step(#[motion(fraction)] f64);

impl Lerp for Step {
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        if t < 1.0 { self.clone() } else { other.clone() }
    }
}

/// A generic struct interpolates whenever its fields do.
#[derive(Clone, Debug, PartialEq, Lerp)]
struct Span<T> {
    start: T,
    end: T,
}

fn a_value_with_its_own_interpolation_derives_only_its_vector() {
    assert_eq!(Step(1.0).to_vector(), [1.0]);
    assert_eq!(Step::from_vector([3.0]), Step(3.0));
    assert_eq!(
        Step(1.0).lerp_to(&Step(3.0), 0.5),
        Step(1.0),
        "its own rule"
    );
    assert_eq!(Step(1.0).lerp_to(&Step(3.0), 1.0), Step(3.0));
}

fn a_generic_struct_derives_lerp_over_its_fields() {
    let from = Span {
        start: Offset::new(0.0, 0.0),
        end: Offset::new(0.0, 2.0),
    };
    let to = Span {
        start: Offset::new(4.0, 0.0),
        end: Offset::new(2.0, 6.0),
    };
    assert_eq!(
        from.lerp_to(&to, 0.5),
        Span {
            start: Offset::new(2.0, 0.0),
            end: Offset::new(1.0, 4.0)
        }
    );
}
#[test]
fn motion_value_derive_contract() {
    crate::run_table(&[
        (
            "nested spring rest units",
            nested_springs_keep_each_fields_rest_units,
        ),
        ("finite extreme lerp", derived_extreme_lerp),
        ("vector round trip", named_struct_round_trips_through_vector),
        ("componentwise lerp", derived_lerp_is_componentwise),
        ("keyframe value", derived_type_is_a_keyframe_value),
        (
            "its own interpolation",
            a_value_with_its_own_interpolation_derives_only_its_vector,
        ),
        (
            "generic lerp",
            a_generic_struct_derives_lerp_over_its_fields,
        ),
        (
            "a type from a macro",
            a_type_from_a_macro_round_trips_and_lerps,
        ),
        (
            "nested interpolation",
            nested_fields_keep_their_interpolation_contracts,
        ),
        (
            "nested registered motion",
            nested_values_retarget_on_one_registered_motion,
        ),
    ]);
}

fn derived_extreme_lerp() {
    use flui_foundation::geometry::MaybeLerp;
    let a = Translation {
        x: 1e308,
        y: -0.0,
        z: 2.0,
    };
    let b = Translation {
        x: -1e308,
        y: 0.0,
        z: 4.0,
    };
    let p = Pair(1e308, -0.0);
    let q = Pair(-1e308, 0.0);
    for (t, expected) in [(0.0, 1e308), (0.25, 5e307), (0.5, 0.0), (1.0, -1e308)] {
        assert_eq!(a.lerp_to(&b, t).x, expected);
        assert_eq!(p.lerp_to(&q, t).0, expected);
        assert_eq!(Pair::maybe_lerp(&p, &q, t).expect("compatible").0, expected);
    }
    assert_eq!(a.lerp_to(&b, 0.0).y.to_bits(), (-0.0_f64).to_bits());
    assert!(p.lerp_to(&q, f64::NAN).0.is_nan());
}
