//! The outline of what a glyph's contours fill together.
//!
//! The contours of a variable font lie over one another, and the parts of
//! their edges inside the filled shape are no outline of it: a field that
//! measured its way to them would draw a seam. [`outline_of`] leaves them out
//! and turns what is kept so that the filled side lies to its left, which
//! gives a distance its sign.

use zeno::Point;

use super::{FlatSegment, MAX_MSDF_SEGMENTS};

/// How far apart two points still count as one, in texels, near the origin.
const TOUCH: f32 = 1e-3;

/// The segments that part the filled from the empty, by the nonzero rule,
/// each with the filled side to its left.
pub(super) fn outline_of(segments: &[FlatSegment]) -> Vec<FlatSegment> {
    let farthest = segments.iter().fold(0.0f32, |farthest, segment| {
        farthest.max(segment.p0.x.abs()).max(segment.p0.y.abs())
    });
    let touch = TOUCH.max(farthest * f32::EPSILON * 16.0);
    let shape = Shape::new(segments);
    let mut outline = Vec::with_capacity(segments.len());
    for piece in cut_where_they_meet(segments, touch) {
        let middle = Point::new(
            piece.p0.x.midpoint(piece.p1.x),
            piece.p0.y.midpoint(piece.p1.y),
        );
        let across = Point::new(-piece.dir.y * touch, piece.dir.x * touch);
        match shape.are_filled([middle + across, middle - across]) {
            [true, false] => outline.push(piece),
            [false, true] => outline.push(piece.reversed()),
            [true, true] | [false, false] => {}
        }
    }
    outline
}

/// What the segments fill, a value in an array of its own, so that a point is
/// tested against many of them at once.
struct Shape {
    x: Vec<f32>,
    y: Vec<f32>,
    end_y: Vec<f32>,
    /// The way along x for each step along y.
    slope: Vec<f32>,
}

impl Shape {
    fn new(segments: &[FlatSegment]) -> Self {
        let slope =
            |segment: &FlatSegment| (segment.p1.x - segment.p0.x) / (segment.p1.y - segment.p0.y);
        Self {
            x: segments.iter().map(|segment| segment.p0.x).collect(),
            y: segments.iter().map(|segment| segment.p0.y).collect(),
            end_y: segments.iter().map(|segment| segment.p1.y).collect(),
            slope: segments.iter().map(slope).collect(),
        }
    }

    /// Whether the segments wind around each point.
    fn are_filled(&self, points: [Point; 2]) -> [bool; 2] {
        points.map(|at| {
            // Counted in whole numbers, a lane of the pass for each segment.
            let mut winding = 0i32;
            let ends = self.y.iter().zip(&self.end_y);
            for (((y, end_y), x), slope) in ends.zip(&self.x).zip(&self.slope) {
                let (starts_below, ends_below) = (i32::from(*y <= at.y), i32::from(*end_y <= at.y));
                let to_right = i32::from(x + (at.y - y) * slope > at.x);
                winding += (starts_below - ends_below) * to_right;
            }
            winding != 0
        })
    }
}

/// The segments, cut where another crosses or touches them, so that either
/// side of a piece is filled along its whole length or not at all.
///
/// An outline that would come to more than [`MAX_MSDF_SEGMENTS`] pieces, a
/// tangle no font means, is left uncut.
fn cut_where_they_meet(segments: &[FlatSegment], touch: f32) -> Vec<FlatSegment> {
    // The segment and how far along it, for each cut.
    let mut cuts: Vec<(usize, f32)> = Vec::new();
    for (index, one) in segments.iter().enumerate() {
        let (low, high) = (one.p0.y.min(one.p1.y), one.p0.y.max(one.p1.y));
        let (low, high) = (low - touch, high + touch);
        for (other_index, other) in segments.iter().enumerate().skip(index + 1) {
            if other.p0.y.min(other.p1.y) > high || other.p0.y.max(other.p1.y) < low {
                continue;
            }
            let Some(meeting) = meeting(one, other, touch) else {
                continue;
            };
            for (index, along) in [index, other_index].into_iter().zip(meeting) {
                if along > touch && along < segments[index].len - touch {
                    cuts.push((index, along));
                }
            }
        }
        if segments.len() + cuts.len() > MAX_MSDF_SEGMENTS {
            return segments.to_vec();
        }
    }
    if cuts.is_empty() {
        return segments.to_vec();
    }
    cuts.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut pieces = Vec::with_capacity(segments.len() + cuts.len());
    let mut cuts = cuts.into_iter().peekable();
    for (index, segment) in segments.iter().enumerate() {
        let mut rest = *segment;
        let mut done = 0.0;
        while let Some((_, along)) = cuts.next_if(|(cut, _)| *cut == index) {
            if along - done <= touch {
                continue;
            }
            let at = segment.p0 + segment.dir * along;
            // The outline turns where contours meet, as at a corner.
            pieces.push(FlatSegment {
                p1: at,
                len: along - done,
                extend_end: true,
                ..rest
            });
            rest = FlatSegment {
                p0: at,
                len: segment.len - along,
                extend_start: true,
                ..rest
            };
            done = along;
        }
        pieces.push(rest);
    }
    pieces
}

/// How far along each of two segments they meet, or `None` where they do not
/// or run side by side.
fn meeting(one: &FlatSegment, other: &FlatSegment, touch: f32) -> Option<[f32; 2]> {
    /// The sine of the angle below which two segments run side by side.
    const PARALLEL: f32 = 1e-4;
    let cross = |a: Point, b: Point| a.x * b.y - a.y * b.x;
    let turn = cross(one.dir, other.dir);
    if turn.abs() < PARALLEL {
        return None;
    }
    let between = other.p0 - one.p0;
    let along_one = cross(between, other.dir) / turn;
    let along_other = cross(between, one.dir) / turn;
    let on = |along: f32, len: f32| along >= -touch && along <= len + touch;
    (on(along_one, one.len) && on(along_other, other.len)).then_some([along_one, along_other])
}
