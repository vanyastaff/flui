//! Immutable geometry admission before clip recording; no GPU allocation.
use crate::error::GeometryError;
use flui_foundation::geometry::{Point, RRect, RSuperellipse, Radius, Rect};
use flui_painting::paint::{Path, PathCommand};
use glam::Vec4Swizzles;

/// A finite 2D affine transform, with singular transforms explicitly empty.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ValidatedAffine {
    matrix: glam::DAffine2,
    inverse: Option<glam::DAffine2>,
}

impl ValidatedAffine {
    /// The plane part of `matrix`. What a sine or a cosine rounds off at a
    /// quarter turn is taken out, so that a turned box is told as upright.
    pub(crate) fn try_new(matrix: glam::DMat4) -> Result<Self, GeometryError> {
        if !matrix.is_finite() {
            return Err(GeometryError::NonFinite {
                context: "transform",
            });
        }
        let planar = matrix.x_axis.zw() == glam::DVec2::ZERO
            && matrix.y_axis.zw() == glam::DVec2::ZERO
            && matrix.z_axis == glam::DVec4::Z
            && matrix.w_axis.zw() == glam::DVec2::Y;
        if !planar {
            return Err(GeometryError::UnsupportedTransform);
        }
        let mut matrix =
            glam::DAffine2::from_cols(matrix.x_axis.xy(), matrix.y_axis.xy(), matrix.w_axis.xy());
        let [across, down] = [&mut matrix.matrix2.x_axis, &mut matrix.matrix2.y_axis];
        if axis_roundoff(across.y, across.x) && axis_roundoff(down.x, down.y) {
            (across.y, down.x) = (0.0, 0.0);
        } else if axis_roundoff(across.x, across.y) && axis_roundoff(down.y, down.x) {
            (across.x, down.y) = (0.0, 0.0);
        }
        Ok(Self {
            matrix,
            inverse: inverse_of(&matrix)?,
        })
    }

    pub(crate) fn is_empty(self) -> bool {
        self.inverse.is_none()
    }

    /// The way back, or `None` from a singular transform.
    pub(crate) fn inverted(self) -> Option<Self> {
        let inverse = self.inverse?;
        Some(Self {
            matrix: inverse,
            inverse: Some(self.matrix),
        })
    }

    pub(crate) fn affine(self) -> glam::DAffine2 {
        self.matrix
    }

    pub(crate) fn matrix(self) -> glam::DMat4 {
        let coefficients = self.matrix.to_cols_array();
        glam::DMat4::from_cols(
            glam::dvec4(coefficients[0], coefficients[1], 0.0, 0.0),
            glam::dvec4(coefficients[2], coefficients[3], 0.0, 0.0),
            glam::dvec4(0.0, 0.0, 1.0, 0.0),
            glam::dvec4(coefficients[4], coefficients[5], 0.0, 1.0),
        )
    }

    pub(crate) fn map_point(self, point: Point<f64>) -> Result<Point<f64>, GeometryError> {
        validate_point(point)?;
        let mapped = self.matrix.transform_point2(glam::dvec2(point.x, point.y));
        let point = Point::new(mapped.x, mapped.y);
        validate_point(point)?;
        Ok(point)
    }

    pub(crate) fn map_bounds(self, rect: Rect<f64>) -> Result<Option<Rect<f64>>, GeometryError> {
        validate_rect(rect)?;
        if self.is_empty() {
            return Ok(None);
        }
        let corners = [
            self.map_point(Point::new(rect.left(), rect.top()))?,
            self.map_point(Point::new(rect.right(), rect.top()))?,
            self.map_point(Point::new(rect.right(), rect.bottom()))?,
            self.map_point(Point::new(rect.left(), rect.bottom()))?,
        ];
        let bounds = Rect::from_ltrb(
            corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min),
            corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min),
            corners
                .iter()
                .map(|p| p.x)
                .fold(f64::NEG_INFINITY, f64::max),
            corners
                .iter()
                .map(|p| p.y)
                .fold(f64::NEG_INFINITY, f64::max),
        );
        validate_rect(bounds)?;
        Ok(Some(bounds))
    }
}

/// The inverse of `matrix`, or `None` when it is singular.
///
/// The plane's part is a 2x2 matrix, so its adjugate over its determinant is the whole
/// inverse and no 4x4 one is taken.
fn inverse_of(matrix: &glam::DAffine2) -> Result<Option<glam::DAffine2>, GeometryError> {
    let linear = matrix.matrix2.to_cols_array();
    // Scale before testing rank: a tiny uniform scale is not singular merely because its
    // unnormalized determinant underflows.
    let maximum = linear
        .iter()
        .fold(0.0_f64, |maximum, value| maximum.max(value.abs()));
    if maximum == 0.0 {
        return Ok(None);
    }
    // A power-of-two divisor preserves binary significands. Arbitrary normalization can
    // round distinct columns into proportional ones.
    let scale = f64::from_bits(maximum.to_bits() & 0x7ff0_0000_0000_0000).max(f64::MIN_POSITIVE);
    let normalized = linear.map(|value| value / scale);
    if std::iter::zip(linear, normalized).any(|(value, scaled)| value != 0.0 && scaled == 0.0) {
        return Err(GeometryError::NonFiniteInverse);
    }
    let [a, b, c, d] = normalized;
    let left = a * d;
    let right = b * c;
    let determinant = left - right;
    if determinant == 0.0 {
        // A rounded zero determinant is not evidence of an empty image. FMA exposes product
        // rounding; underflow remains a typed rejection.
        if (a != 0.0 && d != 0.0 && left.abs() < f64::MIN_POSITIVE)
            || (b != 0.0 && c != 0.0 && right.abs() < f64::MIN_POSITIVE)
            || a.mul_add(d, -left) != b.mul_add(c, -right)
        {
            return Err(GeometryError::NonFiniteInverse);
        }
        return Ok(None);
    }
    let offset = matrix.translation;
    let inverse = glam::DAffine2::from_cols_array(
        &[
            d,
            -b,
            -c,
            a,
            c * offset.y - d * offset.x,
            b * offset.x - a * offset.y,
        ]
        .map(|cofactor| cofactor * determinant.recip() * scale.recip()),
    );
    if inverse.is_finite() {
        Ok(Some(inverse))
    } else {
        Err(GeometryError::NonFiniteInverse)
    }
}

/// Validated owned shapes retain f64 radii, curves and the original fill rule.
#[derive(Clone, Debug)]
pub(crate) enum ValidatedClip {
    Rect(Rect<f64>),
    RRect(RRect),
    RSuperellipse(RSuperellipse),
    Path(PathClip),
}

/// A path and the box around its curves, which every mask of it asks for.
#[derive(Clone, Debug)]
pub(crate) struct PathClip {
    pub(crate) path: Path,
    pub(crate) bounds: Rect<f64>,
}

impl ValidatedClip {
    pub(crate) fn as_path(&self) -> Option<&Path> {
        match self {
            Self::Path(clip) => Some(&clip.path),
            _ => None,
        }
    }
    pub(crate) fn rect(rect: Rect<f64>) -> Result<Self, GeometryError> {
        validate_rect(rect)?;
        Ok(Self::Rect(rect))
    }
    pub(crate) fn rrect(rect: RRect) -> Result<Self, GeometryError> {
        validate_rect(rect.rect)?;
        validate_radii([
            rect.top_left,
            rect.top_right,
            rect.bottom_right,
            rect.bottom_left,
        ])?;
        Ok(Self::RRect(rect))
    }
    pub(crate) fn rsuperellipse(rect: RSuperellipse) -> Result<Self, GeometryError> {
        validate_rect(rect.outer_rect())?;
        validate_radii([
            rect.tl_radius(),
            rect.tr_radius(),
            rect.br_radius(),
            rect.bl_radius(),
        ])?;
        Ok(Self::RSuperellipse(rect))
    }
    pub(crate) fn path(path: &Path, command_limit: usize) -> Result<Self, GeometryError> {
        let requested = path.commands().len();
        if requested > command_limit {
            return Err(GeometryError::PathCommandLimit {
                requested,
                limit: command_limit,
            });
        }
        for command in path.commands() {
            match command {
                PathCommand::MoveTo(p) | PathCommand::LineTo(p) => validate_point(p)?,
                PathCommand::QuadraticTo(a, b) => {
                    validate_point(a)?;
                    validate_point(b)?;
                }
                PathCommand::CubicTo(a, b, c) => {
                    validate_point(a)?;
                    validate_point(b)?;
                    validate_point(c)?;
                }
                PathCommand::Close => {}
            }
        }
        // A copy of the path shares its commands and never sees an edit.
        Ok(Self::Path(PathClip {
            path: path.clone(),
            bounds: path.compute_bounds(),
        }))
    }
}

fn validate_point(point: Point<f64>) -> Result<(), GeometryError> {
    if point.x.is_finite() && point.y.is_finite() {
        Ok(())
    } else {
        Err(GeometryError::NonFinite {
            context: "clip point",
        })
    }
}

fn validate_rect(rect: Rect<f64>) -> Result<(), GeometryError> {
    validate_point(Point::new(rect.left(), rect.top()))?;
    validate_point(Point::new(rect.right(), rect.bottom()))?;
    if !rect.width().is_finite()
        || !rect.height().is_finite()
        || rect.width() < 0.0
        || rect.height() < 0.0
    {
        return Err(GeometryError::InvalidExtent);
    }
    Ok(())
}

fn validate_radii(radii: [Radius<f64>; 4]) -> Result<(), GeometryError> {
    if radii
        .iter()
        .all(|r| r.is_finite() && r.x >= 0.0 && r.y >= 0.0)
    {
        Ok(())
    } else {
        Err(GeometryError::InvalidRadius)
    }
}

/// Whether `off_axis` is only rounding beside `on_axis`. Compared within one
/// column, so a large scale in the other column cannot hide a shear.
pub(crate) fn axis_roundoff(off_axis: f64, on_axis: f64) -> bool {
    off_axis.abs() <= 8.0 * f64::EPSILON * on_axis.abs()
}

#[cfg(test)]
mod tests {
    use glam::{DMat4, DVec2, dvec2, dvec3, dvec4};

    use super::ValidatedAffine;
    use crate::error::GeometryError;

    fn planar(x_axis: DVec2, y_axis: DVec2) -> DMat4 {
        DMat4::from_cols(
            x_axis.extend(0.0).extend(0.0),
            y_axis.extend(0.0).extend(0.0),
            dvec4(0.0, 0.0, 1.0, 0.0),
            dvec4(0.0, 0.0, 0.0, 1.0),
        )
    }

    #[test]
    fn an_inverse_undoes_its_transform() {
        let moved = DMat4::from_translation(dvec3(37.25, -1203.5, 0.0));
        for (name, matrix) in [
            ("a translation", moved),
            ("a scale", moved * DMat4::from_scale(dvec3(1.5, 0.75, 1.0))),
            ("a rotation", moved * DMat4::from_rotation_z(0.4)),
            ("a reflection", moved * planar(dvec2(-1.0, 0.0), DVec2::Y)),
            ("a skew", moved * planar(dvec2(3.0, 0.5), dvec2(-1.25, 0.2))),
            (
                "a tiny scale",
                DMat4::from_scale(dvec3(1e-200, 3e-200, 1.0)),
            ),
            ("a huge scale", DMat4::from_scale(dvec3(1e200, 3e200, 1.0))),
        ] {
            let affine = ValidatedAffine::try_new(matrix).expect(name);
            let inverse = affine.inverse.expect(name);
            for point in [DVec2::ZERO, dvec2(640.0, -3.5), dvec2(-0.125, 4096.0)] {
                let back = inverse.transform_point2(affine.matrix.transform_point2(point));
                assert!(
                    back.abs_diff_eq(point, 1e-9),
                    "{name}: {point} came back as {back}"
                );
            }
        }
    }

    #[test]
    fn a_singular_transform_is_empty() {
        for (name, matrix) in [
            ("zero", planar(DVec2::ZERO, DVec2::ZERO)),
            ("one axis collapsed", planar(DVec2::ZERO, DVec2::Y)),
            (
                "proportional axes",
                planar(dvec2(1.0, 2.0), dvec2(2.0, 4.0)),
            ),
        ] {
            assert!(
                ValidatedAffine::try_new(matrix).expect(name).is_empty(),
                "{name}"
            );
        }
    }

    #[test]
    fn a_transform_whose_rank_arithmetic_cannot_tell_is_refused() {
        // `above * below` is 1 only after rounding, so the determinant is a rounded zero.
        let above = 1.0 + f64::EPSILON;
        let below = 1.0 - f64::EPSILON / 2.0;
        for (name, matrix) in [
            (
                "a rounded determinant",
                planar(dvec2(above, 1.0), dvec2(1.0, below)),
            ),
            (
                "an underflowed product",
                planar(dvec2(1.0, 1e-200), dvec2(1e-200, 0.0)),
            ),
            (
                "an axis lost beside the other",
                planar(dvec2(f64::MAX, 0.0), dvec2(0.0, f64::MIN_POSITIVE)),
            ),
            (
                "an inverse out of range",
                planar(dvec2(1.0, 0.0), dvec2(0.0, 1e-310)),
            ),
        ] {
            assert!(
                matches!(
                    ValidatedAffine::try_new(matrix),
                    Err(GeometryError::NonFiniteInverse)
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn a_transform_that_leaves_the_plane_is_refused() {
        for (row, column) in (0..4).flat_map(|row| (0..4).map(move |column| (row, column))) {
            let mut coefficients = DMat4::IDENTITY.to_cols_array_2d();
            coefficients[column][row] += 0.5;
            let refused = matches!(
                ValidatedAffine::try_new(DMat4::from_cols_array_2d(&coefficients)),
                Err(GeometryError::UnsupportedTransform)
            );
            let in_plane = row < 2 && column != 2;
            assert_eq!(refused, !in_plane, "row {row}, column {column}");
        }
    }
}
