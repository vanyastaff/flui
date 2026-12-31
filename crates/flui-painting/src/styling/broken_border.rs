//! How a border of dashes or dots is laid along its box (ADR-0628).
//!
//! A side of [`BorderStyle::Dashed`] or [`BorderStyle::Dotted`] is one stroke along the middle of
//! its band. The pattern is fitted to the length of the line: a whole number of dashes, each as
//! long as the style says, with the gaps between them stretched or shrunk alike, so a side ends as
//! it begins, a square corner is a whole dash, and a ring has no seam where it closes.

use flui_foundation::geometry::{Point, RRect, Radius, Rect};

use super::resolved_border::{ResolvedBorder, ResolvedSide};
use crate::canvas::Canvas;
use crate::paint::{Clip, ClipOp, Paint, Path, Shader, StrokeCap};
use crate::styling::{BorderStyle, Color};

/// A line narrower than this has dashes three widths long and not two, by which a hairline does
/// not read as dots.
const NARROW: f64 = 3.0;

/// How a line begins or ends beside what comes next to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LineEnd {
    /// With a whole dash, as in a corner.
    Dash,
    /// With half of a gap, the other half of which is the next line's.
    HalfGap,
    /// With a whole gap: the next line has a dash there.
    Gap,
}

impl LineEnd {
    /// The share of a gap the line has here.
    fn gap(self) -> f64 {
        match self {
            Self::Dash => 0.0,
            Self::HalfGap => 0.5,
            Self::Gap => 1.0,
        }
    }
}

/// `paint`, a stroke, broken by `style` along a line of `length` that begins and ends as `ends`
/// says. A line too short for a dash and its gaps is left whole, and so is a solid one.
pub(super) fn broken(paint: Paint, style: BorderStyle, length: f64, ends: [LineEnd; 2]) -> Paint {
    let width = paint.stroke_width;
    let dash = match style {
        BorderStyle::Dashed if width < NARROW => width * 3.0,
        BorderStyle::Dashed => width * 2.0,
        BorderStyle::Dotted => width,
        BorderStyle::Solid | BorderStyle::None => return paint,
    };
    let at_ends = ends[0].gap() + ends[1].gap();
    // As many as there are when a gap is as long as a dash.
    let dashes = ((length / dash + 1.0 - at_ends) / 2.0).round().max(1.0);
    let gap = (length - dashes * dash) / (dashes - 1.0 + at_ends);
    if !(gap > 0.0 && gap.is_finite()) {
        return paint;
    }
    let cycle = dash + gap;
    let before = gap * ends[0].gap();
    if style == BorderStyle::Dotted {
        // A dash of no length is the dot its round caps make.
        return paint
            .with_stroke_cap(StrokeCap::Round)
            .with_dash(vec![0.0, cycle], cycle - (before + dash / 2.0));
    }
    let phase = if before > 0.0 { cycle - before } else { 0.0 };
    paint.with_dash(vec![dash, gap], phase)
}

/// Paints `border` about `shape`, some side of which is of dashes or dots. `shader`, where there is
/// one, takes the place of the colours of the sides.
///
/// Four sides alike under four round corners are one closed line. Else each side is a line of its
/// own: in a round corner it meets the next one half way, and in a square one the horizontal side
/// has the corner.
pub(super) fn paint_broken_border(
    canvas: &mut Canvas,
    shape: &RRect,
    border: &ResolvedBorder,
    shader: Option<&Shader>,
) {
    let lines = SideLines::new(shape, border);
    let stroke = |side: ResolvedSide| {
        let width = side.logical();
        match shader {
            Some(shader) => Paint::stroke(Color::WHITE, width).with_shader(shader.clone()),
            None => Paint::stroke(side.color, width),
        }
    };
    let is_cut = lines.leave_the_outer_edge();
    if is_cut {
        canvas.save();
        canvas.clip_rrect_with(lines.outer, ClipOp::Intersect, Clip::AntiAlias);
    }
    let is_round = lines.corners.iter().all(|corner| corner.is_round());
    if let Some(side) = border.uniform_side().filter(|_| is_round) {
        let ring = lines.ring();
        let length = ring.measure().total_length();
        let ends = [LineEnd::HalfGap; 2];
        canvas.draw_path(&ring, &broken(stroke(side), side.style, length, ends));
    } else {
        for index in 0..4 {
            let side = lines.sides[index];
            if side.paints() {
                lines.paint_side(canvas, index, stroke(side));
            }
        }
    }
    if is_cut {
        canvas.restore();
    }
}

/// A corner of the line half way between the edges of a border.
#[derive(Clone, Copy)]
struct Corner {
    /// Where the two sides would meet were it square.
    tip: Point<f64>,
    radius: Radius<f64>,
}

impl Corner {
    fn is_round(self) -> bool {
        // A radius that is not a number is kept for the canvas to refuse.
        !(self.radius.x <= 0.0 || self.radius.y <= 0.0)
    }
}

/// The lines half way between the edges of a border, which the strokes of its sides go along.
///
/// Corners and sides go clockwise from the top left: side `i` goes from corner `i` to the next.
struct SideLines {
    corners: [Corner; 4],
    /// Top, right, bottom, left.
    sides: [ResolvedSide; 4],
    outer: RRect,
    inner: Rect<f64>,
}

impl SideLines {
    fn new(shape: &RRect, border: &ResolvedBorder) -> Self {
        let [left, top, right, bottom] = border.sides();
        let outer = border.outer_edge(shape);
        let half = |side: ResolvedSide| side.logical() / 2.0;
        let (l, t, r, b) = (half(left), half(top), half(right), half(bottom));
        let Rect { min, max } = outer.rect;
        let corner = |x: f64, y: f64, radius: Radius<f64>, dx: f64, dy: f64| Corner {
            tip: Point::new(x, y),
            radius: Radius::new(radius.x - dx, radius.y - dy),
        };
        Self {
            corners: [
                corner(min.x + l, min.y + t, outer.top_left, l, t),
                corner(max.x - r, min.y + t, outer.top_right, r, t),
                corner(max.x - r, max.y - b, outer.bottom_right, r, b),
                corner(min.x + l, max.y - b, outer.bottom_left, l, b),
            ],
            sides: [top, right, bottom, left],
            inner: Rect::from_ltrb(
                min.x + left.logical(),
                min.y + top.logical(),
                max.x - right.logical(),
                max.y - bottom.logical(),
            ),
            outer,
        }
    }

    /// Whether a stroke along these lines may leave the outer edge in a corner that is round there:
    /// where the line in the middle is square, or the two sides differ in width, since a stroke is as
    /// wide in the corner as along its side.
    fn leave_the_outer_edge(&self) -> bool {
        let outer = [
            self.outer.top_left,
            self.outer.top_right,
            self.outer.bottom_right,
            self.outer.bottom_left,
        ];
        outer.into_iter().enumerate().any(|(index, radius)| {
            let widths = [index, (index + 3) % 4].map(|side| self.sides[side].width);
            radius.x > 0.0
                && radius.y > 0.0
                && (!self.corners[index].is_round() || widths[0] != widths[1])
        })
    }

    /// The closed line through all four corners, each of them round.
    fn ring(&self) -> Path {
        let mut path = Path::new();
        for side in 0..4 {
            self.go_along(&mut path, side);
        }
        path.close();
        path
    }

    /// Adds side `index` to `path`: from the middle of a round corner, or the end the side has in a
    /// square one, to that of the next corner. A path that has a line goes on from its end.
    fn go_along(&self, path: &mut Path, index: usize) {
        // Of an eighth of a turn on a circle of radius 1: where it ends on each axis, how far along
        // the tangent its control point is, and the weight of the conic it is.
        const END: f64 = std::f64::consts::FRAC_1_SQRT_2;
        const CONTROL: f64 = std::f64::consts::SQRT_2 - 1.0;
        const WEIGHT: f64 = 0.923_879_532_511_286_7;

        let (along, out) = DIRECTIONS[index];
        // A point of the ellipse of `corner`, in its radii from its centre: `forward` along the side
        // and `outward` from the box. The centre is `behind` radii along the side from the tip.
        let at = |corner: Corner, behind: f64, forward: f64, outward: f64| {
            let (forward, outward) = (forward - behind, outward - 1.0);
            Point::new(
                corner.tip.x + (along.0 * forward + out.0 * outward) * corner.radius.x,
                corner.tip.y + (along.1 * forward + out.1 * outward) * corner.radius.y,
            )
        };
        let (from, to) = (self.corners[index], self.corners[(index + 1) % 4]);
        let (first, last) = self.straight(index);
        if from.is_round() {
            if path.is_empty() {
                path.move_to(at(from, -1.0, -END, END));
            }
            path.conic_to(
                at(from, -1.0, -CONTROL, 1.0),
                at(from, -1.0, 0.0, 1.0),
                WEIGHT,
            );
        } else {
            path.move_to(first);
        }
        if to.is_round() {
            path.line_to(at(to, 1.0, 0.0, 1.0));
            path.conic_to(at(to, 1.0, CONTROL, 1.0), at(to, 1.0, END, END), WEIGHT);
        } else {
            path.line_to(last);
        }
    }

    /// The ends of side `index`, were both its corners square: a horizontal side has the corner, and a
    /// vertical one stops at the horizontal, which takes no room where it is not painted.
    fn straight(&self, index: usize) -> (Point<f64>, Point<f64>) {
        let (from, to) = (self.corners[index].tip, self.corners[(index + 1) % 4].tip);
        let (outer, inner) = (self.outer.rect, self.inner);
        match index {
            0 => (
                Point::new(outer.min.x, from.y),
                Point::new(outer.max.x, to.y),
            ),
            1 => (
                Point::new(from.x, inner.min.y),
                Point::new(to.x, inner.max.y),
            ),
            2 => (
                Point::new(outer.max.x, from.y),
                Point::new(outer.min.x, to.y),
            ),
            _ => (
                Point::new(from.x, inner.max.y),
                Point::new(to.x, inner.min.y),
            ),
        }
    }

    /// Paints side `index` by itself.
    fn paint_side(&self, canvas: &mut Canvas, index: usize, stroke: Paint) {
        let style = self.sides[index].style;
        let (from, to) = (self.corners[index], self.corners[(index + 1) % 4]);
        let (before, after) = (self.sides[(index + 3) % 4], self.sides[(index + 1) % 4]);
        let is_horizontal = index.is_multiple_of(2);
        let end = |corner: Corner, next: ResolvedSide| {
            if !next.paints() {
                LineEnd::Dash
            } else if corner.is_round() {
                LineEnd::HalfGap
            } else if is_horizontal {
                LineEnd::Dash
            } else {
                LineEnd::Gap
            }
        };
        let ends = [end(from, before), end(to, after)];
        if from.is_round() || to.is_round() {
            let mut path = Path::new();
            self.go_along(&mut path, index);
            let length = path.measure().total_length();
            canvas.draw_path(&path, &broken(stroke, style, length, ends));
        } else {
            let (first, last) = self.straight(index);
            let length = (last.x - first.x).abs() + (last.y - first.y).abs();
            canvas.draw_line(first, last, &broken(stroke, style, length, ends));
        }
    }
}

/// Along each side of a box, clockwise from the top, and out of the box there.
const DIRECTIONS: [((f64, f64), (f64, f64)); 4] = [
    ((1.0, 0.0), (0.0, -1.0)),
    ((0.0, 1.0), (1.0, 0.0)),
    ((-1.0, 0.0), (0.0, 1.0)),
    ((0.0, -1.0), (-1.0, 0.0)),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Where `paint` inks a line of `length`, as ranges along it.
    fn inked(paint: &Paint, length: f64) -> Vec<(f64, f64)> {
        let dash = paint.dash_pattern.as_ref().expect("a broken line");
        let [on, off] = dash.intervals[..] else {
            unreachable!("BUG: a dash and a gap")
        };
        let cap = if paint.stroke_cap == StrokeCap::Round {
            paint.stroke_width / 2.0
        } else {
            0.0
        };
        let mut at = -dash.phase;
        let mut found = Vec::new();
        while at - cap < length - 1e-9 {
            if at + on + cap > 1e-9 {
                found.push((at - cap, at + on + cap));
            }
            at += on + off;
        }
        found
    }

    #[test]
    fn a_line_ends_as_it_is_told_to_and_its_gaps_are_alike() {
        use LineEnd::{Dash, Gap, HalfGap};
        for style in [BorderStyle::Dashed, BorderStyle::Dotted] {
            for width in [0.5, 1.0, 2.0, 5.0] {
                for ends in [
                    [Dash, Dash],
                    [Dash, Gap],
                    [HalfGap, HalfGap],
                    [Gap, Gap],
                    [Gap, Dash],
                ] {
                    for length in [47.3, 61.0, 100.0, 333.3] {
                        let paint = broken(Paint::stroke(Color::RED, width), style, length, ends);
                        let inked = inked(&paint, length);
                        let case = format!("{style:?} {width} {ends:?} {length}: {inked:?}");
                        let dash = inked[0].1 - inked[0].0;
                        let gaps: Vec<f64> =
                            inked.windows(2).map(|two| two[1].0 - two[0].1).collect();
                        let gap = gaps[0];
                        assert!(gaps.iter().all(|one| (one - gap).abs() < 1e-6), "{case}");
                        assert!((dash * 0.4..dash * 2.0).contains(&gap), "{case}");
                        let first = inked[0].0;
                        let last = length - inked[inked.len() - 1].1;
                        assert!((first - gap * ends[0].gap()).abs() < 1e-6, "{case}");
                        assert!((last - gap * ends[1].gap()).abs() < 1e-6, "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_line_with_no_room_for_a_gap_is_whole() {
        for (length, ends) in [
            (3.0, [LineEnd::Dash; 2]),
            (2.0, [LineEnd::Gap; 2]),
            (0.0, [LineEnd::HalfGap; 2]),
            (f64::NAN, [LineEnd::Dash; 2]),
        ] {
            let paint = broken(
                Paint::stroke(Color::RED, 2.0),
                BorderStyle::Dashed,
                length,
                ends,
            );
            assert_eq!(paint.dash_pattern, None, "{length}");
        }
    }
}
