//! The ring between two rounded boxes as a path: what a ring is drawn as
//! that no single instance covers (`bands.rs`, `elliptical_rings.rs`).

use flui_foundation::geometry::{Point, RRect, Radius, Rect};
use flui_painting::paint::{PaintStyle, Path, PathCommand, PathOp};

use crate::record::state_stack::{GridRect, NotSnapped};

/// The points of `outer` that are not in `inner`.
///
/// `placed` is the bounds of the two through the grid (ADR-0425 §4). Fitted, each
/// shape stands on its fitted rectangle with its recorded radii, so the ring's
/// outer edge lands where a fill beside it ends and its inner edge where a box
/// inset by the ring's width starts. Between pixels the shapes keep their
/// recorded rectangles.
///
/// `None` where nothing is left of the ring, or its edge is not finite.
pub(super) fn ring_path(
    outer: &RRect,
    inner: &RRect,
    placed: Result<(GridRect, GridRect), NotSnapped>,
) -> Option<Path> {
    let (outer, inner) = fitted_ring(outer, inner, &placed);
    if !has_area(&outer) {
        return None;
    }
    let mut ring = Path::from_rrect(outer);
    if !has_area(&inner) {
        return Some(ring);
    }
    if reaches_past_a_side(&inner) || !rrect_strictly_nests(&outer, &inner) {
        return ring.op(&hole_path(&inner)?, PathOp::Difference);
    }
    // The hole runs against the box around it, so that in a pixel both their
    // edges cross its area is taken from the box's: under the even-odd rule the
    // two would add up before the rule is applied (ADR-0512). The box mirrored
    // in the vertical axis and its points mirrored back are the same contour
    // run the other way.
    let mirrored = Path::from_rrect(RRect::from_rect_and_corners(
        Rect::from_ltrb(-inner.right(), inner.top(), -inner.left(), inner.bottom()),
        inner.top_right,
        inner.top_left,
        inner.bottom_left,
        inner.bottom_right,
    ));
    add_contours(&mut ring, &mirrored, |at| Point::new(-at.x, at.y));
    Some(ring)
}

/// The contours of `outer` and of `inner` in one path, which a stroke follows both of, each
/// where it was recorded and with the corners a ring of the two has. An inner box without area
/// has no contour. `None` where the outer one has no area, or a value is not finite.
fn ring_outline(outer: &RRect, inner: &RRect) -> Option<Path> {
    let (outer, inner) = fitted_ring(outer, inner, &Err(NotSnapped::Grid));
    if !has_area(&outer) {
        return None;
    }
    let mut outline = Path::from_rrect(outer);
    if has_area(&inner) {
        add_contours(&mut outline, &hole_path(&inner)?, |at| at);
    }
    Some(outline)
}

/// The path of a ring that `paint` strokes or blurs, the two shapes where they were recorded:
/// both contours under a stroke, the area between them under a mask filter. `None` where nothing
/// is left of the ring, or its edge is not finite.
pub(crate) fn stroked_or_blurred_ring(
    outer: &RRect,
    inner: &RRect,
    style: PaintStyle,
) -> Option<Path> {
    match style {
        PaintStyle::Stroke => ring_outline(outer, inner),
        PaintStyle::Fill => ring_path(outer, inner, Err(NotSnapped::Grid)),
    }
}

fn has_area(rrect: &RRect) -> bool {
    rrect.width() > 0.0 && rrect.height() > 0.0
}

/// Adds the contours of `added` to `path`, each point where `place` puts it.
fn add_contours(path: &mut Path, added: &Path, place: impl Fn(Point<f64>) -> Point<f64>) {
    for command in added.commands() {
        match command {
            PathCommand::MoveTo(at) => path.move_to(place(at)),
            PathCommand::LineTo(to) => path.line_to(place(to)),
            PathCommand::QuadraticTo(control, to) => {
                path.quadratic_bezier_to(place(control), place(to));
            }
            PathCommand::CubicTo(first, second, to) => {
                path.cubic_to(place(first), place(second), place(to));
            }
            PathCommand::Close => path.close(),
        }
    }
}

/// `rrect` with the corners it is drawn with ([`RRect::normalized`]). One with a value that is not
/// finite stays as it is, for the checks downstream to refuse: `normalized` would square a corner
/// that is not a number.
pub(super) fn fitted_rrect(rrect: &RRect) -> RRect {
    if rrect.is_finite() {
        rrect.normalized()
    } else {
        *rrect
    }
}

/// The two boxes of a ring where `placed` puts them, with the corners they are drawn with: the
/// outer one's fitted to its sides, the inner one's as [`fitted_hole`] reads them.
pub(super) fn fitted_ring(
    outer: &RRect,
    inner: &RRect,
    placed: &Result<(GridRect, GridRect), NotSnapped>,
) -> (RRect, RRect) {
    let (outer_rect, inner_rect) = match placed {
        Ok((outer, inner)) => (outer.local(), inner.local()),
        Err(_between_pixels) => (outer.rect, inner.rect),
    };
    let fitted = fitted_rrect(&RRect {
        rect: outer_rect,
        ..*outer
    });
    let hole = fitted_hole(outer, &fitted, inner, inner_rect);
    (fitted, hole)
}

/// `inner` on the rectangle `placed` it went to, with the corners it cuts a hole in `outer` with,
/// where `outer` is drawn as `fitted`.
///
/// A corner a band leaves of a corner of `outer` that takes a whole side of it is longer than the
/// hole's side: 40 on a height of 40 leaves 38 in a hole 36 high under a band 2 wide. It keeps its
/// radius, and the hole is its box cut by the arc, wherever the arc's centre lies. Scaled to 36,
/// the arc would leave the band thinner in the corner than along its sides. Where the grid
/// shortened the outer corner with its box, the hole's is shortened by as much, and the band keeps
/// its width.
///
/// Any other hole is fitted to its sides as every shape is ([`RRect::normalized`]): one whose
/// corners fit, two curved corners that overlap along a side where they are drawn, and a radius
/// longer than the outer corner's, which no band leaves (a `circular(9999.0)` that stands for a
/// round end). One with a value that is not finite keeps it, for the checks downstream to refuse.
fn fitted_hole(outer: &RRect, fitted: &RRect, inner: &RRect, placed: Rect) -> RRect {
    let own = RRect {
        rect: placed,
        ..*inner
    };
    if !own.is_finite() || !outer.is_finite() || !reaches_past_a_side(&own) {
        return fitted_rrect(&own);
    }
    let recorded = outer.normalized();
    // The corner the band leaves, or `None` for one no band leaves.
    let left_by_the_band = |radius: Radius<f64>, recorded: Radius<f64>, fitted: Radius<f64>| {
        if radius.x <= 0.0 || radius.y <= 0.0 {
            return Some(Radius::ZERO);
        }
        if radius.x > recorded.x || radius.y > recorded.y {
            return None;
        }
        let x = radius.x - (recorded.x - fitted.x).max(0.0);
        let y = radius.y - (recorded.y - fitted.y).max(0.0);
        // A corner without length on one axis is square.
        Some(if x > 0.0 && y > 0.0 {
            Radius::elliptical(x, y)
        } else {
            Radius::ZERO
        })
    };
    let corners = (
        left_by_the_band(own.top_left, recorded.top_left, fitted.top_left),
        left_by_the_band(own.top_right, recorded.top_right, fitted.top_right),
        left_by_the_band(own.bottom_right, recorded.bottom_right, fitted.bottom_right),
        left_by_the_band(own.bottom_left, recorded.bottom_left, fitted.bottom_left),
    );
    let (Some(tl), Some(tr), Some(br), Some(bl)) = corners else {
        return fitted_rrect(&own);
    };
    let overlap = |a: f64, b: f64, side: f64| a > 0.0 && b > 0.0 && a + b > side * (1.0 + 1e-9);
    if overlap(tl.x, tr.x, placed.width())
        || overlap(bl.x, br.x, placed.width())
        || overlap(tl.y, bl.y, placed.height())
        || overlap(tr.y, br.y, placed.height())
    {
        return fitted_rrect(&own);
    }
    RRect::from_rect_and_corners(placed, tl, tr, br, bl)
}

/// Whether a corner of `hole` is longer than a side of it, which cuts the corner's arc.
pub(super) fn reaches_past_a_side(hole: &RRect) -> bool {
    [
        hole.top_left,
        hole.top_right,
        hole.bottom_right,
        hole.bottom_left,
    ]
    .iter()
    .any(|radius| radius.x > hole.width() || radius.y > hole.height())
}

/// The contour of `hole`, a [`fitted_hole`] with an area; `None` where it is not finite.
///
/// A corner longer than a side of the hole is cut out of the box by itself: a box long enough for
/// it, sharing its vertex, is intersected with the rest.
fn hole_path(hole: &RRect) -> Option<Path> {
    let rect = hole.rect;
    let mut corners = [
        hole.top_left,
        hole.top_right,
        hole.bottom_right,
        hole.bottom_left,
    ];
    let mut cuts = Vec::<Path>::new();
    for at in 0..corners.len() {
        let radius = corners[at];
        if radius.x <= rect.width() && radius.y <= rect.height() {
            continue;
        }
        corners[at] = Radius::ZERO;
        let (is_right, is_low) = (at == 1 || at == 2, at >= 2);
        let (width, height) = (radius.x.max(rect.width()), radius.y.max(rect.height()));
        let left = if is_right {
            rect.right() - width
        } else {
            rect.left()
        };
        let top = if is_low {
            rect.bottom() - height
        } else {
            rect.top()
        };
        let mut alone = [Radius::ZERO; 4];
        alone[at] = radius;
        let [tl, tr, br, bl] = alone;
        let long = Rect::from_xywh(left, top, width, height);
        cuts.push(Path::from_rrect(RRect::from_rect_and_corners(
            long, tl, tr, br, bl,
        )));
    }
    let [tl, tr, br, bl] = corners;
    let fitting = Path::from_rrect(RRect::from_rect_and_corners(rect, tl, tr, br, bl));
    cuts.iter()
        .try_fold(fitting, |hole, cut| hole.op(cut, PathOp::Intersect))
}

/// Conservative `O(1)` check that `inner` lies strictly inside `outer` (`inner ⊆ outer`),
/// allowing [`ring_path`] to skip the boolean subtraction in the
/// common border case, and an elliptical ring to draw as one instance that takes
/// the inner shape's coverage from the outer one's.
pub(super) fn rrect_strictly_nests(outer: &RRect, inner: &RRect) -> bool {
    if !(inner.left() >= outer.left()
        && inner.top() >= outer.top()
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom())
    {
        return false;
    }
    let check_corner = |out_r: Radius<f64>,
                        in_r: Radius<f64>,
                        out_edge_x: f64,
                        out_edge_y: f64,
                        in_edge_x: f64,
                        in_edge_y: f64,
                        sx: f64,
                        sy: f64|
     -> bool {
        if !(out_r.x > 0.0 && out_r.y > 0.0) {
            return true;
        }
        // The inner shape stops short of the outer corner's radius box on
        // one axis, so no point of it reaches the outer arc.
        if sx * (in_edge_x - out_edge_x) >= out_r.x || sy * (in_edge_y - out_edge_y) >= out_r.y {
            return true;
        }
        let ocx = out_edge_x + sx * out_r.x;
        let ocy = out_edge_y + sy * out_r.y;
        let (icx, icy, r_max) = if in_r.x > 0.0 && in_r.y > 0.0 {
            (
                in_edge_x + sx * in_r.x,
                in_edge_y + sy * in_r.y,
                (in_r.x / out_r.x).max(in_r.y / out_r.y),
            )
        } else {
            (in_edge_x, in_edge_y, 0.0)
        };
        let dx = (sx * (ocx - icx)).max(0.0) / out_r.x;
        let dy = (sy * (ocy - icy)).max(0.0) / out_r.y;
        dx.hypot(dy) + r_max <= 1.0
    };
    check_corner(
        outer.top_left,
        inner.top_left,
        outer.left(),
        outer.top(),
        inner.left(),
        inner.top(),
        1.0,
        1.0,
    ) && check_corner(
        outer.top_right,
        inner.top_right,
        outer.right(),
        outer.top(),
        inner.right(),
        inner.top(),
        -1.0,
        1.0,
    ) && check_corner(
        outer.bottom_right,
        inner.bottom_right,
        outer.right(),
        outer.bottom(),
        inner.right(),
        inner.bottom(),
        -1.0,
        -1.0,
    ) && check_corner(
        outer.bottom_left,
        inner.bottom_left,
        outer.left(),
        outer.bottom(),
        inner.left(),
        inner.bottom(),
        1.0,
        -1.0,
    )
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Point, RRect, Radius, Rect};
    use flui_foundation::testing::goals::Goals;

    use super::{fitted_hole, fitted_rrect, reaches_past_a_side, ring_path, rrect_strictly_nests};
    use crate::{record::state_stack::NotSnapped, tests::support::Numbers};

    /// Whether the ring of the two boxes, `[left, top, width, height, radius]`
    /// each, holds each of `points`.
    fn holds<const N: usize>(outer: [f64; 5], inner: [f64; 5], points: [[f64; 2]; N]) -> [bool; N] {
        let shape = |[left, top, width, height, radius]: [f64; 5]| {
            RRect::from_rect_circular(Rect::from_xywh(left, top, width, height), radius)
        };
        let ring = ring_path(&shape(outer), &shape(inner), Err(NotSnapped::Grid));
        points.map(|[x, y]| {
            ring.as_ref()
                .is_some_and(|ring| ring.contains(Point::new(x, y)))
        })
    }

    #[test]
    fn a_ring_lies_between_the_arcs_of_its_two_boxes() {
        let outer = [0.0, 0.0, 100.0, 100.0, 40.0];
        let inner = [10.0, 10.0, 80.0, 80.0, 30.0];
        // On the diagonal of the corner's centre, `from` it.
        let corner = |from: f64| [40.0 - from * 0.5_f64.sqrt(); 2];
        assert_eq!(
            holds(
                outer,
                inner,
                [
                    corner(40.1),
                    corner(39.9),
                    corner(30.1),
                    corner(29.9),
                    [50.0, 5.0],
                    [50.0, 50.0]
                ]
            ),
            [false, true, true, false, true, false]
        );
    }

    /// How far `at` lies outside `rrect`, less than zero inside, in units of about a
    /// pixel near its edge.
    fn outside(rrect: &RRect, at: Point<f64>) -> f64 {
        let rect = rrect.rect;
        let (left, top) = (at.x < rect.center().x, at.y < rect.center().y);
        let radius = match (left, top) {
            (true, true) => rrect.top_left,
            (false, true) => rrect.top_right,
            (false, false) => rrect.bottom_right,
            (true, false) => rrect.bottom_left,
        };
        let across = if left {
            rect.left() - at.x
        } else {
            at.x - rect.right()
        };
        let down = if top {
            rect.top() - at.y
        } else {
            at.y - rect.bottom()
        };
        // Past the centre of the corner's arc on both axes the arc bounds the box.
        let (x, y) = (across + radius.x, down + radius.y);
        if x > 0.0 && y > 0.0 && radius.x > 0.0 && radius.y > 0.0 {
            ((x / radius.x).hypot(y / radius.y) - 1.0) * radius.x.min(radius.y)
        } else {
            across.max(down)
        }
    }

    /// A ring holds what its outer box holds and its inner one does not, and one
    /// box is said to nest in another only where no point of its edge is outside:
    /// wherever that is so, for circular corners no larger than the outer ones.
    #[test]
    fn a_ring_of_any_two_boxes_is_the_difference_of_them() {
        let mut numbers = Numbers::new(0x5851_F42D_4C95_7F2D);
        let mut below = |bound: u32| f64::from(numbers.below(bound * 16)) / 16.0;
        let (mut nested, mut apart) = (0, 0);
        for pair in 0..800 {
            let is_circular = pair % 2 == 0;
            let mut corners = |most: f64| {
                [0; 4].map(|_| {
                    let radius = below(5) * most / 4.0;
                    let radius = if radius > most { 0.0 } else { radius };
                    if is_circular {
                        Radius::circular(radius)
                    } else {
                        Radius::elliptical(radius, below(4) * most / 4.0)
                    }
                })
            };
            let shape = |rect: Rect, [a, b, c, d]: [Radius<f64>; 4]| {
                RRect::from_rect_and_corners(rect, a, b, c, d)
            };
            let outer = shape(Rect::from_ltrb(0.0, 0.0, 60.0, 50.0), corners(25.0));
            let of_inner = corners(14.0);
            // Mostly inside, at times past an edge.
            let inset = [0; 4].map(|_| below(11) - 1.0);
            let rect = Rect::from_ltrb(inset[0], inset[1], 60.0 - inset[2], 50.0 - inset[3]);
            let inner = shape(rect, of_inner);

            // The furthest out a point of the inner edge lies.
            let furthest = (0..4 * 90)
                .map(|step| {
                    let (corner, turn) = (step / 90, f64::from(step % 90) / 89.0);
                    let (sin, cos) = (turn * std::f64::consts::FRAC_PI_2).sin_cos();
                    let (radius, x, y, sx, sy) = match corner {
                        0 => (inner.top_left, rect.left(), rect.top(), 1.0, 1.0),
                        1 => (inner.top_right, rect.right(), rect.top(), -1.0, 1.0),
                        2 => (inner.bottom_right, rect.right(), rect.bottom(), -1.0, -1.0),
                        _ => (inner.bottom_left, rect.left(), rect.bottom(), 1.0, -1.0),
                    };
                    let at = Point::new(
                        x + sx * radius.x * (1.0 - cos),
                        y + sy * radius.y * (1.0 - sin),
                    );
                    outside(&outer, at)
                })
                .fold(f64::NEG_INFINITY, f64::max);
            let nests = rrect_strictly_nests(&outer, &inner);
            let is_tighter = [
                (inner.top_left, outer.top_left),
                (inner.top_right, outer.top_right),
                (inner.bottom_right, outer.bottom_right),
                (inner.bottom_left, outer.bottom_left),
            ]
            .iter()
            .all(|(inner, outer)| inner.x <= outer.x);
            assert!(
                !nests || furthest < 1e-6,
                "{inner:?} is {furthest} out of {outer:?}"
            );
            assert!(
                nests || !(is_circular && is_tighter) || furthest > -1e-2,
                "{inner:?} is {furthest} within {outer:?}"
            );
            nested += u32::from(nests);
            apart += u32::from(!nests);

            let ring = ring_path(&outer, &inner, Err(NotSnapped::Grid)).expect("a ring");
            for _ in 0..12 {
                // Near a corner, where the arcs are.
                let [x, y] = [below(30), below(30)];
                let at = Point::new(
                    if below(2) < 1.0 { x } else { 60.0 - x },
                    if below(2) < 1.0 { y } else { 50.0 - y },
                );
                let (out, hole) = (outside(&outer, at), outside(&inner, at));
                if out.abs() > 0.1 && hole.abs() > 0.1 {
                    let expected = out < 0.0 && hole > 0.0;
                    assert_eq!(
                        ring.contains(at),
                        expected,
                        "{at:?} of {outer:?} less {inner:?}"
                    );
                }
            }
        }
        assert!(nested > 100 && apart > 100, "{nested} nested, {apart} not");
    }

    /// Whether `at` is in `rrect` as it stands, its box cut by the ellipse of each corner.
    fn is_inside(rrect: &RRect, at: Point<f64>) -> bool {
        let rect = rrect.rect;
        let (left, top) = (at.x - rect.left(), at.y - rect.top());
        let (right, bottom) = (rect.right() - at.x, rect.bottom() - at.y);
        left.min(top).min(right).min(bottom) >= 0.0
            && [
                (rrect.top_left, left, top),
                (rrect.top_right, right, top),
                (rrect.bottom_right, right, bottom),
                (rrect.bottom_left, left, bottom),
            ]
            .into_iter()
            .all(|(radius, x, y)| {
                x >= radius.x
                    || y >= radius.y
                    || (1.0 - x / radius.x).hypot(1.0 - y / radius.y) <= 1.0
            })
    }

    /// The borders of boxes with corners up to a whole side long, of any four widths: each hole
    /// nests in its box, and the ring is the one less the other.
    #[test]
    fn a_border_nests_in_its_box_whatever_side_a_corner_takes() {
        let mut numbers = Numbers::new(0x2545_F491_4F6C_DD1D);
        let mut below = |bound: u32| f64::from(numbers.below(bound * 16)) / 16.0;
        let goals = Goals::new();
        let cut = goals.must_times(60, "a side cut an arc of a hole");
        for _ in 0..600 {
            let mut corner = || match below(3) {
                kind if kind < 1.0 => Radius::ZERO,
                kind if kind < 2.0 => Radius::circular(below(50)),
                _ => Radius::elliptical(below(60), below(50)),
            };
            let outer = RRect::from_rect_and_corners(
                Rect::from_ltrb(0.0, 0.0, 60.0, 50.0),
                corner(),
                corner(),
                corner(),
                corner(),
            )
            .normalized();
            let [left, top, right, bottom] = [0; 4].map(|_| below(24));
            let less = |radius: Radius<f64>, x: f64, y: f64| {
                Radius::elliptical((radius.x - x).max(0.0), (radius.y - y).max(0.0))
            };
            let inner = RRect::from_rect_and_corners(
                Rect::from_ltrb(left, top, 60.0 - right, 50.0 - bottom),
                less(outer.top_left, left, top),
                less(outer.top_right, right, top),
                less(outer.bottom_right, right, bottom),
                less(outer.bottom_left, left, bottom),
            );
            let hole = fitted_hole(&outer, &outer.normalized(), &inner, inner.rect);
            cut.reach_if(reaches_past_a_side(&hole));
            assert!(rrect_strictly_nests(&outer, &hole), "{hole:?} in {outer:?}");
            let ring = ring_path(&outer, &inner, Err(NotSnapped::Grid)).expect("a ring");
            for _ in 0..24 {
                let at = Point::new(below(60), below(50));
                let near = [(-0.1, 0.0), (0.1, 0.0), (0.0, -0.1), (0.0, 0.1), (0.0, 0.0)];
                let around = near.map(|(x, y)| {
                    let at = Point::new(at.x + x, at.y + y);
                    (is_inside(&outer, at), is_inside(&hole, at))
                });
                // Where an edge is as near as this, the curve of the path may be on its other side.
                if around.iter().any(|&side| side != around[0]) {
                    continue;
                }
                let (is_in_box, is_in_hole) = around[0];
                assert!(is_in_box || !is_in_hole, "{at:?}: {hole:?} in {outer:?}");
                assert_eq!(
                    ring.contains(at),
                    is_in_box && !is_in_hole,
                    "{at:?} of {outer:?} less {hole:?}"
                );
            }
        }
    }

    /// A radius no band leaves is fitted to the hole's side, as a shape's own corner is: one longer
    /// than the outer corner, one in a square corner, and two that overlap.
    #[test]
    fn a_hole_no_band_left_is_fitted_to_its_sides() {
        let boxed = |[left, top, right, bottom]: [f64; 4], [a, b, c, d]: [f64; 4]| {
            RRect::from_rect_and_corners(
                Rect::from_ltrb(left, top, right, bottom),
                Radius::circular(a),
                Radius::circular(b),
                Radius::circular(c),
                Radius::circular(d),
            )
        };
        let (outside, inside) = ([0.0, 0.0, 100.0, 40.0], [2.0, 2.0, 98.0, 38.0]);
        for (outer, inner) in [
            ([9999.0, 0.0, 0.0, 0.0], [9997.0, 0.0, 0.0, 0.0]),
            ([0.0; 4], [38.0, 0.0, 0.0, 0.0]),
            ([40.0, 0.0, 0.0, 0.0], [38.0, 0.0, 0.0, 4.0]),
            ([20.0; 4], [36.0; 4]),
            ([38.0, 0.0, 0.0, 2.0], [37.0, 0.0, 0.0, 2.0]),
        ] {
            let (outer, inner) = (boxed(outside, outer), boxed(inside, inner));
            let hole = fitted_hole(&outer, &outer.normalized(), &inner, inner.rect);
            assert_eq!(hole, inner.normalized(), "{inner:?} in {outer:?}");
            let ring = ring_path(&outer, &inner, Err(NotSnapped::Grid)).expect("a ring");
            assert!(
                !ring.contains(Point::new(60.0, 20.0)),
                "{inner:?} has no hole"
            );
        }
        let (outer, inner) = (
            boxed(outside, [40.0, 40.0, 0.0, 0.0]),
            boxed(inside, [38.0, 38.0, 0.0, 0.0]),
        );
        assert_eq!(
            fitted_hole(&outer, &outer.normalized(), &inner, inner.rect),
            inner
        );

        // A corner a band leaves no height of is square, beside one longer than its side.
        let flat = |x: f64, y: f64| Radius::elliptical(x, y);
        let outer = RRect {
            top_left: flat(60.0, 2.0),
            ..outer
        };
        let inner = RRect {
            top_left: flat(58.0, 0.0),
            ..inner
        };
        let hole = fitted_hole(&outer, &outer.normalized(), &inner, inner.rect);
        assert_eq!(
            (hole.top_left, hole.top_right),
            (Radius::ZERO, inner.top_right)
        );
    }

    /// Two corners that fit the recorded side together and not the shorter one the grid placed are
    /// fitted to it, and a corner the grid leaves no height of is square.
    ///
    /// Red-check: test the overlap on `inner.rect`, or shorten a corner without squaring it.
    /// ```diff
    /// src/record/batches/rings.rs
    /// -    if overlap(tl.x, tr.x, placed.width())
    /// -        || overlap(bl.x, br.x, placed.width())
    /// -        || overlap(tl.y, bl.y, placed.height())
    /// -        || overlap(tr.y, br.y, placed.height())
    /// +    if overlap(tl.x, tr.x, inner.rect.width())
    /// +        || overlap(bl.x, br.x, inner.rect.width())
    /// +        || overlap(tl.y, bl.y, inner.rect.height())
    /// +        || overlap(tr.y, br.y, inner.rect.height())
    /// ```
    /// ```diff
    /// src/record/batches/rings.rs
    /// -        Some(if x > 0.0 && y > 0.0 {
    /// -            Radius::elliptical(x, y)
    /// -        } else {
    /// -            Radius::ZERO
    /// -        })
    /// +        Some(Radius::elliptical(x, y))
    /// ```
    #[test]
    fn a_holes_corners_are_judged_where_the_grid_placed_them() {
        let flat = |x: f64, y: f64| Radius::elliptical(x, y);
        let boxed = |[left, top, right, bottom]: [f64; 4], tl: Radius<f64>, tr: Radius<f64>| {
            let rect = Rect::from_ltrb(left, top, right, bottom);
            RRect::from_rect_and_corners(rect, tl, tr, Radius::ZERO, Radius::ZERO)
        };
        let outer = boxed([0.0, 0.0, 100.0, 40.0], flat(40.0, 40.0), flat(60.0, 12.0));
        let inner = boxed([2.0, 2.0, 98.0, 38.0], flat(38.0, 38.0), flat(58.0, 10.0));
        assert_eq!(fitted_hole(&outer, &outer, &inner, inner.rect), inner);
        let shorter = Rect::from_ltrb(2.0, 2.0, 97.0, 38.0);
        let hole = fitted_hole(&outer, &outer, &inner, shorter);
        let own = RRect {
            rect: shorter,
            ..inner
        };
        assert_eq!(hole, own.normalized());

        let outer = boxed([0.0, 0.0, 100.0, 40.0], flat(60.0, 2.5), flat(40.0, 40.0));
        let fitted = RRect {
            top_left: flat(60.0, 2.0),
            ..outer
        };
        let inner = boxed([2.0, 2.0, 98.0, 38.0], flat(58.0, 0.5), flat(38.0, 38.0));
        let hole = fitted_hole(&outer, &fitted, &inner, inner.rect);
        assert_eq!(
            (hole.top_left, hole.top_right),
            (Radius::ZERO, inner.top_right)
        );
    }

    /// The corner of a hole that stands out of the outer box's arc is not filled.
    #[test]
    fn a_hole_past_the_outer_arc_is_cut_out_of_the_box() {
        // 410 from the centre of the corner of radius 400, inside the hole.
        let past_the_arc = [110.0, 110.0];
        assert_eq!(
            holds(
                [0.0, 0.0, 1000.0, 1000.0, 400.0],
                [105.0, 105.0, 200.0, 200.0, 0.0],
                [past_the_arc, [200.0, 200.0], [500.0, 500.0]]
            ),
            [false, false, true]
        );
    }

    #[test]
    fn a_box_without_area_is_no_ring_and_no_hole() {
        let full = [0.0, 0.0, 20.0, 20.0, 4.0];
        let empty = [10.0, 10.0, 0.0, 5.0, 0.0];
        assert_eq!(holds(empty, full, [[10.0, 12.0]]), [false]);
        assert_eq!(
            holds(full, empty, [[10.0, 12.0], [0.2, 0.2]]),
            [true, false]
        );
    }

    #[test]
    fn a_negative_corner_is_square_before_the_radii_are_fitted() {
        let round = Radius::circular(20.0);
        let rrect = fitted_rrect(&RRect::from_rect_and_corners(
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            Radius::circular(-30.0),
            round,
            round,
            round,
        ));
        assert_eq!(rrect.top_left, Radius::ZERO);
        assert_eq!(
            [rrect.top_right, rrect.bottom_right, rrect.bottom_left],
            [round; 3]
        );
    }
}
