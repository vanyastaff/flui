//! The linear part of the map from a space to the surface: what a pixel and a blur of the
//! surface span in the space.

use flui_foundation::geometry::{Matrix4, Rect};

use super::links::{Link, Links, Map};
use super::reach::{outset, widened};
use crate::damage::sweep::Sweep;

/// How far, against the length beside it, a map may lean an upright side or scale one
/// axis past the other and pass for one that does not: no pixel shows it.
const LEAN: f64 = 1e-9;

/// The linear part of the map from a space to the surface, `[xx, xy, yx, yy]`
/// by column, as far as its reader knows the chain between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToSurface {
    /// `None` under a perspective, which bounds no distance.
    plane: Option<[f64; 4]>,
    /// Whether it leads to the surface. A bound a version stores is taken without
    /// the maps above its space, which only its reader knows: what it keeps holds
    /// whatever upright scale they are, and the reader adds what a turn of theirs
    /// needs ([`Self::reached`]).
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

    /// From the space inside `map`, a step of the space this one maps.
    pub(super) fn inside(self, map: Option<Map>) -> Self {
        let Some(Map::Matrix(matrix)) = map else {
            return self;
        };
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

    /// How far past `spread` a blur that reaches it in the space does along x and along
    /// y there: the renderer blurs as wide on both axes of the surface as the map stretches
    /// the longer one ([`Scope::spread`](super::scope::Scope::spread)). `None` where the map
    /// collapses a direction or bounds no distance.
    pub(super) fn blur(self, spread: f64) -> Option<(f64, f64)> {
        if spread == 0.0 {
            return Some((0.0, 0.0));
        }
        let widest = widened(&self.matrix()?, spread)?;
        let [xx, xy, yx, yy] = self.plane?;
        // The inverse takes a circle of the surface to an ellipse, as far along each axis as
        // the length of its row for the axis.
        let area = (xx * yy - xy * yx).abs();
        let past = |row: f64| (widest * row / area - spread).max(0.0);
        let (along_x, along_y) = (past(yx.hypot(yy)), past(xx.hypot(xy)));
        (along_x.is_finite() && along_y.is_finite()).then_some((along_x, along_y))
    }

    /// The map with no translation; `None` under a perspective.
    fn matrix(self) -> Option<Matrix4> {
        let [xx, xy, yx, yy] = self.plane?;
        let mut to = Matrix4::IDENTITY;
        (to.m[0], to.m[1], to.m[4], to.m[5]) = (xx, xy, yx, yy);
        Some(to)
    }

    /// How far apart along x and along y two points of one device pixel can lie
    /// in the space; `None` where the map collapses a direction or bounds no
    /// distance.
    pub(super) fn pixel(self) -> Option<(f64, f64)> {
        self.matrix()?.pixel_reach()
    }

    /// What of the space the pixels that show the cut `rect` can stand in. A display list
    /// and a clip keep the box that ink and clip share, or a strip between the two. A pixel
    /// shows ink through a clip where it touches both, and an upright one then touches
    /// what was kept, since it meets it on each axis. A turned one meets it on each axis with
    /// the box around itself alone, and so holds a point within its reach of it.
    pub(crate) fn reached(self, rect: Rect<f64>) -> Rect<f64> {
        if self.keeps_sides() {
            return rect;
        }
        // A map that leaves the plane no area shows nothing, and one that bounds no distance
        // bounds nothing it maps either (`mapped`).
        self.pixel().map_or(rect, |reach| outset(rect, reach))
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

    /// Whether an upright rect in the space is one on the surface, to a lean no pixel shows:
    /// [`Matrix4::rotation_z`] of a quarter turn keeps a rounding of its cosine.
    pub(super) fn keeps_sides(self) -> bool {
        let leans_not = |across: f64, along: f64| across.abs() <= LEAN * along.abs();
        self.plane.is_some_and(|[a, b, c, d]| {
            (leans_not(b, a) && leans_not(c, d)) || (leans_not(a, b) && leans_not(d, c))
        })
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

/// Whether `matrix` keeps the sides of a rect upright and scales both axes by one
/// factor, to a difference no pixel shows.
pub(super) fn scales_alike(matrix: &Matrix4) -> bool {
    plane_part(matrix).is_some_and(|plane @ [xx, xy, yx, yy]| {
        let (x, y) = (xx.abs() + xy.abs(), yx.abs() + yy.abs());
        upright(plane) && (x - y).abs() <= LEAN * x.max(y)
    })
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
            assert_eq!(
                (to.keeps_sides(), keeps_sides(&matrix)),
                (sides, sides),
                "{cells:?}"
            );
        }
        for entry in [3, 7, 15] {
            let mut matrix = plane([2.0, 0.0, 0.0, 2.0]);
            matrix.m[entry] = 0.5;
            let to = ToSurface::of(&matrix);
            assert_eq!(
                (to, to.pixel(), keeps_sides(&matrix)),
                (
                    ToSurface {
                        plane: None,
                        whole: true,
                    },
                    None,
                    false
                ),
                "entry {entry} divides by a w that is not 1"
            );
        }
        // The rounding of a cosine leans a pixel by less than it shows.
        let quarter = Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
        assert!(ToSurface::of(&quarter).keeps_sides() && !keeps_sides(&quarter));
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
}
