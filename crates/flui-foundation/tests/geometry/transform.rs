//! Public transform decomposition at finite numerical extremes.

use flui_foundation::geometry::{Matrix4, Transform};

fn scales(x: f64, y: f64, expected_y: f64) {
    let (tx, ty, rotation, sx, sy) = Transform::scale_xy(x, y).decompose();
    assert_eq!((tx, ty, rotation), (0.0, 0.0, 0.0));
    assert_eq!(sx, x, "first scale");
    assert_eq!(sy, expected_y, "second scale");
}
#[test]
fn three_four_five_columns() {
    scales(3.0, 4.0, 4.0);
}
#[test]
fn mirrored_columns() {
    scales(3.0, -4.0, -4.0);
}
#[test]
fn columns_near_1e200() {
    scales(1e200, 2e200, 2e200);
}
#[test]
fn mirrored_columns_near_1e200() {
    scales(1e200, -2e200, -2e200);
}
#[test]
fn columns_near_1e_minus_200() {
    scales(1e-200, 2e-200, 2e-200);
}
#[test]
fn degenerate_first_column() {
    scales(0.0, 1e200, 1e200);
}
fn anisotropic_shear(sign: f64) {
    let mut matrix = Matrix4::identity();
    matrix.m[0] = sign * 1e-200;
    matrix.m[1] = 1e150;
    matrix.m[4] = 0.0;
    matrix.m[5] = 1e150;
    let (_, _, _, sx, sy) = Transform::from_matrix(matrix).decompose();
    assert_eq!(sx, 1e150);
    assert!(
        (sy / (sign * 1e-200) - 1.0).abs() < 1e-15,
        "signed scale {sy}"
    );
}
#[test]
fn anisotropic_shear_preserves_small_scale() {
    anisotropic_shear(1.0);
}
#[test]
fn anisotropic_shear_preserves_small_reflection() {
    anisotropic_shear(-1.0);
}
#[test]
fn determinant_underflow_preserves_reflection() {
    let (_, _, _, sx, sy) = Transform::scale_xy(1e-10, -1e-320).decompose();
    assert_eq!(sx, 1e-10);
    assert_eq!(sy, -1e-320);
}
#[test]
fn rotation_by_45_degrees() {
    let (_, _, rotation, sx, sy) = Transform::rotate(std::f64::consts::FRAC_PI_4).decompose();
    assert!((rotation - std::f64::consts::FRAC_PI_4).abs() < 1e-15);
    assert!((sx - 1.0).abs() < 1e-15);
    assert!((sy - 1.0).abs() < 1e-15);
}

fn assert_point(matrix: Matrix4, input: (f64, f64), expected: (f64, f64)) {
    let actual = matrix.transform_point(input.0, input.1);
    assert!(
        (actual.0 - expected.0).abs() < 1e-12,
        "x: {actual:?} != {expected:?}"
    );
    assert!(
        (actual.1 - expected.1).abs() < 1e-12,
        "y: {actual:?} != {expected:?}"
    );
}
#[test]
fn horizontal_shear() {
    assert_point(
        Transform::skew(0.2, 0.0).into(),
        (2.0, 3.0),
        (2.0 + 3.0 * 0.2_f64.tan(), 3.0),
    );
}
#[test]
fn vertical_shear() {
    assert_point(
        Transform::skew(0.0, 0.3).into(),
        (2.0, 3.0),
        (2.0, 3.0 + 2.0 * 0.3_f64.tan()),
    );
}
#[test]
fn two_axis_shear_inverse() {
    let forward = Transform::skew(0.2, 0.3);
    let inverse = forward.inverse().expect("finite shear is invertible");
    assert_point(forward.then(inverse).into(), (2.0, 3.0), (2.0, 3.0));
}
#[test]
fn then_applies_translation_before_scale() {
    assert_point(
        Transform::translate(10.0, 5.0)
            .then(Transform::scale(2.0))
            .into(),
        (2.0, 3.0),
        (24.0, 16.0),
    );
}
#[test]
fn nested_compositions_keep_application_order() {
    let first = Transform::translate(10.0, 5.0).then(Transform::scale(2.0));
    let second = Transform::translate(-4.0, 3.0).then(Transform::scale_xy(3.0, 4.0));
    assert_point(first.then(second).into(), (2.0, 3.0), (60.0, 76.0));
}

fn assert_inverse_point(forward: Transform, input: (f64, f64), expected: (f64, f64)) {
    let inverse = forward
        .inverse()
        .expect("finite analytical inverse is admitted");
    assert_point(inverse.into(), input, expected);
}

fn assert_inverse_refusal(forward: Transform) {
    assert!(
        forward.inverse().is_none(),
        "invalid inverse admitted for {forward:?}"
    );
    // Refusal does not compromise a subsequent ordinary geometry operation.
    assert_inverse_point(Transform::translate(3.0, 5.0), (8.0, 12.0), (5.0, 7.0));
}

#[test]
fn tiny_uniform_scale_has_finite_analytical_inverse() {
    assert_inverse_point(Transform::scale(1e-20), (5e-20, 7e-20), (5.0, 7.0));
}

#[test]
fn tiny_axis_scale_has_finite_analytical_inverse() {
    assert_inverse_point(Transform::scale_xy(1e-20, -2.0), (5e-20, -14.0), (5.0, 7.0));
}

#[test]
fn large_scale_keeps_finite_analytical_inverse() {
    assert_inverse_point(Transform::scale(f64::MAX), (f64::MAX, f64::MAX), (1.0, 1.0));
}

#[test]
fn finite_translation_keeps_inverse_coordinates() {
    assert_inverse_point(Transform::translate(3.0, 5.0), (8.0, 12.0), (5.0, 7.0));
}

#[test]
fn finite_rotation_keeps_inverse_coordinates() {
    assert_inverse_point(
        Transform::rotate(std::f64::consts::FRAC_PI_2),
        (-7.0, 5.0),
        (5.0, 7.0),
    );
}

#[test]
fn zero_uniform_scale_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale(0.0));
}

#[test]
fn zero_axis_scale_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale_xy(1.0, 0.0));
}

#[test]
fn overflowing_uniform_reciprocal_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale(f64::from_bits(1)));
}

#[test]
fn overflowing_axis_reciprocal_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale_xy(f64::from_bits(1), 1.0));
}

#[test]
fn nan_uniform_scale_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale(f64::NAN));
}

#[test]
fn infinite_uniform_scale_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale(f64::INFINITY));
}

#[test]
fn negative_infinite_x_scale_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale_xy(f64::NEG_INFINITY, 1.0));
}

#[test]
fn nan_y_scale_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::scale_xy(1.0, f64::NAN));
}

#[test]
fn nan_x_translation_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::translate(f64::NAN, 1.0));
}

#[test]
fn infinite_y_translation_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::translate(1.0, f64::INFINITY));
}

#[test]
fn nan_rotation_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::rotate(f64::NAN));
}

#[test]
fn negative_infinite_rotation_refuses_analytical_inverse() {
    assert_inverse_refusal(Transform::rotate(f64::NEG_INFINITY));
}
