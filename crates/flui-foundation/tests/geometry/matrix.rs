//! Finite matrix admission for geometry optimizations.
use flui_foundation::geometry::{Matrix4, Transform};

fn finite_boundary_is_inclusive() {
    let mut matrix = Matrix4::identity();
    matrix.m[12] = 0.125;
    assert!(matrix.is_identity_with_epsilon(0.125));
    assert!(matrix.approx_eq_eps(&Matrix4::identity(), 0.125));
    assert!(!matrix.is_identity_with_epsilon(0.0625));
    assert!(!matrix.approx_eq_eps(&Matrix4::identity(), 0.0625));
}
fn zero_tolerance_accepts_exact_identity() {
    let identity = Matrix4::identity();
    assert!(identity.is_identity_with_epsilon(0.0));
    assert!(identity.approx_eq_eps(&identity, 0.0));
}
fn negative_tolerance_is_refused() {
    refused_tolerance(-1.0);
}
fn nan_tolerance_is_refused() {
    refused_tolerance(f64::NAN);
}
fn infinite_tolerance_is_refused() {
    refused_tolerance(f64::INFINITY);
}
fn refused_tolerance(epsilon: f64) {
    let identity = Matrix4::identity();
    assert!(!identity.is_identity_with_epsilon(epsilon));
    assert!(!identity.approx_eq_eps(&identity, epsilon));
}
fn nan_matrix_is_not_discarded_as_identity() {
    let mut matrix = Matrix4::identity();
    matrix.m[12] = f64::NAN;
    assert!(!matrix.is_identity());
    assert!(!matrix.approx_eq(&Matrix4::identity()));
    assert!(!matrix.approx_eq(&matrix));
    let converted: Matrix4 = Transform::from(matrix).into();
    assert!(
        converted.m[12].is_nan(),
        "conversion discarded the admitted matrix"
    );
}
fn infinite_matrix_is_refused() {
    let mut matrix = Matrix4::identity();
    matrix.m[12] = f64::INFINITY;
    assert!(!matrix.is_identity());
    assert!(!matrix.approx_eq(&Matrix4::identity()));
    assert!(!matrix.approx_eq(&matrix));
}

fn checked_projection_preserves_the_local_plane_and_finite_extremes() {
    let mut tiny_homogeneous = Matrix4::identity();
    for entry in &mut tiny_homogeneous.m {
        *entry *= 1e-300;
    }
    let mut huge_homogeneous = Matrix4::identity();
    for entry in &mut huge_homogeneous.m {
        *entry *= 1e300;
    }
    for (label, matrix, point, expected) in [
        (
            "translation",
            Matrix4::translation(3.0, 5.0, 2.0),
            (5.0, 7.0),
            (8.0, 12.0),
        ),
        (
            "tilted source plane",
            Matrix4::rotation_x(std::f64::consts::FRAC_PI_3),
            (5.0, 8.0),
            (5.0, 4.0),
        ),
        (
            "tiny positive homogeneous scale",
            tiny_homogeneous,
            (5.0, 7.0),
            (5.0, 7.0),
        ),
        (
            "finite quotient after product overflow",
            huge_homogeneous,
            (f64::MAX, 7.0),
            (f64::MAX, 7.0),
        ),
    ] {
        let (x, y) = matrix.project_plane_point(point.0, point.1).expect(label);
        assert!(
            (x - expected.0).abs() <= expected.0.abs().max(1.0) * 1e-14,
            "{label}: {x}"
        );
        assert!(
            (y - expected.1).abs() <= expected.1.abs().max(1.0) * 1e-14,
            "{label}: {y}"
        );
    }
    let mut behind = Matrix4::identity();
    behind.m[15] = -1.0;
    let mut horizon = Matrix4::identity();
    horizon.m[3] = -1.0;
    for matrix in [behind, horizon, Matrix4::translation(f64::NAN, 0.0, 0.0)] {
        assert_eq!(
            matrix.project_plane_point(1.0, 0.0),
            None,
            "unstable screen coordinates are refused"
        );
    }
}
/// A perspective row is read exactly from a finite matrix's `w` row
/// (ADR-0465 §1): its x or y entry not zero, or its constant not positive.
#[test]
fn has_perspective_row_reads_the_w_row_of_a_finite_matrix() {
    let with = |index: usize, value: f64| {
        let mut matrix = Matrix4::identity();
        matrix.m[index] = value;
        matrix
    };
    let mut camera = Matrix4::identity();
    camera.m[11] = -1.0 / 800.0;
    let turned = camera * Matrix4::rotation_y(55.0_f64.to_radians());
    let mut residue = Matrix4::identity();
    residue.m[3] = 1e-17;
    for (name, matrix, perspective) in [
        ("identity", Matrix4::identity(), false),
        ("w constant 2", with(15, 2.0), false),
        ("w constant 0", with(15, 0.0), true),
        ("w constant -1", with(15, -1.0), true),
        ("w row reads x by 1e-17", residue, true),
        ("w row reads y", with(7, 0.001), true),
        ("camera over an unturned plane (m[11])", camera, false),
        (
            "turn about Y without a camera",
            Matrix4::rotation_y(1.0),
            false,
        ),
        ("camera over a turn about Y", turned, true),
        ("NaN in the w row", with(3, f64::NAN), false),
        ("infinite translation", with(12, f64::INFINITY), false),
    ] {
        assert_eq!(matrix.has_perspective_row(), perspective, "{name}");
    }
}

/// A flattened matrix maps the plane as the matrix does and holds no depth, so
/// a chain of them is the chain of layers the renderer draws (ADR-0437); one
/// with a value that is not finite is answered as it is.
#[test]
fn flattened_maps_the_plane_as_the_matrix_does_and_drops_its_depth() {
    let quarter = std::f64::consts::FRAC_PI_4;
    let mut doubled = Matrix4::translation(3.0, 4.0, 5.0) * Matrix4::rotation_z(0.3);
    for entry in &mut doubled.m {
        *entry *= 2.0;
    }
    let mut camera = Matrix4::identity();
    camera.m[11] = -1.0 / 800.0;
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    for (name, matrix) in [
        ("identity", Matrix4::identity()),
        (
            "translation with a depth",
            Matrix4::translation(3.0, 4.0, 5.0),
        ),
        ("turn about Y", Matrix4::rotation_y(quarter)),
        ("turn about X", Matrix4::rotation_x(quarter)),
        ("common scale of 2", doubled),
        ("camera over a turn", camera * Matrix4::rotation_y(quarter)),
    ] {
        let flat = matrix.flattened();
        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (-7.0, 25.0)] {
            let before = matrix.project_plane_point(x, y).expect("before the eye");
            let after = flat.project_plane_point(x, y).expect("before the eye");
            assert!(
                near(before.0, after.0) && near(before.1, after.1),
                "{name}: ({x}, {y}) lands at {before:?}, flattened at {after:?}"
            );
        }
        let m = flat.m;
        assert_eq!(
            [m[2], m[6], m[8], m[9], m[10], m[11], m[14]],
            [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            "{name}"
        );
        assert_eq!(flat.flattened(), flat, "{name}: flattened again");
    }

    assert_eq!(
        doubled.flattened().m[15],
        1.0,
        "a common scale is divided out"
    );
    assert_eq!(
        Matrix4::translation(3.0, 4.0, 5.0)
            .flattened()
            .as_translation(),
        Some((3.0, 4.0))
    );
    let turn = Matrix4::rotation_y(quarter).flattened();
    let (x, _) = (turn * turn).transform_point(100.0, 0.0);
    assert!(near(x, 50.0), "two turns of 45° halve a width: {x}");

    let infinite = Matrix4::translation(f64::INFINITY, 0.0, 5.0);
    assert_eq!(infinite.flattened(), infinite);

    let mut far = Matrix4::translation(20.0, 0.0, 0.0);
    far.m[15] = 1e-307;
    assert_eq!(
        far.flattened(),
        far,
        "a constant whose quotient has no finite value stays beside what it divides"
    );
}

#[test]
fn matrix_tolerance_requires_finite_values() {
    crate::run_table(&[
        ("inclusive finite boundary", finite_boundary_is_inclusive),
        (
            "exact zero tolerance",
            zero_tolerance_accepts_exact_identity,
        ),
        ("negative tolerance", negative_tolerance_is_refused),
        ("nan tolerance", nan_tolerance_is_refused),
        ("infinite tolerance", infinite_tolerance_is_refused),
        (
            "nan matrix preserved",
            nan_matrix_is_not_discarded_as_identity,
        ),
        ("infinite matrix refused", infinite_matrix_is_refused),
        (
            "checked plane projection",
            checked_projection_preserves_the_local_plane_and_finite_extremes,
        ),
    ]);
}

fn assert_inverse_coordinates(matrix: Matrix4, transformed: (f64, f64)) {
    assert!(matrix.is_invertible());
    let inverse = matrix.try_inverse().expect("finite inverse is admitted");
    let point = inverse.transform_point(transformed.0, transformed.1);
    assert!((point.0 - 5.0).abs() < 1e-10 && (point.1 - 7.0).abs() < 1e-10);
    let mut in_place = matrix;
    assert!(in_place.invert());
    let point = in_place.transform_point(transformed.0, transformed.1);
    assert!((point.0 - 5.0).abs() < 1e-10 && (point.1 - 7.0).abs() < 1e-10);
}

fn tiny_scale_keeps_its_finite_inverse() {
    assert_inverse_coordinates(Matrix4::scaling(1e-9, 1e-9, 1.0), (5e-9, 7e-9));
}

fn ordinary_composed_inverse_keeps_coordinates() {
    assert_inverse_coordinates(
        Matrix4::translation(3.0, 5.0, 0.0) * Matrix4::scaling(2.0, 3.0, 1.0),
        (13.0, 26.0),
    );
}

fn assert_inverse_refused(matrix: Matrix4) {
    assert!(!matrix.is_invertible());
    assert!(matrix.try_inverse().is_none());
    let original = matrix.m.map(f64::to_bits);
    let mut in_place = matrix;
    assert!(!in_place.invert());
    assert_eq!(
        in_place.m.map(f64::to_bits),
        original,
        "refusal preserves input coordinates"
    );
}

fn singular_scale_refuses_inversion() {
    assert_inverse_refused(Matrix4::scaling(0.0, 1.0, 1.0));
}

fn nan_input_refuses_inversion() {
    assert_inverse_refused(Matrix4::translation(f64::NAN, 0.0, 0.0));
}

fn infinite_input_refuses_inversion() {
    assert_inverse_refused(Matrix4::scaling(f64::INFINITY, 1.0, 1.0));
}

fn negative_infinite_input_refuses_inversion() {
    assert_inverse_refused(Matrix4::scaling(f64::NEG_INFINITY, 1.0, 1.0));
}

fn overflowing_inverse_refuses_inversion() {
    assert_inverse_refused(Matrix4::scaling(f64::from_bits(1), 1.0, 1.0));
}

fn overflowing_computed_determinant_refuses_inversion() {
    let mut matrix = Matrix4::scaling(1e100, 1e100, 1e100);
    matrix.m[15] = 1e100;
    assert_inverse_refused(matrix);
}

fn underflowing_computed_determinant_refuses_inversion() {
    assert_inverse_refused(Matrix4::scaling(1e-200, 1e-200, 1.0));
}

#[test]
fn matrix_inverse_requires_a_finite_computed_result() {
    crate::run_table(&[
        (
            "tiny_scale_keeps_its_finite_inverse",
            tiny_scale_keeps_its_finite_inverse,
        ),
        (
            "ordinary_composed_inverse_keeps_coordinates",
            ordinary_composed_inverse_keeps_coordinates,
        ),
        (
            "singular_scale_refuses_inversion",
            singular_scale_refuses_inversion,
        ),
        ("nan_input_refuses_inversion", nan_input_refuses_inversion),
        (
            "infinite_input_refuses_inversion",
            infinite_input_refuses_inversion,
        ),
        (
            "negative_infinite_input_refuses_inversion",
            negative_infinite_input_refuses_inversion,
        ),
        (
            "overflowing_inverse_refuses_inversion",
            overflowing_inverse_refuses_inversion,
        ),
        (
            "overflowing_computed_determinant_refuses_inversion",
            overflowing_computed_determinant_refuses_inversion,
        ),
        (
            "underflowing_computed_determinant_refuses_inversion",
            underflowing_computed_determinant_refuses_inversion,
        ),
    ]);
}

/// The points of the plane one device pixel shows lie as far apart as
/// `pixel_reach` answers and no farther: the corners of the pixel, taken back
/// through the inverse, reach that far. Where nothing bounds them, or the plane
/// has no area left, there is no answer.
#[test]
fn a_pixel_reaches_as_far_as_its_corners_do_through_the_inverse() {
    let turn = Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
    for (name, matrix) in [
        ("identity", Matrix4::identity()),
        ("a move", Matrix4::translation(30.0, -4.0, 5.0)),
        ("a scale", Matrix4::scaling(0.5, -4.0, 1.0)),
        ("a turn", turn),
        (
            "a turn of a stretch",
            turn * Matrix4::scaling(10.0, 0.3, 1.0),
        ),
        (
            "a stretch of a turn",
            Matrix4::scaling(10.0, 0.3, 1.0) * turn,
        ),
        ("a shear", Matrix4::skew_2d(0.6, 0.0)),
        (
            "a turn out of the plane",
            Matrix4::rotation_y(1.0).flattened(),
        ),
    ] {
        let inverse = matrix.try_inverse().expect("a map of full rank");
        let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
            .map(|(x, y)| inverse.transform_point(x, y));
        let across = |of: fn(&(f64, f64)) -> f64| {
            let (least, most) = corners
                .iter()
                .map(of)
                .fold((f64::MAX, f64::MIN), |(least, most), at| {
                    (least.min(at), most.max(at))
                });
            most - least
        };
        let (x, y) = matrix.pixel_reach().expect("a map of full rank");
        assert!(
            (x - across(|at| at.0)).abs() < 1e-9 && (y - across(|at| at.1)).abs() < 1e-9,
            "{name}: ({x}, {y}), and the corners lie {corners:?}"
        );
    }

    let mut doubled = Matrix4::scaling(2.0, 2.0, 2.0);
    doubled.m[15] = 2.0;
    assert_eq!(
        doubled.pixel_reach(),
        None,
        "a common scale is not divided out"
    );
    assert_eq!(doubled.flattened().pixel_reach(), Some((1.0, 1.0)));
    let mut perspective = Matrix4::identity();
    perspective.m[3] = 0.001;
    for (name, matrix) in [
        ("a perspective", perspective),
        ("a plane seen edge-on", Matrix4::scaling(0.0, 1.0, 1.0)),
        (
            "a scale past the largest `f64`",
            Matrix4::scaling(1e200, 1e200, 1.0),
        ),
        ("not a number", Matrix4::scaling(f64::NAN, 1.0, 1.0)),
    ] {
        assert_eq!(matrix.pixel_reach(), None, "{name}");
    }
}

/// A quarter turn is exact: a reader asking `m00 == 0.0` for a turned grid finds it, and it turns
/// the way `rotation_z` does.
#[test]
fn a_quarter_turn_has_only_zeros_and_ones() {
    for turns in -5..=8 {
        let exact = Matrix4::quarter_turns(turns);
        let near = Matrix4::rotation_z(std::f64::consts::FRAC_PI_2 * f64::from(turns));
        for (exact, near) in exact
            .to_col_major_array()
            .iter()
            .zip(near.to_col_major_array())
        {
            assert!([-1.0, 0.0, 1.0].contains(exact), "{turns} turns: {exact}");
            assert!(
                (exact - near).abs() < 1e-12,
                "{turns} turns: {exact} for {near}"
            );
        }
    }
}
