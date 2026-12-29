//! Which of the planes of one space is drawn before which (ADR-0586 §2).

use flui_foundation::geometry::{Matrix4, Size};

type Point3 = [f64; 3];

/// Two planes nearer to each other than this, in logical pixels, are one.
const ONE_PLANE: f64 = 1e-3;

fn minus(a: Point3, b: Point3) -> Point3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Point3, b: Point3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Point3, b: Point3) -> Point3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Where the planes are looked at from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Eye {
    /// From a point this far in front of the origin.
    At(f64),
    /// From without end far in front.
    Far,
}

impl Eye {
    /// Towards the eye from `point`, of no particular length.
    fn from(self, point: Point3) -> Point3 {
        match self {
            Self::At(distance) => minus([0.0, 0.0, distance], point),
            Self::Far => [0.0, 0.0, 1.0],
        }
    }

    /// How far `point` is.
    fn distance(self, point: Point3) -> f64 {
        match self {
            Self::At(_) => {
                let way = self.from(point);
                dot(way, way)
            }
            Self::Far => -point[2],
        }
    }

    /// Where `point` shows on the plane through the origin; nowhere for one that is not in front.
    fn shows(self, point: Point3) -> Option<[f64; 2]> {
        let [x, y, z] = point;
        let nearer = match self {
            Self::At(distance) => 1.0 - z / distance,
            Self::Far => 1.0,
        };
        (nearer > 1e-6).then(|| [x / nearer, y / nearer])
    }
}

/// `of` at length one; none for one of no length or of no number.
fn unit(of: Point3) -> Option<Point3> {
    // Divided by its largest part first, so that a square neither overflows nor vanishes.
    let largest = of.iter().fold(0.0_f64, |most, part| most.max(part.abs()));
    if largest == 0.0 || !of.iter().all(|part| part.is_finite()) {
        return None;
    }
    let even = of.map(|part| part / largest);
    let length = dot(even, even).sqrt();
    Some(even.map(|part| part / length))
}

/// One plane as it stands in the space.
#[derive(Clone, Debug)]
pub(super) struct Quad {
    corners: [Point3; 4],
    /// Of length one and towards the eye.
    facing: Point3,
    shows_front: bool,
    /// Its corners as the eye sees them; none where one is not in front of it.
    shown: Option<[[f64; 2]; 4]>,
    distance: f64,
}

impl Quad {
    /// A box of `size` about the origin of its plane, stood by `pose`; none for one that shows
    /// nothing: seen from its edge, squeezed to a line, or of no finite place.
    pub(super) fn new(pose: &Matrix4, size: Size, eye: Eye) -> Option<Self> {
        let (right, bottom) = (size.width / 2.0, size.height / 2.0);
        let at = |x: f64, y: f64| pose.transform_point3([x, y, 0.0]);
        let corners = [
            at(-right, -bottom),
            at(right, -bottom),
            at(right, bottom),
            at(-right, bottom),
        ];
        if !corners.as_flattened().iter().all(|part| part.is_finite()) {
            return None;
        }
        let middle = at(0.0, 0.0);
        // Read off one unit of the plane, so that a box of no size has a side too.
        let along = unit(minus(at(1.0, 0.0), middle))?;
        let down = unit(minus(at(0.0, 1.0), middle))?;
        let normal = unit(cross(along, down))?;
        let side = dot(normal, unit(eye.from(middle))?);
        if side == 0.0 {
            return None;
        }
        let [a, b, c, d] = corners.map(|corner| eye.shows(corner));
        Some(Self {
            corners,
            facing: normal.map(|part| part * side.signum()),
            shows_front: side > 0.0,
            shown: a.zip(b).zip(c.zip(d)).map(|((a, b), (c, d))| [a, b, c, d]),
            distance: eye.distance(middle),
        })
    }

    /// Whether the side a box is painted on is towards the eye. It is the same all over a plane.
    pub(super) const fn shows_front(&self) -> bool {
        self.shows_front
    }

    /// Whether the two show anywhere in one place. Yes, where one reaches past the eye.
    fn meets(&self, other: &Self) -> bool {
        let (Some(own), Some(other)) = (&self.shown, &other.shown) else {
            return true;
        };
        let is_apart_along = |of: &[[f64; 2]; 4]| {
            (0..4).any(|n| {
                let ([x, y], [next_x, next_y]) = (of[n], of[(n + 1) % 4]);
                let (across, down) = (y - next_y, next_x - x);
                let extent = |quad: &[[f64; 2]; 4]| {
                    quad.iter()
                        .map(|[x, y]| x * across + y * down)
                        .fold((f64::INFINITY, f64::NEG_INFINITY), |(least, most), at| {
                            (least.min(at), most.max(at))
                        })
                };
                let (own, other) = (extent(own), extent(other));
                // Two that share an edge do not cover each other.
                let slack = 1e-9 * (own.1 - own.0).max(other.1 - other.0);
                (across != 0.0 || down != 0.0)
                    && (own.1 <= other.0 + slack || other.1 <= own.0 + slack)
            })
        };
        !is_apart_along(own) && !is_apart_along(other)
    }

    /// How far the corners of `other` are on the eye's side of this plane: the least and the most.
    fn sides(&self, other: &Self) -> (f64, f64) {
        let offsets = other
            .corners
            .map(|corner| dot(self.facing, minus(corner, self.corners[0])));
        offsets.into_iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(least, most), offset| (least.min(offset), most.max(offset)),
        )
    }

    /// Whether this one, before `later` in the list, is drawn before it; `None` where either order
    /// shows the same.
    fn is_drawn_before(&self, later: &Self) -> Option<bool> {
        if !self.meets(later) {
            return None;
        }
        let (of_later, of_own) = (self.sides(later), later.sides(self));
        let is_near = |(least, _): (f64, f64)| least >= -ONE_PLANE;
        let is_far = |(_, most): (f64, f64)| most <= ONE_PLANE;
        if is_near(of_later) && is_far(of_later) {
            return Some(true);
        }
        let later_is_in_front = is_near(of_later) || is_far(of_own);
        let own_is_in_front = is_near(of_own) || is_far(of_later);
        match (later_is_in_front, own_is_in_front) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            // Each is in front of the plane of the other: a ray meets one of them alone.
            (true, true) => None,
            (false, false) => Some(self.distance >= later.distance),
        }
    }
}

/// The places in `quads` from the one drawn first.
pub(super) fn from_the_farthest(quads: &[Quad]) -> Vec<usize> {
    let count = quads.len();
    // The later of each pair, by the earlier.
    let mut before = vec![Vec::new(); count];
    let mut waits_for = vec![0_usize; count];
    for (own, quad) in quads.iter().enumerate() {
        for (later, other) in quads.iter().enumerate().skip(own + 1) {
            let (first, second) = match quad.is_drawn_before(other) {
                Some(true) => (own, later),
                Some(false) => (later, own),
                None => continue,
            };
            before[first].push(second);
            waits_for[second] += 1;
        }
    }
    let mut left: Vec<usize> = (0..count).collect();
    let mut order = Vec::with_capacity(count);
    while !left.is_empty() {
        let free = left.iter().position(|&index| waits_for[index] == 0);
        // Those left go round in a circle: the farthest of them breaks it.
        let next = free.unwrap_or_else(|| {
            let far = |&(_, index): &(usize, &usize)| quads[*index].distance;
            let farthest = left.iter().enumerate().max_by(|a, b| {
                let by_place = b.0.cmp(&a.0);
                far(a).total_cmp(&far(b)).then(by_place)
            });
            farthest.map_or(0, |(place, _)| place)
        });
        let index = left.remove(next);
        for &second in &before[index] {
            waits_for[second] = waits_for[second].saturating_sub(1);
        }
        order.push(index);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    const EYE: Eye = Eye::At(600.0);

    fn order(planes: &[(Matrix4, f64)]) -> Vec<usize> {
        let quads: Vec<_> = planes
            .iter()
            .map(|(pose, width)| Quad::new(pose, Size::new(*width, 100.0), EYE).expect("finite"))
            .collect();
        from_the_farthest(&quads)
    }

    fn away(z: f64) -> Matrix4 {
        Matrix4::translation(0.0, 0.0, z)
    }

    #[test]
    fn planes_are_drawn_from_the_farthest() {
        assert_eq!(order(&[(away(10.0), 100.0), (away(-10.0), 100.0)]), [1, 0]);
        assert_eq!(order(&[(away(-10.0), 100.0), (away(10.0), 100.0)]), [0, 1]);
        assert_eq!(
            order(&[(away(0.0), 100.0), (away(0.0), 50.0)]),
            [0, 1],
            "as listed"
        );
        assert_eq!(order(&[]), [0_usize; 0]);
    }

    /// The middle of the wide plane, which leans, is nearer than the narrow one before it at its far
    /// end.
    #[test]
    fn a_wide_plane_behind_a_narrow_one_is_drawn_first() {
        let wide = Matrix4::rotation_y(0.6);
        // At the end that leans away, a little in front of the wide one.
        let narrow = wide * Matrix4::translation(150.0, 0.0, 5.0);
        let distances = [&wide, &narrow].map(|pose| EYE.distance(pose.transform_point3([0.0; 3])));
        assert!(
            distances[0] < distances[1],
            "by the middles it is the other way round"
        );
        assert_eq!(order(&[(narrow, 40.0), (wide, 400.0)]), [1, 0]);
        assert_eq!(order(&[(wide, 400.0), (narrow, 40.0)]), [0, 1]);
    }

    /// Of a cube from any side, wherever a face shows, none of those it hides is drawn over it, and
    /// that does not hang on the list.
    #[test]
    fn no_face_of_a_cube_is_drawn_over_one_that_hides_it() {
        let half = std::f64::consts::FRAC_PI_2;
        let faces: Vec<_> = (0..4)
            .map(|n| Matrix4::rotation_y(f64::from(n) * half))
            .chain([half, -half].map(Matrix4::rotation_x))
            .map(|turn| turn * away(50.0))
            .collect();
        let mut over = 0;
        for step in 0..60 {
            let step = f64::from(step);
            let cube = Matrix4::rotation_x(step * 0.31) * Matrix4::rotation_y(step * 0.47);
            for shift in 0..6 {
                let planes: Vec<_> = (0..6)
                    .map(|n| (cube * faces[(n + shift) % 6], 100.0))
                    .collect();
                let seen = |index: usize| (Matrix4::camera_at(600.0) * planes[index].0).flattened();
                let is_front = |index: usize| {
                    let quad = Quad::new(&planes[index].0, Size::new(100.0, 100.0), EYE);
                    quad.is_some_and(|quad| quad.shows_front())
                };
                let order = order(&planes);
                for (place, &front) in order.iter().enumerate() {
                    let samples = [-45.0, 0.0, 45.0].map(|x| [-45.0, 0.0, 45.0].map(|y| (x, y)));
                    for (x, y) in samples.into_iter().flatten().filter(|_| is_front(front)) {
                        let shown = seen(front).project_plane_point(x, y).expect("ahead");
                        let covers = |index: usize| {
                            let back = seen(index).try_inverse().expect("it shows");
                            back.unproject_to_plane(shown.0, shown.1)
                                .is_some_and(|(x, y)| x.abs() < 50.0 && y.abs() < 50.0)
                        };
                        let hides = |index: &&usize| covers(**index) && **index != front;
                        assert_eq!(order[place..].iter().find(hides), None, "{step}, {shift}");
                        over += order[..place].iter().filter(hides).count();
                    }
                }
            }
        }
        assert!(over > 1000, "the faces lie over each other: {over}");
    }

    /// Three that lie each over the next, as a paper ring is woven, have no order; all are drawn.
    #[test]
    fn planes_in_a_circle_are_all_drawn() {
        let third = std::f64::consts::TAU / 3.0;
        let woven: Vec<_> = (0..3)
            .map(|n| {
                let turned = Matrix4::rotation_z(f64::from(n) * third);
                let pose = turned * Matrix4::translation(0.0, 60.0, 0.0) * Matrix4::rotation_y(0.2);
                (pose, 400.0)
            })
            .collect();
        let mut drawn = order(&woven);
        drawn.sort_unstable();
        assert_eq!(drawn, [0, 1, 2]);
    }

    #[test]
    fn a_plane_that_shows_nothing_is_none() {
        let quad = |pose: Matrix4| Quad::new(&pose, Size::new(1.0, 1.0), EYE);
        assert!(quad(away(f64::NAN)).is_none());
        assert!(quad(Matrix4::scaling(1.0, 0.0, 1.0)).is_none());
        // Its plane goes through the eye.
        assert!(quad(away(600.0)).is_none());
        // A box with no size has a front: what it holds may be drawn past it.
        let empty = Quad::new(&Matrix4::IDENTITY, Size::ZERO, EYE).expect("a place");
        assert!(empty.shows_front());
        // Neither does a scale past the square root of the largest number hide it.
        assert!(quad(Matrix4::scaling(1e200, 1e200, 1.0)).is_some());
    }

    /// By where the eye is, and not by the way the plane is turned alone.
    #[test]
    fn the_side_that_shows_is_the_one_towards_the_eye() {
        let half = std::f64::consts::FRAC_PI_2;
        let front = |pose: Matrix4| {
            let quad = Quad::new(&pose, Size::new(10.0, 10.0), EYE).expect("it shows");
            quad.shows_front()
        };
        assert!(front(Matrix4::rotation_y(half - 0.1)));
        assert!(!front(Matrix4::rotation_y(half + 0.1)));
        // Turned away a little, and seen from the side where its front still shows.
        let beside = |x: f64| Matrix4::translation(x, 0.0, 0.0) * Matrix4::rotation_y(half + 0.1);
        assert!(front(beside(-200.0)));
        assert!(!front(beside(200.0)));
    }

    /// One that reaches past the eye is ordered by the planes all the same.
    #[test]
    fn a_plane_past_the_eye_is_ordered() {
        let floor = Matrix4::translation(0.0, 200.0, 0.0)
            * Matrix4::rotation_x(std::f64::consts::FRAC_PI_2);
        let quad = |pose: Matrix4, width: f64, height: f64| {
            Quad::new(&pose, Size::new(width, height), EYE).expect("it shows")
        };
        let floor = quad(floor, 100.0, 4000.0);
        assert!(floor.shown.is_none());
        let above = quad(away(-60.0), 100.0, 100.0);
        assert_eq!(from_the_farthest(&[above.clone(), floor.clone()]), [1, 0]);
        assert_eq!(from_the_farthest(&[floor, above]), [0, 1]);
    }
}
