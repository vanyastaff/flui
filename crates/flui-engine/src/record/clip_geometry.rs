//! Immutable geometry admission before clip recording; no GPU allocation.
use crate::error::GeometryError;
use flui_foundation::geometry::{Point, RRect, RSuperellipse, Radius, Rect};
use flui_painting::paint::{Path, PathCommand};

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
        let coefficients = matrix.to_cols_array();
        if coefficients[2] != 0.0
            || coefficients[3] != 0.0
            || coefficients[6] != 0.0
            || coefficients[7] != 0.0
            || coefficients[8] != 0.0
            || coefficients[9] != 0.0
            || coefficients[10] != 1.0
            || coefficients[11] != 0.0
            || coefficients[14] != 0.0
            || coefficients[15] != 1.0
        {
            return Err(GeometryError::UnsupportedTransform);
        }
        // Scale before testing rank: a tiny uniform scale is not singular
        // merely because its unnormalized determinant underflows.
        let maximum = coefficients[0]
            .abs()
            .max(coefficients[1].abs())
            .max(coefficients[4].abs())
            .max(coefficients[5].abs());
        // A power-of-two divisor preserves binary significands. Arbitrary
        // normalization can round distinct columns into proportional ones.
        let scale = if maximum == 0.0 {
            0.0
        } else {
            f64::from_bits(maximum.to_bits() & 0x7ff0_0000_0000_0000).max(f64::MIN_POSITIVE)
        };
        let mut normalized = coefficients;
        if scale > 0.0 {
            for index in [0, 1, 4, 5] {
                normalized[index] /= scale;
                if coefficients[index] != 0.0 && normalized[index] == 0.0 {
                    return Err(GeometryError::NonFiniteInverse);
                }
            }
        }
        let determinant = glam::DMat2::from_cols(
            glam::dvec2(normalized[0], normalized[1]),
            glam::dvec2(normalized[4], normalized[5]),
        )
        .determinant();
        let singular = if scale == 0.0 {
            true
        } else if determinant == 0.0 {
            let a = normalized[0];
            let b = normalized[1];
            let c = normalized[4];
            let d = normalized[5];
            let left = a * d;
            let right = b * c;
            // A rounded zero determinant is not evidence of an empty image.
            // FMA exposes product rounding; underflow remains a typed rejection.
            if (a != 0.0 && d != 0.0 && left.abs() < f64::MIN_POSITIVE)
                || (b != 0.0 && c != 0.0 && right.abs() < f64::MIN_POSITIVE)
                || a.mul_add(d, -left) != b.mul_add(c, -right)
            {
                return Err(GeometryError::NonFiniteInverse);
            }
            true
        } else {
            false
        };
        let inverse = if singular {
            None
        } else {
            let inverse = glam::DMat4::from_scale(glam::dvec3(1.0 / scale, 1.0 / scale, 1.0))
                * glam::DMat4::from_cols_array(&normalized).inverse();
            if !inverse.is_finite() {
                return Err(GeometryError::NonFiniteInverse);
            }
            Some(affine_snapshot(inverse))
        };
        Ok(Self {
            matrix: affine_snapshot(matrix),
            inverse,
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

fn affine_snapshot(matrix: glam::DMat4) -> glam::DAffine2 {
    let coefficients = matrix.to_cols_array();
    glam::DAffine2::from_mat2_translation(
        glam::DMat2::from_cols(
            glam::dvec2(coefficients[0], coefficients[1]),
            glam::dvec2(coefficients[4], coefficients[5]),
        ),
        glam::dvec2(coefficients[12], coefficients[13]),
    )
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

/// The shape a path made as one rectangle, oval, rounded rectangle or rounded
/// superellipse clips as.
///
/// A clip to such a path resolves through the shape's own mask node: one test
/// of a sample against the curve, and none for the pixels clear of every
/// corner of a rectangle, rounded or not. The node of a path walks every
/// flattened edge of the contour for every sample of every pixel
/// (`replay::clip_mask::membership_work`) and never reads the shape. Flutter's
/// display list turns a clip to such a path into the clip of its rectangle,
/// oval or rounded rectangle the same way (`flutter/flutter@3.50.3`
/// `engine/src/flutter/display_list/dl_builder.cc:1170-1192`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PathShape {
    Rect(Rect<f64>),
    RRect(RRect),
    /// An oval, as the rounded rectangle whose corners are its half extents.
    /// No edge of it lies along an axis, so its clip keeps its bounds as
    /// recorded, where a rounded rectangle's clip fits them to the device
    /// grid (ADR-0425 §4).
    Oval(RRect),
    RSuperellipse(RSuperellipse),
}

impl PathShape {
    /// The shape `path` still is, or `None` where it was edited after its
    /// constructor or the shape's mask node would not resolve the contour
    /// `Path` builds for it: a rectangle that runs right to left or bottom to
    /// top, a non-finite value, an oval with no area, and a corner radius
    /// with one component zero or negative, which the contour squares while
    /// the node would still fit its other component to the side. Such a path
    /// keeps the path's node.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let runs_forward = |rect: Rect<f64>| {
            rect.is_finite()
                && rect.width().is_finite()
                && rect.height().is_finite()
                && rect.left() <= rect.right()
                && rect.top() <= rect.bottom()
        };
        let square_or_curved = |corners: [Radius<f64>; 4]| {
            corners.into_iter().all(|corner| {
                corner == Radius::ZERO
                    || (corner.x.is_finite()
                        && corner.y.is_finite()
                        && corner.x > 0.0
                        && corner.y > 0.0)
            })
        };
        if let Some(rect) = path.rect_hint() {
            return runs_forward(rect).then_some(Self::Rect(rect));
        }
        if let Some(rect) = path.oval_hint() {
            let (half_width, half_height) = (rect.width() * 0.5, rect.height() * 0.5);
            return (runs_forward(rect) && half_width > 0.0 && half_height > 0.0)
                .then(|| Self::Oval(RRect::from_rect_elliptical(rect, half_width, half_height)));
        }
        if let Some(rrect) = path.rrect_hint() {
            let corners = [
                rrect.top_left,
                rrect.top_right,
                rrect.bottom_right,
                rrect.bottom_left,
            ];
            return (runs_forward(rrect.rect) && square_or_curved(corners))
                .then_some(Self::RRect(rrect));
        }
        let rse = path.rsuperellipse_hint()?;
        let corners = [
            rse.tl_radius(),
            rse.tr_radius(),
            rse.br_radius(),
            rse.bl_radius(),
        ];
        (runs_forward(rse.outer_rect()) && square_or_curved(corners))
            .then_some(Self::RSuperellipse(rse))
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

/// The rounded box a draw's clip slot carries for a shape of these fitted
/// `bounds` and `corners` (clockwise from the top left): local bounds and one
/// radius a corner, `[x, y, w, h, tl, tr, br, bl]`.
///
/// The slot's distance function reads one radius a corner and picks the
/// corner by the quadrant of the box, so a slot is the shape only where every
/// corner is circular and no wider than half the shorter side, at the slot's
/// precision. `None` for any other shape, whose draws read the clip chain's
/// mask, and for a box without area, whose slot the shader reads as no clip
/// (`clipAlpha` in `shaders/include/clip.wgsl`).
fn slot_layout(bounds: Rect<f64>, corners: [Radius<f64>; 4]) -> Option<[f32; 8]> {
    let (width, height) = (bounds.width() as f32, bounds.height() as f32);
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let half = 0.5 * width.min(height);
    let [top_left, top_right, bottom_right, bottom_left] = corners.map(|corner| {
        let radius = corner.x as f32;
        (radius == corner.y as f32 && radius <= half).then_some(radius)
    });
    Some([
        bounds.left() as f32,
        bounds.top() as f32,
        width,
        height,
        top_left?,
        top_right?,
        bottom_right?,
        bottom_left?,
    ])
}

/// The slot of a rounded rectangle, fitted as hit testing and the mask fit
/// it ([`RRect::normalized`]), where a slot is that shape ([`slot_layout`]).
pub(crate) fn rrect_slot(rrect: RRect) -> Option<[f32; 8]> {
    let rrect = rrect.normalized();
    slot_layout(
        rrect.rect,
        [
            rrect.top_left,
            rrect.top_right,
            rrect.bottom_right,
            rrect.bottom_left,
        ],
    )
}

/// The slot of a rounded superellipse, fitted as the mask fits it
/// ([`RSuperellipse::normalized`]), where a slot is that shape
/// ([`slot_layout`]).
pub(crate) fn rsuperellipse_slot(rse: RSuperellipse) -> Option<[f32; 8]> {
    let rse = rse.normalized();
    slot_layout(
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
    use flui_foundation::geometry::Offset;

    use super::*;

    const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);

    /// A path rebuilt command by command: the curves of `path` with no shape.
    fn contour_of(path: &Path) -> Path {
        let mut contour = Path::new();
        for command in path.commands() {
            match command {
                PathCommand::MoveTo(point) => contour.move_to(point),
                PathCommand::LineTo(point) => contour.line_to(point),
                PathCommand::QuadraticTo(control, end) => contour.quadratic_bezier_to(control, end),
                PathCommand::CubicTo(first, second, end) => contour.cubic_to(first, second, end),
                PathCommand::Close => contour.close(),
            }
        }
        contour
    }

    /// Every constructor of one shape answers the shape its clip resolves
    /// as, read from the path as it stands after a move.
    #[test]
    fn a_path_made_as_one_shape_is_that_shape() {
        let four_corners = [
            Radius::circular(4.0),
            Radius::elliptical(20.0, 9.0),
            Radius::ZERO,
            Radius::circular(14.0),
        ];
        let [tl, tr, br, bl] = four_corners;
        let rrect = RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl);
        let rse = RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl);
        let moved_by = Offset::new(6.5, -4.25);
        let moved = BOUNDS.translate_offset(moved_by);
        let no_width = Rect::from_ltrb(12.0, 10.0, 12.0, 54.0);
        let rows: [(&str, Path, PathShape); 11] = [
            (
                "rectangle",
                Path::rectangle(BOUNDS),
                PathShape::Rect(BOUNDS),
            ),
            (
                "rectangle with no width",
                Path::rectangle(no_width),
                PathShape::Rect(no_width),
            ),
            (
                "rounded rectangle with no rounding",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 0.0)),
                PathShape::Rect(BOUNDS),
            ),
            (
                "rounded superellipse with no rounding",
                Path::from_rsuperellipse(RSuperellipse::from_rect_circular(BOUNDS, 0.0)),
                PathShape::Rect(BOUNDS),
            ),
            (
                "oval",
                Path::oval(BOUNDS),
                PathShape::Oval(RRect::from_rect_elliptical(BOUNDS, 30.0, 22.0)),
            ),
            (
                "circle",
                Path::circle(Point::new(40.0, 30.0), 8.0),
                PathShape::Oval(RRect::from_rect_circular(
                    Rect::from_ltrb(32.0, 22.0, 48.0, 38.0),
                    8.0,
                )),
            ),
            (
                "rounded rectangle",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5)),
                PathShape::RRect(RRect::from_rect_circular(BOUNDS, 9.5)),
            ),
            (
                "rounded rectangle, four corners, one of them square",
                Path::from_rrect(rrect),
                PathShape::RRect(rrect),
            ),
            (
                "rounded rectangle whose radii pass its sides",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 80.0)),
                PathShape::RRect(RRect::from_rect_circular(BOUNDS, 80.0)),
            ),
            (
                "rounded superellipse, four corners, one of them square",
                Path::from_rsuperellipse(rse),
                PathShape::RSuperellipse(rse),
            ),
            (
                "rounded rectangle moved after it was made",
                Path::from_rrect(RRect::from_rect_circular(BOUNDS, 12.0)).translate(moved_by),
                PathShape::RRect(RRect::from_rect_circular(moved, 12.0)),
            ),
        ];
        for (name, path, shape) in rows {
            assert_eq!(PathShape::of(&path), Some(shape), "{name}");
        }
    }

    /// A path that is no longer one shape, and a shape whose node would not
    /// resolve the contour `Path` builds for it, keep the path's node.
    #[test]
    fn a_path_its_shape_does_not_describe_stays_a_path() {
        let backwards = Rect::from_ltrb(72.0, 10.0, 12.0, 54.0);
        let upside_down = Rect::from_ltrb(12.0, 54.0, 72.0, 10.0);
        let unbounded = Rect::from_ltrb(12.0, 10.0, f64::INFINITY, 54.0);
        let one_corner = |corner: Radius<f64>| {
            RRect::from_rect_and_corners(
                BOUNDS,
                Radius::circular(6.0),
                corner,
                Radius::circular(6.0),
                Radius::circular(6.0),
            )
        };
        let one_superellipse_corner = |corner: Radius<f64>| {
            RSuperellipse::from_rect_and_corners(
                BOUNDS,
                Radius::circular(6.0),
                corner,
                Radius::circular(6.0),
                Radius::circular(6.0),
            )
        };
        let mut edited = Path::rectangle(BOUNDS);
        edited.line_to(Point::new(40.0, 60.0));
        let mut two_shapes = Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5));
        two_shapes.add_rect(BOUNDS);
        let rows: [(&str, Path); 20] = [
            ("empty path", Path::new()),
            ("rectangle with a line added", edited),
            ("rounded rectangle with a rectangle added", two_shapes),
            (
                "contour of a rounded rectangle",
                contour_of(&Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5))),
            ),
            (
                "rectangle that runs right to left",
                Path::rectangle(backwards),
            ),
            (
                "rectangle that runs bottom to top",
                Path::rectangle(upside_down),
            ),
            ("rectangle without an end", Path::rectangle(unbounded)),
            ("oval that runs right to left", Path::oval(backwards)),
            ("oval that runs bottom to top", Path::oval(upside_down)),
            ("oval without an end", Path::oval(unbounded)),
            (
                "oval with no width",
                Path::oval(Rect::from_ltrb(12.0, 10.0, 12.0, 54.0)),
            ),
            (
                "oval with no height",
                Path::oval(Rect::from_ltrb(12.0, 10.0, 72.0, 10.0)),
            ),
            (
                "rounded rectangle that runs right to left",
                Path::from_rrect(RRect::from_rect_circular(backwards, 9.5)),
            ),
            (
                "rounded rectangle with a corner of no height",
                Path::from_rrect(one_corner(Radius::elliptical(8.0, 0.0))),
            ),
            (
                "rounded rectangle with a corner of no width",
                Path::from_rrect(one_corner(Radius::elliptical(0.0, 8.0))),
            ),
            (
                "rounded rectangle with a negative corner",
                Path::from_rrect(one_corner(Radius::circular(-4.0))),
            ),
            (
                "rounded rectangle with a corner that is not a number",
                Path::from_rrect(one_corner(Radius::elliptical(f64::NAN, 8.0))),
            ),
            (
                "rounded rectangle with a corner without an end",
                Path::from_rrect(one_corner(Radius::elliptical(8.0, f64::INFINITY))),
            ),
            (
                "rounded superellipse that runs bottom to top",
                Path::from_rsuperellipse(RSuperellipse::from_rect_circular(upside_down, 9.5)),
            ),
            (
                "rounded superellipse with a corner of no height",
                Path::from_rsuperellipse(one_superellipse_corner(Radius::elliptical(8.0, 0.0))),
            ),
        ];
        for (name, path) in rows {
            assert_eq!(PathShape::of(&path), None, "{name}");
        }
    }
}
