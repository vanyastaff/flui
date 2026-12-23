//! Immutable geometry admission before clip recording; no GPU allocation.
use crate::error::GeometryError;
use flui_foundation::geometry::{Point, RRect, RSuperellipse, Radius, Rect};
use flui_painting::paint::{Path, PathCommand};
use glam::Vec4Swizzles;

/// Conservative payload bound, not a promise of subpixel accuracy at this limit.
pub(crate) const GPU_CLIP_LIMIT: f64 = 1_048_576.0;

pub(crate) fn pack_clip_value(value: f64, context: &'static str) -> Result<f32, GeometryError> {
    let packed = value as f32;
    if !value.is_finite()
        || value.abs() > GPU_CLIP_LIMIT
        || !packed.is_finite()
        || (value != 0.0 && packed == 0.0)
    {
        Err(GeometryError::Unrepresentable { context })
    } else {
        Ok(packed)
    }
}

/// A finite 2D affine transform, with singular transforms explicitly empty.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ValidatedAffine {
    matrix: glam::DAffine2,
    inverse: Option<glam::DAffine2>,
}

impl ValidatedAffine {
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
        let matrix =
            glam::DAffine2::from_cols(matrix.x_axis.xy(), matrix.y_axis.xy(), matrix.w_axis.xy());
        Ok(Self {
            matrix,
            inverse: inverse_of(&matrix)?,
        })
    }

    pub(crate) fn is_empty(self) -> bool {
        self.inverse.is_none()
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

    pub(crate) fn inverse_coefficients(self) -> Result<Option<[f32; 6]>, GeometryError> {
        let Some(inverse) = self.inverse else {
            return Ok(None);
        };
        let coefficients = inverse.to_cols_array();
        let mut packed = [0.0; 6];
        for (output, value) in packed.iter_mut().zip(coefficients) {
            *output = pack_clip_value(value, "clip inverse")?;
        }
        Ok(Some(packed))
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
    Path(Path),
}

impl ValidatedClip {
    pub(crate) fn as_path(&self) -> Option<&Path> {
        match self {
            Self::Path(path) => Some(path),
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
        // COW clone freezes the validated commands; this is not flattening.
        // Lowering must separately admit generated segments and scratch storage.
        Ok(Self::Path(path.clone()))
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
        .all(|r| r.x.is_finite() && r.y.is_finite() && r.x >= 0.0 && r.y >= 0.0)
    {
        Ok(())
    } else {
        Err(GeometryError::InvalidRadius)
    }
}

/// The geometry a draw's clip slot carries, in the shape's own space about its
/// `centre`: a coordinate far from the origin stays in the mapping
/// ([`Self::mapped`]), where `f64` holds it, and costs the shape no precision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClipSlotLayout {
    centre: glam::DVec2,
    /// Bounds and horizontal radii `[x, y, w, h, rx_tl, rx_tr, rx_br, rx_bl]`.
    pub(crate) rrect: [f32; 8],
    /// Vertical radii `[ry_tl, ry_tr, ry_br, ry_bl]`.
    pub(crate) radii_y: [f32; 4],
    /// Whether any corner is elliptical or wider than half the shorter side.
    pub(crate) elliptical: bool,
}

impl ClipSlotLayout {
    /// `None` for a box without area, which a shader reads as no clip, and for
    /// one so large that its squares overflow the `f32`s a shader measures with.
    fn try_new(bounds: Rect<f64>, rx: [f32; 4], ry: [f32; 4], elliptical: bool) -> Option<Self> {
        const LARGEST: f32 = (1_u64 << 62) as f32;
        let centre = bounds.center();
        let (width, height) = (bounds.width() as f32, bounds.height() as f32);
        if !(width > 0.0 && height > 0.0 && width.max(height) <= LARGEST) {
            return None;
        }
        let [tl, tr, br, bl] = rx;
        Some(Self {
            centre: glam::dvec2(centre.x, centre.y),
            rrect: [-0.5 * width, -0.5 * height, width, height, tl, tr, br, bl],
            radii_y: ry,
            elliptical,
        })
    }
    /// The mapping of the slot, from the device space of `transform` into the
    /// shape's own about its centre: `[a, b, c, d, tx, ty]`, columns first.
    /// `None` where an `f32` holds no such mapping: a singular `transform`, or
    /// one whose inverse overflows. Keyed on the arithmetic and not on a
    /// threshold of the determinant, which would refuse `scale(1e-4)`, a frame
    /// of any scale animation that starts near zero.
    pub(crate) fn mapped(&self, transform: &glam::DMat4) -> Option<[f32; 6]> {
        let (a, b) = (transform.x_axis.x, transform.x_axis.y);
        let (c, d) = (transform.y_axis.x, transform.y_axis.y);
        let (tx, ty) = (transform.w_axis.x, transform.w_axis.y);
        let inv_det = 1.0 / (a * d - b * c);
        let (ia, ib, ic, id) = (d * inv_det, -b * inv_det, -c * inv_det, a * inv_det);
        // own = M⁻¹ · (p − t) − centre
        let mapping = [
            ia,
            ib,
            ic,
            id,
            -(ia * tx + ic * ty) - self.centre.x,
            -(ib * tx + id * ty) - self.centre.y,
        ]
        .map(|value| value as f32);
        mapping
            .iter()
            .all(|value| value.is_finite())
            .then_some(mapping)
    }

    /// Whether the slot under `mapping` ([`Self::mapped`]) is as near its shape
    /// as a mask of it: up to 22 levels of 255 off the area of a pixel, where
    /// the samples of a mask are up to 30. In three places it is not:
    ///
    /// - The shape is over twice [`GPU_CLIP_LIMIT`] across: its `f32`
    ///   coordinates about its centre step by more than a sixteenth of a pixel
    ///   at its ends.
    /// - The mapping leans its axes to within 41 degrees of each other, and the
    ///   area two sides leave of a pixel is not the product of what each does.
    /// - The mapping squeezes one axis over twice as much as the other, or leans
    ///   them past 60 degrees, and bends a corner to under a fifth of a pixel:
    ///   the shader finds the side nearest a pixel in the shape's space
    ///   (`clipShapeArea`), and there it is another one.
    pub(crate) fn is_as_near_as_a_mask(&self, mapping: [f32; 6]) -> bool {
        let [xx, yx, xy, yy, ..] = mapping.map(f64::from);
        let [_, _, width, height, radii_x @ ..] = self.rrect.map(f64::from);
        // How each axis of the shape runs across a pixel, and how far.
        let (across, down) = (glam::dvec2(xx, xy), glam::dvec2(yx, yy));
        let pixel = glam::dvec2(across.length(), down.length());
        let lean = across.dot(down).abs() / (pixel.x * pixel.y);
        let bends_sharply = || {
            std::iter::zip(radii_x, self.radii_y).any(|(rx, ry)| {
                let radii = glam::dvec2(rx, f64::from(ry)) / pixel;
                // An ellipse bends the most at the ends of its longer axis,
                // to a radius of the shorter one's square over the longer.
                radii.min_element().powi(2) < 0.2 * radii.max_element()
            })
        };
        let extent = (glam::dvec2(width, height) / pixel).max_element();
        let squeezes = pixel.max_element() > 2.0 * pixel.min_element() || lean > 0.5;
        extent <= 2.0 * GPU_CLIP_LIMIT && lean <= 0.75 && !(squeezes && bends_sharply())
    }
}

/// The rounded box a draw's clip slot carries for a circular shape of these
/// fitted `bounds` and `corners` (clockwise from the top left). `None` when
/// any corner is elliptical or wider than half the shorter side, or when no
/// slot holds the box ([`ClipSlotLayout::try_new`]).
fn circular_slot_layout(bounds: Rect<f64>, corners: [Radius<f64>; 4]) -> Option<ClipSlotLayout> {
    let half = 0.5 * (bounds.width() as f32).min(bounds.height() as f32);
    let [top_left, top_right, bottom_right, bottom_left] = corners.map(|corner| {
        let radius = corner.x as f32;
        (radius == corner.y as f32 && radius <= half).then_some(radius)
    });
    let radii = [top_left?, top_right?, bottom_right?, bottom_left?];
    ClipSlotLayout::try_new(bounds, radii, radii, false)
}

/// The slot of a rounded rectangle, fitted as hit testing and the mask fit it
/// ([`RRect::normalized`]). Circular corners at most half the shorter side
/// take the circular slot (`elliptical == false`); elliptical corners or ones
/// wider than half the shorter side take the elliptical slot. `None` only where
/// no slot holds the box ([`ClipSlotLayout::try_new`]).
pub(crate) fn rrect_slot(rrect: RRect) -> Option<ClipSlotLayout> {
    let rrect = rrect.normalized();
    let bounds = rrect.rect;
    let corners = [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ]
    .map(|corner| {
        if corner.x > 0.0 && corner.y > 0.0 {
            corner
        } else {
            Radius::ZERO
        }
    });
    let rx = corners.map(|corner| corner.x as f32);
    let ry = corners.map(|corner| corner.y as f32);
    let half = 0.5 * (bounds.width() as f32).min(bounds.height() as f32);
    let circular = rx.into_iter().zip(ry).all(|(x, y)| x == y && x <= half);
    ClipSlotLayout::try_new(bounds, rx, ry, !circular)
}

/// The slot of a rounded superellipse, fitted as the mask fits it
/// ([`RSuperellipse::normalized`]), where a circular slot holds that shape
/// ([`circular_slot_layout`]).
pub(crate) fn rsuperellipse_slot(rse: RSuperellipse) -> Option<ClipSlotLayout> {
    let rse = rse.normalized();
    circular_slot_layout(
        rse.outer_rect(),
        [
            rse.tl_radius(),
            rse.tr_radius(),
            rse.br_radius(),
            rse.bl_radius(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use glam::{DMat4, DVec2, dvec2, dvec3, dvec4};

    use flui_foundation::geometry::{RRect, RSuperellipse, Radius, Rect};

    use super::{ValidatedAffine, rrect_slot, rsuperellipse_slot};
    use crate::error::GeometryError;

    fn planar(x_axis: DVec2, y_axis: DVec2) -> DMat4 {
        DMat4::from_cols(
            x_axis.extend(0.0).extend(0.0),
            y_axis.extend(0.0).extend(0.0),
            dvec4(0.0, 0.0, 1.0, 0.0),
            dvec4(0.0, 0.0, 0.0, 1.0),
        )
    }

    /// A slot holds a box a shader can measure: one whose sides squared stay
    /// within an `f32`, and one with an area. A mask answers for the rest, with
    /// a typed refusal where they pass its limit.
    ///
    /// Red-check: with the bound left out, the boxes of 10^19 and of 10^39
    /// have a slot, the second of infinite sides.
    #[test]
    fn a_slot_holds_no_box_its_shader_cannot_measure() {
        for (side, held) in [
            (0.0, false),
            (1.0e-30, true),
            (4.0e18, true),
            (1.0e19, false),
            (1.0e39, false),
        ] {
            let bounds = Rect::from_ltrb(-side / 2.0, -side / 2.0, side / 2.0, side / 2.0);
            let corner = Radius::circular(side / 4.0);
            assert_eq!(
                rrect_slot(RRect::from_rect_and_radius(bounds, corner)).is_some(),
                held,
                "a rounded rectangle of {side}"
            );
            let oval = Radius::elliptical(side / 2.0, side / 4.0);
            assert_eq!(
                rrect_slot(RRect::from_rect_and_radius(bounds, oval)).is_some(),
                held,
                "one of elliptical corners of {side}"
            );
            assert_eq!(
                rsuperellipse_slot(RSuperellipse::from_rect_and_corners(
                    bounds, corner, corner, corner, corner
                ))
                .is_some(),
                held,
                "a superellipse of {side}"
            );
        }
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
