//! Which of the planes of one space is drawn before which (ADR-0591 §2).

use flui_foundation::geometry::{Matrix4, Size};
use smallvec::{SmallVec, smallvec};

/// Where a corner is seen, and how near it is.
type Seen = [f64; 3];

/// The corners of a flat, convex shape. A quad cut in front of the eye has five at the most, and what
/// two of those share ten.
type Shape = SmallVec<[Seen; 10]>;

/// Two planes that differ by less than this after the division by `w` are one. It is in logical pixels at
/// the plane of the screen, and more behind it.
const ONE_PLANE: f64 = 1e-3;

/// Planes that share less of the screen than this, in square pixels, do not cover each other. Faces
/// with a common edge share as much as rounding leaves.
const SHARED: f64 = 1e-6;

/// The most planes in one circle that are cut. Each of them may cut all the others, and each part is
/// drawn on its own, so more are drawn whole, the farthest first.
const MOST_CUT: usize = 6;

/// How far from the middle of the box a part goes that no cut ends, in logical pixels.
const FAR: f64 = 16_384.0;

/// The least `w` of a point in front of the eye.
const IN_FRONT: f64 = 1e-6;

/// `x`, `y` and the rest of what changes evenly over the screen. As a side of a line it is the distance
/// from it in logical pixels, above nothing on the side that is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Line([f64; 3]);

type Lines = SmallVec<[Line; 5]>;

impl Line {
    /// The side on which `slope` is above nothing.
    fn new(slope: [f64; 3]) -> Self {
        let steep = slope[0].hypot(slope[1]);
        Self(slope.map(|part| part / steep))
    }

    /// Two planes that are even have no line where they meet.
    fn is_line(&self) -> bool {
        self.0.iter().all(|part| part.is_finite())
    }

    fn at(self, x: f64, y: f64) -> f64 {
        self.0[0] * x + self.0[1] * y + self.0[2]
    }

    /// Whether a place is on the side that is kept. Of a line and its reverse it is one that holds a place
    /// on the line itself, so a hit there meets a plane that is cut along it.
    fn holds(self, x: f64, y: f64) -> bool {
        let by = self.at(x, y);
        by > 0.0 || by == 0.0 && (self.0[0], self.0[1]) > (0.0, 0.0)
    }

    fn reversed(self) -> Self {
        Self(self.0.map(|part| -part))
    }
}

/// How one plane covers another where both are seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cover {
    /// They do not share the screen.
    Beside,
    Whole,
    /// It is covered instead.
    Not,
    /// They cross.
    InPart,
}

/// What a cut leaves of a plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keep {
    /// The pixels whose middle is in one of the shapes.
    Inside,
    /// What is in one of the shapes, its edge smooth.
    SmoothlyInside,
    /// The pixels [`Self::Inside`] leaves out.
    Outside,
}

/// A cut through what is drawn of a plane, along lines of the screen about the middle of the box.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PlaneClip {
    /// Each is what lies on all of its sides.
    shapes: Vec<Lines>,
    keep: Keep,
}

impl PlaneClip {
    fn new(sides: Lines, keep: Keep) -> Self {
        Self {
            shapes: vec![sides],
            keep,
        }
    }

    /// No cut: all that a part holds.
    pub(super) fn whole() -> Self {
        Self::new(Lines::new(), Keep::Inside)
    }

    pub(super) const fn keep(&self) -> Keep {
        self.keep
    }

    /// The corners of each shape, all the same way round, as far as a part goes.
    pub(super) fn shapes(&self) -> impl Iterator<Item = Vec<(f64, f64)>> {
        self.shapes.iter().map(|sides| {
            let whole = [(-FAR, -FAR), (FAR, -FAR), (FAR, FAR), (-FAR, FAR)];
            let whole: Shape = whole.iter().map(|&(x, y)| [x, y, 0.0]).collect();
            let shape = sides.iter().fold(whole, |shape, &side| kept(&shape, side));
            shape.into_iter().map(|[x, y, _]| (x, y)).collect()
        })
    }

    fn holds(&self, x: f64, y: f64) -> bool {
        let is_in = |sides: &Lines| sides.iter().all(|side| side.holds(x, y));
        self.shapes.iter().any(is_in) != (self.keep == Keep::Outside)
    }
}

/// What is drawn of a plane at one place of the order: all of it, or what the cuts leave.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Part {
    /// Its place in the list.
    pub(super) plane: usize,
    pub(super) cuts: Vec<PlaneClip>,
}

impl Part {
    /// Whether it is this part that shows the plane at a place of the screen.
    pub(super) fn holds(&self, x: f64, y: f64) -> bool {
        self.cuts.iter().all(|cut| cut.holds(x, y))
    }
}

/// One plane as it is seen: after the division by `w`, `x` and `y` are on the screen and `z` grows
/// towards the eye. The division takes planes to planes, so the three stay in one, and how much one
/// plane is nearer than another is an even slope over the screen.
#[derive(Clone, Debug)]
pub(super) struct Plane {
    /// What of its box is in front of the eye, the way round that has a positive area.
    shape: Shape,
    /// How near it is at each place of the screen.
    nearness: Line,
    shows_front: bool,
}

impl Plane {
    /// A box of `size` about the origin of its plane, under `seen`, the camera and all poses; none for
    /// one that shows nothing: behind the eye, seen from its edge, squeezed to a line, or of no finite
    /// place.
    pub(super) fn new(seen: &Matrix4, size: Size) -> Option<Self> {
        let (side, nearness) = side(seen)?;
        let (right, bottom) = (size.width / 2.0, size.height / 2.0);
        let mut corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(x, y)| (x * right, y * bottom))
            .map(|(x, y)| [0, 1, 2, 3].map(|n| seen.m[n] * x + seen.m[4 + n] * y + seen.m[12 + n]));
        if side < 0.0 {
            corners.reverse();
        }
        let mut shape = Shape::new();
        for (n, to) in corners.iter().enumerate() {
            let from = &corners[(n + 3) % 4];
            let (before, after) = (from[3] - IN_FRONT, to[3] - IN_FRONT);
            if (before > 0.0) != (after > 0.0) {
                let part = before / (before - after);
                let cut = [0, 1, 2].map(|n| (from[n] + (to[n] - from[n]) * part) / IN_FRONT);
                shape.push(cut);
            }
            if after > 0.0 {
                shape.push([0, 1, 2].map(|n| to[n] / to[3]));
            }
        }
        let is_finite = shape
            .as_slice()
            .as_flattened()
            .iter()
            .all(|part| part.is_finite());
        (is_finite && !shape.is_empty()).then_some(Self {
            shape,
            nearness,
            shows_front: side > 0.0,
        })
    }

    /// Whether the side a box is painted on is towards the eye. It is the same all over a plane.
    pub(super) const fn shows_front(&self) -> bool {
        self.shows_front
    }

    /// How near the middle of what shows is.
    fn middle_nearness(&self) -> f64 {
        let count = self.shape.len().max(1);
        #[expect(clippy::cast_precision_loss, reason = "at most ten corners")]
        let count = count as f64;
        self.shape.iter().map(|corner| corner[2] / count).sum()
    }

    /// How near this plane is where it is seen at `x`, `y`.
    fn nearness_at(&self, [x, y, _]: Seen) -> f64 {
        self.nearness.at(x, y)
    }

    /// How much nearer than `other` this one is at each corner of what `shape` holds.
    fn nearer_than(&self, other: &Self, shape: &[Seen]) -> (f64, f64) {
        let by = shape
            .iter()
            .map(|&corner| self.nearness_at(corner) - other.nearness_at(corner));
        by.fold((f64::INFINITY, f64::NEG_INFINITY), |(least, most), by| {
            (least.min(by), most.max(by))
        })
    }

    /// Whether some of this one is farther than the plane of `by`, on and past its box, and some nearer.
    fn is_parted_by(&self, by: &Self) -> bool {
        let (least, most) = self.nearer_than(by, &self.shape);
        least < -ONE_PLANE && most > ONE_PLANE && self.nearer_side(by).is_line()
    }

    fn is_farther_than(&self, other: &Self) -> bool {
        let (least, most) = self.nearer_than(other, &self.shape);
        least + most < 0.0
    }

    /// The side of the screen on which this plane is nearer than `other`.
    fn nearer_side(&self, other: &Self) -> Line {
        let [own, other] = [self.nearness, other.nearness];
        Line::new([0, 1, 2].map(|n| own.0[n] - other.0[n]))
    }

    /// The sides of what shows, each a pixel further out.
    fn outline(&self) -> Lines {
        let count = self.shape.len();
        let sides = (0..count).map(|n| {
            let (from, to) = (self.shape[(n + count - 1) % count], self.shape[n]);
            let (x, y) = (from[1] - to[1], to[0] - from[0]);
            Line::new([x, y, -(x * from[0] + y * from[1])])
        });
        // Two corners at one place have no side between them.
        let sides = sides.filter(Line::is_line);
        sides
            .map(|Line([x, y, past])| Line([x, y, past + 1.0]))
            .collect()
    }

    /// What of the screen both show in.
    fn shared_with(&self, other: &Self) -> Shape {
        let count = other.shape.len();
        (0..count).fold(self.shape.clone(), |shared, n| {
            let (from, to) = (other.shape[(n + count - 1) % count], other.shape[n]);
            let (x, y) = (from[1] - to[1], to[0] - from[0]);
            // From the corner itself, which may be far out.
            kept_by(&shared, |point| {
                x * (point[0] - from[0]) + y * (point[1] - from[1])
            })
        })
    }

    /// How `later` in the list covers this one, where both are seen.
    fn covered_by(&self, later: &Self) -> Cover {
        let shared = self.shared_with(later);
        let area = area(&shared);
        if !area.is_finite() || area <= SHARED {
            return Cover::Beside;
        }
        // An even slope is the most and the least at corners.
        let (least, most) = later.nearer_than(self, &shared);
        if least >= -ONE_PLANE {
            Cover::Whole
        } else if most <= ONE_PLANE {
            Cover::Not
        } else {
            Cover::InPart
        }
    }
}

/// What of `shape` lies where `inside` is above nothing. It changes evenly over the screen.
fn kept_by(shape: &[Seen], inside: impl Fn(Seen) -> f64) -> Shape {
    let mut kept = Shape::new();
    for (n, &to) in shape.iter().enumerate() {
        let from = shape[(n + shape.len() - 1) % shape.len()];
        let (before, after) = (inside(from), inside(to));
        if (before > 0.0) != (after > 0.0) {
            let part = before / (before - after);
            kept.push([0, 1, 2].map(|n| from[n] + (to[n] - from[n]) * part));
        }
        if after > 0.0 {
            kept.push(to);
        }
    }
    kept
}

fn kept(shape: &[Seen], side: Line) -> Shape {
    kept_by(shape, |[x, y, _]| side.at(x, y))
}

fn minus(a: Seen, b: Seen) -> Seen {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn area(shape: &[Seen]) -> f64 {
    let Some(&first) = shape.first() else {
        return 0.0;
    };
    let spans = shape.windows(2).map(|pair| {
        let [a, b] = [pair[0], pair[1]].map(|to| minus(to, first));
        (a[0] * b[1] - a[1] * b[0]) / 2.0
    });
    spans.sum()
}

/// More than nothing where the front of a plane under `seen` shows, less where its back does, and none
/// where it is seen from its edge. It is the sign of the area an even square of it takes on the screen,
/// which is one all over what is in front of the eye. With it, how near the plane is over the screen.
fn side(seen: &Matrix4) -> Option<(f64, Line)> {
    // Each column at length one, so that no scale overflows the product. The depth goes along.
    let column = |n: usize| {
        let whole = [seen.m[n], seen.m[n + 1], seen.m[n + 3]];
        let largest = whole
            .iter()
            .fold(0.0_f64, |most, part| most.max(part.abs()));
        (largest > 0.0).then(|| (whole.map(|part| part / largest), seen.m[n + 2] / largest))
    };
    let ((a, near_a), (b, near_b), (c, near_c)) = (column(0)?, column(4)?, column(12)?);
    let cross = |a: Seen, b: Seen| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let (of_a, of_b, of_c) = (cross(b, c), cross(c, a), cross(a, b));
    let side = a[0] * of_a[0] + a[1] * of_a[1] + a[2] * of_a[2];
    // `z / w` is even in `x / w` and `y / w`: the three numbers that give the depth of each column.
    let nearness =
        [0, 1, 2].map(|n| (near_a * of_a[n] + near_b * of_b[n] + near_c * of_c[n]) / side);
    (side.abs() > 1e-12).then_some((side, Line(nearness)))
}

/// A plane among those that are being put in order, or what the cuts left of it.
#[derive(Clone, Debug)]
struct Piece {
    plane: usize,
    /// What it shows, cut.
    seen: Plane,
    /// The lines it ends at, and the side it is on.
    sides: Lines,
    /// Of the planes it was cut by and is nearer than: the side it is on, and the outline of the plane.
    over: Vec<(Line, Lines)>,
    /// What a part drawn later shows in its place.
    without: Option<Lines>,
}

impl Piece {
    const fn whole(plane: usize, seen: Plane) -> Self {
        Self {
            plane,
            seen,
            sides: SmallVec::new_const(),
            over: Vec::new(),
            without: None,
        }
    }

    /// Where the plane it was cut by lies between it and the farther piece, a piece ends smoothly:
    /// through its edge shows that plane. Elsewhere it would be what lies behind both, so there the two
    /// pieces meet at the same pixels, and one with both kinds of edge is drawn in two parts.
    fn draw(self, order: &mut Vec<Part>) {
        let plane = self.plane;
        let hard =
            (!self.sides.is_empty()).then(|| PlaneClip::new(self.sides.clone(), Keep::Inside));
        if self.over.is_empty() {
            let without = self
                .without
                .map(|sides| PlaneClip::new(sides, Keep::Outside));
            let cuts = hard.into_iter().chain(without).collect();
            order.push(Part { plane, cuts });
            return;
        }
        let near: Lines = self.over.iter().map(|(side, _)| *side).collect();
        let smooth = PlaneClip::new(near.clone(), Keep::SmoothlyInside);
        let is_in = |outline: &Lines| {
            let mut corners = self.seen.shape.iter();
            corners.all(|&[x, y, _]| outline.iter().all(|side| side.at(x, y) > -SHARED))
        };
        if self.over.iter().any(|(_, outline)| is_in(outline)) {
            let cuts = hard.into_iter().chain([smooth]).collect();
            order.push(Part { plane, cuts });
            return;
        }
        let outlines = self.over.into_iter().map(|(_, outline)| outline);
        let outlines: Vec<_> = outlines.collect();
        let mut sides = self.sides;
        sides.extend(near);
        let beside = outlines
            .iter()
            .map(|sides| PlaneClip::new(sides.clone(), Keep::Outside));
        order.push(Part {
            plane,
            cuts: [PlaneClip::new(sides, Keep::Inside)]
                .into_iter()
                .chain(beside)
                .collect(),
        });
        let before = PlaneClip {
            shapes: outlines,
            keep: Keep::Inside,
        };
        let cuts = hard.into_iter().chain([before, smooth]).collect();
        order.push(Part { plane, cuts });
    }
}

/// The parts of `planes` from the one drawn first. A plane is whole, unless the order goes round in a
/// circle through it: two that cross, or three where each covers the next.
pub(super) fn from_the_farthest(planes: &[Plane]) -> Vec<Part> {
    let mut order = Vec::with_capacity(planes.len());
    let pieces = planes.iter().enumerate();
    let pieces = pieces.map(|(plane, seen)| Piece::whole(plane, seen.clone()));
    draw(pieces.collect(), &mut order);
    order
}

/// Puts `pieces` after what is in `order`, from the farthest.
fn draw(pieces: Vec<Piece>, order: &mut Vec<Part>) {
    let count = pieces.len();
    // By piece, those it covers, which are drawn before it.
    let mut covers: Vec<SmallVec<[usize; 8]>> = vec![smallvec![]; count];
    for (own, piece) in pieces.iter().enumerate() {
        for (later, other) in pieces.iter().enumerate().skip(own + 1) {
            let cover = piece.seen.covered_by(&other.seen);
            if matches!(cover, Cover::Whole | Cover::InPart) {
                covers[later].push(own);
            }
            if matches!(cover, Cover::Not | Cover::InPart) {
                covers[own].push(later);
            }
        }
    }
    let mut is_drawn = vec![false; count];
    let mut left = count;
    while left > 0 {
        let mut undrawn = (0..count).filter(|&index| !is_drawn[index]);
        let free = undrawn.find(|&index| covers[index].iter().all(|&under| is_drawn[under]));
        let next = if let Some(free) = free {
            free
        } else {
            let circle = lowest_circle(&covers, &is_drawn);
            if circle.len() <= MOST_CUT {
                for &index in &circle {
                    is_drawn[index] = true;
                }
                left -= circle.len();
                cut(circle.iter().map(|&n| pieces[n].clone()).collect(), order);
                continue;
            }
            let farther = |a: &usize, b: &usize| {
                let [near_a, near_b] = [*a, *b].map(|n| pieces[n].seen.middle_nearness());
                near_a.total_cmp(&near_b).then(a.cmp(b))
            };
            circle.into_iter().min_by(farther).unwrap_or(0)
        };
        is_drawn[next] = true;
        left -= 1;
        pieces[next].clone().draw(order);
    }
}

/// Cuts the pieces of a circle by the plane of one of them: what is farther than it is drawn before it,
/// and what is nearer after it.
fn cut(mut circle: Vec<Piece>, order: &mut Vec<Part>) {
    circle.sort_by_key(|piece| piece.plane);
    let is_pair = circle.len() == 2;
    let parted = |by: usize| {
        let by = &circle[by].seen;
        let others = circle.iter().filter(|other| other.seen.is_parted_by(by));
        others.count()
    };
    // The plane that cuts the fewest.
    let by = (0..circle.len()).min_by_key(|&by| parted(by)).unwrap_or(0);
    let divider = circle.remove(by);
    let (mut farther, mut nearer) = (Vec::new(), Vec::new());
    for piece in circle {
        if !piece.seen.is_parted_by(&divider.seen) {
            let is_farther = piece.seen.is_farther_than(&divider.seen);
            let side = if is_farther {
                &mut farther
            } else {
                &mut nearer
            };
            side.push(piece);
            continue;
        }
        let near = piece.seen.nearer_side(&divider.seen);
        let on = |side: Line| {
            let mut piece = piece.clone();
            piece.seen.shape = kept(&piece.seen.shape, side);
            piece
        };
        let (mut far_part, mut near_part) = (on(near.reversed()), on(near));
        if area(&piece.seen.shared_with(&divider.seen)) <= SHARED {
            near_part.sides.push(near);
        } else {
            let outline = divider.seen.outline();
            if is_pair && far_part.over.is_empty() {
                // Nothing else is between the two, so what is nearer beside the divider goes with
                // what is farther, and is drawn once.
                let mut before = outline.clone();
                before.push(near);
                near_part.sides.extend(outline.iter().copied());
                near_part.seen.shape = near_part.seen.shared_with(&divider.seen);
                far_part = piece.clone();
                far_part.without = Some(before);
            }
            near_part.over.push((near, outline));
        }
        if far_part.without.is_none() {
            far_part.sides.push(near.reversed());
        }
        farther.push(far_part);
        nearer.push(near_part);
    }
    draw(farther, order);
    divider.draw(order);
    draw(nearer, order);
}

/// Planes of which each covers the next round a circle, and which cover no others that are left. Asked
/// where every plane left covers another.
///
/// It is the first strongly connected part that Tarjan's walk closes, which has no way out of it: a step
/// for each plane and for each pair.
fn lowest_circle(covers: &[SmallVec<[usize; 8]>], is_drawn: &[bool]) -> Vec<usize> {
    const UNSEEN: usize = usize::MAX;
    // When each plane was met, and the earliest met that is reached from it.
    let mut met = vec![UNSEEN; covers.len()];
    let mut earliest = met.clone();
    let mut entered = Vec::new();
    // The way to where the walk stands, with how many of its covers each was asked.
    let mut way = Vec::new();
    way.extend(
        is_drawn
            .iter()
            .position(|is_drawn| !is_drawn)
            .map(|n| (n, 0)),
    );
    while let Some((plane, asked)) = way.last_mut() {
        let plane = *plane;
        if *asked == 0 {
            met[plane] = entered.len();
            earliest[plane] = entered.len();
            entered.push(plane);
        }
        let next = covers[plane].get(*asked).copied();
        *asked += 1;
        match next {
            Some(next) if is_drawn[next] => {}
            Some(next) if met[next] == UNSEEN => way.push((next, 0)),
            Some(next) => earliest[plane] = earliest[plane].min(met[next]),
            None if earliest[plane] == met[plane] => return entered.split_off(met[plane]),
            None => {
                way.pop();
                if let Some(&(from, _)) = way.last() {
                    earliest[from] = earliest[from].min(earliest[plane]);
                }
            }
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, TAU};

    use super::*;

    /// Under a camera 600 px away.
    fn plane(pose: Matrix4, width: f64, height: f64) -> Option<Plane> {
        Plane::new(
            &(Matrix4::camera_at(600.0) * pose),
            Size::new(width, height),
        )
    }

    fn parts(planes: &[(Matrix4, f64, f64)]) -> Vec<Part> {
        let planes: Vec<_> = planes
            .iter()
            .map(|&(pose, width, height)| plane(pose, width, height).expect("it shows"))
            .collect();
        from_the_farthest(&planes)
    }

    /// Of planes none of which is cut.
    fn order(planes: &[(Matrix4, f64, f64)]) -> Vec<usize> {
        let parts = parts(planes);
        assert!(parts.iter().all(|part| part.cuts.is_empty()), "{parts:?}");
        parts.iter().map(|part| part.plane).collect()
    }

    fn at(x: f64, y: f64, z: f64) -> Matrix4 {
        Matrix4::translation(x, y, z)
    }

    /// How near a plane under `pose` is where it is seen at a point, if it is seen there.
    fn seen_at((pose, width, height): &(Matrix4, f64, f64), x: f64, y: f64) -> Option<f64> {
        let seen = Matrix4::camera_at(600.0) * *pose;
        let on_plane = seen.flattened().try_inverse()?.unproject_to_plane(x, y)?;
        let nearness = seen.transform_point3([on_plane.0, on_plane.1, 0.0])[2];
        let is_inside = on_plane.0.abs() < width / 2.0 && on_plane.1.abs() < height / 2.0;
        is_inside.then_some(nearness)
    }

    /// Whether an edge of the box of `own` goes through the box of `other`.
    fn goes_through(own: &(Matrix4, f64, f64), other: &(Matrix4, f64, f64)) -> bool {
        let to_other = other.0.try_inverse().expect("a turn and a move") * own.0;
        let corners = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
            .map(|(x, y)| to_other.transform_point3([x * own.1, y * own.2, 0.0]));
        (0..4).any(|n| {
            let (from, to) = (corners[n], corners[(n + 1) % 4]);
            let part = from[2] / (from[2] - to[2]);
            let [x, y] = [0, 1].map(|n| from[n] + (to[n] - from[n]) * part);
            from[2] * to[2] < 0.0 && x.abs() < other.1 / 2.0 && y.abs() < other.2 / 2.0
        })
    }

    #[test]
    fn planes_are_drawn_from_the_farthest() {
        let square = |z: f64| (at(0.0, 0.0, z), 100.0, 100.0);
        assert_eq!(order(&[square(10.0), square(-10.0)]), [1, 0]);
        assert_eq!(order(&[square(-10.0), square(10.0)]), [0, 1]);
        assert_eq!(
            order(&[square(0.0), (at(9.0, 0.0, 0.0), 50.0, 50.0)]),
            [0, 1],
            "as listed"
        );
        assert_eq!(order(&[]), [0_usize; 0]);
    }

    /// Each reaches through the plane of the other, past the edge of the box, and they do not touch:
    /// neither the middles nor the planes tell which one covers the other.
    #[test]
    fn planes_no_plane_divides_are_ordered_where_they_share_the_screen() {
        let wide = (Matrix4::rotation_y(0.5), 300.0, 40.0);
        let tall = (
            at(100.0, 0.0, -25.0) * Matrix4::rotation_x(0.5),
            40.0,
            300.0,
        );
        assert_eq!(order(&[wide, tall]), [0, 1]);
        assert_eq!(order(&[tall, wide]), [1, 0]);
    }

    /// Of any two that do not cross, the one drawn last is the nearer wherever both are seen.
    #[test]
    fn the_nearer_of_any_two_is_drawn_last() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |range: f64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            #[expect(clippy::cast_precision_loss, reason = "any number will do")]
            let part = (state >> 12) as f64 / (1_u64 << 52) as f64;
            (part * 2.0 - 1.0) * range
        };
        let mut compared = 0;
        for _ in 0..3000 {
            let planes = [(); 2].map(|()| {
                let turn = Matrix4::rotation_x(next(3.0)) * Matrix4::rotation_y(next(3.0));
                let pose = at(next(150.0), next(150.0), next(300.0)) * turn;
                (pose, 170.0 + next(130.0), 170.0 + next(130.0))
            });
            let quads = planes.map(|(pose, width, height)| plane(pose, width, height));
            let [Some(own), Some(later)] = quads else {
                continue;
            };
            let points = (0..625).map(|n| (f64::from(n % 25), f64::from(n / 25)));
            let nearer: Vec<_> = points
                .filter_map(|(x, y)| {
                    let (x, y) = (x * 24.0 - 288.0, y * 24.0 - 288.0);
                    Some(seen_at(&planes[1], x, y)? - seen_at(&planes[0], x, y)?)
                })
                .collect();
            let is_later_nearer = own.covered_by(&later);
            if nearer.is_empty() {
                continue;
            }
            if goes_through(&planes[0], &planes[1]) || goes_through(&planes[1], &planes[0]) {
                continue;
            }
            let over = nearer.iter().any(|by| *by > 0.01);
            let under = nearer.iter().any(|by| *by < -0.01);
            assert!(!(over && under), "they do not cross: {planes:?}");
            if over || under {
                let expected = if over { Cover::Whole } else { Cover::Not };
                assert_eq!(is_later_nearer, expected, "{planes:?}");
                compared += 1;
            }
        }
        assert!(compared > 500, "{compared}");
    }

    /// Of a cube from any side, no face is drawn over one that hides it, and that does not hang on the
    /// list.
    #[test]
    fn no_face_of_a_cube_is_drawn_over_one_that_hides_it() {
        let faces: Vec<_> = (0..4)
            .map(|n| Matrix4::rotation_y(f64::from(n) * FRAC_PI_2))
            .chain([FRAC_PI_2, -FRAC_PI_2].map(Matrix4::rotation_x))
            .map(|turn| turn * at(0.0, 0.0, 50.0))
            .collect();
        for step in 1..60 {
            let step = f64::from(step);
            let cube = Matrix4::rotation_x(step * 0.31) * Matrix4::rotation_y(step * 0.47);
            for shift in 0..6 {
                let planes: Vec<_> = (0..6)
                    .map(|n| (cube * faces[(n + shift) % 6], 100.0, 100.0))
                    .collect();
                let order = order(&planes);
                assert_eq!(order.len(), 6);
                let points = (0..100).map(|n| (f64::from(n % 10), f64::from(n / 10)));
                for (x, y) in points.map(|(x, y)| (x * 17.0 - 77.0, y * 17.0 - 77.0)) {
                    let seen = order.iter().filter_map(|&n| seen_at(&planes[n], x, y));
                    let seen: Vec<_> = seen.collect();
                    let is_in_order = seen.is_sorted_by(|a, b| *a <= *b + 1e-6);
                    assert!(is_in_order, "{step}, {shift}: {seen:?}");
                }
            }
        }
    }

    /// Three bars, each with one end over the next and one under the last.
    fn woven() -> Vec<(Matrix4, f64, f64)> {
        let bar = at(0.0, 60.0, 0.0) * Matrix4::rotation_y(0.2);
        let turned = |n: u8| Matrix4::rotation_z(f64::from(n) * TAU / 3.0) * bar;
        (0..3).map(|n| (turned(n), 400.0, 40.0)).collect()
    }

    /// At each place each plane is shown by one part, and each part by what is nearer than the last.
    fn assert_is_right_everywhere(planes: &[(Matrix4, f64, f64)]) -> Vec<Part> {
        let parts = parts(planes);
        let points = (0..900).map(|n| (f64::from(n % 30), f64::from(n / 30)));
        for (x, y) in points.map(|(x, y)| (x * 13.7 - 198.0, y * 13.3 - 191.0)) {
            let held = parts.iter().filter(|part| part.holds(x, y));
            let held: Vec<_> = held.map(|part| part.plane).collect();
            let mut once = held.clone();
            once.sort_unstable();
            assert_eq!(
                once,
                (0..planes.len()).collect::<Vec<_>>(),
                "{x}, {y}: {parts:?}"
            );
            let seen = held.iter().filter_map(|&n| seen_at(&planes[n], x, y));
            let seen: Vec<_> = seen.collect();
            let is_in_order = seen.is_sorted_by(|a, b| *a <= *b + 0.01);
            assert!(is_in_order, "{x}, {y}: {seen:?} of {held:?} in {planes:?}");
        }
        parts
    }

    /// Red-check: draw two that cross whole.
    /// ```diff
    /// src/layout/space_3d/order.rs
    /// -            Cover::InPart
    /// +            Cover::Whole
    /// ```
    #[test]
    fn of_two_that_cross_one_is_drawn_in_two_parts() {
        let pages = [0.7, -0.7].map(|turn| (Matrix4::rotation_y(turn), 200.0, 120.0));
        let parts = assert_is_right_everywhere(&pages);
        let drawn: Vec<_> = parts.iter().map(|part| part.plane).collect();
        assert_eq!(drawn, [1, 0, 1]);
        let keeps: Vec<_> = parts[2].cuts.iter().map(PlaneClip::keep).collect();
        assert_eq!(keeps, [Keep::Inside, Keep::SmoothlyInside]);
    }

    /// Bars woven in a circle have no order, and no two of them cross.
    #[test]
    fn a_circle_is_cut() {
        let bars = woven();
        let quads = [0, 1, 2].map(|n: usize| {
            let (pose, width, height) = bars[n];
            plane(pose, width, height).expect("it shows")
        });
        let next = [0, 1, 2].map(|n: usize| quads[n].covered_by(&quads[(n + 1) % 3]));
        assert!(
            next == [Cover::Whole; 3] || next == [Cover::Not; 3],
            "{next:?}"
        );
        assert_is_right_everywhere(&bars);

        // What covers all of it is drawn after it, however far its own middle is.
        let panel = at(-250.0, 0.0, 110.0) * Matrix4::rotation_y(0.1) * at(2000.0, 0.0, 0.0);
        let mut planes = bars;
        planes.insert(0, (panel, 4000.0, 500.0));
        let parts = assert_is_right_everywhere(&planes);
        assert_eq!(
            parts.iter().position(|part| part.plane == 0),
            Some(parts.len() - 1)
        );
        assert_eq!(parts[parts.len() - 1].cuts, []);
    }

    #[test]
    fn planes_that_cross_at_random_are_each_shown_where_they_are_nearest() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |range: f64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            #[expect(clippy::cast_precision_loss, reason = "any number will do")]
            let part = (state >> 12) as f64 / (1_u64 << 52) as f64;
            (part * 2.0 - 1.0) * range
        };
        let mut most = [0; MOST_CUT + 1];
        for count in (2..=MOST_CUT).cycle().take(420) {
            let planes: Vec<_> = (0..count)
                .map(|_| {
                    let turn = Matrix4::rotation_x(next(1.4)) * Matrix4::rotation_y(next(1.4));
                    let pose = at(next(60.0), next(60.0), next(60.0)) * turn;
                    (pose, 200.0 + next(90.0), 200.0 + next(90.0))
                })
                .collect();
            let parts = assert_is_right_everywhere(&planes).len();
            most[count] = most[count].max(parts);
        }
        assert!(most[2] <= 3 && most[MOST_CUT] <= 64, "{most:?}");
    }

    /// Three sheets through one upright line in the middle, the first lower than the others: above it, and on
    /// the line, one of the others is still met.
    #[test]
    fn a_place_on_the_line_of_a_cut_is_held_by_one_part() {
        let heights = [60.0, 160.0, 160.0];
        let sheets: Vec<_> = (0..3_u8)
            .zip(heights)
            .map(|(n, height)| (Matrix4::rotation_y(f64::from(n) * TAU / 6.0), 200.0, height))
            .collect();
        let parts = parts(&sheets);
        assert!(parts.len() > 3, "{parts:?}");
        for y in [-70.0, 0.0, 70.0] {
            for plane in 0..3 {
                let own = parts.iter().filter(|part| part.plane == plane);
                assert_eq!(
                    own.filter(|part| part.holds(0.0, y)).count(),
                    1,
                    "{plane} at {y}"
                );
            }
        }
    }

    /// Of more than are cut the farthest are drawn whole, and all are shown once.
    #[test]
    fn of_a_large_circle_no_more_are_cut_than_the_limit() {
        let fan: Vec<_> = (0..=MOST_CUT)
            .map(|n| {
                #[expect(clippy::cast_precision_loss, reason = "a few")]
                let turn = n as f64 * 0.1 - 0.45;
                (Matrix4::rotation_y(turn), 200.0, 100.0)
            })
            .collect();
        let parts = parts(&fan);
        assert!(parts[0].cuts.is_empty(), "{parts:?}");
        let whole = parts.iter().filter(|part| part.cuts.is_empty()).count();
        assert_eq!(whole, 2, "the farthest, and the one that cuts the others");
        assert!(parts.len() <= 3 * MOST_CUT, "{}", parts.len());
    }

    #[test]
    fn a_plane_that_shows_nothing_is_none() {
        let shows = |pose: Matrix4| plane(pose, 1.0, 1.0).is_some();
        assert!(!shows(at(0.0, 0.0, f64::NAN)));
        assert!(!shows(Matrix4::scaling(1.0, 0.0, 1.0)));
        assert!(!shows(Matrix4::rotation_y(FRAC_PI_2)), "from its edge");
        assert!(!shows(at(0.0, 0.0, 700.0)), "behind the eye");
        // Neither a scale past the square root of the largest number hides it, nor one of the depth.
        assert!(shows(Matrix4::scaling(1e200, 1e200, 1.0)));
        assert!(shows(Matrix4::scaling(2.0, 2.0, 0.0)));
        // A box with no size has a front: what it holds may be drawn past it.
        assert!(plane(Matrix4::IDENTITY, 0.0, 0.0).is_some_and(|plane| plane.shows_front()));
    }

    /// By where the eye is, and not by the way the plane is turned alone.
    #[test]
    fn the_side_that_shows_is_the_one_towards_the_eye() {
        let front = |pose: Matrix4| plane(pose, 10.0, 10.0).expect("it shows").shows_front();
        assert!(front(Matrix4::rotation_y(FRAC_PI_2 - 0.1)));
        assert!(!front(Matrix4::rotation_y(FRAC_PI_2 + 0.1)));
        // Turned away a little, and seen from the side where its front still shows.
        let beside = |x: f64| at(x, 0.0, 0.0) * Matrix4::rotation_y(FRAC_PI_2 + 0.1);
        assert!(front(beside(-200.0)));
        assert!(!front(beside(200.0)));
        assert!(!front(Matrix4::scaling(-1.0, 1.0, 1.0)), "a mirror");
    }

    /// What goes on past the eye is cut just before it, and its other corners stay where they are seen.
    #[test]
    fn a_plane_past_the_eye_ends_before_it() {
        let floor = |turn: f64| {
            let pose = at(0.0, 200.0, 0.0) * Matrix4::rotation_x(turn);
            let shape = plane(pose, 400.0, 4000.0).expect("it shows").shape;
            let mut corners: Vec<_> = shape.iter().map(|&[x, y, _]| (x, y)).collect();
            corners.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
            corners
        };
        // The far side is 2000 behind the screen, where all is 600 / 2600 as large.
        let far = 200.0 * 600.0 / 2600.0;
        let near = 200.0 / IN_FRONT;
        let wanted = [(-far, far), (far, far), (-near, near), (near, near)];
        // Seen from above, the way round of its corners is the other one.
        for turn in [FRAC_PI_2, -FRAC_PI_2] {
            let corners = floor(turn);
            assert_eq!(corners.len(), 4, "{corners:?}");
            for (is, wanted) in corners.into_iter().zip(wanted) {
                let off = (is.0 - wanted.0).abs().max((is.1 - wanted.1).abs());
                assert!(off < 1e-5 * wanted.1, "{is:?} and not {wanted:?}");
            }
        }
    }

    /// A floor that goes on past the eye is under what stands on it.
    #[test]
    fn a_plane_past_the_eye_is_ordered_by_what_is_before_it() {
        let floor = at(0.0, 200.0, 0.0) * Matrix4::rotation_x(FRAC_PI_2);
        let floor = (floor, 400.0, 4000.0);
        // It leans over the floor far behind, and its foot does not reach it.
        let sign = (at(0.0, 150.0, -500.0), 100.0, 90.0);
        assert_eq!(order(&[sign, floor]), [1, 0]);
        assert_eq!(order(&[floor, sign]), [0, 1]);
    }
}
