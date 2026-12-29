//! A rotation as a unit quaternion: what is one, the matrix it is, and the way from one to another.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use flui_foundation::geometry::{Matrix4, UnitQuaternion};

/// The rotation by `angle` around `z`.
fn around_z(angle: f64) -> UnitQuaternion {
    let half = angle / 2.0;
    UnitQuaternion::try_new([0.0, 0.0, half.sin(), half.cos()]).expect("a direction")
}

fn assert_turned(rotation: UnitQuaternion, angle: f64) {
    let (matrix, expected) = (Matrix4::from(rotation), Matrix4::rotation_z(angle));
    assert!(matrix.approx_eq(&expected), "{matrix:?} is not {angle}");
}

/// Any quaternion that points somewhere is a rotation, whatever its length.
///
/// Red-check: a quaternion is kept at the length it came with
/// ```diff
/// src/geometry/unit_quaternion.rs
/// -        points.then(|| Self(parts.map(|part| part / length)))
/// +        points.then_some(Self(parts))
/// ```
///
/// Red-check: one that points nowhere is taken
/// ```diff
/// src/geometry/unit_quaternion.rs
/// -        let points = length > 1e-12 && length.is_finite();
/// +        let points = length > 0.0;
/// ```
#[test]
fn a_quaternion_that_points_somewhere_is_a_rotation() {
    for length in [1e-9, 0.5, 1.0, 1e200] {
        let rotation = UnitQuaternion::try_new([0.0, 0.0, length, length]);
        assert_turned(rotation.expect("a direction"), FRAC_PI_2);
    }
    for parts in [
        [0.0; 4],
        [1e-13, 0.0, 0.0, 0.0],
        [f64::NAN, 0.0, 0.0, 1.0],
        [0.0, f64::INFINITY, 0.0, 1.0],
        [f64::MAX; 4],
    ] {
        assert_eq!(UnitQuaternion::try_new(parts), None, "{parts:?}");
    }
    assert_eq!(Matrix4::from(UnitQuaternion::IDENTITY), Matrix4::IDENTITY);
}

/// From one rotation to another the angle goes evenly, the shorter way round, and on past both ends.
///
/// Red-check: the longer way round
/// ```diff
/// src/geometry/unit_quaternion.rs
/// -        let b = if cos < 0.0 { b.map(|v| -v) } else { b };
/// +        let b = if cos > 2.0 { b.map(|v| -v) } else { b };
/// ```
#[test]
fn a_rotation_goes_to_another_the_shorter_way() {
    let (from, to) = (around_z(0.0), around_z(FRAC_PI_2));
    let [x, y, z, w] = to.parts();
    let negative = UnitQuaternion::try_new([-x, -y, -z, -w]).expect("the same rotation");
    for to in [to, negative] {
        for (t, angle) in [
            (0.0, 0.0),
            (0.25, FRAC_PI_4 / 2.0),
            (1.0, FRAC_PI_2),
            (-1.0, -FRAC_PI_2),
            (2.0, PI),
        ] {
            assert_turned(from.slerp(to, t), angle);
        }
    }
    assert_eq!(from.slerp(from, 0.3), from);
}
