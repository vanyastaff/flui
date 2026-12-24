//! The contours of a clip chain on the pixels of one coverage mask.
//!
//! Whatever its shape, a link of a chain is closed contours of straight edges
//! here: a rectangle has four, and a curve as many as keep it within [`FLAT`]
//! of a pixel, or one where it lies beside the mask. The edges are laid out in
//! mask pixels and in `f64`, so nothing downstream maps a point, and a link
//! squeezed to a line is a contour that encloses nothing.

use std::{hash::Hasher, ops::Range};

use flui_foundation::geometry::{Point, RRect, Radius, Rect};
use flui_painting::paint::{Path, PathCommand, PathFillType};
use glam::{DAffine2, DVec2, dvec2};

use crate::{
    error::{Error, GeometryError, Result},
    record::{clip_chain::ClipOp, clip_geometry::ValidatedClip},
};

/// How far an edge may lie from the curve it stands for, in pixels: a
/// sixteenth of the way between two samples of a mask.
const FLAT: f64 = 1.0 / 128.0;

/// The grid the points a contour is made of are put on, in pixels. A clip laid
/// out at two places of the screen differs by what an `f64` rounds off there,
/// far less than this; on the grid its contours are the same, which finds the
/// mask cut at the first place ([`crate::replay::clip_mask::kept`]).
const GRID: f64 = 1.0 / (1 << 20) as f64;

/// How often a curve is halved at most. A halving brings a curve four times
/// nearer to its chord, so one 2^40 pixels long is flat by then.
const HALVINGS: u32 = 24;

/// The largest coordinate an edge may have, in pixels: the products of two
/// that [`crate::replay::clip_mask`] asks for stay finite.
const FARTHEST: f64 = 1e150;

/// The work of an edge laid out, against 1 for one looked at beside a cell
/// ([`crate::replay::clip_mask`]). It bounds the memory of the contours as well.
const EDGE_WORK: usize = 16;

/// A straight piece of a contour, in the direction the contour runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ContourEdge {
    pub(crate) from: DVec2,
    pub(crate) to: DVec2,
}

impl ContourEdge {
    /// What the edge adds to the winding of a point whose ray to the right
    /// crosses it: one downwards, minus one upwards.
    pub(crate) fn winding(self) -> i32 {
        if self.from.y < self.to.y { 1 } else { -1 }
    }
}

/// The closed contours of one link, and what they leave of a mask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClipContour {
    /// Of [`ClipContours::edges`].
    pub(crate) edges: Range<usize>,
    /// Whether a point the contours wind around an even number of times is
    /// outside. Otherwise only one they do not wind around is.
    pub(crate) even_odd: bool,
    pub(crate) op: ClipOp,
    /// Whether a pixel is in or out by its centre alone.
    pub(crate) hard: bool,
}

impl ClipContour {
    /// Whether the link lets a point through that its contours wind around
    /// `winding` times.
    pub(crate) fn passes(&self, winding: i32) -> bool {
        let inside = if self.even_odd {
            winding & 1 != 0
        } else {
            winding != 0
        };
        inside == (self.op == ClipOp::Intersect)
    }
}

/// The contours of the links of a chain, outermost first. Reused from mask to
/// mask, so a warm frame lays them out in memory it holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClipContours {
    links: Vec<ClipContour>,
    edges: Vec<ContourEdge>,
    extent: DVec2,
    /// The work the edges may take.
    most: usize,
}

impl ClipContours {
    /// Starts the contours of a chain for a mask of `extent` pixels, which may
    /// take `most` work.
    pub(crate) fn start(&mut self, extent: (u32, u32), most: usize) {
        self.links.clear();
        self.edges.clear();
        self.extent = dvec2(f64::from(extent.0), f64::from(extent.1));
        self.most = most;
    }

    /// The work it took to lay the edges out.
    pub(crate) fn work(&self) -> usize {
        self.edges.len() * EDGE_WORK
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn capacity(&self) -> usize {
        self.links.capacity() + self.edges.capacity()
    }

    pub(crate) fn links(&self) -> &[ClipContour] {
        &self.links
    }

    pub(crate) fn edges(&self) -> &[ContourEdge] {
        &self.edges
    }

    /// Whether these are the contours of `other`, on a mask of the same size:
    /// one mask is the mask of both.
    pub(crate) fn cut_alike(&self, other: &Self) -> bool {
        self.extent == other.extent && self.links == other.links && self.edges == other.edges
    }

    /// Feeds `hasher` what [`Self::cut_alike`] compares.
    pub(crate) fn hash_into(&self, hasher: &mut impl Hasher) {
        for link in &self.links {
            hasher.write_usize(link.edges.end);
            hasher.write_u8(
                u8::from(link.even_odd)
                    | u8::from(link.op == ClipOp::Intersect) << 1
                    | u8::from(link.hard) << 2,
            );
        }
        let points = self.edges.iter().flat_map(|edge| [edge.from, edge.to]);
        for point in points.chain([self.extent]) {
            hasher.write_u64(point.x.to_bits());
            hasher.write_u64(point.y.to_bits());
        }
    }

    /// Adds a link to `shape`, which `to_pixels` takes to the mask's pixels.
    pub(crate) fn push(
        &mut self,
        shape: &ValidatedClip,
        to_pixels: DAffine2,
        op: ClipOp,
        hard: bool,
    ) -> Result<()> {
        let first = self.edges.len();
        let mut pen = Pen {
            to_pixels,
            extent: self.extent,
            edges: &mut self.edges,
            most: self.most,
        };
        let mut even_odd = false;
        match shape {
            ValidatedClip::Rect(rect) => pen.rounded(*rect, [Radius::ZERO; 4], Corner::Ellipse)?,
            ValidatedClip::RRect(rrect) => {
                // The shape `RRect::contains` hit-tests.
                let RRect {
                    rect,
                    top_left,
                    top_right,
                    bottom_right,
                    bottom_left,
                    ..
                } = rrect.normalized();
                pen.rounded(
                    rect,
                    [top_left, top_right, bottom_right, bottom_left],
                    Corner::Ellipse,
                )?;
            }
            ValidatedClip::RSuperellipse(rse) => {
                // Hit testing reads the same normalized shape.
                let shape = rse.normalized();
                pen.rounded(
                    rse.outer_rect(),
                    [
                        shape.tl_radius(),
                        shape.tr_radius(),
                        shape.br_radius(),
                        shape.bl_radius(),
                    ],
                    Corner::Superellipse,
                )?;
            }
            ValidatedClip::Path(clip) => {
                even_odd = matches!(clip.path.fill_type(), PathFillType::EvenOdd);
                pen.path(&clip.path)?;
            }
        }
        self.links.push(ClipContour {
            edges: first..self.edges.len(),
            even_odd,
            op,
            hard,
        });
        Ok(())
    }
}

/// `at` on the [`GRID`]. A coordinate too large to have a fraction stays.
pub(crate) fn on_grid(at: DVec2) -> DVec2 {
    // The sum has no negative zero, which is another key.
    (at / GRID).round() * GRID + DVec2::ZERO
}

/// The curve of a rounded corner, `|x|^n + |y|^n = 1` between its two radii.
#[derive(Clone, Copy)]
enum Corner {
    /// `n` of 2.
    Ellipse,
    /// `n` of 4.
    Superellipse,
}

impl Corner {
    /// Where the curve meets the ray along `direction`, a unit vector.
    fn at(self, direction: DVec2) -> DVec2 {
        match self {
            Self::Ellipse => direction,
            Self::Superellipse => {
                let squares = direction * direction;
                direction / squares.length_squared().sqrt().sqrt()
            }
        }
    }
}

/// The curve of one corner, laid out in mask pixels.
#[derive(Clone, Copy)]
struct Arc {
    corner: Corner,
    centre: DVec2,
    /// The radii it starts and ends at.
    start: DVec2,
    end: DVec2,
}

impl Arc {
    /// The pixel of a point of the unit corner.
    fn pixel(&self, at: DVec2) -> DVec2 {
        self.centre + self.start * at.x + self.end * at.y
    }
}

/// Draws contours in the space of a link as edges in mask pixels.
struct Pen<'a> {
    to_pixels: DAffine2,
    extent: DVec2,
    edges: &'a mut Vec<ContourEdge>,
    /// The work all of `edges` may take.
    most: usize,
}

impl Pen<'_> {
    /// The pixel of a point of the link. No curve or edge between such points
    /// lies farther than they do.
    fn pixel(&self, at: DVec2) -> Result<DVec2> {
        let pixel = on_grid(self.to_pixels.transform_point2(at));
        // Neither does a NaN pass.
        if pixel.abs().cmple(DVec2::splat(FARTHEST)).all() {
            Ok(pixel)
        } else {
            Err(GeometryError::Unrepresentable {
                context: "clip contour",
            }
            .into())
        }
    }

    fn line(&mut self, from: DVec2, to: DVec2) -> Result<()> {
        if from == to {
            return Ok(());
        }
        let requested = (self.edges.len() + 1) * EDGE_WORK;
        if requested > self.most {
            return Err(Error::PreparedResourceLimit {
                resource: "clip mask work",
                requested,
                limit: self.most,
            });
        }
        self.edges.push(ContourEdge { from, to });
        Ok(())
    }

    /// Whether the hull of `points` lies beside the mask on one side, so the
    /// curve in it cuts the mask as its chord does.
    fn misses(&self, points: [DVec2; 4]) -> bool {
        let [a, b, c, d] = points;
        let (low, high) = (a.min(b).min(c.min(d)), a.max(b).max(c.max(d)));
        high.cmplt(DVec2::ZERO).any() || low.cmpgt(self.extent).any()
    }

    /// A rectangle whose corners, top left, top right, bottom right and bottom
    /// left, bend by `radii`.
    fn rounded(&mut self, rect: Rect<f64>, radii: [Radius<f64>; 4], corner: Corner) -> Result<()> {
        let (left, top) = (rect.left(), rect.top());
        let (right, bottom) = (rect.right(), rect.bottom());
        if !(left < right && top < bottom) {
            return Ok(());
        }
        let corners = [
            (dvec2(left, top), DVec2::NEG_X, DVec2::NEG_Y),
            (dvec2(right, top), DVec2::NEG_Y, DVec2::X),
            (dvec2(right, bottom), DVec2::X, DVec2::Y),
            (dvec2(left, bottom), DVec2::Y, DVec2::NEG_X),
        ];
        let mut contour: Option<(DVec2, DVec2)> = None;
        for ((tip, start, end), radius) in corners.into_iter().zip(radii) {
            let radius = dvec2(radius.x, radius.y);
            let curved = radius.cmpgt(DVec2::ZERO).all();
            let radius = if curved { radius } else { DVec2::ZERO };
            // The rest of the corner lies between the tips.
            self.pixel(tip)?;
            let arc = Arc {
                corner,
                centre: on_grid(
                    self.to_pixels
                        .transform_point2(tip - (start + end) * radius),
                ),
                start: on_grid(self.to_pixels.transform_vector2(start * radius)),
                end: on_grid(self.to_pixels.transform_vector2(end * radius)),
            };
            let (from, to) = (arc.centre + arc.start, arc.centre + arc.end);
            if let Some((_, last)) = contour {
                self.line(last, from)?;
            }
            if curved {
                self.arc(&arc, (DVec2::X, from), (DVec2::Y, to), HALVINGS)?;
            }
            contour = Some((contour.map_or(from, |(first, _)| first), to));
        }
        if let Some((first, last)) = contour {
            self.line(last, first)?;
        }
        Ok(())
    }

    /// The part of `arc` between two directions, each with the pixel it is at.
    fn arc(
        &mut self,
        arc: &Arc,
        from: (DVec2, DVec2),
        to: (DVec2, DVec2),
        halvings: u32,
    ) -> Result<()> {
        // The curve runs one way along both radii, so this part of it lies in
        // the box between its ends along them.
        let (a, b) = (arc.corner.at(from.0), arc.corner.at(to.0));
        let beside = [arc.pixel(dvec2(a.x, b.y)), arc.pixel(dvec2(b.x, a.y))];
        let direction = (from.0 + to.0).normalize();
        let middle = arc.pixel(arc.corner.at(direction));
        let bend = middle.distance_squared(from.1.midpoint(to.1));
        if halvings == 0 || bend <= FLAT * FLAT || self.misses([from.1, beside[0], beside[1], to.1])
        {
            return self.line(from.1, to.1);
        }
        let middle = (direction, middle);
        self.arc(arc, from, middle, halvings - 1)?;
        self.arc(arc, middle, to, halvings - 1)
    }

    /// A cubic Bézier curve in mask pixels.
    fn cubic(&mut self, curve: [DVec2; 4], halvings: u32) -> Result<()> {
        let [a, b, c, d] = curve;
        // Wang's bound on how far a cubic runs from its chord.
        let bend = (a - b * 2.0 + c)
            .length_squared()
            .max((b - c * 2.0 + d).length_squared());
        if halvings == 0 || bend * 0.5625 <= FLAT * FLAT || self.misses(curve) {
            return self.line(a, d);
        }
        let (ab, bc, cd) = (a.midpoint(b), b.midpoint(c), c.midpoint(d));
        let (abc, bcd) = (ab.midpoint(bc), bc.midpoint(cd));
        let middle = abc.midpoint(bcd);
        self.cubic([a, ab, abc, middle], halvings - 1)?;
        self.cubic([middle, bcd, cd, d], halvings - 1)
    }

    /// The contours of `path`, each closed whether the path closes it or not.
    fn path(&mut self, path: &Path) -> Result<()> {
        let point = |point: Point<f64>| dvec2(point.x, point.y);
        // Where the open contour starts, and where the pen is.
        let mut contour: Option<(DVec2, DVec2)> = None;
        for command in path.commands() {
            let to = match command {
                PathCommand::MoveTo(at) => {
                    if let Some((first, last)) = contour {
                        self.line(last, first)?;
                    }
                    let at = self.pixel(point(at))?;
                    contour = Some((at, at));
                    continue;
                }
                PathCommand::Close => {
                    if let Some((first, last)) = contour.take() {
                        self.line(last, first)?;
                    }
                    continue;
                }
                PathCommand::LineTo(to)
                | PathCommand::QuadraticTo(_, to)
                | PathCommand::CubicTo(_, _, to) => self.pixel(point(to))?,
            };
            let Some((_, last)) = &mut contour else {
                return Err(GeometryError::InvalidExtent.into());
            };
            let from = std::mem::replace(last, to);
            match command {
                PathCommand::QuadraticTo(control, _) => {
                    let control = self.pixel(point(control))?;
                    let towards = |end: DVec2| end + (control - end) * (2.0 / 3.0);
                    self.cubic([from, towards(from), towards(to), to], HALVINGS)?;
                }
                PathCommand::CubicTo(first, second, _) => {
                    let (first, second) = (self.pixel(point(first))?, self.pixel(point(second))?);
                    self.cubic([from, first, second, to], HALVINGS)?;
                }
                _ => self.line(from, to)?,
            }
        }
        if let Some((first, last)) = contour {
            self.line(last, first)?;
        }
        Ok(())
    }
}
