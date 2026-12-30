//! A path's contours in tile space, and the scale that space has against the
//! path's own.

use flui_foundation::geometry::{Matrix4, Point};
use flui_painting::paint::{Path, PathCommand};
use glam::{DVec2, dvec2};

use super::{TileEdge, TileRefusal};

/// How far an edge may lie from the curve it stands for, in tile units,
/// before a path is stretched: a tile unit is at most two device pixels there,
/// so the edge lies within a sixteenth of one.
const FLAT: f64 = 1.0 / 32.0;

/// The most halvings of [`FLAT`] a stretched path is given. Past it a path is
/// squeezed to a line of a thousandth of its length and is not drawn as tiles.
const MAX_STRETCH: u8 = 10;

/// The most the axes of tile space may lean from a right angle once
/// transformed, as the cosine of the angle between them: 30 degrees. A turn, a
/// mirror and a scale along the path's own axes lean nothing. A shear leans
/// them, and so does a turn under an uneven scale; the box a pixel is given is
/// then wider than the pixel, and at this lean a pixel beside an edge is off by
/// an eighth (`a_leaned_fill_stays_within_an_eighth_of_its_share`). Past it tile
/// space takes most of the lean into itself ([`Lean`]).
const MAX_LEAN: f64 = 0.5;

/// The steps of a [`Lean`] to one: each is a number an `f32` holds.
const LEAN_STEPS: f64 = 1024.0;

/// The most edges the contours of one path may have.
const MAX_EDGES: usize = 1 << 18;

/// The scale of tile space against a path's own space, for the transform the
/// path is drawn by.
///
/// Tile space is the path's space times a power of two, the largest at which
/// a device pixel is no wider than a tile unit along either axis of the path:
/// a pixel's box then stays within [`MAX_HALF_BOX`](super::MAX_HALF_BOX) of its centre and so
/// inside the reach of the tile that holds the centre. A path drawn at any
/// transform of one scale has one set of tiles.
///
/// Where the transform leans the path's axes past [`MAX_LEAN`], tile space is
/// that space leaned too ([`Lean`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TileScale {
    /// Tile units are `2^octave` to a unit of the path.
    octave: i16,
    /// How many times [`FLAT`] is halved: a transform that stretches the path
    /// along one direction makes a tile unit longer than two pixels there.
    stretch: u8,
    lean: Lean,
}

/// How tile space leans against the path's own: what a transform that leans the
/// path does to it already, so that the rest leaves the axes near a right angle
/// and a pixel's box is near the pixel (ADR-0512 §1). In steps of [`LEAN_STEPS`],
/// and at most one: the longer image of the two axes stays as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Lean {
    None,
    /// `x` takes this much of `y`.
    Across(i16),
    /// `y` takes this much of `x`.
    Down(i16),
}

impl Lean {
    /// What the axes `x` and `y` of a path are transformed to leaned by, so that
    /// what is left is under a quarter of a right angle's.
    fn of(x: DVec2, y: DVec2) -> Self {
        let is_across = x.length_squared() >= y.length_squared();
        let long = if is_across { x } else { y };
        let lean = x.dot(y) / long.length_squared();
        // How far the shorter axis stands from the longer one, by its length: the
        // coarsest step that keeps to a half of it, so that a lean in motion keeps
        // its tiles for a while.
        let stands = x.perp_dot(y).abs() / long.length_squared();
        let step = (stands.log2().floor() - 1.0).exp2().max(1.0 / LEAN_STEPS);
        let steps = ((lean / step).round() * step * LEAN_STEPS) as i16;
        if is_across {
            Self::Across(steps)
        } else {
            Self::Down(steps)
        }
    }

    /// How much of `y` its `x` takes, and of `x` its `y`: one of them is zero.
    fn shares(self) -> DVec2 {
        match self {
            Self::None => DVec2::ZERO,
            Self::Across(steps) => dvec2(f64::from(steps) / LEAN_STEPS, 0.0),
            Self::Down(steps) => dvec2(0.0, f64::from(steps) / LEAN_STEPS),
        }
    }
}

/// How the tile space of a path leans, as the shaders read it
/// (`pathUnleaned` of `include/path_lean.wgsl`): up to one for the share of `y` its
/// `x` takes, and [`Self::DOWN`] beside the share of `x` its `y` takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DrawnLean(f32);

impl DrawnLean {
    const DOWN: f32 = 4.0;

    pub(crate) const fn number(self) -> f32 {
        self.0
    }

    /// The most a box of tile space reaches in the space it leans against, for each
    /// unit it reaches in its own.
    pub(crate) fn reach(self) -> f32 {
        let is_across = self.0.abs() <= 1.0;
        1.0 + (if is_across {
            self.0
        } else {
            self.0 - Self::DOWN
        })
        .abs()
    }
}

impl TileScale {
    /// The scale for a path drawn by the transform whose linear part takes
    /// `(x, y)` to `(xx * x + yx * y, xy * x + yy * y)` device pixels, given
    /// as `[xx, xy, yx, yy]`.
    ///
    /// `None` where the transform is not finite, takes the path to a line or
    /// a point, stretches it past [`MAX_STRETCH`], or leans its axes so far that
    /// no [`Lean`] brings them within [`MAX_LEAN`].
    pub(crate) fn of(linear: [f64; 4]) -> Option<Self> {
        Self::leaned_by(Lean::None, linear).or_else(|| {
            let [xx, xy, yx, yy] = linear;
            Self::leaned_by(Lean::of(dvec2(xx, xy), dvec2(yx, yy)), linear)
        })
    }

    /// The scale of the tile space that leans by `lean`, as [`Self::of`].
    fn leaned_by(lean: Lean, linear: [f64; 4]) -> Option<Self> {
        let [xx, xy, yx, yy] = unleaned(lean, linear);
        let det = xx * yy - yx * xy;
        // How far along the path's x and y a device pixel reaches: the rows
        // of the inverse.
        let reach = yy.hypot(yx).max(xy.hypot(xx)) / det.abs();
        if !(reach.is_finite() && reach > 0.0) {
            return None;
        }
        // A pixel's box is taken along the path's axes, as long along each as
        // the pixel reaches. Where the transform keeps the axes at a right
        // angle that is the pixel, turned; where it leans them, a rhombus
        // wider than the pixel by the lean.
        let left = (xx * yx + xy * yy).abs() / (xx.hypot(xy) * yx.hypot(yy));
        if left.is_nan() || left > MAX_LEAN {
            return None;
        }
        let octave = (-reach.log2()).floor();
        if !(-64.0..=64.0).contains(&octave) {
            return None;
        }
        // The longest a tile unit gets in device pixels: the transform's
        // larger singular value over the octave. A stroke is outlined before
        // its space is leaned, so the longer of the two counts.
        let longest = |[xx, xy, yx, yy]: [f64; 4]| {
            let squares = xx * xx + xy * xy + yx * yx + yy * yy;
            let spread = (squares * squares - 4.0 * det * det).max(0.0).sqrt();
            f64::midpoint(squares, spread).sqrt() * (-octave).exp2()
        };
        let longest = longest([xx, xy, yx, yy]).max(longest(linear));
        let stretch = (longest.log2().ceil() - 1.0).max(0.0);
        if stretch.is_nan() || stretch > f64::from(MAX_STRETCH) {
            return None;
        }
        Some(Self {
            octave: octave as i16,
            stretch: stretch as u8,
            lean,
        })
    }

    /// The scale of tiles twice as wide, for a path whose grid would have too many
    /// cells: a pixel's box is half as wide in them, and a tile lists more pieces.
    pub(crate) fn coarser(self) -> Self {
        Self {
            octave: self.octave - 1,
            stretch: self.stretch + 1,
            ..self
        }
    }

    /// Where a point `from` the anchor of a path, in the path's space, lies in tile space.
    fn place(self, from: DVec2) -> DVec2 {
        self.leaned(from * self.units())
    }

    /// Where a point lies in tile space that lies at `at` in the same space before it leans.
    pub(super) fn leaned(self, at: DVec2) -> DVec2 {
        let shares = self.lean.shares();
        dvec2(at.x + shares.x * at.y, at.y + shares.y * at.x)
    }

    /// What [`Self::leaned`] took to `at`.
    pub(super) fn before_it_leans(self, at: DVec2) -> DVec2 {
        let shares = self.lean.shares();
        dvec2(at.x - shares.x * at.y, at.y - shares.y * at.x)
    }

    /// Whether tile space is the path's own, larger or smaller.
    pub(super) fn is_upright(self) -> bool {
        self.lean.shares() == DVec2::ZERO
    }

    /// [`Self::leaned`] as a matrix.
    pub(crate) fn lean_matrix(self) -> Matrix4 {
        let shares = self.lean.shares();
        let mut matrix = Matrix4::IDENTITY;
        (matrix.m[1], matrix.m[4]) = (shares.y, shares.x);
        matrix
    }

    /// The lean as a shader reads it.
    pub(crate) fn drawn_lean(self) -> DrawnLean {
        let shares = self.lean.shares();
        DrawnLean(match self.lean {
            Lean::None | Lean::Across(_) => shares.x as f32,
            Lean::Down(_) => DrawnLean::DOWN + shares.y as f32,
        })
    }

    /// The linear part that takes tile space to the device, for the path's own, `linear`, as
    /// [`Self::of`] takes it.
    pub(crate) fn to_device(self, linear: [f64; 4]) -> [f64; 4] {
        unleaned(self.lean, linear).map(|share| share / self.units())
    }

    /// Tile units to a unit of the path.
    pub(crate) fn units(self) -> f64 {
        f64::from(self.octave).exp2()
    }

    /// How many times longer than two device pixels a tile unit may be
    /// along the direction the transform stretches the path most.
    pub(crate) fn stretched(self) -> f64 {
        f64::from(self.stretch).exp2()
    }

    /// How far an edge may lie from its curve, in tile units.
    pub(super) fn flat(self) -> f64 {
        FLAT * (-f64::from(self.stretch)).exp2()
    }

    /// Half the box of a device pixel along the path's axes, in tile units,
    /// for the transform [`Self::of`] read. `pathHalfBox` works out the
    /// same from the transform of its instance.
    #[cfg(test)]
    pub(crate) fn half_box(self, linear: [f64; 4]) -> [f32; 2] {
        let [xx, xy, yx, yy] = unleaned(self.lean, linear);
        let det = (xx * yy - yx * xy).abs();
        let units = self.units();
        [yy.hypot(yx), xy.hypot(xx)]
            .map(|reach| ((0.5 * units * reach / det) as f32).min(super::MAX_HALF_BOX))
    }
}

/// The linear part that takes to the device what `lean` leans the path's space to, for the path's
/// own, `[xx, xy, yx, yy]`.
fn unleaned(lean: Lean, [xx, xy, yx, yy]: [f64; 4]) -> [f64; 4] {
    let shares = lean.shares();
    [
        xx - shares.y * yx,
        xy - shares.y * yy,
        yx - shares.x * xx,
        yy - shares.x * xy,
    ]
}

/// Where the tiles of `path` are laid out from: the start of its first
/// contour. Paths that differ by a translation then have the same contours
/// and one set of tiles, which each draw places (ADR-0512 §1). A path that
/// draws before it moves starts at the origin wherever its points are, and is
/// laid out from there.
pub(crate) fn anchor(path: &Path) -> DVec2 {
    match path.commands().next() {
        Some(PathCommand::MoveTo(at)) if at.x.is_finite() && at.y.is_finite() => dvec2(at.x, at.y),
        _ => DVec2::ZERO,
    }
}

/// Lays the contours of `path` out from `anchor` in the tile space of `scale`, as closed
/// chains of straight edges, each closed whether the path closes it or not.
pub(crate) fn lay_out(
    path: &Path,
    scale: TileScale,
    anchor: DVec2,
    edges: &mut Vec<TileEdge>,
) -> Result<(), TileRefusal> {
    let point = |point: Point<f64>| scale.place(dvec2(point.x, point.y) - anchor);
    lay_out_commands(path.commands(), point, scale, edges)
}

/// Lays contours out as [`lay_out`] does, `point` taking a point of theirs to
/// the tile space of `scale`.
pub(super) fn lay_out_commands(
    commands: impl Iterator<Item = PathCommand>,
    point: impl Fn(Point<f64>) -> DVec2,
    scale: TileScale,
    edges: &mut Vec<TileEdge>,
) -> Result<(), TileRefusal> {
    edges.clear();
    let mut pen = Pen {
        flat: scale.flat(),
        edges,
    };
    // Where the contour began, and whether it is open. A drawing command
    // with none open starts one at the pen, as `Path` says.
    let (mut first, mut last, mut open) = (DVec2::ZERO, DVec2::ZERO, false);
    for command in commands {
        match command {
            PathCommand::MoveTo(at) => {
                if open {
                    pen.line(last, first)?;
                }
                first = point(at);
                last = first;
                open = true;
                continue;
            }
            PathCommand::Close => {
                if open {
                    pen.line(last, first)?;
                }
                last = first;
                open = false;
                continue;
            }
            PathCommand::LineTo(_) | PathCommand::QuadraticTo(..) | PathCommand::CubicTo(..) => {}
        }
        if !open {
            first = last;
            open = true;
        }
        let from = last;
        match command {
            PathCommand::LineTo(to) => {
                last = point(to);
                pen.line(from, last)?;
            }
            PathCommand::QuadraticTo(control, to) => {
                last = point(to);
                pen.quadratic([from, point(control), last])?;
            }
            PathCommand::CubicTo(control1, control2, to) => {
                last = point(to);
                pen.cubic([from, point(control1), point(control2), last])?;
            }
            PathCommand::MoveTo(_) | PathCommand::Close => {}
        }
    }
    if open {
        pen.line(last, first)?;
    }
    Ok(())
}

struct Pen<'a> {
    flat: f64,
    edges: &'a mut Vec<TileEdge>,
}

impl Pen<'_> {
    fn line(&mut self, from: DVec2, to: DVec2) -> Result<(), TileRefusal> {
        if from == to {
            return Ok(());
        }
        if self.edges.len() == MAX_EDGES {
            return Err(TileRefusal::TooDense);
        }
        self.edges.push(TileEdge { from, to });
        Ok(())
    }

    /// The edges of a curve cut into `pieces` at even steps of its parameter.
    fn pieces(
        &mut self,
        from: DVec2,
        to: DVec2,
        pieces: f64,
        at: impl Fn(f64) -> DVec2,
    ) -> Result<(), TileRefusal> {
        let pieces = if pieces >= 1.0 { pieces.ceil() } else { 1.0 };
        if pieces > MAX_EDGES as f64 {
            return Err(TileRefusal::TooDense);
        }
        let mut last = from;
        for step in 1..pieces as usize {
            let next = at(step as f64 / pieces);
            self.line(last, next)?;
            last = next;
        }
        self.line(last, to)
    }

    fn quadratic(&mut self, [a, b, c]: [DVec2; 3]) -> Result<(), TileRefusal> {
        // The ends are refused by the binner; the control point is in no edge.
        if !b.is_finite() {
            return Err(TileRefusal::OutOfRange);
        }
        // A quadratic cut into n even pieces runs within a quarter of its
        // second difference, over n squared, of their chords.
        let bend = (a - b * 2.0 + c).length();
        self.pieces(a, c, (bend * 0.25 / self.flat).sqrt(), |t| {
            a.lerp(b, t).lerp(b.lerp(c, t), t)
        })
    }

    fn cubic(&mut self, [a, b, c, d]: [DVec2; 4]) -> Result<(), TileRefusal> {
        if !(b.is_finite() && c.is_finite()) {
            return Err(TileRefusal::OutOfRange);
        }
        // Wang's bound for a cubic: three quarters of its larger second
        // difference, over n squared.
        let bend = (a - b * 2.0 + c).length().max((b - c * 2.0 + d).length());
        self.pieces(a, d, (bend * 0.75 / self.flat).sqrt(), |t| {
            let (ab, bc, cd) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
            ab.lerp(bc, t).lerp(bc.lerp(cd, t), t)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(angle: f64, scale: DVec2) -> [f64; 4] {
        let (sin, cos) = angle.sin_cos();
        [cos * scale.x, sin * scale.x, -sin * scale.y, cos * scale.y]
    }

    #[test]
    fn a_pixel_is_between_half_a_tile_unit_and_one_at_any_turn() {
        for step in 0..400 {
            let scale = 0.01 * 1.03_f64.powi(step);
            for angle in [0.0, 0.3, 1.0, 2.5, -0.7] {
                for mirror in [1.0, -1.0] {
                    let m = turn(angle, dvec2(scale, scale * mirror));
                    let tiles = TileScale::of(m).unwrap();
                    let [x, y] = tiles.half_box(m);
                    assert!(
                        (0.25..=0.5).contains(&x) && (0.25..=0.5).contains(&y),
                        "half a pixel is {x} by {y} tile units at scale {scale}"
                    );
                    assert_eq!(tiles.stretch, 0, "an even scale stretches nothing");
                }
            }
        }
    }

    #[test]
    fn a_zoom_through_an_octave_keeps_its_tiles() {
        let scales: Vec<TileScale> = (0..100)
            .map(|step| 1.0 + f64::from(step) * 0.0099)
            .map(|scale| TileScale::of(turn(0.4, DVec2::splat(scale))).unwrap())
            .collect();
        assert!(scales.iter().all(|&scale| scale == scales[0]));
        assert_ne!(TileScale::of(turn(0.4, DVec2::splat(2.0))), Some(scales[0]));
    }

    /// Tile space leans with the path, so the axes a pixel's box lies along stay within 30 degrees
    /// of a right angle however far the path's own lean, and the box within a tile's reach.
    #[test]
    fn any_lean_leaves_tile_space_near_a_right_angle() {
        for step in 0..200 {
            // From a square to a sliver a three hundredth as wide.
            let stands = 0.972_f64.powi(step);
            for turned in [0.0_f64, 0.4, 1.9] {
                for length in [1.0, 0.37, 5.2] {
                    let (sin, cos) = turned.sin_cos();
                    let at = |x: f64, y: f64| [cos * x - sin * y, sin * x + cos * y];
                    let lean = (1.0 - stands * stands).max(0.0).sqrt();
                    let ([xx, xy], [yx, yy]) =
                        (at(2.0, 0.0), at(2.0 * length * lean, 2.0 * length * stands));
                    let m = [xx, xy, yx, yy];
                    let scale = TileScale::of(m).expect("tiles");
                    let [xx, xy, yx, yy] = scale.to_device(m);
                    let left = (xx * yx + xy * yy) / (xx.hypot(xy) * yx.hypot(yy));
                    assert!(left.abs() <= MAX_LEAN, "{stands} leaves {left}");
                    let [x, y] = scale.half_box(m);
                    assert!((0.25..=0.5).contains(&x.max(y)), "{x} by {y} at {stands}");
                    // What tiles take to the device is what the path does.
                    let point = dvec2(3.0, -2.0);
                    let tile = scale.place(point);
                    let shown = dvec2(xx * tile.x + yx * tile.y, xy * tile.x + yy * tile.y);
                    let path = dvec2(m[0] * 3.0 - m[2] * 2.0, m[1] * 3.0 - m[3] * 2.0);
                    assert!(shown.distance(path) < 1e-9, "{shown} for {path}");
                }
            }
        }
    }

    #[test]
    fn a_lean_in_motion_keeps_its_tiles_for_a_while() {
        let scales: Vec<TileScale> = (0..200)
            .map(|step| {
                TileScale::of([1.0, 0.0, 1.0 + f64::from(step) * 0.01, 1.0]).expect("tiles")
            })
            .collect();
        let changes = scales.windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert!(changes <= 20, "{changes} cuts in 200 frames");
    }

    #[test]
    fn a_stretched_path_is_flattened_for_its_long_side() {
        // Ten device pixels to a unit along x, one along y: a tile unit is
        // ten pixels wide, so an edge must lie ten times nearer its curve.
        let m = turn(0.0, dvec2(10.0, 1.0));
        let tiles = TileScale::of(m).unwrap();
        assert_eq!(tiles.units(), 1.0);
        assert!(
            tiles.flat() * 10.0 <= 1.0 / 16.0,
            "{} tile units",
            tiles.flat()
        );
        let [x, y] = tiles.half_box(m);
        assert!(
            (x - 0.05).abs() < 1e-6 && (y - 0.5).abs() < 1e-6,
            "{x} by {y}"
        );
    }

    #[test]
    fn a_transform_that_leaves_no_area_has_no_tiles() {
        for m in [
            [0.0; 4],
            [1.0, 2.0, 2.0, 4.0],
            [f64::NAN, 0.0, 0.0, 1.0],
            [f64::INFINITY, 0.0, 0.0, 1.0],
            [1e30, 0.0, 0.0, 1e30],
            [1e-30, 0.0, 0.0, 1e-30],
            [1e6, 0.0, 0.0, 1.0],
        ] {
            assert_eq!(TileScale::of(m), None, "{m:?}");
        }
    }

    #[test]
    fn an_edge_lies_within_a_sixteenth_of_a_pixel_of_its_curve() {
        // The parabola y = 2x(1 - x/100) from (0, 0) to (100, 0), as a
        // quadratic and as the cubic that is the same curve.
        let (start, control, end) = (dvec2(0.0, 0.0), dvec2(50.0, 100.0), dvec2(100.0, 0.0));
        let at = |point: DVec2| Point::new(point.x, point.y);
        let mut quadratic = Path::new();
        quadratic.move_to(at(start));
        quadratic.quadratic_bezier_to(at(control), at(end));
        let mut cubic = Path::new();
        cubic.move_to(at(start));
        cubic.cubic_to(
            at(start.lerp(control, 2.0 / 3.0)),
            at(end.lerp(control, 2.0 / 3.0)),
            at(end),
        );
        for path in [quadratic, cubic] {
            for scale in [0.3, 1.0, 1.9, 7.0, 40.0] {
                let tiles = TileScale::of(turn(0.0, DVec2::splat(scale))).unwrap();
                let mut edges = Vec::new();
                lay_out(&path, tiles, DVec2::ZERO, &mut edges).unwrap();
                // How far a point in tile space lies from the parabola, in
                // device pixels, to first order.
                let off = |point: DVec2| {
                    let point = point / tiles.units();
                    let height = 2.0 * point.x * (1.0 - point.x / 100.0);
                    let slope = 2.0 - point.x / 25.0;
                    (point.y - height).abs() / slope.hypot(1.0) * scale
                };
                let (curve, closing) = edges.split_at(edges.len() - 1);
                for edge in curve {
                    let middle = off(edge.from.midpoint(edge.to));
                    assert!(
                        middle <= 1.0 / 16.0,
                        "{middle} px off the curve at scale {scale}"
                    );
                    assert!(off(edge.from) < 1e-9, "an end is off the curve");
                }
                let worst = curve
                    .iter()
                    .map(|edge| off(edge.from.midpoint(edge.to)))
                    .fold(0.0, f64::max);
                assert!(
                    worst > 1.0 / 128.0,
                    "the edges lie within {worst} px: more of them than a pixel needs"
                );
                assert_eq!(
                    (closing[0].from, closing[0].to),
                    (end * tiles.units(), start * tiles.units()),
                    "the open contour is closed"
                );
            }
        }
    }

    #[test]
    fn an_open_contour_is_closed_and_a_draw_after_a_close_starts_at_the_pen() {
        let mut path = Path::new();
        path.move_to(Point::new(1.0, 1.0));
        path.line_to(Point::new(5.0, 1.0));
        path.line_to(Point::new(5.0, 4.0));
        path.close();
        // Starts at (1, 1), where the closed contour began.
        path.line_to(Point::new(9.0, 9.0));
        path.line_to(Point::new(1.0, 9.0));
        path.move_to(Point::new(20.0, 20.0));
        path.line_to(Point::new(30.0, 20.0));
        path.line_to(Point::new(30.0, 30.0));
        let mut edges = Vec::new();
        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).unwrap();
        lay_out(&path, scale, DVec2::ZERO, &mut edges).unwrap();
        let ends: Vec<(DVec2, DVec2)> = edges.iter().map(|edge| (edge.from, edge.to)).collect();
        let at = |x: f64, y: f64| dvec2(x, y);
        assert_eq!(
            ends,
            [
                (at(1.0, 1.0), at(5.0, 1.0)),
                (at(5.0, 1.0), at(5.0, 4.0)),
                (at(5.0, 4.0), at(1.0, 1.0)),
                (at(1.0, 1.0), at(9.0, 9.0)),
                (at(9.0, 9.0), at(1.0, 9.0)),
                (at(1.0, 9.0), at(1.0, 1.0)),
                (at(20.0, 20.0), at(30.0, 20.0)),
                (at(30.0, 20.0), at(30.0, 30.0)),
                (at(30.0, 30.0), at(20.0, 20.0)),
            ]
        );
    }

    #[test]
    fn a_curve_bent_by_no_number_is_refused() {
        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).unwrap();
        let mut edges = Vec::new();
        for control in [f64::NAN, f64::INFINITY] {
            let mut quadratic = Path::new();
            quadratic.move_to(Point::new(0.0, 0.0));
            quadratic.quadratic_bezier_to(Point::new(control, 4.0), Point::new(8.0, 8.0));
            quadratic.line_to(Point::new(0.0, 8.0));
            let mut cubic = Path::new();
            cubic.move_to(Point::new(0.0, 0.0));
            cubic.cubic_to(
                Point::new(control, 2.0),
                Point::new(control, 6.0),
                Point::new(8.0, 8.0),
            );
            cubic.line_to(Point::new(0.0, 8.0));
            for path in [quadratic, cubic] {
                assert_eq!(
                    lay_out(&path, scale, DVec2::ZERO, &mut edges),
                    Err(TileRefusal::OutOfRange),
                    "a control point at {control} is in no edge, and its curve is no chord"
                );
            }
        }
    }

    #[test]
    fn a_path_of_too_many_edges_is_refused() {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        // A curve whose bend asks for more pieces than a path may have.
        path.cubic_to(
            Point::new(1e12, 0.0),
            Point::new(-1e12, 1.0),
            Point::new(0.0, 1.0),
        );
        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).unwrap();
        let mut edges = Vec::new();
        assert_eq!(
            lay_out(&path, scale, DVec2::ZERO, &mut edges),
            Err(TileRefusal::TooDense)
        );
    }
}
