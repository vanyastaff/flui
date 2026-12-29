//! What of a flat surface in a scene its view shows, and at how many pixels: what an offscreen for
//! it holds (ADR-0543, ADR-0568).

use flui_foundation::geometry::{Matrix4, Rect, Size};
use glam::{DVec2, DVec3};

/// The steps a magnification takes between one and two.
const STEPS_AN_OCTAVE: f64 = 4.0;

/// The most a unit of a surface that lies along the view's axes leans off them for each of its
/// length: the rounding of an `f64` product, not a turn.
const UPRIGHT_SLOPE: f64 = 1e-6;

/// The part of a flat surface that a view shows.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ShownPart {
    /// The least box that holds it, in the surface's units.
    pub part: Rect<f64>,
    /// The most pixels of the view that a unit along each axis of the surface covers in it.
    pub density: [f64; 2],
    /// Whether the axes of the surface lie along the view's, neither turned nor mirrored.
    pub is_upright: bool,
}

impl ShownPart {
    /// The most texels an offscreen of a surface has for one pixel of its view.
    pub const TEXELS_A_PIXEL: f64 = 4.0;

    /// How far from one a magnification may be and still count as one.
    pub const SAME_SCALE: f64 = 0.01;

    /// What a view of `view` pixels shows of `surface`, a box of a plane that `to_clip` takes to the
    /// clip space of the camera, or `None` when it shows none of it.
    ///
    /// The surface is cut by the planes the rasteriser cuts it by, before any divide, so a point at
    /// or behind the camera reaches no arithmetic.
    #[must_use]
    pub fn of(surface: Rect<f64>, to_clip: &Matrix4, view: Size) -> Option<Self> {
        let half_view = DVec2::new(view.width, view.height) / 2.0;
        if !half_view.is_finite() || half_view.min_element() <= 0.0 {
            return None;
        }
        // A clip coordinate of the surface's point `(u, v, 1)`.
        let row = |row: usize| DVec3::new(to_clip.m[row], to_clip.m[4 + row], to_clip.m[12 + row]);
        let [x, y, z, w] = [0, 1, 2, 3].map(row);
        let mut shown = Polygon::of(surface);
        for plane in [z, w - z, w + x, w - x, w + y, w - y] {
            shown = shown.cut(plane);
        }
        let mut min = DVec2::INFINITY;
        let mut max = DVec2::NEG_INFINITY;
        let mut density = DVec2::ZERO;
        let mut is_upright = true;
        for (corner, next) in shown.edges() {
            min = min.min(corner.truncate());
            max = max.max(corner.truncate());
            let depth = [w.dot(corner), w.dot(next)];
            // A point at the camera itself, or a matrix that takes the surface to none, has no density.
            if depth[0] <= 0.0 {
                return None;
            }
            for axis in 0..2 {
                let (along_x, along_y) = (along(x, w, axis), along(y, w, axis));
                let at = |point: DVec3| DVec2::new(along_x.dot(point), along_y.dot(point));
                let unit = [corner, next].map(|point| at(point) * half_view);
                density[axis] = density[axis].max(longest(unit, depth));
                // The view's y runs down as the surface's does, clip space's up.
                let (own, across) = if axis == 0 {
                    (unit[0].x, unit[0].y)
                } else {
                    (-unit[0].y, unit[0].x)
                };
                is_upright &= across.abs() <= own * UPRIGHT_SLOPE;
            }
        }
        let extent = max - min;
        (density.is_finite() && extent.is_finite() && extent.min_element() > 0.0).then(|| Self {
            part: Rect::from_ltrb(min.x, min.y, max.x, max.y),
            density: density.to_array(),
            is_upright,
        })
    }

    /// The step of `magnification`: the least power of the fourth root of two that is no less, and
    /// one for a magnification within a hundredth of one.
    ///
    /// An offscreen of a stepped size keeps it while a camera moves within the step, and has under
    /// 1.19 times the texels a side needs.
    #[must_use]
    pub fn step(magnification: f64) -> f64 {
        if (magnification - 1.0).abs() <= Self::SAME_SCALE {
            return 1.0;
        }
        ((magnification.log2() * STEPS_AN_OCTAVE).ceil() / STEPS_AN_OCTAVE).exp2()
    }

    /// The step below that of `magnification`, or that of it where it is a step itself.
    pub(super) fn step_down(magnification: f64) -> f64 {
        ((magnification.log2() * STEPS_AN_OCTAVE).floor() / STEPS_AN_OCTAVE).exp2()
    }
}

/// A box of a plane as it is cut by planes, in homogeneous coordinates: each of the six of a view
/// adds one corner at most.
#[derive(Clone, Copy)]
struct Polygon {
    corners: [DVec3; 10],
    count: usize,
}

impl Polygon {
    fn of(surface: Rect<f64>) -> Self {
        let (left, top) = (surface.left(), surface.top());
        let (right, bottom) = (surface.right(), surface.bottom());
        let mut polygon = Self {
            corners: [DVec3::ZERO; 10],
            count: 0,
        };
        for (x, y) in [(left, top), (right, top), (right, bottom), (left, bottom)] {
            polygon.push(DVec3::new(x, y, 1.0));
        }
        polygon
    }

    /// A corner past the tenth, which rounding alone could make, is left out.
    fn push(&mut self, corner: DVec3) {
        if let Some(slot) = self.corners.get_mut(self.count) {
            *slot = corner;
            self.count += 1;
        }
    }

    /// Each corner, with the one after it.
    fn edges(&self) -> impl Iterator<Item = (DVec3, DVec3)> {
        let corners = &self.corners[..self.count];
        (corners.iter().copied()).zip(corners.iter().copied().cycle().skip(1))
    }

    /// The part on the side of `plane` where the product is not negative.
    fn cut(&self, plane: DVec3) -> Self {
        let mut kept = Self { count: 0, ..*self };
        for (corner, next) in self.edges() {
            let (here, there) = (plane.dot(corner), plane.dot(next));
            if here >= 0.0 {
                kept.push(corner);
            }
            if (here >= 0.0) != (there >= 0.0) {
                kept.push(corner + (next - corner) * (here / (here - there)));
            }
        }
        kept
    }
}

/// The function of a surface's point whose value, over the square of the point's depth `w`, is how
/// fast the clip coordinate `clip` over `w` changes along the surface's `axis`.
fn along(clip: DVec3, w: DVec3, axis: usize) -> DVec3 {
    w * clip[axis] - clip * w[axis]
}

/// The most pixels a unit covers along an edge, from `unit`, its image at the edge's two ends times
/// the square of the `depth` there.
///
/// Both are linear along the edge, `a + b·t` and `c + d·t`, so the length `|a + b·t| / (c + d·t)²`
/// peaks at an end or where its derivative is zero:
/// `-d·b²·t² + (c·b² - 3d·ab)·t + (c·ab - 2d·a²) = 0`.
fn longest(unit: [DVec2; 2], depth: [f64; 2]) -> f64 {
    let (a, b) = (unit[0], unit[1] - unit[0]);
    let (c, d) = (depth[0], depth[1] - depth[0]);
    let square = -d * b.length_squared();
    let linear = c * b.length_squared() - 3.0 * d * a.dot(b);
    let constant = c * a.dot(b) - 2.0 * d * a.length_squared();
    let root = (linear * linear - 4.0 * square * constant).max(0.0).sqrt();
    // The form that loses no digits to a difference of near equals.
    let sum = -(linear + root.copysign(linear)) / 2.0;
    [0.0, 1.0, sum / square, constant / sum]
        .into_iter()
        .filter(|t| (0.0..=1.0).contains(t))
        .map(|t| (a + b * t).length() / (c + d * t).powi(2))
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view without a pixel and a matrix that keeps nothing of the surface show no part of it, and
    /// not one of density zero.
    ///
    /// Red-check: drop the check of the view, or of the depth, in `ShownPart::of`.
    /// ```diff
    /// src/scene3d/shown.rs
    /// -        if !half_view.is_finite() || half_view.min_element() <= 0.0 {
    /// +        if false {
    /// ```
    /// ```diff
    /// src/scene3d/shown.rs
    /// -            if depth[0] <= 0.0 {
    /// +            if false {
    /// ```
    #[test]
    fn nothing_is_shown_by_a_view_without_pixels_or_a_matrix_without_depth() {
        let surface = Rect::from_ltrb(-0.5, -0.5, 0.5, 0.5);
        let view = Size::new(100.0, 100.0);
        assert!(ShownPart::of(surface, &Matrix4::IDENTITY, view).is_some());
        for side in [0.0, -100.0, f64::NAN, f64::INFINITY] {
            for view in [Size::new(side, 100.0), Size::new(100.0, side)] {
                let shown = ShownPart::of(surface, &Matrix4::IDENTITY, view);
                assert_eq!(shown, None, "{view:?}");
            }
        }
        let no_depth = Matrix4::ZERO;
        assert_eq!(ShownPart::of(surface, &no_depth, view), None);
    }

    /// The length `|a + b·t| / (c + d·t)²` is the greatest wherever it lies on the
    /// edge: at an end, or between the two at a value read by hand or by steps.
    #[test]
    fn the_most_an_edge_covers_may_lie_between_its_ends() {
        let edge = |unit: [(f64, f64); 2], depth: [f64; 2]| {
            let unit = unit.map(DVec2::from);
            let read = (0..=10_000)
                .map(|step| f64::from(step) / 10_000.0)
                .map(|t| {
                    let depth = depth[0] + (depth[1] - depth[0]) * t;
                    unit[0].lerp(unit[1], t).length() / (depth * depth)
                })
                .fold(0.0, f64::max);
            let longest = super::longest(unit, depth);
            assert!((longest - read).abs() < 1e-6 * read, "{longest} and {read}");
            longest
        };
        // (1 + 4t) / (1 + t)², whose peak is 3 / 1.5² at a half; its ends have 1
        // and 1.25.
        let peak = 4.0 / 3.0;
        assert!((edge([(1.0, 0.0), (5.0, 0.0)], [1.0, 2.0]) - peak).abs() < 1e-12);
        assert!((edge([(0.0, 5.0), (0.0, 1.0)], [2.0, 1.0]) - peak).abs() < 1e-12);
        // At an end, at one depth, and turning on the way, past both ends' 3.17 and
        // 3.905.
        assert_eq!(edge([(2.0, 0.0), (2.0, 0.0)], [1.0, 2.0]), 2.0);
        assert_eq!(edge([(1.0, 0.0), (3.0, 0.0)], [1.0, 1.0]), 3.0);
        let turning = edge([(3.0, 1.0), (4.0, 12.0)], [1.0, 1.8]);
        assert!(turning > 3.91, "{turning}");
    }
}
