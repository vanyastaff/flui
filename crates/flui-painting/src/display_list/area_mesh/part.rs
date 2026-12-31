//! Cuts the rings of an area at the sides of a box.

use flui_foundation::geometry::Rect;

/// The box the areas of a mesh are cut to.
#[derive(Clone, Copy, Debug)]
pub(super) struct Part {
    /// Left and top, then right and bottom.
    from: [f32; 2],
    to: [f32; 2],
}

impl Part {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the points it is held against are `f32`"
    )]
    pub(super) fn new(part: Rect<f64>) -> Self {
        Self {
            from: [part.left() as f32, part.top() as f32],
            to: [part.right() as f32, part.bottom() as f32],
        }
    }

    /// Whether the way from `a` to `b` goes along a side of the box. An area ends there because it is
    /// cut, or because the next box goes on with it.
    pub(super) fn has_side(self, a: [f32; 2], b: [f32; 2]) -> bool {
        (0..2).any(|axis| {
            a[axis] == b[axis] && (a[axis] == self.from[axis] || a[axis] == self.to[axis])
        })
    }

    /// Leaves of the ring in `points` from `first` on what lies in the box, by the way of Sutherland
    /// and Hodgman: side after side, each corner past it is replaced by where the ring crosses it.
    /// Pieces that part are still one ring then, joined along the side. `room` is used again.
    pub(super) fn cut(self, points: &mut Vec<[f32; 2]>, first: usize, room: &mut Vec<[f32; 2]>) {
        for axis in 0..2 {
            for (side, sign) in [(self.from[axis], 1.0), (self.to[axis], -1.0)] {
                let is_in = |point: &[f32; 2]| (point[axis] - side) * sign >= 0.0;
                if points[first..].iter().all(is_in) {
                    continue;
                }
                room.clear();
                room.extend_from_slice(&points[first..]);
                points.truncate(first);
                let ends = room.iter().zip(room.iter().cycle().skip(1));
                for (a, b) in ends {
                    if is_in(a) {
                        points.push(*a);
                    }
                    if is_in(a) != is_in(b) {
                        points.push(crossing(*a, *b, axis, side));
                    }
                }
            }
        }
    }
}

/// Where the way between `a` and `b`, which are to both sides of `side` of `axis`, crosses it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "between two numbers that are `f32`"
)]
fn crossing(a: [f32; 2], b: [f32; 2], axis: usize, side: f32) -> [f32; 2] {
    // From the lesser end whichever way the ring goes, so that two areas with this edge between
    // them are cut at one point.
    let (a, b) = if a[axis] < b[axis] { (a, b) } else { (b, a) };
    let [a, b] = [a.map(f64::from), b.map(f64::from)];
    let share = (f64::from(side) - a[axis]) / (b[axis] - a[axis]);
    let mut point = [0, 1].map(|at| (a[at] + (b[at] - a[at]) * share) as f32);
    point[axis] = side;
    point
}
