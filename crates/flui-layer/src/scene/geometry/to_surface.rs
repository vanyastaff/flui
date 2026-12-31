//! The linear part of the map from a space to the surface: what a pixel of the
//! surface span in the space.

use flui_foundation::geometry::Matrix4;

use super::links::{Link, Links, Map};
use crate::damage::sweep::Sweep;

/// How far, against the length beside it, a map may lean an upright side or scale one
/// axis past the other and pass for one that does not: no pixel shows it.
const LEAN: f64 = 1e-9;

/// The linear part of the map from a space to the surface, `[xx, xy, yx, yy]`
/// by column, as far as its reader knows the chain between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToSurface {
    /// `None` inside a motion track that scales or turns the space, which bounds no distance.
    plane: Option<[f64; 4]>,
    /// Whether it leads to the surface. A bound a version stores is taken without
    /// the maps above its space, which only its reader knows: what it keeps holds
    /// whatever upright scale they are, and how far a turned pixel stands beside it is held in
    /// pixels, which a map above takes on ([`Self::turned`]).
    pub(super) whole: bool,
}

impl ToSurface {
    /// The surface's own.
    pub(super) const SURFACE: Self = Self {
        plane: Some([1.0, 0.0, 0.0, 1.0]),
        whole: true,
    };

    /// The space of a bound that is stored.
    pub(super) const STORED: Self = Self {
        whole: false,
        ..Self::SURFACE
    };

    /// From the space `matrix` maps.
    pub(crate) fn of(matrix: &Matrix4) -> Self {
        Self::SURFACE.inside(Some(Map::Matrix(*matrix)))
    }

    /// From the space `links` lead into.
    pub(crate) fn through(links: &Links<'_>) -> Self {
        links
            .steps()
            .iter()
            .fold(Self::SURFACE, |to, link| to.within(link, links))
    }

    /// From the space inside `link`, a step of `links` in the space this one maps.
    pub(super) fn within<'v>(self, link: &Link<'v>, links: &Links<'v>) -> Self {
        match link {
            Link::Swept(sweep) => self.swept(*sweep),
            _ => self.inside(links.map(link)),
        }
    }

    /// From a space that `sweep` moves in this one. A pixel spans no one distance there while
    /// a track scales it or turns it, and a turn keeps no side of a rect upright. Bounds that
    /// are stored hold under any upright scale as they are.
    pub(super) fn swept(self, sweep: Sweep) -> Self {
        let plane = match sweep {
            Sweep::Offsets(_) => self.plane,
            Sweep::Toward(_) if !self.whole => self.plane,
            Sweep::Toward(_) | Sweep::Around { .. } => None,
        };
        Self { plane, ..self }
    }

    /// From the space inside `map`, a step of the space this one maps. What is under a perspective
    /// is drawn flat in the pixels around it ([`Camera`](super::camera::Camera)), which it spans as
    /// they do.
    pub(super) fn inside(self, map: Option<Map>) -> Self {
        let Some(Map::Matrix(matrix)) = map else {
            return self;
        };
        if matrix.has_perspective_row() {
            return self;
        }
        let plane = self.plane.zip(plane_part(&matrix));
        Self {
            plane: plane.map(|([a, b, c, d], [xx, xy, yx, yy])| {
                [
                    a * xx + c * xy,
                    b * xx + d * xy,
                    a * yx + c * yy,
                    b * yx + d * yy,
                ]
            }),
            ..self
        }
    }

    /// The map with no translation; `None` where no distance is bounded.
    fn matrix(self) -> Option<Matrix4> {
        let [xx, xy, yx, yy] = self.plane?;
        let mut to = Matrix4::IDENTITY;
        (to.m[0], to.m[1], to.m[4], to.m[5]) = (xx, xy, yx, yy);
        Some(to)
    }

    /// Whether a distance on the surface is one in the space: not while a motion track turns the
    /// space.
    pub(super) fn bounds_distance(self) -> bool {
        self.plane.is_some()
    }

    /// How far apart along x and along y two points of one device pixel can lie
    /// in the space; `None` where the map collapses a direction or bounds no
    /// distance.
    pub(super) fn pixel(self) -> Option<(f64, f64)> {
        self.matrix()?.pixel_reach()
    }

    /// How many device pixels a length of the space spans, where the map spans the same in every
    /// direction and leaves a right angle one, to a difference no pixel shows; `None` elsewhere.
    pub(crate) fn even_scale(self) -> Option<f64> {
        let [xx, xy, yx, yy] = self.plane?;
        let (along_x, along_y) = (xx.hypot(xy), yx.hypot(yy));
        let widest = along_x.max(along_y);
        let even = (along_x - along_y).abs() <= LEAN * widest
            && (xx * yx + xy * yy).abs() <= LEAN * widest * widest;
        even.then_some(along_x)
    }

    /// How many device pixels a pixel that shows what a clip left can stand beside the box of it,
    /// where one mapped by this stands `held` beside the box it is mapped from
    /// ([`Scope::turned`](super::scope::Scope::turned)). In halves of a pixel, so that a turn that
    /// goes on changes the box alone. Infinite where one axis is stretched past an `f64` against the
    /// other, and 0 where the map leaves the plane no area, which shows nothing.
    pub(crate) fn turned(self, held: f64) -> f64 {
        let Some(plane) = self.plane else {
            // A motion adds its own (`Sweep::turned`).
            return held;
        };
        if alike(plane) || (held == 0.0 && upright(plane)) {
            return held;
        }
        // `beside` follows from the size of neither axis of the space, and `stretched` not from the
        // size of the two together: the products of the cells can leave the range of an `f64`.
        let [a, b, c, d] = plane;
        let (across, down) = (a.abs().max(b.abs()), c.abs().max(d.abs()));
        let unit = [a / across, b / across, c / down, d / down];
        if across == 0.0 || down == 0.0 || area(unit) == 0.0 {
            return 0.0;
        }
        let size = across.max(down);
        let pixels = stretched(plane.map(|cell| cell / size), held) + beside(unit);
        // A rounding above a half is no reach.
        ((pixels - LEAN) * 2.0).ceil().max(0.0) / 2.0
    }
}

/// How many pixels of the surface a pixel that touches a clip and the ink in it can stand beside
/// the box that lies between the two on each axis, once a map of the linear part `plane` turns
/// them. The pixel touches the clip at one point and the ink at another, no more than itself apart.
/// Between the two it crosses the span of the box along each axis, though not both at once, and what
/// the map makes of the one axis runs against what it makes of the other by a part of the pixel. So
/// the distance follows from no scale: half a pixel at the most under a turn that scales both axes
/// alike.
fn beside([a, b, c, d]: [f64; 4]) -> f64 {
    let (along, across) = (a * d, b * c);
    let mixed = (a * c).abs().max((b * d).abs());
    // Where the map leans both axes the same way, one runs past the pixel by what the other takes
    // back.
    let past = if (along < 0.0) == (across < 0.0) {
        along.abs().min(across.abs())
    } else {
        0.0
    };
    pixels_over(mixed + past, along - across)
}

/// How far `pixels` of the surface a map ends on reach on the one a map of the linear part `plane`
/// takes it to, where a pixel of that is as many of the first as the inverse says.
fn stretched(plane @ [a, b, c, d]: [f64; 4], pixels: f64) -> f64 {
    if pixels == 0.0 {
        return 0.0;
    }
    let there = (a.abs() + c.abs()).max(b.abs() + d.abs());
    let back = (c.abs() + d.abs()).max(a.abs() + b.abs());
    pixels_over(pixels * there * back, area(plane))
}

/// The area a map of the linear part `plane` takes a unit square to, with the sign of its turn.
fn area([a, b, c, d]: [f64; 4]) -> f64 {
    a * d - b * c
}

/// `length` over the `area` a map takes a unit square to: infinite where the quotient is past the
/// range of an `f64`.
fn pixels_over(length: f64, area: f64) -> f64 {
    let pixels = length / area.abs();
    if pixels.is_finite() {
        pixels
    } else {
        f64::INFINITY
    }
}

/// The 2×2 linear part of `matrix`, a map of a chain ([`Links::map`], so with
/// no depth in it), `[xx, xy, yx, yy]` by column; `None` under a perspective,
/// where a length grows by no one factor.
fn plane_part(matrix: &Matrix4) -> Option<[f64; 4]> {
    let m = &matrix.m;
    // Column-major: the linear part is entries 0, 1, 4 and 5, and the w row's
    // entries for x, y and the constant are 3, 7 and 15.
    (m[3] == 0.0 && m[7] == 0.0 && m[15] == 1.0).then(|| [m[0], m[1], m[4], m[5]])
}

/// Whether `matrix` takes each side of an upright rect to a side of an
/// upright rect, whatever the other three are: a move, a scale, a mirror and a
/// quarter turn whose cosine is 0 do. `Matrix4::rotation_z` of a quarter turn
/// keeps a rounding of the cosine (6e-17), which mixes the sides by that much,
/// and a bound taken by side would differ from the folded one in its last bits.
pub(super) fn keeps_sides(matrix: &Matrix4) -> bool {
    plane_part(matrix).is_some_and(upright)
}

/// Whether a linear part takes each axis to an axis and stretches both by one factor.
fn alike(plane @ [xx, xy, yx, yy]: [f64; 4]) -> bool {
    let (x, y) = (xx.abs() + xy.abs(), yx.abs() + yy.abs());
    upright(plane) && (x - y).abs() <= LEAN * x.max(y)
}

/// Whether a linear part takes each axis to an axis.
fn upright([a, b, c, d]: [f64; 4]) -> bool {
    (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A matrix by the plane's linear part, `[xx, xy, yx, yy]` by column.
    fn plane([a, b, c, d]: [f64; 4]) -> Matrix4 {
        let mut matrix = Matrix4::translation(30.0, -4.0, 2.0);
        for (entry, cell) in [(0, a), (1, b), (4, c), (5, d)] {
            matrix.m[entry] = cell;
        }
        matrix
    }

    #[test]
    fn a_map_is_read_by_its_plane_part() {
        // (the plane part, how far a pixel reaches across x and down y, whether
        // it keeps a rect's sides)
        for (cells, pixel, sides) in [
            ([1.0, 0.0, 0.0, 1.0], Some((1.0, 1.0)), true),
            ([0.5, 0.0, 0.0, 2.0], Some((2.0, 0.5)), true),
            ([-4.0, 0.0, 0.0, 0.25], Some((0.25, 4.0)), true),
            ([0.0, 1.0, -1.0, 0.0], Some((1.0, 1.0)), true),
            // x goes to y four times as long, y to x half as long.
            ([0.0, 4.0, 0.5, 0.0], Some((0.25, 2.0)), true),
            ([0.6, 0.8, -0.8, 0.6], Some((1.4, 1.4)), false),
            // A shear mixes the other axis into one of them.
            ([1.0, 1.0, 0.0, 1.0], Some((1.0, 2.0)), false),
            ([1.0, 0.0, 1.0, 1.0], Some((2.0, 1.0)), false),
            // One cell of a quarter turn left standing keeps no side either.
            ([1.0, 1.0, 1.0, 0.0], Some((1.0, 2.0)), false),
            ([0.0, 1.0, 1.0, 1.0], Some((2.0, 1.0)), false),
            ([1.0, 1.0, 1.0, 1.0], None, false),
            // The product of two scales is past the largest `f64`.
            ([1e200, 0.0, 0.0, 1e200], None, true),
        ] {
            let matrix = plane(cells);
            let to = ToSurface::of(&matrix);
            let near = match (to.pixel(), pixel) {
                (Some((x, y)), Some((across, down))) => {
                    (x - across).abs() < 1e-12 && (y - down).abs() < 1e-12
                }
                (read, pixel) => read == pixel,
            };
            assert!(near, "{cells:?}: {:?}, not {pixel:?}", to.pixel());
            assert_eq!(keeps_sides(&matrix), sides, "{cells:?}");
        }
        // What a perspective shows is drawn flat in the pixels around it, and no side of it stays one.
        // A `w` of another constant is divided out before a map is read here.
        let around = ToSurface::of(&plane([3.0, 0.0, 0.0, 3.0]));
        for (entry, inside) in [
            (3, around),
            (7, around),
            (
                15,
                ToSurface {
                    plane: None,
                    whole: true,
                },
            ),
        ] {
            let mut matrix = plane([2.0, 0.0, 0.0, 2.0]);
            matrix.m[entry] = 0.5;
            assert_eq!(
                (
                    around.inside(Some(Map::Matrix(matrix))),
                    keeps_sides(&matrix)
                ),
                (inside, false),
                "entry {entry}"
            );
        }
        // The rounding of a cosine leans a pixel by less than it shows.
        let quarter = Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
        assert!(!keeps_sides(&quarter));
        assert_eq!(ToSurface::of(&quarter).turned(0.0), 0.0);
        // A step inside a turn is read through it: a shear is a scale across the
        // sides of a rect turned by 45°.
        let turn = Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
        let sheared = ToSurface::SURFACE
            .inside(Some(Map::Matrix(Matrix4::scaling(10.0, 1.0, 1.0))))
            .inside(Some(Map::Matrix(turn)));
        let (x, y) = sheared.pixel().expect("a map of full rank");
        let reach = 1.1 * std::f64::consts::FRAC_1_SQRT_2;
        assert!(
            (x - reach).abs() < 1e-12 && (y - reach).abs() < 1e-12,
            "{x} across and {y} down, not {reach}"
        );
    }

    /// A turn that scales both axes alike leaves a pixel no more than half of itself beside the
    /// box, at any scale and any angle; one of the axes apart more, by as much as they differ.
    #[test]
    fn a_turned_pixel_stands_beside_the_box_by_a_part_of_itself() {
        let turn = Matrix4::rotation_z;
        let uneven = Matrix4::scaling(4.0, 1.0, 1.0);
        for scale in [1e-170, 0.01, 0.3, 1.0, 40.0, 1e170] {
            for degrees in 1..90_u32 {
                let map =
                    Matrix4::scaling(scale, scale, 1.0) * turn(f64::from(degrees).to_radians());
                assert_eq!(ToSurface::of(&map).turned(0.0), 0.5, "{scale} at {degrees}");
            }
        }
        for (named, map, held, turned) in [
            ("nothing held, upright", uneven, 0.0, 0.0),
            ("a scale alike", Matrix4::scaling(0.1, 0.1, 1.0), 0.5, 0.5),
            ("a mirror", Matrix4::scaling(-2.0, 2.0, 1.0), 0.5, 0.5),
            ("a scale apart", uneven, 0.5, 2.0),
            (
                "a turn over a turn",
                turn(std::f64::consts::FRAC_PI_4),
                0.5,
                1.5,
            ),
            (
                "a scale over a turn",
                uneven * turn(std::f64::consts::FRAC_PI_4),
                0.0,
                2.0,
            ),
            // The pixel follows the lean of the one axis the shear moves.
            ("a shear", plane([1.0, 0.0, 3.0, 1.0]), 0.0, 3.0),
            // Both axes lean one way, and what one gives the other takes back.
            (
                "a shear of both axes",
                plane([1.0, 0.9, 0.9, 1.0]),
                0.0,
                9.0,
            ),
            // What the shear takes a pixel held before it to adds to its own.
            (
                "a shear, a pixel held",
                plane([1.0, 0.0, 3.0, 1.0]),
                0.5,
                11.0,
            ),
            ("no area", plane([1.0, 1.0, 1.0, 1.0]), 0.0, 0.0),
            (
                "a lean of no size",
                plane([1e200, 1.0, 0.0, 1e200]),
                0.5,
                0.5,
            ),
            (
                "one axis out of range of the other",
                plane([1.0, 1.0, 0.0, 1e-320]),
                0.5,
                f64::INFINITY,
            ),
            // A map of an area, though the product of its cells over the largest is none.
            (
                "a lean past an axis of almost no size",
                plane([1e200, 1e200, 0.0, 1e-200]),
                0.0,
                1.0,
            ),
            (
                "the same lean of a pixel past the cut already",
                plane([1e200, 1e200, 0.0, 1e-200]),
                0.5,
                f64::INFINITY,
            ),
        ] {
            assert_eq!(ToSurface::of(&map).turned(held), turned, "{named}");
        }
    }

    /// What a chain adds step by step is no less than what its map adds at once, so a bound that
    /// is stored covers what a reader of the whole chain finds.
    #[test]
    fn a_chain_adds_no_less_step_by_step() {
        let steps = [
            Matrix4::rotation_z(0.4),
            Matrix4::rotation_z(1.2),
            Matrix4::scaling(3.0, 0.5, 1.0),
            Matrix4::scaling(0.2, 0.9, 1.0),
            Matrix4::skew_2d(0.6, 0.0),
            Matrix4::skew_2d(-0.3, 0.8),
        ];
        for inner in &steps {
            for middle in &steps {
                for outer in &steps {
                    for held in [0.0, 0.5, 2.0] {
                        let stepped = [inner, middle, outer]
                            .into_iter()
                            .fold(held, |held, map| ToSurface::of(map).turned(held));
                        let at_once = ToSurface::of(&(*outer * *middle * *inner)).turned(held);
                        assert!(
                            stepped >= at_once,
                            "{held} under {inner:?}, {middle:?}, {outer:?}: {stepped} < {at_once}"
                        );
                    }
                }
            }
        }
    }

    /// A step inside a chain is read through the steps around it as their product is, a length
    /// spans one scale only where the map turns and scales it alike, and a track that scales or
    /// turns a space leaves no distance in it.
    #[test]
    fn a_distance_is_bounded_only_where_the_chain_keeps_one() {
        let outer = Matrix4::rotation_z(0.4) * Matrix4::scaling(3.0, 0.5, 1.0);
        for inner in [Matrix4::skew_2d(0.6, -0.3), Matrix4::rotation_z(1.1)] {
            let stepped = ToSurface::of(&outer).inside(Some(Map::Matrix(inner)));
            let (x, y) = stepped.pixel().expect("a map of full rank");
            let (across, down) = ToSurface::of(&(outer * inner))
                .pixel()
                .expect("a map of full rank");
            assert!(
                (x - across).abs() < 1e-12 && (y - down).abs() < 1e-12,
                "{x} across and {y} down, not {across} and {down}"
            );
        }
        let turned = Matrix4::rotation_z(0.5) * Matrix4::scaling(3.0, 3.0, 1.0);
        for (map, even) in [
            (turned, Some(3.0)),
            (plane([0.0, -2.0, 2.0, 0.0]), Some(2.0)),
            (plane([3.0, 0.0, 0.0, 2.0]), None),
            // Sides of one length that no longer meet at a right angle.
            (plane([1.0, 0.5, 0.5, 1.0]), None),
        ] {
            let read = ToSurface::of(&map).even_scale();
            assert_eq!(
                read.map(|scale| (scale * 1e9).round() / 1e9),
                even,
                "{map:?}"
            );
        }
        let about = flui_foundation::geometry::Point::ZERO;
        let around = Sweep::Around {
            about,
            stretch: 1.0,
        };
        let offsets = Sweep::Offsets(flui_foundation::geometry::Rect::ZERO);
        for (space, sweep, bounded) in [
            (ToSurface::SURFACE, offsets, true),
            (ToSurface::SURFACE, Sweep::Toward(about), false),
            (ToSurface::STORED, Sweep::Toward(about), true),
            (ToSurface::STORED, around, false),
        ] {
            let inside = space.within(&Link::Swept(sweep), &Links::new());
            assert_eq!(inside.bounds_distance(), bounded, "{sweep:?} in {space:?}");
        }
    }
}
