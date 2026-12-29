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

/// The least `w` of a point in front of the eye.
const IN_FRONT: f64 = 1e-6;

/// One plane as it is seen: after the division by `w`, `x` and `y` are on the screen and `z` grows
/// towards the eye. The division takes planes to planes, so the three stay in one, and how much one
/// plane is nearer than another is an even slope over the screen.
#[derive(Clone, Debug)]
pub(super) struct Plane {
    /// What of its box is in front of the eye, the way round that has a positive area.
    shape: Shape,
    shows_front: bool,
}

impl Plane {
    /// A box of `size` about the origin of its plane, under `seen`, the camera and all poses; none for
    /// one that shows nothing: behind the eye, seen from its edge, squeezed to a line, or of no finite
    /// place.
    pub(super) fn new(seen: &Matrix4, size: Size) -> Option<Self> {
        let side = side(seen)?;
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
            shows_front: side > 0.0,
        })
    }

    /// Whether the side a box is painted on is towards the eye. It is the same all over a plane.
    pub(super) const fn shows_front(&self) -> bool {
        self.shows_front
    }

    /// How near the middle of what shows is.
    fn nearness(&self) -> f64 {
        let count = self.shape.len().max(1);
        #[expect(clippy::cast_precision_loss, reason = "at most ten corners")]
        let count = count as f64;
        self.shape.iter().map(|corner| corner[2] / count).sum()
    }

    /// How near this plane is where it is seen at `x`, `y`.
    fn nearness_at(&self, [x, y, _]: Seen) -> f64 {
        let first = self.shape[0];
        // Of the corners, the three that span the most: a cut one may lie beside its neighbour.
        let spans = (1..self.shape.len() - 1).map(|n| {
            let [a, b] = [self.shape[n], self.shape[n + 1]].map(|to| minus(to, first));
            (a, b, a[0] * b[1] - a[1] * b[0])
        });
        let Some((a, b, area)) = spans.max_by(|a, b| a.2.total_cmp(&b.2)) else {
            return first[2];
        };
        let (x, y) = (x - first[0], y - first[1]);
        let along = (x * b[1] - y * b[0]) / area;
        let down = (a[0] * y - a[1] * x) / area;
        first[2] + a[2] * along + b[2] * down
    }

    /// What of the screen both show in.
    fn shared_with(&self, other: &Self) -> Shape {
        let mut shared = self.shape.clone();
        for (n, to) in other.shape.iter().enumerate() {
            let from = other.shape[(n + other.shape.len() - 1) % other.shape.len()];
            let edge = minus(*to, from);
            let inside = |point: Seen| {
                let way = minus(point, from);
                edge[0] * way[1] - edge[1] * way[0]
            };
            let whole = std::mem::take(&mut shared);
            for (n, &to) in whole.iter().enumerate() {
                let from = whole[(n + whole.len() - 1) % whole.len()];
                let (before, after) = (inside(from), inside(to));
                if (before > 0.0) != (after > 0.0) {
                    let part = before / (before - after);
                    shared.push([0, 1, 2].map(|n| from[n] + (to[n] - from[n]) * part));
                }
                if after > 0.0 {
                    shared.push(to);
                }
            }
        }
        shared
    }

    /// Whether this one, before `later` in the list, is drawn before it; `None` where neither covers
    /// the other.
    fn is_drawn_before(&self, later: &Self) -> Option<bool> {
        let shared = self.shared_with(later);
        if area(&shared) <= SHARED {
            return None;
        }
        // An even slope is the most and the least at corners.
        let nearer = shared
            .iter()
            .map(|&corner| later.nearness_at(corner) - self.nearness_at(corner));
        let (least, most, sum) = nearer.fold(
            (f64::INFINITY, f64::NEG_INFINITY, 0.0),
            |(least, most, sum), by| (least.min(by), most.max(by), sum + by),
        );
        Some(if least >= -ONE_PLANE {
            true
        } else if most <= ONE_PLANE {
            false
        } else {
            // They cross.
            sum >= 0.0
        })
    }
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
/// which is one all over what is in front of the eye.
fn side(seen: &Matrix4) -> Option<f64> {
    // Each column at length one, so that no scale overflows the product.
    let column = |n: usize| {
        let whole = [seen.m[n], seen.m[n + 1], seen.m[n + 3]];
        let largest = whole
            .iter()
            .fold(0.0_f64, |most, part| most.max(part.abs()));
        (largest > 0.0).then(|| whole.map(|part| part / largest))
    };
    let (a, b, c) = (column(0)?, column(4)?, column(12)?);
    let side = a[0] * (b[1] * c[2] - b[2] * c[1]) - b[0] * (a[1] * c[2] - a[2] * c[1])
        + c[0] * (a[1] * b[2] - a[2] * b[1]);
    (side.abs() > 1e-12).then_some(side)
}

/// The places in `planes` from the one drawn first.
pub(super) fn from_the_farthest(planes: &[Plane]) -> Vec<usize> {
    let count = planes.len();
    // By plane, those it covers, which are drawn before it.
    let mut covers: Vec<SmallVec<[usize; 8]>> = vec![smallvec![]; count];
    for (own, plane) in planes.iter().enumerate() {
        for (later, other) in planes.iter().enumerate().skip(own + 1) {
            match plane.is_drawn_before(other) {
                Some(true) => covers[later].push(own),
                Some(false) => covers[own].push(later),
                None => {}
            }
        }
    }
    let mut is_drawn = vec![false; count];
    let mut order = Vec::with_capacity(count);
    while order.len() < count {
        let mut left = (0..count).filter(|&index| !is_drawn[index]);
        let free = left.find(|&index| covers[index].iter().all(|&under| is_drawn[under]));
        let next = free.unwrap_or_else(|| {
            let circle = lowest_circle(&covers, &is_drawn);
            let farther = |a: &usize, b: &usize| {
                let by_place = a.cmp(b);
                planes[*a]
                    .nearness()
                    .total_cmp(&planes[*b].nearness())
                    .then(by_place)
            };
            circle.into_iter().min_by(farther).unwrap_or(0)
        });
        is_drawn[next] = true;
        order.push(next);
    }
    order
}

/// Planes of which each covers the next round a circle, and which cover no others that are left. Asked
/// where every plane left covers another.
fn lowest_circle(covers: &[SmallVec<[usize; 8]>], is_drawn: &[bool]) -> Vec<usize> {
    let all_under = |index: usize| {
        let mut under = Vec::new();
        let mut open = vec![index];
        while let Some(index) = open.pop() {
            for &next in &covers[index] {
                if !is_drawn[next] && !under.contains(&next) {
                    under.push(next);
                    open.push(next);
                }
            }
        }
        under
    };
    // The fewest are under one of the circle itself, or under one that covers it alone: the circle.
    let left = (0..covers.len()).filter(|&index| !is_drawn[index]);
    left.map(all_under).min_by_key(Vec::len).unwrap_or_default()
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

    fn order(planes: &[(Matrix4, f64, f64)]) -> Vec<usize> {
        let planes: Vec<_> = planes
            .iter()
            .map(|&(pose, width, height)| plane(pose, width, height).expect("it shows"))
            .collect();
        from_the_farthest(&planes)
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
            let is_later_nearer = own.is_drawn_before(&later);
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
                assert_eq!(is_later_nearer, Some(over), "{planes:?}");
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

    /// A circle has no order: the farthest of it is drawn first. What covers all of it is drawn after
    /// it, however far its own middle is.
    #[test]
    fn a_circle_is_broken_by_one_of_its_own() {
        let bars = woven();
        let quads = [0, 1, 2].map(|n: usize| {
            let (pose, width, height) = bars[n];
            plane(pose, width, height).expect("it shows")
        });
        let next = [0, 1, 2].map(|n: usize| quads[n].is_drawn_before(&quads[(n + 1) % 3]));
        assert!(
            next == [Some(true); 3] || next == [Some(false); 3],
            "{next:?}"
        );

        let mut planes = bars;
        planes[1].0 = at(0.0, 0.0, -1.0) * planes[1].0;
        assert_eq!(order(&planes)[0], 1);

        let panel = at(-250.0, 0.0, 110.0) * Matrix4::rotation_y(0.1) * at(2000.0, 0.0, 0.0);
        planes.insert(0, (panel, 4000.0, 500.0));
        let order = order(&planes);
        assert_eq!((order[0], order[3]), (2, 0), "{order:?}");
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
