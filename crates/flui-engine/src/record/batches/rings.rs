//! The ring between two rounded boxes as a path: what a ring is drawn as
//! that no single instance covers (`bands.rs`, `elliptical_rings.rs`).

use flui_foundation::geometry::{Point, RRect, Radius, Rect};
use flui_painting::paint::{Path, PathCommand, PathOp};

use crate::record::state_stack::{Fitted, NotSnapped};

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
    placed: Result<(Fitted, Fitted), NotSnapped>,
) -> Option<Path> {
    let (outer, inner) = match placed {
        Ok((fitted_outer, fitted_inner)) => (
            RRect {
                rect: fitted_outer.local(),
                ..*outer
            },
            RRect {
                rect: fitted_inner.local(),
                ..*inner
            },
        ),
        Err(_between_pixels) => (*outer, *inner),
    };
    let has_area = |rrect: &RRect| rrect.width() > 0.0 && rrect.height() > 0.0;
    let outer = fitted_rrect(&outer);
    if !has_area(&outer) {
        return None;
    }
    let inner = fitted_rrect(&inner);
    let mut ring = Path::from_rrect(outer);
    if !has_area(&inner) {
        return Some(ring);
    }
    if !rrect_strictly_nests(&outer, &inner) {
        return ring.op(&Path::from_rrect(inner), PathOp::Difference);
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
    let back = |at: Point<f64>| Point::new(-at.x, at.y);
    for command in mirrored.commands() {
        match command {
            PathCommand::MoveTo(at) => ring.move_to(back(at)),
            PathCommand::LineTo(to) => ring.line_to(back(to)),
            PathCommand::QuadraticTo(control, to) => {
                ring.quadratic_bezier_to(back(control), back(to));
            }
            PathCommand::CubicTo(first, second, to) => {
                ring.cubic_to(back(first), back(second), back(to));
            }
            PathCommand::Close => ring.close(),
        }
    }
    Some(ring)
}

/// `rrect` with the corners it is drawn with ([`RRect::normalized`]). One with a value that is not
/// finite stays as it is, for the checks downstream to refuse: `normalized` would square a corner
/// that is not a number.
pub(super) fn fitted_rrect(rrect: &RRect) -> RRect {
    let corners = [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ];
    let finite = rrect.rect.is_finite()
        && corners
            .into_iter()
            .all(|corner| corner.x.is_finite() && corner.y.is_finite());
    if finite { rrect.normalized() } else { *rrect }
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
    let half_ow = outer.width() * 0.5;
    let half_oh = outer.height() * 0.5;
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
        if out_r.x > half_ow || out_r.y > half_oh {
            return false;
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

    use super::{fitted_rrect, ring_path, rrect_strictly_nests};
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
