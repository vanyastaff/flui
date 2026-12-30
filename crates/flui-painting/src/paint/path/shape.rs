//! The shape a path was constructed as, the constructors that make one and the outlines they lay down.

use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius, Rect};

use super::{CURVE_TOLERANCE, Path};
use crate::display_list::fingerprint::{Fingerprint, Sink};

/// The shape a path was constructed as, while nothing else has been added to it.
///
/// Analytic fill, shadow and clip routes read it through [`Path::rect_hint`], [`Path::oval_hint`],
/// [`Path::rrect_hint`], and [`Path::rsuperellipse_hint`]; any edit after construction clears it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(super) enum ShapeHint {
    None,
    Rect(Rect<f64>),
    Oval(Rect<f64>),
    RRect(RRect),
    RSuperellipse(RSuperellipse),
}

impl ShapeHint {
    /// Feeds the shape to a display list's fingerprint.
    pub(super) fn fingerprint<S: Sink>(self, fp: &mut Fingerprint<S>) {
        fp.tag(&self);
        match self {
            Self::None => {}
            Self::Rect(rect) | Self::Oval(rect) => fp.rect(&rect),
            Self::RRect(rrect) => fp.rrect(&rrect),
            Self::RSuperellipse(rse) => fp.rsuperellipse(&rse),
        }
    }

    pub(super) fn translate(self, offset: Offset<f64>) -> Self {
        match self {
            Self::None => Self::None,
            Self::Rect(rect) => Self::Rect(rect.translate_offset(offset)),
            Self::Oval(rect) => Self::Oval(rect.translate_offset(offset)),
            Self::RRect(rrect) => Self::RRect(rrect.translate_offset(offset)).fitted(),
            Self::RSuperellipse(rse) => Self::RSuperellipse(rse.translate_offset(offset)).fitted(),
        }
    }

    /// The shape with the corners it is drawn with ([`RRect::normalized`]), a rectangle when none
    /// is curved.
    ///
    /// Fitted again after a move, which may round a side an ulp shorter than its radii. The
    /// curves are built from these corners and every analytic route reads them, so no reader
    /// fits them for itself. A shape with a value that is not finite has no outline and stays as
    /// given.
    pub(super) fn fitted(self) -> Self {
        match self {
            Self::RRect(rrect) if rrect.is_rect() => Self::Rect(rrect.rect),
            Self::RSuperellipse(rse) if rse.is_rect() => Self::Rect(rse.outer_rect()),
            Self::RRect(rrect) if rrect.is_finite() => {
                let rrect = rrect.normalized();
                if rrect.is_rect() {
                    Self::Rect(rrect.rect)
                } else {
                    Self::RRect(rrect)
                }
            }
            Self::RSuperellipse(rse) if rse.is_finite() => {
                let rse = rse.normalized();
                if rse.is_rect() {
                    Self::Rect(rse.outer_rect())
                } else {
                    Self::RSuperellipse(rse)
                }
            }
            Self::None
            | Self::Rect(_)
            | Self::Oval(_)
            | Self::RRect(_)
            | Self::RSuperellipse(_) => self,
        }
    }

    /// Whether a path of this shape, its corners [`Self::fitted`], may leave its curves
    /// unbuilt: no shape, or a rounded rectangle / rounded superellipse the GPU fills and
    /// shadows from its hint without reading curves.
    ///
    /// That is every rounded rectangle with a side and corners that are finite, and a rounded
    /// superellipse whose corners are circular, each radius at most half its shorter side:
    /// shapes `flui-engine`'s direct instanced SDF fill accepts. Any other shape is drawn from
    /// its curves, so it builds them at once and its clones share them. Every coordinate is
    /// within `DEFERRED_LIMIT`, so the curves built later are finite, as the path's flag
    /// already says, and stay inside [`Self::bounds`], whose widening is still above a
    /// coordinate's rounding there.
    pub(super) fn may_defer(self) -> bool {
        /// Far beyond any coordinate a frame lays out, and low enough that a coordinate's
        /// rounding (about 1e-7 at this size) stays far below [`CURVE_TOLERANCE`].
        const DEFERRED_LIMIT: f64 = 1e9;
        let small = |value: f64| value.is_finite() && value.abs() <= DEFERRED_LIMIT;
        let extent = |bounds: Rect<f64>| {
            let (width, height) = (
                bounds.right() - bounds.left(),
                bounds.bottom() - bounds.top(),
            );
            ([bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
                .into_iter()
                .all(small)
                && width >= 0.0
                && height >= 0.0)
                .then_some((width, height))
        };
        match self {
            Self::None => true,
            Self::Rect(_) | Self::Oval(_) => false,
            Self::RRect(rrect) => extent(rrect.bounding_rect()).is_some() && rrect.is_finite(),
            Self::RSuperellipse(rse) => {
                let Some((width, height)) = extent(rse.outer_rect()) else {
                    return false;
                };
                let fits = width.min(height) * 0.5;
                rsuperellipse_corners(&rse)
                    .into_iter()
                    .all(|radius| radius.x == radius.y && radius.x >= 0.0 && radius.x <= fits)
            }
        }
    }

    /// Bounds that hold the curves built for the shape: the box widened by
    /// [`CURVE_TOLERANCE`], the most its corner curves stray outside the true outline.
    /// Only a rounded rectangle, a circular-corner rounded superellipse, or an empty path
    /// leaves its curves unbuilt ([`Self::may_defer`]).
    pub(super) fn bounds(self) -> Rect<f64> {
        match self {
            Self::RRect(rrect) => rrect.bounding_rect().expand(CURVE_TOLERANCE),
            Self::RSuperellipse(rse) => rse.outer_rect().expand(CURVE_TOLERANCE),
            Self::None | Self::Rect(_) | Self::Oval(_) => Rect::ZERO,
        }
    }
}

/// The corners of `shape`, clockwise from the top left.
fn rsuperellipse_corners(shape: &RSuperellipse) -> [Radius<f64>; 4] {
    [
        shape.tl_radius(),
        shape.tr_radius(),
        shape.br_radius(),
        shape.bl_radius(),
    ]
}

impl Path {
    /// Creates a path consisting of a single rectangle.
    #[must_use]
    pub fn rectangle(rect: Rect<f64>) -> Self {
        Self::of_shape(ShapeHint::Rect(rect))
    }

    /// Creates a path consisting of a single oval inscribed in `rect`.
    #[must_use]
    pub fn oval(rect: Rect<f64>) -> Self {
        Self::of_shape(ShapeHint::Oval(rect))
    }

    /// Creates a circular path around `center` with the given `radius`.
    #[must_use]
    pub fn circle(center: Point<f64>, radius: f64) -> Self {
        Self::oval(Rect::from_ltrb(
            center.x - radius,
            center.y - radius,
            center.x + radius,
            center.y + radius,
        ))
    }

    /// Creates a closed polygon through `points`.
    #[must_use]
    pub fn polygon(points: &[Point<f64>]) -> Self {
        let mut path = Self::new();
        if let Some((first, rest)) = points.split_first() {
            path.move_to(*first);
            for point in rest {
                path.line_to(*point);
            }
            path.close();
        }
        path
    }

    /// Creates a path consisting of a single arc on the oval inscribed in `rect`, starting at
    /// `start_angle` and sweeping by `sweep_angle` (both in radians, clockwise in y-down
    /// coordinates).
    #[must_use]
    pub fn arc(rect: Rect<f64>, start_angle: f64, sweep_angle: f64) -> Self {
        let mut path = Self::new();
        path.add_arc(rect, start_angle, sweep_angle);
        path
    }

    /// Creates a path outlining a rounded rectangle, each corner an elliptical quarter arc.
    ///
    /// The path is the rounded rectangle as it is drawn, and [`Self::rrect_hint`] answers that
    /// one: a corner zero or negative on either axis is square, and radii longer than their
    /// sides are scaled to fit them ([`RRect::normalized`]), so a radius of 9999 makes a pill.
    /// A rounded rectangle with no rounding is a plain rectangle.
    #[must_use]
    pub fn from_rrect(rrect: RRect) -> Self {
        Self::of_shape(ShapeHint::RRect(rrect).fitted())
    }

    /// Adds the outline of `rrect`, whose corners are [`ShapeHint::fitted`], as one contour,
    /// each corner an elliptical quarter arc joined to the edges around it.
    pub(super) fn add_rrect_contour(&mut self, rrect: RRect) {
        use std::f64::consts::{FRAC_PI_2, PI};
        if !rrect.is_finite() {
            self.move_to(Point::new(f64::NAN, f64::NAN));
            return;
        }
        let rect = rrect.bounding_rect();
        let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
        let (tl, tr, br, bl) = (
            rrect.top_left,
            rrect.top_right,
            rrect.bottom_right,
            rrect.bottom_left,
        );
        let corner = |path: &mut Self, x: f64, y: f64, rx: f64, ry: f64, start: f64| {
            if rx > 0.0 && ry > 0.0 {
                path.add_arc(
                    Rect::from_ltrb(x - rx, y - ry, x + rx, y + ry),
                    start,
                    FRAC_PI_2,
                );
            }
        };

        self.move_to(Point::new(l + tl.x, t));
        self.line_to(Point::new(r - tr.x, t));
        corner(self, r - tr.x, t + tr.y, tr.x, tr.y, -FRAC_PI_2);
        self.line_to(Point::new(r, b - br.y));
        corner(self, r - br.x, b - br.y, br.x, br.y, 0.0);
        self.line_to(Point::new(l + bl.x, b));
        corner(self, l + bl.x, b - bl.y, bl.x, bl.y, FRAC_PI_2);
        self.line_to(Point::new(l, t + tl.y));
        corner(self, l + tl.x, t + tl.y, tl.x, tl.y, PI);
        self.close();
    }

    /// Creates a path outlining a rounded superellipse (`n = 4` squircle), each corner a
    /// fourth-order superellipse quadrant joined smoothly to the straight edges.
    ///
    /// The path is the shape as it is drawn, and [`Self::rsuperellipse_hint`] answers that one,
    /// its corners fitted as [`Self::from_rrect`] fits them. A rounded superellipse with no
    /// rounding is a plain rectangle.
    #[must_use]
    pub fn from_rsuperellipse(rsuperellipse: RSuperellipse) -> Self {
        Self::of_shape(ShapeHint::RSuperellipse(rsuperellipse).fitted())
    }

    /// Adds the outline of `shape`, whose corners are [`ShapeHint::fitted`], as one clockwise
    /// contour, splitting each `n = 4` corner quadrant at `X = Y = 2^(-1/4)` into two smooth
    /// Hermite cubic halves so neither endpoint suffers a tangent singularity and every control
    /// point stays inside `outer_rect()`.
    pub(super) fn add_rsuperellipse_contour(&mut self, shape: RSuperellipse) {
        if !shape.is_finite() {
            self.move_to(Point::new(f64::NAN, f64::NAN));
            return;
        }
        let rect = shape.outer_rect();
        let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
        let (tl, tr, br, bl) = (
            shape.tl_radius(),
            shape.tr_radius(),
            shape.br_radius(),
            shape.bl_radius(),
        );

        let mid = 0.5_f64.powf(0.25);
        // Evaluates `(X, Y, dX/ds, dY/ds)` on Half 1 (`X = param` in `[0, mid]`).
        let half1 = |param: f64| -> (f64, f64, f64, f64) {
            let p4 = (param * param) * (param * param);
            let one_minus = (1.0 - p4).max(1e-30);
            let val_y = one_minus.powf(0.25);
            let dy = -(param * param * param) * one_minus.powf(-0.75);
            (param, val_y, 1.0, dy)
        };
        // Evaluates `(X, Y, dX/ds, dY/ds)` on Half 2 (`Y = mid - param`, `param` in `[0, mid]`).
        let half2 = |param: f64| -> (f64, f64, f64, f64) {
            let val_y = (mid - param).max(0.0);
            let y4 = (val_y * val_y) * (val_y * val_y);
            let one_minus = (1.0 - y4).max(1e-30);
            let val_x = one_minus.powf(0.25);
            let dx = (val_y * val_y * val_y) * one_minus.powf(-0.75);
            (val_x, val_y, dx, -1.0)
        };

        let emit_quadrant = |path: &mut Self, map: &dyn Fn(f64, f64) -> Point<f64>| {
            const SUB_SEGMENTS: u32 = 4;
            let step = mid / f64::from(SUB_SEGMENTS);
            let halves: [&dyn Fn(f64) -> (f64, f64, f64, f64); 2] = [&half1, &half2];
            for half in halves {
                for seg in 0..SUB_SEGMENTS {
                    let s0 = f64::from(seg) * step;
                    let s1 = s0 + step;
                    let (x0, y0, dx0, dy0) = half(s0);
                    let (x1, y1, dx1, dy1) = half(s1);
                    let c0x = (x0 + dx0 * (step / 3.0)).clamp(0.0, 1.0);
                    let c0y = (y0 + dy0 * (step / 3.0)).clamp(0.0, 1.0);
                    let c1x = (x1 - dx1 * (step / 3.0)).clamp(0.0, 1.0);
                    let c1y = (y1 - dy1 * (step / 3.0)).clamp(0.0, 1.0);
                    path.cubic_to(map(c0x, c0y), map(c1x, c1y), map(x1, y1));
                }
            }
        };

        self.move_to(Point::new(left + tl.x, top));
        self.line_to(Point::new(right - tr.x, top));
        if tr.x > 0.0 && tr.y > 0.0 {
            let (cx, cy) = (right - tr.x, top + tr.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx + tr.x * ux, cy - tr.y * uy));
        }
        self.line_to(Point::new(right, bottom - br.y));
        if br.x > 0.0 && br.y > 0.0 {
            let (cx, cy) = (right - br.x, bottom - br.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx + br.x * uy, cy + br.y * ux));
        }
        self.line_to(Point::new(left + bl.x, bottom));
        if bl.x > 0.0 && bl.y > 0.0 {
            let (cx, cy) = (left + bl.x, bottom - bl.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx - bl.x * ux, cy + bl.y * uy));
        }
        self.line_to(Point::new(left, top + tl.y));
        if tl.x > 0.0 && tl.y > 0.0 {
            let (cx, cy) = (left + tl.x, top + tl.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx - tl.x * uy, cy - tl.y * ux));
        }
        self.close();
    }

    /// The rectangle this path was built from by [`Self::rectangle`], or by a constructor of a
    /// rounded shape whose corners are all square, while nothing else has been added to it.
    #[must_use]
    pub fn rect_hint(&self) -> Option<Rect<f64>> {
        match self.shape() {
            ShapeHint::Rect(rect) => Some(rect),
            _ => None,
        }
    }

    /// The bounding rectangle of the oval this path was built from by [`Self::oval`] or
    /// [`Self::circle`], while nothing else has been added to it.
    #[must_use]
    pub fn oval_hint(&self) -> Option<Rect<f64>> {
        match self.shape() {
            ShapeHint::Oval(rect) => Some(rect),
            _ => None,
        }
    }

    /// The rounded rectangle this path was built from by [`Self::from_rrect`], with the radii
    /// it is drawn with ([`RRect::normalized`]), while nothing else has been added to it.
    ///
    /// A rounded rectangle whose corners are all square, each zero or negative on an axis, is
    /// a rectangle: it answers `None` here and `Some` from [`Self::rect_hint`].
    #[must_use]
    pub fn rrect_hint(&self) -> Option<RRect> {
        match self.shape() {
            ShapeHint::RRect(rrect) => Some(rrect),
            _ => None,
        }
    }

    /// The rounded superellipse this path was built from by [`Self::from_rsuperellipse`],
    /// with the radii it is drawn with, while nothing else has been added to it.
    ///
    /// A rounded superellipse whose corners are all square, each zero or negative on an axis,
    /// is a rectangle: it answers `None` here and `Some` from [`Self::rect_hint`].
    #[must_use]
    pub fn rsuperellipse_hint(&self) -> Option<RSuperellipse> {
        match self.shape() {
            ShapeHint::RSuperellipse(rse) => Some(rse),
            _ => None,
        }
    }
}
