//! What a 4x4 transform does to the plane a 2D subtree draws in (ADR-0437).
//!
//! The subtree lies on its `z = 0` plane, so only the matrix's x, y and
//! translation columns and its x, y and `w` rows reach it; the z column and the
//! z row move points off the plane and are dropped, as CSS's flat
//! `transform-style` and `Matrix4::project_plane_point` drop them. What is left
//! is a 3x3 map of the plane: affine when the `w` row takes nothing from x or y
//! and its constant is positive, projective otherwise.

use flui_foundation::geometry::Matrix4;

/// The map of the `z = 0` plane a transform states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PlaneMap {
    /// An affine map, as a planar `Matrix4` (z column and z row the identity,
    /// `w = 1`) that the 2D pipelines draw through. A matrix with a value that
    /// is not finite is passed on whole, for validation to refuse as before.
    Affine(Matrix4),
    /// A map with a perspective row, from the layer's plane to its parent's
    /// plane in homogeneous coordinates: its third row is the camera depth `w`.
    Projective(glam::DMat3),
}

impl PlaneMap {
    /// The map `matrix` (column-major, `m[col * 4 + row]`) makes of the plane.
    pub(crate) fn of(matrix: &Matrix4) -> Self {
        let m = &matrix.m;
        if !matrix.has_perspective_row() {
            if m.iter().any(|value| !value.is_finite()) {
                return Self::Affine(*matrix);
            }
            let planar = [m[2], m[6], m[8], m[9], m[11], m[14]]
                .iter()
                .all(|&value| value == 0.0)
                && m[10] == 1.0
                && m[15] == 1.0;
            if planar {
                return Self::Affine(*matrix);
            }
            let w = m[15];
            return Self::Affine(Matrix4 {
                m: [
                    m[0] / w,
                    m[1] / w,
                    0.0,
                    0.0,
                    m[4] / w,
                    m[5] / w,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                    m[12] / w,
                    m[13] / w,
                    0.0,
                    1.0,
                ],
            });
        }
        Self::Projective(glam::DMat3::from_cols(
            glam::DVec3::new(m[0], m[1], m[3]),
            glam::DVec3::new(m[4], m[5], m[7]),
            glam::DVec3::new(m[12], m[13], m[15]),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_planar_matrix_passes_unchanged() {
        let matrix = Matrix4::translation(3.0, 4.0, 0.0) * Matrix4::rotation_z(0.3);
        assert_eq!(PlaneMap::of(&matrix), PlaneMap::Affine(matrix));
    }

    #[test]
    fn a_turn_about_x_without_a_camera_flattens_to_its_cosine() {
        let matrix = Matrix4::rotation_x(60.0_f64.to_radians());
        let PlaneMap::Affine(flat) = PlaneMap::of(&matrix) else {
            panic!("a turn without a camera maps the plane affinely");
        };
        let (x, y) = flat.transform_point(10.0, 100.0);
        assert!((x - 10.0).abs() < 1e-9);
        assert!((y - 50.0).abs() < 1e-9, "y = {y}");
        assert_eq!(flat.m[10], 1.0);
        assert_eq!([flat.m[2], flat.m[6], flat.m[8], flat.m[9]], [0.0; 4]);
    }

    #[test]
    fn a_camera_after_a_turn_about_y_is_projective() {
        let mut camera = Matrix4::identity();
        camera.m[11] = -1.0 / 800.0;
        let matrix = camera * Matrix4::rotation_y(55.0_f64.to_radians());
        let PlaneMap::Projective(plane) = PlaneMap::of(&matrix) else {
            panic!("a camera over a turn about Y has a perspective row");
        };
        assert!(plane.x_axis.z != 0.0);
    }

    #[test]
    fn a_camera_over_an_unturned_plane_is_affine() {
        // The camera's row reads z, which the plane does not have.
        let mut camera = Matrix4::identity();
        camera.m[11] = -1.0 / 800.0;
        assert_eq!(PlaneMap::of(&camera), PlaneMap::Affine(Matrix4::identity()));
    }

    /// This map and `Matrix4::has_perspective_row`, which the canvas refuses
    /// by, both answer the `w` row of a finite matrix (ADR-0465 §1): each row
    /// states its answer, and the row read straight off the column-major
    /// array, apart from both, agrees with it.
    #[test]
    fn plane_map_and_has_perspective_row_read_the_w_row_over_edge_matrices() {
        let with = |index: usize, value: f64| {
            let mut matrix = Matrix4::identity();
            matrix.m[index] = value;
            matrix
        };
        let w_row_is_projective = |matrix: &Matrix4| {
            let m = &matrix.m;
            m.iter().all(|value| value.is_finite()) && (m[3] != 0.0 || m[7] != 0.0 || m[15] <= 0.0)
        };
        let mut camera = Matrix4::identity();
        camera.m[11] = -1.0 / 800.0;
        let turned = camera * Matrix4::rotation_y(55.0_f64.to_radians());
        let cancelled = turned
            * turned
                .try_inverse()
                .expect("a camera over a turn is invertible");
        for (name, matrix, projective) in [
            ("w constant 2", with(15, 2.0), false),
            ("w constant 0", with(15, 0.0), true),
            ("w constant -1", with(15, -1.0), true),
            ("w row reads x by 1e-17", with(3, 1e-17), true),
            ("w row reads y", with(7, 0.5), true),
            ("NaN in the w row", with(3, f64::NAN), false),
            ("camera row m[11]", camera, false),
            (
                "turn about Y without a camera",
                Matrix4::rotation_y(1.0),
                false,
            ),
            (
                "turn about X without a camera",
                Matrix4::rotation_x(1.0),
                false,
            ),
            ("camera over a turn about Y", turned, true),
            (
                "a camera cancelled by its inverse",
                cancelled,
                cancelled.m[3] != 0.0 || cancelled.m[7] != 0.0 || cancelled.m[15] <= 0.0,
            ),
            (
                "translation and turn",
                Matrix4::translation(3.0, 4.0, 0.0) * Matrix4::rotation_z(0.3),
                false,
            ),
        ] {
            assert_eq!(
                w_row_is_projective(&matrix),
                projective,
                "{name}: the w row"
            );
            assert_eq!(
                matrix.has_perspective_row(),
                projective,
                "{name}: has_perspective_row"
            );
            assert_eq!(
                matches!(PlaneMap::of(&matrix), PlaneMap::Projective(_)),
                projective,
                "{name}: PlaneMap::of"
            );
        }
    }

    #[test]
    fn a_non_finite_matrix_is_left_to_validation() {
        let mut matrix = Matrix4::identity();
        matrix.m[11] = f64::NAN;
        assert!(matches!(PlaneMap::of(&matrix), PlaneMap::Affine(kept) if kept.m[11].is_nan()));
    }
}
