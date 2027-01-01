//! Rounded rectangle type.
//!
//! API design inspired by kurbo.

use super::{
    Point, Rect, Size,
    coordinate::{CoordinateSpace, NumericUnit},
};

/// A radius value with separate horizontal and vertical components.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[repr(C)]
pub struct Radius<T: CoordinateSpace = f64> {
    /// Horizontal radius.
    pub x: T,
    /// Vertical radius.
    pub y: T,
}

// ============================================================================
// Constants (generic over Unit)
// ============================================================================

impl<T: CoordinateSpace> Radius<T> {
    /// Creates a zero radius.
    #[inline]
    pub fn zero() -> Self {
        Self {
            x: T::zero(),
            y: T::zero(),
        }
    }
}

// ============================================================================
// Logical-pixel (`f64`) constants
// ============================================================================

impl Radius<f64> {
    /// A zero radius constant.
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    /// Whether both radii are finite (not infinity or NaN).
    #[inline]
    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

// ============================================================================
// Basic Constructors (generic over Unit)
// ============================================================================

impl<T: CoordinateSpace> Radius<T> {
    /// Creates a radius with separate horizontal and vertical values.
    #[inline]
    #[must_use]
    pub const fn new(x: T, y: T) -> Self {
        Self { x, y }
    }

    /// Creates a circular radius (same horizontal and vertical).
    #[inline]
    #[must_use]
    pub const fn circular(r: T) -> Self {
        Self::new(r, r)
    }

    /// Creates an elliptical radius with separate horizontal and vertical
    /// values.
    #[inline]
    #[must_use]
    pub const fn elliptical(x: T, y: T) -> Self {
        Self::new(x, y)
    }

    /// Checks if this radius is zero.
    #[inline]
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.x == T::zero() && self.y == T::zero()
    }

    /// Checks if this radius is circular (x equals y).
    #[inline]
    #[must_use]
    pub fn is_circular(&self) -> bool {
        self.x == self.y
    }
}

// ============================================================================
// Numeric Unit Operations
// ============================================================================

impl<T: NumericUnit> Radius<T>
where
    T: std::ops::Mul<f64, Output = T>,
{
    /// Scales this radius by a factor.
    #[inline]
    #[must_use]
    pub fn scale(&self, factor: f64) -> Self {
        Self::new(self.x * factor, self.y * factor)
    }

    /// Linearly interpolates between two radii.
    #[inline]
    #[must_use]
    pub fn lerp(a: Self, b: Self, t: f64) -> Self {
        Self::new(a.x * (1.0 - t) + b.x * t, a.y * (1.0 - t) + b.y * t)
    }
}

impl<T: NumericUnit + PartialOrd> Radius<T> {
    /// Clamps this radius to maximum values.
    #[inline]
    #[must_use]
    pub fn clamp(&self, max_x: T, max_y: T) -> Self {
        Self::new(
            if self.x > max_x { max_x } else { self.x },
            if self.y > max_y { max_y } else { self.y },
        )
    }
}

// ============================================================================
// Default Implementation
// ============================================================================

impl<T: CoordinateSpace> Default for Radius<T> {
    fn default() -> Self {
        Self::new(T::zero(), T::zero())
    }
}

/// A rounded rectangle with independent corner radii.
#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RRect {
    /// The base rectangle.
    pub rect: Rect<f64>,
    /// Top-left corner radius.
    pub top_left: Radius<f64>,
    /// Top-right corner radius.
    pub top_right: Radius<f64>,
    /// Bottom-right corner radius.
    pub bottom_right: Radius<f64>,
    /// Bottom-left corner radius.
    pub bottom_left: Radius<f64>,
}

// ============================================================================
// Constructors
// ============================================================================

impl RRect {
    /// Creates a rounded rectangle with independent corner radii.
    #[inline]
    #[must_use]
    pub const fn new(
        rect: Rect<f64>,
        top_left: Radius<f64>,
        top_right: Radius<f64>,
        bottom_right: Radius<f64>,
        bottom_left: Radius<f64>,
    ) -> Self {
        Self {
            rect,
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    /// Creates a rounded rectangle with the same radius for all corners.
    #[inline]
    #[must_use]
    pub const fn from_rect_and_radius(rect: Rect<f64>, radius: Radius<f64>) -> Self {
        Self::new(rect, radius, radius, radius, radius)
    }

    /// Creates a rounded rectangle with a circular radius for all corners.
    #[inline]
    #[must_use]
    pub const fn from_rect_circular(rect: Rect<f64>, radius: f64) -> Self {
        Self::from_rect_and_radius(rect, Radius::circular(radius))
    }

    /// Creates a rounded rectangle with an elliptical radius for all corners.
    #[inline]
    #[must_use]
    pub const fn from_rect_elliptical(rect: Rect<f64>, radius_x: f64, radius_y: f64) -> Self {
        Self::from_rect_and_radius(rect, Radius::elliptical(radius_x, radius_y))
    }

    /// Creates a rounded rectangle with separate x and y radii for all corners.
    #[inline]
    #[must_use]
    pub const fn from_rect_xy(rect: Rect<f64>, radius_x: f64, radius_y: f64) -> Self {
        Self::from_rect_elliptical(rect, radius_x, radius_y)
    }

    /// Creates a rounded rectangle with independent corner radii.
    #[inline]
    #[must_use]
    pub const fn from_rect_and_corners(
        rect: Rect<f64>,
        top_left: Radius<f64>,
        top_right: Radius<f64>,
        bottom_right: Radius<f64>,
        bottom_left: Radius<f64>,
    ) -> Self {
        Self::new(rect, top_left, top_right, bottom_right, bottom_left)
    }

    /// Creates a rounded rectangle from position, size, and circular radius.
    #[inline]
    #[must_use]
    pub fn from_xywh_circular(x: f64, y: f64, width: f64, height: f64, radius: f64) -> Self {
        Self::from_rect_circular(Rect::from_xywh(x, y, width, height), radius)
    }

    /// Creates a rounded rectangle from a plain rectangle (no rounding).
    #[inline]
    #[must_use]
    pub const fn from_rect(rect: Rect<f64>) -> Self {
        Self::from_rect_and_radius(rect, Radius::ZERO)
    }
}

// ============================================================================
// Accessors
// ============================================================================

impl RRect {
    /// Returns the left edge x-coordinate.
    #[inline]
    #[must_use]
    pub fn left(&self) -> f64 {
        self.rect.left()
    }

    /// Returns the top edge y-coordinate.
    #[inline]
    #[must_use]
    pub fn top(&self) -> f64 {
        self.rect.top()
    }

    /// Returns the right edge x-coordinate.
    #[inline]
    #[must_use]
    pub fn right(&self) -> f64 {
        self.rect.right()
    }

    /// Returns the bottom edge y-coordinate.
    #[inline]
    #[must_use]
    pub fn bottom(&self) -> f64 {
        self.rect.bottom()
    }

    /// Returns the width of the rectangle.
    #[inline]
    #[must_use]
    pub fn width(&self) -> f64 {
        self.rect.width()
    }

    /// Returns the height of the rectangle.
    #[inline]
    #[must_use]
    pub fn height(&self) -> f64 {
        self.rect.height()
    }

    /// Returns the size of the rectangle.
    #[inline]
    #[must_use]
    pub fn size(&self) -> Size<f64> {
        self.rect.size()
    }

    /// Returns the center point of the rectangle.
    #[inline]
    #[must_use]
    pub fn center(&self) -> Point<f64> {
        self.rect.center()
    }

    /// Returns the bounding rectangle (without rounded corners).
    #[inline]
    #[must_use]
    pub const fn bounding_rect(&self) -> Rect<f64> {
        self.rect
    }
}

// ============================================================================
// Queries
// ============================================================================

impl RRect {
    /// Checks if this is a plain rectangle (all radii are zero).
    #[inline]
    #[must_use]
    pub fn is_rect(&self) -> bool {
        self.top_left.is_zero()
            && self.top_right.is_zero()
            && self.bottom_right.is_zero()
            && self.bottom_left.is_zero()
    }

    /// Checks if all corners have circular radii.
    #[inline]
    #[must_use]
    pub fn is_circular(&self) -> bool {
        self.top_left.is_circular()
            && self.top_right.is_circular()
            && self.bottom_right.is_circular()
            && self.bottom_left.is_circular()
    }

    /// Checks if all corners have the same radius.
    #[inline]
    #[must_use]
    pub fn is_uniform(&self) -> bool {
        self.top_left == self.top_right
            && self.top_right == self.bottom_right
            && self.bottom_right == self.bottom_left
    }

    /// Checks if this has any rounding (opposite of is_rect).
    #[inline]
    #[must_use]
    pub fn has_rounding(&self) -> bool {
        !self.is_rect()
    }

    /// Checks if the rectangle is empty.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rect.is_empty()
    }

    /// Whether the box and the corners are finite (not infinity or NaN).
    #[inline]
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.rect.is_finite()
            && self.top_left.is_finite()
            && self.top_right.is_finite()
            && self.bottom_right.is_finite()
            && self.bottom_left.is_finite()
    }

    /// Returns the maximum radius value across all corners.
    #[inline]
    #[must_use]
    pub fn max_radius(&self) -> f64 {
        let max_x = self
            .top_left
            .x
            .max(self.top_right.x)
            .max(self.bottom_right.x)
            .max(self.bottom_left.x);
        let max_y = self
            .top_left
            .y
            .max(self.top_right.y)
            .max(self.bottom_right.y)
            .max(self.bottom_left.y);
        max_x.max(max_y)
    }

    /// Computes the area of the rounded rectangle.
    #[inline]
    #[must_use]
    pub fn area(&self) -> f64 {
        if self.is_rect() {
            return self.rect.area();
        }

        let rect_area = self.rect.area();
        let corner_cutout =
            |r: Radius<f64>| -> f64 { r.x * r.y * (1.0 - std::f64::consts::FRAC_PI_4) };

        rect_area
            - corner_cutout(self.top_left)
            - corner_cutout(self.top_right)
            - corner_cutout(self.bottom_right)
            - corner_cutout(self.bottom_left)
    }
}

// ============================================================================
// Hit Testing
// ============================================================================

impl RRect {}

// ============================================================================
// Transformations
// ============================================================================

impl RRect {
    /// Scales all corner radii by a factor.
    #[inline]
    #[must_use]
    pub fn scale_radii(&self, factor: f64) -> Self {
        Self::new(
            self.rect,
            self.top_left.scale(factor),
            self.top_right.scale(factor),
            self.bottom_right.scale(factor),
            self.bottom_left.scale(factor),
        )
    }

    /// Translates the rounded rect by an offset; corner radii are
    /// translation-invariant and pass through unchanged.
    ///
    /// Mirrors [`Rect::translate_offset`].
    #[inline]
    #[must_use]
    pub fn translate_offset(&self, offset: crate::geometry::Offset<f64>) -> Self {
        Self {
            rect: self.rect.translate_offset(offset),
            ..*self
        }
    }

    /// Moves the edges *and the corner radii* outward by `delta`.
    ///
    /// The radii have to travel with the edges: a corner keeps its shape only
    /// if its radius grows by the same amount the box did. Holding them fixed
    /// produces a rounded rect whose corners are too tight for the box they
    /// bound, which shows up as a border of uneven thickness wherever an
    /// inflated and a deflated copy are drawn as a ring.
    ///
    /// Each radius axis is clamped at zero independently, so a `delta` past one
    /// axis's radius squares the corner off on that axis alone.
    #[inline]
    #[must_use]
    pub fn inflate(&self, delta: f64) -> Self {
        let grow = |radius: Radius<f64>| {
            Radius::new((radius.x + delta).max(0.0), (radius.y + delta).max(0.0))
        };
        Self::new(
            self.rect.inflate(delta, delta),
            grow(self.top_left),
            grow(self.top_right),
            grow(self.bottom_right),
            grow(self.bottom_left),
        )
    }

    /// Moves the edges and corner radii inward by `delta` — see
    /// [`Self::inflate`], of which this is the negation.
    #[inline]
    #[must_use]
    pub fn inset(&self, delta: f64) -> Self {
        self.inflate(-delta)
    }

    /// Clamps all corner radii to fit within the rectangle dimensions.
    #[inline]
    #[must_use]
    pub fn clamp_radii(&self) -> Self {
        let max_x = self.width() * 0.5;
        let max_y = self.height() * 0.5;

        Self::new(
            self.rect,
            self.top_left.clamp(max_x, max_y),
            self.top_right.clamp(max_x, max_y),
            self.bottom_right.clamp(max_x, max_y),
            self.bottom_left.clamp(max_x, max_y),
        )
    }

    /// Returns a copy with the corner radii it is drawn with.
    ///
    /// A corner without a positive radius on both axes is square, and takes no
    /// room from its neighbours. Where two radii along one edge then add up to
    /// more than that edge, every radius shrinks by the same factor, keeping
    /// each corner's x/y ratio, the CSS and Skia rule, so a
    /// `BorderRadius::circular(100)` on a 200x20 box is the 10-radius pill it
    /// paints as. Curved corners that already fit keep their radii. A radius that
    /// is not a number, on a corner nothing else squares, squares them all. Each
    /// corner of the copy is positive and finite on both axes or zero on both.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let [top_left, top_right, bottom_right, bottom_left] = drawn_radii(
            [
                self.top_left,
                self.top_right,
                self.bottom_right,
                self.bottom_left,
            ],
            self.width(),
            self.height(),
        );
        Self::new(self.rect, top_left, top_right, bottom_right, bottom_left)
    }

    /// Whether `point` lies inside the rounded rectangle as it is drawn:
    /// inside the base rect, and — where it falls in a corner's radius box —
    /// inside that corner's ellipse, with the radii [normalized] to the
    /// rectangle. A corner with a zero radius on either axis is a square
    /// corner.
    ///
    /// [normalized]: Self::normalized
    #[must_use]
    pub fn contains(&self, point: Point<f64>) -> bool {
        if !self.rect.contains(point) {
            return false;
        }
        let shape = self.normalized();
        let (x, y) = (point.x, point.y);
        let (left, top, right, bottom) = (self.left(), self.top(), self.right(), self.bottom());
        // Each corner: (its ellipse centre, its radii, whether `point` is in
        // its radius box). A box `point` falls in excludes it when it lies
        // outside that corner's ellipse; normalized radii keep boxes on one
        // edge apart, but two diagonal corners' boxes can still overlap, so
        // every box is consulted.
        let corners = [
            (
                shape.top_left,
                left,
                top,
                x < left + shape.top_left.x,
                y < top + shape.top_left.y,
            ),
            (
                shape.top_right,
                right,
                top,
                x > right - shape.top_right.x,
                y < top + shape.top_right.y,
            ),
            (
                shape.bottom_right,
                right,
                bottom,
                x > right - shape.bottom_right.x,
                y > bottom - shape.bottom_right.y,
            ),
            (
                shape.bottom_left,
                left,
                bottom,
                x < left + shape.bottom_left.x,
                y > bottom - shape.bottom_left.y,
            ),
        ];
        for (radius, edge_x, edge_y, in_x, in_y) in corners {
            let (rx, ry) = (radius.x, radius.y);
            if !(in_x && in_y) || rx <= 0.0 || ry <= 0.0 {
                continue;
            }
            let cx = if edge_x == left {
                left + rx
            } else {
                right - rx
            };
            let cy = if edge_y == top { top + ry } else { bottom - ry };
            let (nx, ny) = ((x - cx) / rx, (y - cy) / ry);
            if nx * nx + ny * ny > 1.0 {
                return false;
            }
        }
        true
    }

    /// Returns the center points of each corner's radius.
    #[inline]
    #[must_use]
    pub fn corner_centers(&self) -> [Point<f64>; 4] {
        [
            Point::new(self.left() + self.top_left.x, self.top() + self.top_left.y),
            Point::new(
                self.right() - self.top_right.x,
                self.top() + self.top_right.y,
            ),
            Point::new(
                self.right() - self.bottom_right.x,
                self.bottom() - self.bottom_right.y,
            ),
            Point::new(
                self.left() + self.bottom_left.x,
                self.bottom() - self.bottom_left.y,
            ),
        ]
    }

    /// Linearly interpolates between two rounded rectangles.
    #[inline]
    #[must_use]
    pub fn lerp(a: Self, b: Self, t: f64) -> Self {
        Self::new(
            a.rect.lerp(b.rect, t),
            Radius::lerp(a.top_left, b.top_left, t),
            Radius::lerp(a.top_right, b.top_right, t),
            Radius::lerp(a.bottom_right, b.bottom_right, t),
            Radius::lerp(a.bottom_left, b.bottom_left, t),
        )
    }
}

/// The radii a rounded shape with `radii` is drawn with in a `width` x `height` box, both
/// `[top_left, top_right, bottom_right, bottom_left]`: a corner without a positive radius on both
/// axes is square, and the others are scaled by the one factor that fits them
/// ([`radii_fit_factor`]). Each is positive and finite on both axes or [`Radius::ZERO`].
pub(super) fn drawn_radii(radii: [Radius<f64>; 4], width: f64, height: f64) -> [Radius<f64>; 4] {
    // Squared before the rest are fitted: a corner that is not drawn takes no room. A radius that is
    // not a number, beside one that is not zero or less, is left to the factor, which is zero for it.
    let curved = radii.map(|radius| {
        if radius.x <= 0.0 || radius.y <= 0.0 {
            Radius::ZERO
        } else {
            radius
        }
    });
    let factor = radii_fit_factor(curved, width, height);
    curved.map(|radius| {
        let scaled = Radius::new(radius.x * factor, radius.y * factor);
        // No curve is left of a tiny radius that scales to nothing, nor of an infinite one: scaled by
        // zero it is not a number, and along an infinite side it stays infinite.
        let is_curved = |length: f64| length > 0.0 && length.is_finite();
        if is_curved(scaled.x) && is_curved(scaled.y) {
            scaled
        } else {
            Radius::ZERO
        }
    })
}

/// The one factor every rounded shape scales its radii by to fit a
/// `width` x `height` box: the largest `k <= 1` for which each edge's two
/// radii, scaled by it, sum to at most that edge.
///
/// Radii are `[top_left, top_right, bottom_right, bottom_left]`. Radii that
/// fit answer 1, so fitting a fitted shape changes nothing. The factor is
/// computed without the sum of radii that do not fit, so finite radii whose
/// sum would overflow still fit. A non-positive pair leaves its edge
/// unconstrained.
fn radii_fit_factor(
    [top_left, top_right, bottom_right, bottom_left]: [Radius<f64>; 4],
    width: f64,
    height: f64,
) -> f64 {
    let edges = [
        (top_left.x, top_right.x, width),
        (bottom_left.x, bottom_right.x, width),
        (top_left.y, bottom_left.y, height),
        (top_right.y, bottom_right.y, height),
    ];
    // NaN radii and edges fit nothing.
    let fits = |factor: f64, (a, b, extent): (f64, f64, f64)| {
        (a <= 0.0 && b <= 0.0) || a.max(0.0) * factor + b.max(0.0) * factor <= extent
    };
    let mut factor = 1.0_f64;
    for (a, b, extent) in edges {
        let edge_factor = if a.is_nan() || b.is_nan() || extent.is_nan() {
            0.0
        } else if fits(1.0, (a, b, extent)) {
            1.0
        } else if extent <= 0.0 || a.max(b) == f64::INFINITY {
            0.0
        } else {
            let maximum = a.max(b);
            (extent / maximum) / (a.max(0.0) / maximum + b.max(0.0) / maximum)
        };
        factor = factor.min(edge_factor);
    }
    // The factor and the radii it scales are rounded, so two of them may sum
    // to an ulp or two past their edge. Every edge that constrains the factor
    // is positive and finite here, so a step down for each of those ulps ends
    // it. One factor for all corners, so a circular one stays circular.
    while factor > 0.0 && !edges.into_iter().all(|edge| fits(factor, edge)) {
        factor = factor.next_down();
    }
    factor
}

// ============================================================================
// Conversions
// ============================================================================

impl From<Rect<f64>> for RRect {
    fn from(rect: Rect<f64>) -> Self {
        Self::from_rect(rect)
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inset_shrinks_the_radii_and_clamps_them_at_zero() {
        let rrect = RRect::from_rect_and_radius(
            Rect::from_ltrb(0.0, 0.0, 40.0, 40.0),
            Radius::circular(6.0),
        );

        // The common case: an inner ring for a 2 px border.
        let inner = rrect.inset(2.0);
        assert_eq!(inner.rect, Rect::from_ltrb(2.0, 2.0, 38.0, 38.0));
        assert_eq!(inner.top_left, Radius::circular(4.0));

        // Past the radius the corner squares off rather than inverting.
        let squared = rrect.inset(10.0);
        assert_eq!(squared.top_left, Radius::circular(0.0));
        assert_eq!(squared.bottom_left, Radius::circular(0.0));
    }

    /// The radii `normalized` answers are the ones drawn: two along an edge
    /// never sum past it, whatever the rounding, so fitting them again changes
    /// nothing, and a pill given one radius for all corners has exactly half
    /// its shorter side at most.
    #[test]
    fn fitted_radii_sum_to_at_most_their_edges() {
        // xorshift64: the same boxes on every run.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut below = |bound: f64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1_u64 << 53) as f64 * bound
        };
        let goals = crate::testing::goals::Goals::new();
        let scaled = goals.must_times(15_000, "a box had radii to fit");
        for round in 0..20_000 {
            let rect = Rect::from_xywh(below(2000.0), below(2000.0), below(300.0), below(80.0));
            let mut corner = || Radius::elliptical(below(120.0), below(120.0));
            let pill = Radius::circular(9999.0);
            let given = if round % 2 == 0 {
                RRect::from_rect_and_corners(rect, corner(), corner(), corner(), corner())
            } else {
                RRect::from_rect_and_radius(rect, pill)
            };
            let fitted = given.normalized();
            let (width, height) = (fitted.width(), fitted.height());
            let (tl, tr) = (fitted.top_left, fitted.top_right);
            let (br, bl) = (fitted.bottom_right, fitted.bottom_left);
            assert!(tl.x + tr.x <= width, "{given:?}");
            assert!(bl.x + br.x <= width, "{given:?}");
            assert!(tl.y + bl.y <= height, "{given:?}");
            assert!(tr.y + br.y <= height, "{given:?}");
            assert_eq!(fitted.normalized(), fitted, "{given:?}");
            if round % 2 == 1 {
                let half = width.min(height) * 0.5;
                assert!(
                    tl.x == tl.y && tl.x <= half && half - tl.x <= half * 1e-12,
                    "{given:?}"
                );
            }
            scaled.reach_if(fitted != given);
        }
    }

    #[test]
    fn radii_fit_factor_clamps_negative_and_non_finite_radii() {
        let neg_and_pos = radii_fit_factor(
            [
                Radius::circular(-20.0),
                Radius::circular(20.0),
                Radius::ZERO,
                Radius::ZERO,
            ],
            10.0,
            10.0,
        );
        assert_eq!(
            neg_and_pos, 0.5,
            "a negative corner radius must not cancel out a positive adjacent radius"
        );

        let infinite_radius = radii_fit_factor(
            [
                Radius::circular(f64::INFINITY),
                Radius::circular(10.0),
                Radius::ZERO,
                Radius::ZERO,
            ],
            20.0,
            20.0,
        );
        assert_eq!(
            infinite_radius, 0.0,
            "an infinite corner radius must not produce NaN.min(1.0) == 1.0"
        );

        assert_eq!(
            radii_fit_factor(
                [
                    Radius::circular(f64::NAN),
                    Radius::ZERO,
                    Radius::ZERO,
                    Radius::ZERO
                ],
                20.0,
                20.0
            ),
            0.0,
            "NaN radius must clamp fit factor to 0.0"
        );
        assert_eq!(
            radii_fit_factor(
                [
                    Radius::circular(10.0),
                    Radius::ZERO,
                    Radius::ZERO,
                    Radius::ZERO
                ],
                -5.0,
                20.0
            ),
            0.0,
            "non-positive extent must clamp positive radius fit factor to 0.0"
        );

        let rect = Rect::from_xywh(0.0, 0.0, 20.0, 20.0);
        let rrect_inf = RRect::new(
            rect,
            Radius::circular(f64::INFINITY),
            Radius::circular(-5.0),
            Radius::circular(f64::NAN),
            Radius::circular(4.0),
        )
        .normalized();
        assert_eq!(rrect_inf.top_left, Radius::ZERO);
        assert_eq!(rrect_inf.top_right, Radius::ZERO);
        assert_eq!(rrect_inf.bottom_right, Radius::ZERO);
        assert_eq!(rrect_inf.bottom_left, Radius::ZERO);

        let rsuper = crate::geometry::RSuperellipse::from_rect_and_corners(
            rect,
            Radius::circular(f64::INFINITY),
            Radius::circular(-5.0),
            Radius::circular(f64::NAN),
            Radius::circular(4.0),
        );
        let rsuper_norm = rsuper.normalized();
        assert_eq!(rsuper_norm.tl_radius(), Radius::ZERO);
        assert_eq!(rsuper_norm.tr_radius(), Radius::ZERO);
        assert_eq!(rsuper_norm.br_radius(), Radius::ZERO);
        assert_eq!(rsuper_norm.bl_radius(), Radius::ZERO);
        assert!(
            rsuper.contains(Point::new(10.0, 10.0)),
            "center point must remain inside RSuperellipse with sanitized non-finite radii"
        );

        let rrect_neg_positive = RRect::new(
            rect,
            Radius::circular(-5.0),
            Radius::circular(f64::NEG_INFINITY),
            Radius::circular(20.0),
            Radius::ZERO,
        )
        .normalized();
        assert_eq!(rrect_neg_positive.top_left, Radius::ZERO);
        assert_eq!(rrect_neg_positive.top_right, Radius::ZERO);
        assert_eq!(rrect_neg_positive.bottom_right, Radius::circular(20.0));
        assert_eq!(rrect_neg_positive.bottom_left, Radius::ZERO);

        let rrect_scaled = RRect::new(
            rect,
            Radius::circular(-5.0),
            Radius::circular(20.0),
            Radius::circular(20.0),
            Radius::ZERO,
        )
        .normalized();
        assert_eq!(rrect_scaled.top_left, Radius::ZERO);
        assert_eq!(rrect_scaled.top_right, Radius::circular(10.0));
        assert_eq!(rrect_scaled.bottom_right, Radius::circular(10.0));

        let rsuper_scaled = crate::geometry::RSuperellipse::from_rect_and_corners(
            rect,
            Radius::circular(-5.0),
            Radius::circular(20.0),
            Radius::circular(20.0),
            Radius::circular(f64::NEG_INFINITY),
        )
        .normalized();
        assert_eq!(rsuper_scaled.tl_radius(), Radius::ZERO);
        assert_eq!(rsuper_scaled.tr_radius(), Radius::circular(10.0));
        assert_eq!(rsuper_scaled.br_radius(), Radius::circular(10.0));
        assert_eq!(rsuper_scaled.bl_radius(), Radius::ZERO);

        let big_a = crate::geometry::Circle::new(Point::new(-1.0e308, 0.0), 1.5e308);
        let big_b = crate::geometry::Circle::new(Point::new(1.0e308, 0.0), 1.5e308);
        assert!(big_a.overlaps(&big_b));
        let tiny_a = crate::geometry::Circle::new(Point::new(0.0, 0.0), 1e-200);
        let tiny_b = crate::geometry::Circle::new(Point::new(1e-200, 0.0), 1e-200);
        assert!(tiny_a.overlaps(&tiny_b));

        // Disjoint, tangent, zero, negative, and NaN circles must not overlap.
        let c0 = crate::geometry::Circle::new(Point::new(0.0, 0.0), 10.0);
        let disjoint = crate::geometry::Circle::new(Point::new(25.0, 0.0), 10.0);
        let tangent = crate::geometry::Circle::new(Point::new(20.0, 0.0), 10.0);
        let zero = crate::geometry::Circle::new(Point::new(0.0, 0.0), 0.0);
        let negative = crate::geometry::Circle::new(Point::new(0.0, 0.0), -5.0);
        let nan_r = crate::geometry::Circle::new(Point::new(0.0, 0.0), f64::NAN);
        let nan_c = crate::geometry::Circle::new(Point::new(f64::NAN, 0.0), 10.0);
        assert!(!c0.overlaps(&disjoint));
        assert!(!c0.overlaps(&tangent));
        assert!(!zero.overlaps(&zero));
        assert!(!negative.overlaps(&c0));
        assert!(!c0.overlaps(&negative));
        assert!(!negative.overlaps(&negative));
        assert!(!c0.overlaps(&nan_r));
        assert!(!c0.overlaps(&nan_c));
    }
}
