//! The band a border of uneven widths leaves inside a circle.

use std::f64::consts::FRAC_PI_2;

use flui_foundation::geometry::{Circle, Point, Rect};

use crate::paint::{Path, PathFillType};

/// `circle` less the hole its sides leave: its box moved in by `[left, top, right, bottom]`,
/// each corner a quarter ellipse about the circle's centre with the radius less the two widths
/// beside it, cut by a side that passes the centre
/// ([`ResolvedBorder::inner_edge`](super::ResolvedBorder::inner_edge)). A hole without area
/// leaves the whole disc.
///
/// A path, where a rounded box's border is a `draw_drrect`: a renderer fits that ring's edges to
/// the device grid with the box they surround, and a circle's fill has no edge to fit
/// (ADR-0425 §4), so the ring would stand up to half a pixel beside it.
pub(super) fn circle_ring(circle: Circle<f64>, widths: [f64; 4]) -> Path {
    let mut ring = Path::circle(circle.center, circle.radius);
    ring.set_fill_type(PathFillType::EvenOdd);
    let [left, top, right, bottom] = widths;
    // The hole's sides, from the centre.
    let (x0, x1) = (left - circle.radius, circle.radius - right);
    let (y0, y1) = (top - circle.radius, circle.radius - bottom);
    if !(x0 < x1 && y0 < y1) {
        return ring;
    }
    let disc = ring.clone();
    let mut begun = false;
    // Clockwise from the top left, each corner's arc from a quarter turn's multiple on.
    for (quarter, (at_right, at_bottom)) in [
        (2.0, (false, false)),
        (3.0, (true, false)),
        (0.0, (true, true)),
        (1.0, (false, true)),
    ] {
        // The corner's radii, and how far past the centre the side opposite it lies.
        let (rx, near_x) = if at_right { (x1, x0) } else { (-x0, -x1) };
        let (ry, near_y) = if at_bottom { (y1, y0) } else { (-y0, -y1) };
        if rx > 0.0 && ry > 0.0 {
            let (cut_x, cut_y) = (near_x.max(0.0) / rx, near_y.max(0.0) / ry);
            // Along the arc one coordinate falls from its radius to zero as the other grows.
            let (falls, grows) = if at_right == at_bottom {
                (cut_x, cut_y)
            } else {
                (cut_y, cut_x)
            };
            let (from, to) = (grows.min(1.0).asin(), falls.min(1.0).acos());
            if from >= to {
                return disc;
            }
            let ellipse = Rect::from_ltrb(
                circle.center.x - rx,
                circle.center.y - ry,
                circle.center.x + rx,
                circle.center.y + ry,
            );
            ring.add_arc(ellipse, quarter * FRAC_PI_2 + from, to - from);
        } else if rx <= 0.0 && ry <= 0.0 {
            // Both sides pass the centre and meet inside the one arc left, the opposite corner's.
            let corner = Point::new(
                circle.center.x + if at_right { x1 } else { x0 },
                circle.center.y + if at_bottom { y1 } else { y0 },
            );
            if begun {
                ring.line_to(corner);
            } else {
                ring.move_to(corner);
            }
        } else {
            continue;
        }
        begun = true;
    }
    ring.close();
    ring
}
