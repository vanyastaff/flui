//! Path types for vector drawing.
//!
//! A [`Path`] is a sequence of contours made of lines and quadratic and cubic Bézier curves,
//! plus a [`PathFillType`]. Its geometry is a `kurbo::BezPath` (ADR-0098 §7): containment is
//! kurbo's exact winding number, bounds are the curves' tight bounds, and rectangles, ovals
//! and arcs are built as curves at one fixed construction tolerance. No kurbo type appears in
//! the public API; [`PathCommand`] is FLUI's element vocabulary.

use std::sync::{Arc, OnceLock};

use kurbo::{Affine, ParamCurve, ParamCurveArclen, PathEl, Shape};

use crate::display_list::fingerprint::{Fingerprint, Sink};
use crate::paint::PathFillType;
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius, Rect};

mod measure;
mod ops;
mod svg;

pub use measure::{ContourMeasure, PathMeasure};
pub use ops::PathOp;
pub use svg::SvgPathError;
pub(crate) use svg::read_curves;

/// How close the curves built for an oval or an arc stay to the true ellipse, in logical
/// pixels. Tight enough that at an 8x device scale the error is still a hundredth of a
/// device pixel.
const CURVE_TOLERANCE: f64 = 1e-3;

/// A single element of a [`Path`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "every backend lowers each command, and a `_` arm would drop part of a path"
)]
pub enum PathCommand {
    /// Start a new contour at a point.
    MoveTo(Point<f64>),

    /// A straight line to a point.
    LineTo(Point<f64>),

    /// A quadratic Bézier curve: control point, end point.
    QuadraticTo(Point<f64>, Point<f64>),

    /// A cubic Bézier curve: first control point, second control point, end point.
    CubicTo(Point<f64>, Point<f64>, Point<f64>),

    /// Close the current contour with a line back to its start.
    Close,
}

/// The shape a path was constructed as, while nothing else has been added to it.
///
/// Analytic fill, shadow and clip routes read it through [`Path::rect_hint`], [`Path::oval_hint`],
/// [`Path::rrect_hint`], and [`Path::rsuperellipse_hint`]; any edit after construction clears it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
enum ShapeHint {
    None,
    Rect(Rect<f64>),
    Oval(Rect<f64>),
    RRect(RRect),
    RSuperellipse(RSuperellipse),
}

impl ShapeHint {
    fn translate(self, offset: Offset<f64>) -> Self {
        match self {
            Self::None => Self::None,
            Self::Rect(rect) => Self::Rect(rect.translate_offset(offset)),
            Self::Oval(rect) => Self::Oval(rect.translate_offset(offset)),
            Self::RRect(rrect) => Self::RRect(rrect.translate_offset(offset)).fitted(),
            Self::RSuperellipse(rse) => Self::RSuperellipse(rse.translate_offset(offset)).fitted(),
        }
    }

    /// The shape with the corners it is drawn with, a rectangle when none is curved.
    ///
    /// A corner zero or negative on either axis is square, and radii longer than their sides
    /// are scaled to fit them ([`RRect::normalized`]), again after a move, which may round a
    /// side an ulp shorter than its radii. The curves are built from these corners and every
    /// analytic route reads them, so no reader fits them for itself. A shape with a value
    /// that is not finite has no outline and stays as given.
    fn fitted(self) -> Self {
        let square_or_curved = |corner: Radius<f64>| {
            if corner.x > 0.0 && corner.y > 0.0 {
                corner
            } else {
                Radius::ZERO
            }
        };
        match self {
            Self::RRect(rrect) if rrect.is_rect() => Self::Rect(rrect.rect),
            Self::RSuperellipse(rse) if rse.is_rect() => Self::Rect(rse.outer_rect()),
            Self::RRect(rrect) if has_outline(rrect.rect, rrect_corners(&rrect)) => {
                let [tl, tr, br, bl] = rrect_corners(&rrect).map(square_or_curved);
                let rrect = RRect::from_rect_and_corners(rrect.rect, tl, tr, br, bl).normalized();
                if rrect.is_rect() {
                    Self::Rect(rrect.rect)
                } else {
                    Self::RRect(rrect)
                }
            }
            Self::RSuperellipse(rse)
                if has_outline(rse.outer_rect(), rsuperellipse_corners(&rse)) =>
            {
                let rect = rse.outer_rect();
                let [tl, tr, br, bl] = rsuperellipse_corners(&rse).map(square_or_curved);
                let rse = RSuperellipse::from_rect_and_corners(rect, tl, tr, br, bl).normalized();
                if rse.is_rect() {
                    Self::Rect(rect)
                } else {
                    Self::RSuperellipse(rse)
                }
            }
            Self::None
            | Self::Rect(_)
            | Self::Oval(_)
            | Self::RRect(_)
            | Self::RSuperellipse(_) => self,
        }
    }

    /// Whether a path of this shape, its corners [`Self::fitted`], may leave its curves
    /// unbuilt: no shape, or a rounded rectangle / rounded superellipse the GPU fills and
    /// shadows from its hint without reading curves.
    ///
    /// That is every rounded rectangle with a side and corners that are finite, and a rounded
    /// superellipse whose corners are circular, each radius at most half its shorter side:
    /// shapes `flui-engine`'s direct instanced SDF fill accepts. Any other shape is drawn from
    /// its curves, so it builds them at once and its clones share them. Every coordinate is
    /// within `DEFERRED_LIMIT`, so the curves built later are finite, as the path's flag
    /// already says, and stay inside [`Self::bounds`], whose widening is still above a
    /// coordinate's rounding there.
    fn may_defer(self) -> bool {
        /// Far beyond any coordinate a frame lays out, and low enough that a coordinate's
        /// rounding (about 1e-7 at this size) stays far below [`CURVE_TOLERANCE`].
        const DEFERRED_LIMIT: f64 = 1e9;
        let small = |value: f64| value.is_finite() && value.abs() <= DEFERRED_LIMIT;
        let extent = |bounds: Rect<f64>| {
            let (width, height) = (
                bounds.right() - bounds.left(),
                bounds.bottom() - bounds.top(),
            );
            ([bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
                .into_iter()
                .all(small)
                && width >= 0.0
                && height >= 0.0)
                .then_some((width, height))
        };
        match self {
            Self::None => true,
            Self::Rect(_) | Self::Oval(_) => false,
            Self::RRect(rrect) => {
                extent(rrect.bounding_rect()).is_some()
                    && has_outline(rrect.rect, rrect_corners(&rrect))
            }
            Self::RSuperellipse(rse) => {
                let Some((width, height)) = extent(rse.outer_rect()) else {
                    return false;
                };
                let fits = width.min(height) * 0.5;
                rsuperellipse_corners(&rse)
                    .into_iter()
                    .all(|radius| radius.x == radius.y && radius.x >= 0.0 && radius.x <= fits)
            }
        }
    }

    /// Bounds that hold the curves built for the shape: the box widened by
    /// [`CURVE_TOLERANCE`], the most its corner curves stray outside the true outline.
    /// Only a rounded rectangle, a circular-corner rounded superellipse, or an empty path
    /// leaves its curves unbuilt ([`Self::may_defer`]).
    fn bounds(self) -> Rect<f64> {
        match self {
            Self::RRect(rrect) => rrect.bounding_rect().expand(CURVE_TOLERANCE),
            Self::RSuperellipse(rse) => rse.outer_rect().expand(CURVE_TOLERANCE),
            Self::None | Self::Rect(_) | Self::Oval(_) => Rect::ZERO,
        }
    }
}

/// A vector shape: contours of lines and Bézier curves, filled by a [`PathFillType`].
///
/// A contour left open is closed implicitly when the path is filled or hit-tested, and a
/// standalone shape ([`Self::add_rect`], [`Self::add_oval`]) always ends the open contour
/// before it. The geometry is copy-on-write (Skia's `SkPath` over `SkPathRef`): a clone
/// shares it, and the first mutation of a shared path copies it, so a path recorded into a
/// display list or a clip is a pointer-sized handle, not a copy.
///
/// A rounded rectangle or rounded superellipse made by its constructor that the GPU fills
/// from its hint (see `ShapeHint::may_defer`), and an empty path,
/// leave their curves unbuilt until something reads them ([`Self::commands`],
/// [`Self::contains`], a stroke or an edit), and a [`Self::translate`] of such a path only
/// records the move, even once the original has built its curves: the moved copy builds its
/// own if read. Reading builds the curves an eager build would have laid down, moved the
/// same way; a clone taken before that builds its own on its own read. A shape recorded,
/// moved and drawn through its analytic route ([`Self::rrect_hint`],
/// [`Self::rsuperellipse_hint`]) never builds them at all. Any other shape, which is drawn
/// from its curves, builds at once so its clones share them.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "PathRepr", into = "PathRepr"))]
pub struct Path {
    /// The curves, shared by every clone made after they exist until one of them is
    /// edited. Unset until the first read, which builds `hint`'s shape moved by `offset`
    /// (no elements for no hint), so an unread shape allocates nothing.
    curves: OnceLock<Arc<kurbo::BezPath>>,

    /// The shape a constructor built, where it built it, until any further edit.
    hint: ShapeHint,

    /// How far [`Self::translate`] moved the shape before its curves were built: the
    /// curves are the hint's moved by it, and the shape the path names is the hint moved
    /// by it. Zero after an edit.
    offset: Offset<f64>,

    /// The fill type for this path.
    fill_type: PathFillType,

    /// Whether every point of the geometry is finite, kept current by every edit.
    ///
    /// The bounds cannot stand in: kurbo folds segment boxes with `f64::min` and
    /// `max`, which drop a NaN operand, so a path holding a NaN can report finite bounds.
    finite: bool,
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "Debug shows what equality compares: the curves print built and the pending \
              offset prints folded into the shape"
)]
impl std::fmt::Debug for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Path")
            .field("geometry", self.geometry())
            .field("hint", &self.shape())
            .field("fill_type", &self.fill_type)
            .field("finite", &self.finite)
            .finish()
    }
}

/// Paths are equal when their elements, shape, fill type and finiteness are, whether or not
/// either has built its curves.
impl PartialEq for Path {
    fn eq(&self, other: &Self) -> bool {
        // The shape first: a clip a scroll moved differs there, and the curves would build
        // every corner arc of both paths to give the same answer.
        self.shape() == other.shape()
            && self.fill_type == other.fill_type
            && self.finite == other.finite
            && (self.shares_commands_with(other)
                || self.same_construction(other)
                || self.geometry() == other.geometry())
    }
}

fn to_kurbo(point: Point<f64>) -> kurbo::Point {
    kurbo::Point::new(point.x, point.y)
}

fn from_kurbo(point: kurbo::Point) -> Point<f64> {
    Point::new(point.x, point.y)
}

/// One segment a stroke traces, with its place in its contour.
#[derive(Clone, Copy)]
struct Segment {
    curve: kurbo::PathSeg,
    /// The first segment after a `MoveTo`.
    starts_contour: bool,
    /// The edge a `Close` draws back to the contour's start.
    closing: bool,
    /// The last segment of a closed contour: its closing edge, or its last drawn segment
    /// when the contour already ended at its start.
    ends_closed_contour: bool,
}

/// Segments whose extent from their own start exceeds this are measured on a copy scaled to
/// unit size: kurbo squares coordinate deltas and forms multiples of control points, which
/// overflow long before a length or a sub-curve stops being representable, and an absolute
/// tolerance on such a segment would never converge.
const NORMALIZE_ABOVE: f64 = 1e100;

/// Segments whose extent from their own start is below this (and nonzero) are measured on a
/// copy scaled to unit size too: the same squared deltas underflow to zero long before a
/// length stops being representable.
const NORMALIZE_BELOW: f64 = 1e-100;

/// The largest coordinate magnitude among a segment's control points.
fn segment_extent(segment: kurbo::PathSeg) -> f64 {
    let points: &[kurbo::Point] = match &segment {
        kurbo::PathSeg::Line(line) => &[line.p0, line.p1],
        kurbo::PathSeg::Quad(quad) => &[quad.p0, quad.p1, quad.p2],
        kurbo::PathSeg::Cubic(cubic) => &[cubic.p0, cubic.p1, cubic.p2, cubic.p3],
    };
    points
        .iter()
        .fold(0.0, |extent: f64, p| extent.max(p.x.abs()).max(p.y.abs()))
}

/// A segment moved to its own start and, when large, scaled to unit size, so measuring and
/// subdividing it neither loses adjacent large coordinates to rounding nor overflows.
struct LocalSegment {
    /// The segment as the path holds it.
    original: kurbo::PathSeg,
    curve: kurbo::PathSeg,
    /// Where the local origin sits in path space.
    origin: kurbo::Vec2,
    /// The local copy's unit, in path units.
    unit: f64,
}

impl LocalSegment {
    fn new(segment: kurbo::PathSeg) -> Self {
        let origin = segment.start().to_vec2();
        let moved = Affine::translate(-origin) * segment;
        // Moving to the start can itself overflow for an edge spanning most of f64; such a
        // segment is scaled where it stands.
        let (curve, origin) = if segment_extent(moved).is_finite() {
            (moved, origin)
        } else {
            (segment, kurbo::Vec2::ZERO)
        };
        let extent = segment_extent(curve);
        let normalize = extent.is_finite()
            && (extent > NORMALIZE_ABOVE || (extent > 0.0 && extent < NORMALIZE_BELOW));
        if normalize {
            Self {
                original: segment,
                curve: divided(curve, extent),
                origin,
                unit: extent,
            }
        } else {
            Self {
                original: segment,
                curve,
                origin,
                unit: 1.0,
            }
        }
    }

    fn length(&self) -> f64 {
        self.curve.arclen(CURVE_TOLERANCE) * self.unit
    }

    /// The curve parameter at arclength `length` from the start.
    fn param_at(&self, length: f64) -> f64 {
        self.curve.inv_arclen(length / self.unit, CURVE_TOLERANCE)
    }

    /// The part between parameters `t0` and `t1`, back in path space. An unscaled segment is
    /// subdivided as the path holds it, so its points stay exact.
    fn subsegment(&self, t0: f64, t1: f64) -> kurbo::PathSeg {
        if t0 == 0.0 && t1 == 1.0 {
            return self.original;
        }
        if self.unit == 1.0 {
            return self.original.subsegment(t0..t1);
        }
        let mut piece = Affine::translate(self.origin)
            * Affine::scale(self.unit)
            * self.curve.subsegment(t0..t1);
        // Exact ends come from the segment itself, not from the round trip through the local
        // copy, which can round a far endpoint away.
        if t0 == 0.0 {
            piece = with_start(piece, self.original.start());
        }
        if t1 == 1.0 {
            piece = with_end(piece, self.original.end());
        }
        piece
    }
}

/// The sum of `terms` with Neumaier compensation, so a small term survives cancellation
/// between large ones (`MAX + 1 − MAX` is 1). On ordinary values the compensation is below
/// half an ulp and rounds away, leaving the plain sum.
fn compensated_sum<const N: usize>(terms: [f64; N]) -> f64 {
    let mut sum = 0.0_f64;
    let mut compensation = 0.0_f64;
    for term in terms {
        let next = sum + term;
        compensation += if sum.abs() >= term.abs() {
            (sum - next) + term
        } else {
            (term - next) + sum
        };
        sum = next;
    }
    sum + compensation
}

/// `segment` with every point divided by `extent`. Division, not multiplication by the
/// reciprocal: a subnormal extent has an infinite reciprocal but divides finitely.
fn divided(segment: kurbo::PathSeg, extent: f64) -> kurbo::PathSeg {
    let scale = |p: kurbo::Point| kurbo::Point::new(p.x / extent, p.y / extent);
    match segment {
        kurbo::PathSeg::Line(line) => {
            kurbo::PathSeg::Line(kurbo::Line::new(scale(line.p0), scale(line.p1)))
        }
        kurbo::PathSeg::Quad(quad) => kurbo::PathSeg::Quad(kurbo::QuadBez::new(
            scale(quad.p0),
            scale(quad.p1),
            scale(quad.p2),
        )),
        kurbo::PathSeg::Cubic(cubic) => kurbo::PathSeg::Cubic(kurbo::CubicBez::new(
            scale(cubic.p0),
            scale(cubic.p1),
            scale(cubic.p2),
            scale(cubic.p3),
        )),
    }
}

/// `segment` with its first point replaced by `start`.
fn with_start(segment: kurbo::PathSeg, start: kurbo::Point) -> kurbo::PathSeg {
    match segment {
        kurbo::PathSeg::Line(line) => kurbo::PathSeg::Line(kurbo::Line::new(start, line.p1)),
        kurbo::PathSeg::Quad(quad) => {
            kurbo::PathSeg::Quad(kurbo::QuadBez::new(start, quad.p1, quad.p2))
        }
        kurbo::PathSeg::Cubic(cubic) => {
            kurbo::PathSeg::Cubic(kurbo::CubicBez::new(start, cubic.p1, cubic.p2, cubic.p3))
        }
    }
}

/// `segment` with its last point replaced by `end`.
fn with_end(segment: kurbo::PathSeg, end: kurbo::Point) -> kurbo::PathSeg {
    match segment {
        kurbo::PathSeg::Line(line) => kurbo::PathSeg::Line(kurbo::Line::new(line.p0, end)),
        kurbo::PathSeg::Quad(quad) => {
            kurbo::PathSeg::Quad(kurbo::QuadBez::new(quad.p0, quad.p1, end))
        }
        kurbo::PathSeg::Cubic(cubic) => {
            kurbo::PathSeg::Cubic(kurbo::CubicBez::new(cubic.p0, cubic.p1, cubic.p2, end))
        }
    }
}

/// A segment's arclength, measured on its [`LocalSegment`].
fn segment_length(segment: kurbo::PathSeg) -> f64 {
    LocalSegment::new(segment).length()
}

impl Path {
    /// Creates an empty path with the default fill type (non-zero).
    #[must_use]
    #[inline]
    pub fn new() -> Self {
        Self::with_fill_type(PathFillType::default())
    }

    /// Creates an empty path with the given fill type.
    #[must_use]
    #[inline]
    pub fn with_fill_type(fill_type: PathFillType) -> Self {
        Self {
            curves: OnceLock::new(),
            hint: ShapeHint::None,
            offset: Offset::ZERO,
            fill_type,
            finite: true,
        }
    }

    /// A path that is exactly `hint`'s shape: its curves left unbuilt when
    /// [`ShapeHint::may_defer`] allows, built now otherwise.
    fn of_shape(hint: ShapeHint) -> Self {
        let path = Self {
            hint,
            ..Self::new()
        };
        if hint.may_defer() {
            return path;
        }
        let curves = Self::build(hint, Offset::ZERO);
        Self {
            finite: elements_are_finite(curves.elements()),
            curves: OnceLock::from(curves),
            ..path
        }
    }

    /// The curves of `hint`'s shape as its constructor's builders lay them down, moved by
    /// `offset` as [`Self::translate`] moves built curves.
    fn build(hint: ShapeHint, offset: Offset<f64>) -> Arc<kurbo::BezPath> {
        let mut path = Self::new();
        match hint {
            ShapeHint::None => {}
            ShapeHint::Rect(rect) => path.add_rect(rect),
            ShapeHint::Oval(rect) => path.add_oval(rect),
            ShapeHint::RRect(rrect) => path.add_rrect_contour(rrect),
            ShapeHint::RSuperellipse(rse) => path.add_rsuperellipse_contour(rse),
        }
        let mut built = path.curves.into_inner().unwrap_or_default();
        if offset != Offset::ZERO {
            // The path is this function's own and was never cloned: moved in place.
            Arc::make_mut(&mut built).apply_affine(Affine::translate((offset.dx, offset.dy)));
        }
        built
    }

    /// The curves, built on the first read of a path that left them unbuilt.
    fn geometry(&self) -> &kurbo::BezPath {
        self.curves
            .get_or_init(|| Self::build(self.hint, self.offset))
    }

    /// Feeds what the path draws to a display list's fingerprint, as equality
    /// compares it: its curves (built here when unbuilt), the shape it still
    /// is, which the engine draws by (an analytic shadow, a rounded fill), its
    /// fill type and its finiteness.
    ///
    /// A comparison ([`Sink::COMPARES`]) reads a path that is still the shape
    /// it was constructed as by that shape and the offset it was moved by,
    /// which are all its curves are built from, and builds none. A shape whose
    /// move built its curves is compared as the shape at its new place; one
    /// that defers its move ([`ShapeHint::may_defer`]) as its shape and offset,
    /// which reads apart from the same shape constructed at its new place.
    /// Such a path reads apart from one that holds the same curves element by
    /// element.
    pub(crate) fn fingerprint<S: Sink>(&self, fp: &mut Fingerprint<S>) {
        if S::COMPARES {
            let constructed = self.hint != ShapeHint::None;
            fp.bool(constructed);
            if constructed {
                fp.tag(&self.hint);
                match self.hint {
                    ShapeHint::None => {}
                    ShapeHint::Rect(rect) | ShapeHint::Oval(rect) => fp.rect(&rect),
                    ShapeHint::RRect(rrect) => fp.rrect(&rrect),
                    ShapeHint::RSuperellipse(rse) => fp.rsuperellipse(&rse),
                }
                fp.offset(self.offset);
                fp.tag(&self.fill_type);
                fp.bool(self.finite);
                return;
            }
        }
        let elements = self.geometry().elements();
        fp.len(elements.len());
        for element in elements {
            fp.tag(element);
            let points: &[kurbo::Point] = match element {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => std::slice::from_ref(p),
                PathEl::QuadTo(p1, p2) => &[*p1, *p2],
                PathEl::CurveTo(p1, p2, p3) => &[*p1, *p2, *p3],
                PathEl::ClosePath => &[],
            };
            for point in points {
                fp.f64(point.x);
                fp.f64(point.y);
            }
        }
        let shape = self.shape();
        fp.tag(&shape);
        match shape {
            ShapeHint::None => {}
            ShapeHint::Rect(rect) | ShapeHint::Oval(rect) => fp.rect(&rect),
            ShapeHint::RRect(rrect) => fp.rrect(&rrect),
            ShapeHint::RSuperellipse(rse) => fp.rsuperellipse(&rse),
        }
        fp.tag(&self.fill_type);
        fp.bool(self.finite);
    }

    /// The shape the path is: the constructor's shape, moved by any translate since.
    fn shape(&self) -> ShapeHint {
        if self.offset == Offset::ZERO {
            self.hint
        } else {
            self.hint.translate(self.offset)
        }
    }

    /// Creates a path consisting of a single rectangle.
    #[must_use]
    pub fn rectangle(rect: Rect<f64>) -> Self {
        Self::of_shape(ShapeHint::Rect(rect))
    }

    /// Creates a path consisting of a single oval inscribed in `rect`.
    #[must_use]
    pub fn oval(rect: Rect<f64>) -> Self {
        Self::of_shape(ShapeHint::Oval(rect))
    }

    /// Creates a circular path around `center` with the given `radius`.
    #[must_use]
    pub fn circle(center: Point<f64>, radius: f64) -> Self {
        Self::oval(Rect::from_ltrb(
            center.x - radius,
            center.y - radius,
            center.x + radius,
            center.y + radius,
        ))
    }

    /// Creates a closed polygon through `points`.
    #[must_use]
    pub fn polygon(points: &[Point<f64>]) -> Self {
        let mut path = Self::new();
        if let Some((first, rest)) = points.split_first() {
            path.move_to(*first);
            for point in rest {
                path.line_to(*point);
            }
            path.close();
        }
        path
    }

    /// Creates a path consisting of a single arc on the oval inscribed in `rect`, starting at
    /// `start_angle` and sweeping by `sweep_angle` (both in radians, clockwise in y-down
    /// coordinates).
    #[must_use]
    pub fn arc(rect: Rect<f64>, start_angle: f64, sweep_angle: f64) -> Self {
        let mut path = Self::new();
        path.add_arc(rect, start_angle, sweep_angle);
        path
    }

    /// Creates a path outlining a rounded rectangle, each corner an elliptical quarter arc.
    ///
    /// The path is the rounded rectangle as it is drawn, and [`Self::rrect_hint`] answers that
    /// one: a corner zero or negative on either axis is square, and radii longer than their
    /// sides are scaled to fit them ([`RRect::normalized`]), so a radius of 9999 makes a pill.
    /// A rounded rectangle with no rounding is a plain rectangle.
    #[must_use]
    pub fn from_rrect(rrect: RRect) -> Self {
        Self::of_shape(ShapeHint::RRect(rrect).fitted())
    }

    /// Adds the outline of `rrect`, whose corners are [`ShapeHint::fitted`], as one contour,
    /// each corner an elliptical quarter arc joined to the edges around it.
    fn add_rrect_contour(&mut self, rrect: RRect) {
        use std::f64::consts::{FRAC_PI_2, PI};
        if !has_outline(rrect.rect, rrect_corners(&rrect)) {
            self.move_to(Point::new(f64::NAN, f64::NAN));
            return;
        }
        let rect = rrect.bounding_rect();
        let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
        let (tl, tr, br, bl) = (
            rrect.top_left,
            rrect.top_right,
            rrect.bottom_right,
            rrect.bottom_left,
        );
        let corner = |path: &mut Self, x: f64, y: f64, rx: f64, ry: f64, start: f64| {
            if rx > 0.0 && ry > 0.0 {
                path.add_arc(
                    Rect::from_ltrb(x - rx, y - ry, x + rx, y + ry),
                    start,
                    FRAC_PI_2,
                );
            }
        };

        self.move_to(Point::new(l + tl.x, t));
        self.line_to(Point::new(r - tr.x, t));
        corner(self, r - tr.x, t + tr.y, tr.x, tr.y, -FRAC_PI_2);
        self.line_to(Point::new(r, b - br.y));
        corner(self, r - br.x, b - br.y, br.x, br.y, 0.0);
        self.line_to(Point::new(l + bl.x, b));
        corner(self, l + bl.x, b - bl.y, bl.x, bl.y, FRAC_PI_2);
        self.line_to(Point::new(l, t + tl.y));
        corner(self, l + tl.x, t + tl.y, tl.x, tl.y, PI);
        self.close();
    }

    /// Creates a path outlining a rounded superellipse (`n = 4` squircle), each corner a
    /// fourth-order superellipse quadrant joined smoothly to the straight edges.
    ///
    /// The path is the shape as it is drawn, and [`Self::rsuperellipse_hint`] answers that one,
    /// its corners fitted as [`Self::from_rrect`] fits them. A rounded superellipse with no
    /// rounding is a plain rectangle.
    #[must_use]
    pub fn from_rsuperellipse(rsuperellipse: RSuperellipse) -> Self {
        Self::of_shape(ShapeHint::RSuperellipse(rsuperellipse).fitted())
    }

    /// Adds the outline of `shape`, whose corners are [`ShapeHint::fitted`], as one clockwise
    /// contour, splitting each `n = 4` corner quadrant at `X = Y = 2^(-1/4)` into two smooth
    /// Hermite cubic halves so neither endpoint suffers a tangent singularity and every control
    /// point stays inside `outer_rect()`.
    fn add_rsuperellipse_contour(&mut self, shape: RSuperellipse) {
        if !has_outline(shape.outer_rect(), rsuperellipse_corners(&shape)) {
            self.move_to(Point::new(f64::NAN, f64::NAN));
            return;
        }
        let rect = shape.outer_rect();
        let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
        let (tl, tr, br, bl) = (
            shape.tl_radius(),
            shape.tr_radius(),
            shape.br_radius(),
            shape.bl_radius(),
        );

        let mid = 0.5_f64.powf(0.25);
        // Evaluates `(X, Y, dX/ds, dY/ds)` on Half 1 (`X = param` in `[0, mid]`).
        let half1 = |param: f64| -> (f64, f64, f64, f64) {
            let p4 = (param * param) * (param * param);
            let one_minus = (1.0 - p4).max(1e-30);
            let val_y = one_minus.powf(0.25);
            let dy = -(param * param * param) * one_minus.powf(-0.75);
            (param, val_y, 1.0, dy)
        };
        // Evaluates `(X, Y, dX/ds, dY/ds)` on Half 2 (`Y = mid - param`, `param` in `[0, mid]`).
        let half2 = |param: f64| -> (f64, f64, f64, f64) {
            let val_y = (mid - param).max(0.0);
            let y4 = (val_y * val_y) * (val_y * val_y);
            let one_minus = (1.0 - y4).max(1e-30);
            let val_x = one_minus.powf(0.25);
            let dx = (val_y * val_y * val_y) * one_minus.powf(-0.75);
            (val_x, val_y, dx, -1.0)
        };

        let emit_quadrant = |path: &mut Self, map: &dyn Fn(f64, f64) -> Point<f64>| {
            const SUB_SEGMENTS: u32 = 4;
            let step = mid / f64::from(SUB_SEGMENTS);
            let halves: [&dyn Fn(f64) -> (f64, f64, f64, f64); 2] = [&half1, &half2];
            for half in halves {
                for seg in 0..SUB_SEGMENTS {
                    let s0 = f64::from(seg) * step;
                    let s1 = s0 + step;
                    let (x0, y0, dx0, dy0) = half(s0);
                    let (x1, y1, dx1, dy1) = half(s1);
                    let c0x = (x0 + dx0 * (step / 3.0)).clamp(0.0, 1.0);
                    let c0y = (y0 + dy0 * (step / 3.0)).clamp(0.0, 1.0);
                    let c1x = (x1 - dx1 * (step / 3.0)).clamp(0.0, 1.0);
                    let c1y = (y1 - dy1 * (step / 3.0)).clamp(0.0, 1.0);
                    path.cubic_to(map(c0x, c0y), map(c1x, c1y), map(x1, y1));
                }
            }
        };

        self.move_to(Point::new(left + tl.x, top));
        self.line_to(Point::new(right - tr.x, top));
        if tr.x > 0.0 && tr.y > 0.0 {
            let (cx, cy) = (right - tr.x, top + tr.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx + tr.x * ux, cy - tr.y * uy));
        }
        self.line_to(Point::new(right, bottom - br.y));
        if br.x > 0.0 && br.y > 0.0 {
            let (cx, cy) = (right - br.x, bottom - br.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx + br.x * uy, cy + br.y * ux));
        }
        self.line_to(Point::new(left + bl.x, bottom));
        if bl.x > 0.0 && bl.y > 0.0 {
            let (cx, cy) = (left + bl.x, bottom - bl.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx - bl.x * ux, cy + bl.y * uy));
        }
        self.line_to(Point::new(left, top + tl.y));
        if tl.x > 0.0 && tl.y > 0.0 {
            let (cx, cy) = (left + tl.x, top + tl.y);
            emit_quadrant(self, &|ux, uy| Point::new(cx - tl.x * uy, cy - tl.y * ux));
        }
        self.close();
    }

    /// The rectangle this path was built from by [`Self::rectangle`], or by a constructor of a
    /// rounded shape whose corners are all square, while nothing else has been added to it.
    #[must_use]
    pub fn rect_hint(&self) -> Option<Rect<f64>> {
        match self.shape() {
            ShapeHint::Rect(rect) => Some(rect),
            _ => None,
        }
    }

    /// The bounding rectangle of the oval this path was built from by [`Self::oval`] or
    /// [`Self::circle`], while nothing else has been added to it.
    #[must_use]
    pub fn oval_hint(&self) -> Option<Rect<f64>> {
        match self.shape() {
            ShapeHint::Oval(rect) => Some(rect),
            _ => None,
        }
    }

    /// The rounded rectangle this path was built from by [`Self::from_rrect`], with the radii
    /// it is drawn with ([`RRect::normalized`]), while nothing else has been added to it.
    ///
    /// A rounded rectangle whose corners are all square, each zero or negative on an axis, is
    /// a rectangle: it answers `None` here and `Some` from [`Self::rect_hint`].
    #[must_use]
    pub fn rrect_hint(&self) -> Option<RRect> {
        match self.shape() {
            ShapeHint::RRect(rrect) => Some(rrect),
            _ => None,
        }
    }

    /// The rounded superellipse this path was built from by [`Self::from_rsuperellipse`],
    /// with the radii it is drawn with, while nothing else has been added to it.
    ///
    /// A rounded superellipse whose corners are all square, each zero or negative on an axis,
    /// is a rectangle: it answers `None` here and `Some` from [`Self::rect_hint`].
    #[must_use]
    pub fn rsuperellipse_hint(&self) -> Option<RSuperellipse> {
        match self.shape() {
            ShapeHint::RSuperellipse(rse) => Some(rse),
            _ => None,
        }
    }

    /// Sets the fill type used for filling and containment tests.
    #[inline]
    pub fn set_fill_type(&mut self, fill_type: PathFillType) {
        self.fill_type = fill_type;
    }

    /// Returns the path's current fill type.
    #[must_use]
    #[inline]
    pub const fn fill_type(&self) -> PathFillType {
        self.fill_type
    }

    /// Returns `true` if `point` lies inside this path under its [`PathFillType`]: a non-zero
    /// winding number, or an odd one for even-odd.
    ///
    /// Every open contour counts as closed, as it is when filled. The winding number is exact
    /// for curves (kurbo solves each curve for the ray's crossing), so a shape built from arcs
    /// is contained as the curve it draws.
    #[must_use]
    pub fn contains(&self, point: Point<f64>) -> bool {
        self.hit_test(point, self.fill_type)
    }

    /// Geometric hit-test of `point` under an explicit `fill_type` (`NonZero` or `EvenOdd`),
    /// without mutating or cloning this path.
    #[must_use]
    pub fn hit_test(&self, point: Point<f64>, fill_type: PathFillType) -> bool {
        if !point.x.is_finite() || !point.y.is_finite() || !self.finite {
            return false;
        }
        let winding = self.winding(to_kurbo(point));
        match fill_type {
            PathFillType::NonZero => winding != 0,
            PathFillType::EvenOdd => winding % 2 != 0,
        }
    }

    /// The winding number of `point` with every open contour closed.
    fn winding(&self, point: kurbo::Point) -> i32 {
        let elements = self.geometry().elements();
        let mut closed: smallvec::SmallVec<[PathEl; 32]> =
            smallvec::SmallVec::with_capacity(elements.len() + 1);
        let mut open = false;
        for &element in elements {
            match element {
                PathEl::MoveTo(_) => {
                    if open {
                        closed.push(PathEl::ClosePath);
                    }
                    open = true;
                }
                PathEl::ClosePath => open = false,
                _ => {}
            }
            closed.push(element);
        }
        if open {
            closed.push(PathEl::ClosePath);
        }
        closed.as_slice().winding(point)
    }

    /// Applies `change` to the geometry, copied if it is shared, with the shape hint and
    /// pending offset dropped and the finiteness flag brought up to date: every edit goes
    /// through here.
    ///
    /// An edit appends elements or truncates them all away, so only the appended tail is
    /// checked; a shorter result is checked whole.
    fn edit(&mut self, change: impl FnOnce(&mut kurbo::BezPath)) {
        // Built while the hint and offset still name the shape the unbuilt geometry is.
        self.geometry();
        self.hint = ShapeHint::None;
        self.offset = Offset::ZERO;
        // The cell holds the curves built above; they are copied out of the clones that
        // share them.
        let mut curves = self.curves.take().unwrap_or_default();
        let geometry = Arc::make_mut(&mut curves);
        let before = geometry.elements().len();
        change(geometry);
        let elements = geometry.elements();
        self.finite = if elements.len() >= before {
            self.finite && elements_are_finite(&elements[before..])
        } else {
            elements_are_finite(elements)
        };
        self.curves = OnceLock::from(curves);
    }

    /// Where the pen is: the end of the last element, the start of a contour just closed, or
    /// the origin on an empty path.
    fn pen(&self) -> kurbo::Point {
        let mut contour_start = kurbo::Point::ZERO;
        let mut pen = kurbo::Point::ZERO;
        for element in self.geometry().elements() {
            match *element {
                PathEl::MoveTo(p) => {
                    contour_start = p;
                    pen = p;
                }
                PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => pen = p,
                PathEl::ClosePath => pen = contour_start,
            }
        }
        pen
    }

    /// Whether the last contour is still open (begun and not closed).
    fn contour_open(&self) -> bool {
        !matches!(
            self.geometry().elements().last(),
            None | Some(PathEl::ClosePath)
        )
    }

    /// Starts a contour at the pen if none is open, so a segment always has a start.
    fn begin_at_pen(&mut self) {
        if !self.contour_open() {
            let pen = self.pen();
            self.edit(|path| path.move_to(pen));
        }
    }

    /// Starts a new contour at `point` without drawing.
    pub fn move_to(&mut self, point: Point<f64>) {
        self.edit(|path| path.move_to(to_kurbo(point)));
    }

    /// Adds a straight line from the pen to `point`.
    ///
    /// With no contour open it starts from the pen: the origin on an empty path, or the start
    /// of the contour just closed.
    pub fn line_to(&mut self, point: Point<f64>) {
        self.begin_at_pen();
        self.edit(|path| path.line_to(to_kurbo(point)));
    }

    /// Adds a quadratic Bézier curve from the pen to `end`, pulled toward `control`.
    /// Starts where [`Self::line_to`] does.
    pub fn quadratic_bezier_to(&mut self, control: Point<f64>, end: Point<f64>) {
        self.begin_at_pen();
        self.edit(|path| path.quad_to(to_kurbo(control), to_kurbo(end)));
    }

    /// Adds a cubic Bézier curve from the pen to `end`, with `control1` shaping its start and
    /// `control2` its end. Starts where [`Self::line_to`] does.
    pub fn cubic_to(&mut self, control1: Point<f64>, control2: Point<f64>, end: Point<f64>) {
        self.begin_at_pen();
        self.edit(|path| path.curve_to(to_kurbo(control1), to_kurbo(control2), to_kurbo(end)));
    }

    /// Adds a rational quadratic Bézier (conic) curve from the pen to `end` with `control`
    /// and rational weight `weight` (`weight == 1.0` is an ordinary quadratic; `weight == cos(θ/2)`
    /// traces an exact circular/elliptical arc of sweep `θ`).
    pub fn conic_to(&mut self, control: Point<f64>, end: Point<f64>, weight: f64) {
        self.begin_at_pen();
        let p0 = self.pen();
        let p1 = to_kurbo(control);
        let p2 = to_kurbo(end);
        self.edit(|path| append_conic(path, p0, p1, p2, weight, 0));
    }

    /// Closes the current contour with a line back to its start. Does nothing when no contour
    /// is open.
    pub fn close(&mut self) {
        if self.contour_open() {
            self.edit(kurbo::BezPath::close_path);
        }
    }

    /// Adds `rect` as a closed contour of its own, clockwise from its top-left corner (y-down).
    /// An open contour before it stays open: a stroke does not gain a closing edge.
    pub fn add_rect(&mut self, rect: Rect<f64>) {
        self.edit(|path| {
            path.move_to((rect.left(), rect.top()));
            path.line_to((rect.right(), rect.top()));
            path.line_to((rect.right(), rect.bottom()));
            path.line_to((rect.left(), rect.bottom()));
            path.close_path();
        });
    }

    /// Adds the oval inscribed in `rect` as a closed contour of its own, clockwise from its
    /// rightmost point (y-down), like [`Self::add_rect`].
    pub fn add_oval(&mut self, rect: Rect<f64>) {
        if !rect.is_finite() || !rect.width().is_finite() || !rect.height().is_finite() {
            self.edit(|path| path.move_to((f64::NAN, f64::NAN)));
            return;
        }
        let center = rect.center();
        let rx = (rect.width() * 0.5).abs();
        let ry = (rect.height() * 0.5).abs();
        let tolerance = CURVE_TOLERANCE.max(rx.max(ry) * 1e-6);
        let arc = kurbo::Arc::new(
            kurbo::Point::new(center.x, center.y),
            kurbo::Vec2::new(rx, ry),
            0.0,
            std::f64::consts::TAU,
            0.0,
        );
        self.edit(|path| path.extend(arc.path_elements(tolerance)));
        // kurbo leaves the ellipse's contour open; a standalone shape is closed.
        self.close();
    }

    /// Adds an arc on the oval inscribed in `rect`, starting at `start_angle` and sweeping by
    /// `sweep_angle` (both in radians).
    ///
    /// # Contour joining
    ///
    /// Unlike an arc primitive that always starts a **new** contour (as Skia's `addArc` does),
    /// this joins an open contour with a line from the pen to the arc's start, so a shape built
    /// from edges and corner arcs ([`Self::from_rrect`]) is one continuous contour instead of
    /// four open pieces, each of which would be filled with a chord across its corner. With no
    /// contour open the arc starts its own. A caller wanting a fresh contour calls
    /// [`Self::move_to`] to the arc's start first.
    pub fn add_arc(&mut self, rect: Rect<f64>, start_angle: f64, sweep_angle: f64) {
        if !rect.is_finite()
            || !rect.width().is_finite()
            || !rect.height().is_finite()
            || !start_angle.is_finite()
            || !sweep_angle.is_finite()
        {
            self.edit(|path| path.move_to((f64::NAN, f64::NAN)));
            return;
        }
        let rx = rect.width() * 0.5;
        let ry = rect.height() * 0.5;
        let tau = std::f64::consts::TAU;
        let sweep_angle = sweep_angle.clamp(-tau, tau);
        let center = rect.center();
        let arc = kurbo::Arc::new(
            kurbo::Point::new(center.x, center.y),
            kurbo::Vec2::new(rx, ry),
            start_angle,
            sweep_angle,
            0.0,
        );
        let start = arc.center
            + kurbo::Vec2::new(
                arc.radii.x * start_angle.cos(),
                arc.radii.y * start_angle.sin(),
            );
        if self.contour_open() {
            if self.pen() != start {
                self.edit(|path| path.line_to(start));
            }
        } else {
            self.edit(|path| path.move_to(start));
        }
        let tolerance = CURVE_TOLERANCE.max(rx.abs().max(ry.abs()) * 1e-6);
        self.edit(|path| path.extend(arc.append_iter(tolerance)));
    }

    /// The path's elements in order.
    pub fn commands(&self) -> impl ExactSizeIterator<Item = PathCommand> + '_ {
        self.geometry()
            .elements()
            .iter()
            .map(|element| match *element {
                PathEl::MoveTo(p) => PathCommand::MoveTo(from_kurbo(p)),
                PathEl::LineTo(p) => PathCommand::LineTo(from_kurbo(p)),
                PathEl::QuadTo(c, p) => PathCommand::QuadraticTo(from_kurbo(c), from_kurbo(p)),
                PathEl::CurveTo(c1, c2, p) => {
                    PathCommand::CubicTo(from_kurbo(c1), from_kurbo(c2), from_kurbo(p))
                }
                PathEl::ClosePath => PathCommand::Close,
            })
    }

    /// Whether `self` and `other` share one geometry buffer: true for a clone of a path
    /// whose curves are built, until either side is edited. A path whose curves are not
    /// built yet shares nothing; a clone of it builds its own when read.
    #[must_use]
    pub fn shares_commands_with(&self, other: &Self) -> bool {
        match (self.curves.get(), other.curves.get()) {
            (Some(mine), Some(theirs)) => Arc::ptr_eq(mine, theirs),
            _ => false,
        }
    }

    /// Process-local identity of the shared curve buffer once built, for O(1)
    /// cache keying while a clone of the path keeps that buffer alive.
    #[must_use]
    pub fn commands_ptr(&self) -> Option<usize> {
        self.curves.get().map(|arc| Arc::as_ptr(arc) as usize)
    }

    /// Whether `self` and `other` are known to be equal without building or
    /// walking either one's curves: they share their curves, or neither has
    /// built them and both name the same constructor shape. `false` says
    /// nothing; [`PartialEq`] answers the full question.
    pub(crate) fn known_equal(&self, other: &Self) -> bool {
        let same_geometry = self.shares_commands_with(other)
            || (self.hint != ShapeHint::None && self.same_construction(other));
        same_geometry && self.fill_type == other.fill_type && self.finite == other.finite
    }

    /// Whether neither path has built its curves and both would build them from one hint
    /// at one offset: equal curves, known without building either.
    fn same_construction(&self, other: &Self) -> bool {
        let unbuilt = |path: &Self| path.curves.get().is_none();
        unbuilt(self) && unbuilt(other) && self.hint == other.hint && self.offset == other.offset
    }

    /// Returns `true` if the path has no elements.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        match self.curves.get() {
            Some(geometry) => geometry.elements().is_empty(),
            None => self.hint == ShapeHint::None,
        }
    }

    /// Removes every element. The fill type is kept.
    pub fn reset(&mut self) {
        self.edit(|path| path.truncate(0));
    }

    /// The path's tight bounding box. `Rect::ZERO` for an empty path.
    ///
    /// A rounded rectangle whose curves are not built yet reports its box without building
    /// them, widened by the curve tolerance, so the box always holds the curves built later.
    #[must_use]
    pub fn compute_bounds(&self) -> Rect<f64> {
        if self.is_empty() {
            return Rect::ZERO;
        }
        let Some(geometry) = self.curves.get() else {
            return self.shape().bounds();
        };
        let bounds = geometry.bounding_box();
        Rect::from_ltrb(bounds.x0, bounds.y0, bounds.x1, bounds.y1)
    }

    /// A copy of this path moved by `offset`.
    #[must_use]
    pub fn translate(&self, offset: Offset<f64>) -> Self {
        let shape = self.shape().translate(offset);
        // An edit drops the hint, so built curves under a hint are still the hint's own and
        // the copy may leave them unbuilt; built curves without one are an edited path's.
        let unedited = self.curves.get().is_none() || !matches!(self.hint, ShapeHint::None);
        if unedited && self.offset == Offset::ZERO && shape.may_defer() {
            // Still the constructor's shape: the move is recorded, and the curves built when
            // read are this shape's curves moved, as below.
            return Self {
                curves: OnceLock::new(),
                hint: self.hint,
                offset,
                fill_type: self.fill_type,
                finite: true,
            };
        }
        let mut path = self.geometry().clone();
        path.apply_affine(Affine::translate((offset.dx, offset.dy)));
        Self {
            finite: elements_are_finite(path.elements()),
            curves: OnceLock::from(Arc::new(path)),
            hint: shape,
            offset: Offset::ZERO,
            fill_type: self.fill_type,
        }
    }

    /// A path with this geometry and fill type and no shape hint.
    fn derived(&self, geometry: kurbo::BezPath) -> Self {
        Self::from_bezpath_internal(geometry, self.fill_type)
    }

    pub(super) fn from_bezpath_internal(geometry: kurbo::BezPath, fill_type: PathFillType) -> Self {
        Self {
            finite: elements_are_finite(geometry.elements()),
            curves: OnceLock::from(Arc::new(geometry)),
            hint: ShapeHint::None,
            offset: Offset::ZERO,
            fill_type,
        }
    }

    /// Build a [`PathMeasure`] table for arc-length queries (`position_and_tangent_at`, `extract`).
    #[must_use]
    pub fn measure(&self) -> PathMeasure {
        PathMeasure::new(self)
    }

    /// Combine `self` and `other` with boolean set operation `op`, returning `None` if either
    /// path contains non-finite coordinates.
    #[must_use]
    pub fn op(&self, other: &Self, op: PathOp) -> Option<Self> {
        ops::compute_path_op(self, other, op)
    }

    /// The path's segments in order.
    ///
    /// A closed contour contributes its closing line, so the segments trace exactly what a
    /// stroke draws.
    fn segments(&self) -> Vec<Segment> {
        let mut segments: Vec<Segment> = Vec::new();
        let mut contour_start = kurbo::Point::ZERO;
        let mut pen = kurbo::Point::ZERO;
        let mut new_contour = true;
        for element in self.geometry().elements() {
            let (curve, closing) = match *element {
                PathEl::MoveTo(p) => {
                    contour_start = p;
                    pen = p;
                    new_contour = true;
                    continue;
                }
                PathEl::LineTo(p) => (kurbo::PathSeg::Line(kurbo::Line::new(pen, p)), false),
                PathEl::QuadTo(c, p) => {
                    (kurbo::PathSeg::Quad(kurbo::QuadBez::new(pen, c, p)), false)
                }
                PathEl::CurveTo(c1, c2, p) => (
                    kurbo::PathSeg::Cubic(kurbo::CubicBez::new(pen, c1, c2, p)),
                    false,
                ),
                PathEl::ClosePath => {
                    let line = kurbo::Line::new(pen, contour_start);
                    pen = contour_start;
                    if line.p0 == line.p1 {
                        // No closing edge to trace: the contour's last drawn segment ends it.
                        if !new_contour && let Some(last) = segments.last_mut() {
                            last.ends_closed_contour = true;
                        }
                        continue;
                    }
                    (kurbo::PathSeg::Line(line), true)
                }
            };
            pen = curve.end();
            segments.push(Segment {
                curve,
                starts_contour: new_contour,
                closing,
                ends_closed_contour: closing,
            });
            new_contour = false;
        }
        segments
    }

    /// The length of every contour together, in logical pixels: what a stroke traces,
    /// closing lines included. Curves are measured to within a thousandth of a logical pixel; a
    /// segment with coordinates beyond `1e100` is measured to a thousandth of its own size.
    ///
    /// `0.0` for an empty path, and for one whose geometry is not finite.
    #[must_use]
    pub fn length(&self) -> f64 {
        // A non-finite point that traces no segment (a bare `MoveTo`) still poisons the path.
        if !self.is_finite() {
            return 0.0;
        }
        let length: f64 = self
            .segments()
            .iter()
            .map(|segment| segment_length(segment.curve))
            .sum();
        if length.is_finite() { length } else { 0.0 }
    }

    /// The part of this path between the fractions `start` and `end` of its
    /// [`length`](Self::length), as a stroke would trace it.
    ///
    /// Both fractions are clamped to `[0, 1]`. With `start > end` the trim wraps through the
    /// path's start: it keeps `[start, 1]` and then `[0, end]`, the way an animated offset
    /// moves a trimmed window past the end of a closed shape. Every contour piece the window
    /// covers becomes a contour of its own. A closed contour the window covers whole, in one
    /// piece, keeps its `Close`, so a stroke joins its seam instead of capping two ends; a
    /// partial piece stays open.
    ///
    /// Equal fractions, a non-finite fraction, and a path of no (or non-finite) length give
    /// an empty path. `trim(0.0, 1.0)` is the path itself. The fill type is kept.
    #[must_use]
    pub fn trim(&self, start: f64, end: f64) -> Self {
        if !start.is_finite() || !end.is_finite() {
            return Self::with_fill_type(self.fill_type);
        }
        let (start, end) = (start.clamp(0.0, 1.0), end.clamp(0.0, 1.0));
        let total = self.length();
        if start <= 0.0 && end >= 1.0 && total > 0.0 {
            return self.clone();
        }
        if total <= 0.0 || start == end {
            return Self::with_fill_type(self.fill_type);
        }
        let windows = if start < end {
            vec![(start * total, end * total)]
        } else {
            vec![(start * total, total), (0.0, end * total)]
        };

        let segments: Vec<(Segment, LocalSegment, f64)> = self
            .segments()
            .into_iter()
            .map(|segment| {
                let local = LocalSegment::new(segment.curve);
                let length = local.length();
                (segment, local, length)
            })
            .collect();
        let mut trimmed = kurbo::BezPath::new();
        for (from, to) in windows {
            // The end of the piece most recently appended in this window, while the next
            // segment would continue it without a gap.
            let mut joined: Option<kurbo::Point> = None;
            // Whether that piece began at its contour's start, so reaching the end of a
            // closed contour means it covered the contour whole.
            let mut from_contour_start = false;
            // A contour whose first edges have no length starts at its first edge that does.
            let mut pending_start = false;
            let mut cursor = 0.0;
            for (segment, local, length) in &segments {
                let starts_contour = segment.starts_contour || pending_start;
                let (seg_from, seg_to) = (cursor, cursor + length);
                cursor = seg_to;
                if *length <= 0.0 {
                    // A zero-length edge that ends a closed contour still closes a piece that
                    // ran unbroken from the contour's start.
                    // A zero-length contour of its own closes nothing that came before it.
                    if !segment.starts_contour
                        && segment.ends_closed_contour
                        && from_contour_start
                        && joined.is_some()
                    {
                        trimmed.close_path();
                        joined = None;
                    }
                    pending_start = starts_contour;
                    if segment.starts_contour {
                        joined = None;
                    }
                    continue;
                }
                pending_start = false;
                let (lo, hi) = (from.max(seg_from), to.min(seg_to));
                if hi <= lo {
                    if starts_contour || hi < lo {
                        joined = None;
                    }
                    continue;
                }
                let t0 = if lo <= seg_from {
                    0.0
                } else {
                    local.param_at(lo - seg_from)
                };
                let t1 = if hi >= seg_to {
                    1.0
                } else {
                    local.param_at(hi - seg_from)
                };
                let piece = local.subsegment(t0, t1);
                let continues = !starts_contour && t0 == 0.0 && joined == Some(piece.start());
                if !continues {
                    trimmed.move_to(piece.start());
                    from_contour_start = starts_contour && t0 == 0.0;
                }
                let whole = from_contour_start && segment.ends_closed_contour && t1 == 1.0;
                if !(whole && segment.closing) {
                    trimmed.push(piece.as_path_el());
                }
                if whole {
                    trimmed.close_path();
                    joined = None;
                } else {
                    joined = (t1 == 1.0).then(|| piece.end());
                }
            }
        }
        // Subdivision can still lose a representable sub-curve to rounding; never publish it.
        let path = self.derived(trimmed);
        if path.is_finite() {
            path
        } else {
            Self::with_fill_type(self.fill_type)
        }
    }

    /// This path mapped through the 2D affine part of `matrix`, or `None` when the matrix
    /// is not finite or projects with perspective.
    ///
    /// Curves stay curves: an affine map of a Bézier's control points is exactly the map of
    /// the curve. Perspective is refused because projecting the control points of a curve
    /// does not project the curve. The fill type is kept; the shape hint is not.
    #[must_use]
    pub fn transform(&self, matrix: &flui_foundation::geometry::Matrix4) -> Option<Self> {
        let m = &matrix.m;
        if m.iter().any(|value| !value.is_finite()) || m[3] != 0.0 || m[7] != 0.0 || m[15] == 0.0 {
            return None;
        }
        let w = m[15];
        // Divide each mapped coordinate once, after its homogeneous numerator, so a tiny `w`
        // does not overflow the coefficients when the image is representable. A numerator
        // that overflows on its own falls back to the pre-divided coefficients.
        // Terms that overflow on their own but cancel (`1e308·2 − 1e308·2`) are retried with
        // every term scaled to unit size, so a representable image is never lost to an
        // intermediate infinity.
        // A nonzero product that underflows below the normal range loses precision even though
        // the quotient may be representable (`MIN_POSITIVE · MIN_POSITIVE / MIN_POSITIVE`).
        let underflows = |k: f64, p: f64| k != 0.0 && p != 0.0 && (k * p).abs() < f64::MIN_POSITIVE;
        // Prefer a nonzero finite result: an evaluation that underflowed to zero must not hide
        // a representable one.
        let nonzero = |value: f64| value.is_finite() && value != 0.0;
        // `(kx·px + ky·py) / w`, the linear part alone, through the corrective forms.
        let linear = |kx: f64, px: f64, ky: f64, py: f64| {
            let exact = !underflows(kx, px) && !underflows(ky, py);
            let direct = (kx * px + ky * py) / w;
            if direct.is_finite() && exact {
                return direct;
            }
            let pre_divided = (kx / w) * px + (ky / w) * py;
            if pre_divided.is_finite() && exact {
                return pre_divided;
            }
            let coefficients = kx.abs().max(ky.abs());
            if coefficients == 0.0 {
                return 0.0;
            }
            let point = px.abs().max(py.abs()).max(1.0);
            let unit = (kx / coefficients) * (px / point) + (ky / coefficients) * (py / point);
            let scaled = unit * (coefficients / w) * point;
            let reordered = unit * point / w * coefficients;
            if nonzero(scaled) {
                scaled
            } else if nonzero(reordered) {
                reordered
            } else if nonzero(direct) {
                direct
            } else if scaled.is_finite() {
                scaled
            } else if reordered.is_finite() {
                reordered
            } else {
                direct
            }
        };
        let coordinate = |kx: f64, ky: f64, k0: f64, px: f64, py: f64| {
            // A term whose point component is zero contributes exactly zero: drop its
            // coefficient so it neither forms `∞ · 0` nor sets the normalization scale.
            let kx = if px == 0.0 { 0.0 } else { kx };
            let ky = if py == 0.0 { 0.0 } else { ky };
            let mapped = compensated_sum([kx * px, ky * py, k0]) / w;
            if mapped.is_finite() && !underflows(kx, px) && !underflows(ky, py) {
                return mapped;
            }
            // The offset is kept apart from the linear part, so products that cancel (`MAX·2 −
            // MAX·2`) do not drag a small offset into the same normalization and lose it.
            let separated = linear(kx, px, ky, py) + k0 / w;
            // All three terms normalized together catch an offset that cancels an overflowing
            // linear term (`MAX·2 − MAX`), which the separated form cannot.
            let together = {
                let coefficients = kx.abs().max(ky.abs()).max(k0.abs());
                let point = px.abs().max(py.abs()).max(1.0);
                if coefficients == 0.0 {
                    0.0
                } else {
                    let unit = (kx / coefficients) * (px / point)
                        + (ky / coefficients) * (py / point)
                        + (k0 / coefficients) / point;
                    let scaled = unit * (coefficients / w) * point;
                    if scaled.is_finite() {
                        scaled
                    } else {
                        unit * point / w * coefficients
                    }
                }
            };
            // When the parts overflow against each other, a finite direct quotient is still a
            // representable answer.
            [separated, together, mapped]
                .into_iter()
                .find(|value| nonzero(*value))
                .or_else(|| {
                    [separated, together, mapped]
                        .into_iter()
                        .find(|value| value.is_finite())
                })
                .unwrap_or(mapped)
        };
        let map = |p: kurbo::Point| {
            kurbo::Point::new(
                coordinate(m[0], m[4], m[12], p.x, p.y),
                coordinate(m[1], m[5], m[13], p.x, p.y),
            )
        };
        let mut geometry = kurbo::BezPath::new();
        for &element in self.geometry().elements() {
            geometry.push(match element {
                PathEl::MoveTo(p) => PathEl::MoveTo(map(p)),
                PathEl::LineTo(p) => PathEl::LineTo(map(p)),
                PathEl::QuadTo(c, p) => PathEl::QuadTo(map(c), map(p)),
                PathEl::CurveTo(c1, c2, p) => PathEl::CurveTo(map(c1), map(c2), map(p)),
                PathEl::ClosePath => PathEl::ClosePath,
            });
        }
        let path = self.derived(geometry);
        path.is_finite().then_some(path)
    }

    /// The path between `a` (`t = 0`) and `b` (`t = 1`), point by point, or `None` when the
    /// two are not compatible.
    ///
    /// Compatible paths have the same fill type and the same sequence of element kinds, so
    /// each point of one has a partner in the other: a morph between two hand-matched
    /// shapes. `t` may overshoot `[0, 1]` (a springy curve does); a coordinate both paths
    /// share stays put however far `t` overshoots, and a result that is still not finite, or
    /// a non-finite `t`, gives `None`. The ends are exact: `t = 0` is `a` itself and `t = 1`
    /// is `b` itself, shape hint included, so a rounded rectangle keeps its analytic route.
    #[must_use]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Option<Self> {
        if !t.is_finite() || a.fill_type != b.fill_type {
            return None;
        }
        let (from, to) = (a.geometry().elements(), b.geometry().elements());
        if from.len() != to.len() {
            return None;
        }
        // Equal coordinates need no arithmetic, so overshoot cannot overflow them. Otherwise
        // the weighted sum keeps both ends exact; when its products overflow although the
        // result is representable, the difference form and then the weighted sum on operands
        // scaled to unit size are tried before giving up.
        let mix1 = |x0: f64, x1: f64| {
            if x0 == x1 {
                return x0;
            }
            // Inside [0, 1] the weighted sum is the accurate form; for an overshoot the
            // difference form is, because `1 − t` rounds once t is large.
            let weighted = x0 * (1.0 - t) + x1 * t;
            let difference = x0 + (x1 - x0) * t;
            let (first, second) = if (0.0..=1.0).contains(&t) {
                (weighted, difference)
            } else {
                (difference, weighted)
            };
            if first.is_finite() {
                return first;
            }
            if second.is_finite() {
                return second;
            }
            let scale = x0.abs().max(x1.abs());
            ((x0 / scale) * (1.0 - t) + (x1 / scale) * t) * scale
        };
        let mix = |p0: kurbo::Point, p1: kurbo::Point| {
            kurbo::Point::new(mix1(p0.x, p1.x), mix1(p0.y, p1.y))
        };
        let mut geometry = kurbo::BezPath::new();
        for (&e0, &e1) in from.iter().zip(to) {
            geometry.push(match (e0, e1) {
                (PathEl::MoveTo(p0), PathEl::MoveTo(p1)) => PathEl::MoveTo(mix(p0, p1)),
                (PathEl::LineTo(p0), PathEl::LineTo(p1)) => PathEl::LineTo(mix(p0, p1)),
                (PathEl::QuadTo(c0, p0), PathEl::QuadTo(c1, p1)) => {
                    PathEl::QuadTo(mix(c0, c1), mix(p0, p1))
                }
                (PathEl::CurveTo(a0, b0, p0), PathEl::CurveTo(a1, b1, p1)) => {
                    PathEl::CurveTo(mix(a0, a1), mix(b0, b1), mix(p0, p1))
                }
                (PathEl::ClosePath, PathEl::ClosePath) => PathEl::ClosePath,
                _ => return None,
            });
        }
        // Compatibility is established; the ends are the inputs themselves.
        // A non-finite input is refused at its own end too.
        if t == 0.0 {
            return a.is_finite().then(|| a.clone());
        }
        if t == 1.0 {
            return b.is_finite().then(|| b.clone());
        }
        let path = a.derived(geometry);
        path.is_finite().then_some(path)
    }

    /// Whether every point of the geometry is finite: a flag every edit keeps current, so
    /// asking costs nothing.
    #[must_use]
    #[inline]
    pub(crate) fn is_finite(&self) -> bool {
        self.finite
    }
}

/// Subdivide rational quadratic `(p0, p1, p2, weight)` into ordinary quadratics within `CURVE_TOLERANCE`.
fn append_conic(
    path: &mut kurbo::BezPath,
    p0: kurbo::Point,
    p1: kurbo::Point,
    p2: kurbo::Point,
    weight: f64,
    depth: u8,
) {
    if !weight.is_finite()
        || !p0.x.is_finite()
        || !p0.y.is_finite()
        || !p1.x.is_finite()
        || !p1.y.is_finite()
        || !p2.x.is_finite()
        || !p2.y.is_finite()
    {
        path.line_to((f64::NAN, f64::NAN));
        return;
    }
    if weight <= 0.0 {
        path.line_to(p2);
        return;
    }
    if (weight - 1.0).abs() <= 1e-9 {
        path.quad_to(p1, p2);
        return;
    }

    let inv_denom = 1.0 / (1.0 + weight);
    let p_frac = inv_denom;
    let w_frac = weight * inv_denom;
    let chord_mid = kurbo::Point::new(f64::midpoint(p0.x, p2.x), f64::midpoint(p0.y, p2.y));
    let mid = kurbo::Point::new(
        chord_mid.x * p_frac + p1.x * w_frac,
        chord_mid.y * p_frac + p1.y * w_frac,
    );
    let dx = p0.x - 2.0 * p1.x + p2.x;
    let dy = p0.y - 2.0 * p1.y + p2.y;
    let err = ((weight - 1.0).abs() * 0.125 * inv_denom) * dx.hypot(dy);
    if err <= CURVE_TOLERANCE || depth >= 8 {
        let q_ctrl = kurbo::Point::new(2.0 * mid.x - chord_mid.x, 2.0 * mid.y - chord_mid.y);
        path.quad_to(q_ctrl, p2);
        return;
    }

    let sub_weight = f64::midpoint(1.0, weight).sqrt();
    let left_ctrl = kurbo::Point::new(p0.x * p_frac + p1.x * w_frac, p0.y * p_frac + p1.y * w_frac);
    let right_ctrl =
        kurbo::Point::new(p1.x * w_frac + p2.x * p_frac, p1.y * w_frac + p2.y * p_frac);
    append_conic(path, p0, left_ctrl, mid, sub_weight, depth + 1);
    append_conic(path, mid, right_ctrl, p2, sub_weight, depth + 1);
}

/// The corners of `rrect`, clockwise from the top left.
fn rrect_corners(rrect: &RRect) -> [Radius<f64>; 4] {
    [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ]
}

/// The corners of `shape`, clockwise from the top left.
fn rsuperellipse_corners(shape: &RSuperellipse) -> [Radius<f64>; 4] {
    [
        shape.tl_radius(),
        shape.tr_radius(),
        shape.br_radius(),
        shape.bl_radius(),
    ]
}

/// Whether a rounded shape has an outline: a box and corners with a value that is not finite
/// have none.
fn has_outline(rect: Rect<f64>, corners: [Radius<f64>; 4]) -> bool {
    rect.is_finite()
        && corners
            .into_iter()
            .all(|corner| corner.x.is_finite() && corner.y.is_finite())
}

/// Whether every point of `elements` is finite.
fn elements_are_finite(elements: &[PathEl]) -> bool {
    elements.iter().all(|element| {
        let points: &[kurbo::Point] = match element {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => std::slice::from_ref(p),
            PathEl::QuadTo(c, p) => &[*c, *p],
            PathEl::CurveTo(c1, c2, p) => &[*c1, *c2, *p],
            PathEl::ClosePath => &[],
        };
        points.iter().all(|p| p.x.is_finite() && p.y.is_finite())
    })
}

impl Default for Path {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// The serialized form of a [`Path`]: its elements, fill type, the shape its constructor
/// made and how far that shape was moved since (zero when absent, as from a writer that
/// predates it).
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
struct PathRepr {
    commands: Vec<PathCommand>,
    fill_type: PathFillType,
    hint: ShapeHint,
    #[serde(default)]
    offset: Offset<f64>,
}

#[cfg(feature = "serde")]
impl From<Path> for PathRepr {
    fn from(path: Path) -> Self {
        Self {
            commands: path.commands().collect::<Vec<PathCommand>>(),
            fill_type: path.fill_type,
            hint: path.hint,
            offset: path.offset,
        }
    }
}

/// Deserialization replays the elements through the public builders, so input no builder
/// could have produced — a contour that starts without a `MoveTo`, a `Close` with no open
/// contour — is normalized the way the builders normalize it instead of reaching kurbo's
/// `BezPath` invariants. A path the builders made replays to the same elements.
#[cfg(feature = "serde")]
impl From<PathRepr> for Path {
    fn from(repr: PathRepr) -> Self {
        let mut path = Self::with_fill_type(repr.fill_type);
        for command in repr.commands {
            match command {
                PathCommand::MoveTo(p) => path.move_to(p),
                PathCommand::LineTo(p) => path.line_to(p),
                PathCommand::QuadraticTo(c, p) => path.quadratic_bezier_to(c, p),
                PathCommand::CubicTo(c1, c2, p) => path.cubic_to(c1, c2, p),
                PathCommand::Close => path.close(),
            }
        }
        // A hint may select a different renderer, so only retain it when its constructor,
        // moved by the offset the serialized path still had pending, reproduces the
        // submitted elements exactly. A path whose move was already applied to built curves
        // carries them rounded in other steps, and its hint is dropped: the geometry is kept.
        let hinted = match repr.hint {
            ShapeHint::None => None,
            ShapeHint::Rect(rect) => Some(Self::rectangle(rect)),
            ShapeHint::Oval(rect) => Some(Self::oval(rect)),
            ShapeHint::RRect(rrect) => Some(Self::from_rrect(rrect)),
            ShapeHint::RSuperellipse(rse) => Some(Self::from_rsuperellipse(rse)),
        };
        let hinted = hinted.map(|hinted| hinted.translate(repr.offset));
        if let Some(hinted) = hinted
            && path.geometry() == hinted.geometry()
        {
            path.hint = hinted.shape();
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::geometry::Point;

    /// The command shape a circular Material surface (`CircleBorder`, and
    /// `from_rrect` for a fully-rounded box) actually produces: four
    /// quadrant arcs over the same bounding rect, each preceded by a
    /// degenerate `LineTo` to the arc's start.
    fn quadrant_arc_circle(diameter: f64) -> Path {
        use core::f64::consts::FRAC_PI_2;
        let rect = Rect::from_xywh(0.0, 0.0, diameter, diameter);
        let mid = diameter / 2.0;
        let end = diameter;

        let mut path = Path::new();
        path.move_to(Point::new(mid, 0.0));
        path.line_to(Point::new(mid, 0.0));
        path.add_arc(rect, -FRAC_PI_2, FRAC_PI_2);
        path.line_to(Point::new(end, mid));
        path.add_arc(rect, 0.0, FRAC_PI_2);
        path.line_to(Point::new(mid, end));
        path.add_arc(rect, FRAC_PI_2, FRAC_PI_2);
        path.line_to(Point::new(0.0, mid));
        path.add_arc(rect, core::f64::consts::PI, FRAC_PI_2);
        path.close();
        path
    }

    /// A circle assembled from quadrant arcs must contain the whole disc,
    /// not just the diamond through the arc endpoints.
    ///
    /// `(9, 9)` on a 40px circle is the case that matters in practice: it is
    /// 15.6px from the centre so it is comfortably inside the 20px radius,
    /// but `|9-20| + |9-20| = 22 > 20` puts it outside the inscribed
    /// diamond. Skipping the arcs left exactly that diamond — roughly 64% of
    /// the disc — so the corner of every circular `IconButton` stopped
    /// hit-testing.
    #[test]
    fn a_circle_built_from_quadrant_arcs_contains_its_whole_disc() {
        for fill_type in [PathFillType::NonZero, PathFillType::EvenOdd] {
            let mut path = quadrant_arc_circle(40.0);
            path.set_fill_type(fill_type);

            assert!(
                path.contains(Point::new(9.0, 9.0)),
                "{fill_type:?}: (9,9) is 15.6px from the centre of a 20px \
                 radius, inside the disc but outside the endpoint diamond"
            );
            assert!(
                path.contains(Point::new(20.0, 20.0)),
                "{fill_type:?}: the centre is inside"
            );
            assert!(
                path.contains(Point::new(38.0, 20.0)),
                "{fill_type:?}: a point just inside the right extreme"
            );
        }
    }

    /// A clip moved by a scroll is compared with last frame's clip in the scene patch: the
    /// shapes differ, so the answer is known without building either path's arcs.
    #[test]
    fn shapes_in_different_places_are_unequal_without_building_either() {
        let rrect = RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 80.0, 40.0), 8.0);
        let last_frame = Path::from_rrect(rrect).translate(Offset::new(0.0, 12.0));
        let this_frame = Path::from_rrect(rrect).translate(Offset::new(0.0, 20.0));

        assert_ne!(last_frame, this_frame);
        assert_ne!(Path::from_rrect(rrect), this_frame);
        assert!(
            last_frame.curves.get().is_none() && this_frame.curves.get().is_none(),
            "comparing two different shapes built their curves"
        );

        // Equal shapes still compare by their curves once one is built.
        let built = Path::from_rrect(rrect).translate(Offset::new(0.0, 20.0));
        let _ = built.commands().len();
        assert_eq!(built, this_frame);
    }

    #[test]
    fn conic_quadrant_circle_and_path_measure_and_boolean_ops_are_exact() {
        // 1. Unit circle of radius 100 built from 4 rational quadratic conics (`w = sqrt(2)/2`).
        let r = 100.0;
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let mut conic_circle = Path::new();
        conic_circle.move_to(Point::new(r, 0.0));
        conic_circle.conic_to(Point::new(r, r), Point::new(0.0, r), w);
        conic_circle.conic_to(Point::new(-r, r), Point::new(-r, 0.0), w);
        conic_circle.conic_to(Point::new(-r, -r), Point::new(0.0, -r), w);
        conic_circle.conic_to(Point::new(r, -r), Point::new(r, 0.0), w);
        conic_circle.close();

        let measure = conic_circle.measure();
        let circumference = std::f64::consts::TAU * r;
        assert!(
            (measure.total_length() - circumference).abs() < 0.05,
            "conic circle circumference: got {}, expected {circumference}",
            measure.total_length()
        );
        let (pos_quarter, tan_quarter) = measure
            .position_and_tangent_at(circumference * 0.25)
            .expect("quarter arc query");
        assert!(
            pos_quarter.x.abs() < 0.1 && (pos_quarter.y - r).abs() < 0.1,
            "quarter circle position: {pos_quarter:?}"
        );
        assert!(
            (tan_quarter.x + 1.0).abs() < 0.02 && tan_quarter.y.abs() < 0.02,
            "quarter circle tangent (-1, 0): {tan_quarter:?}"
        );

        let half_arc = measure.extract(0.0, circumference * 0.5);
        assert!(
            (half_arc.length() - circumference * 0.5).abs() < 0.05,
            "extracted half-circle length: {}",
            half_arc.length()
        );

        // 2. Hit-testing NonZero vs EvenOdd on concentric same-winding squares.
        let mut concentric = Path::new();
        concentric.add_rect(Rect::from_xywh(0.0, 0.0, 100.0, 100.0));
        concentric.add_rect(Rect::from_xywh(25.0, 25.0, 50.0, 50.0));
        assert!(concentric.hit_test(Point::new(50.0, 50.0), PathFillType::NonZero));
        assert!(!concentric.hit_test(Point::new(50.0, 50.0), PathFillType::EvenOdd));
        assert!(concentric.hit_test(Point::new(10.0, 50.0), PathFillType::EvenOdd));

        // 3. Boolean PathOps: Union, Intersect, Difference (overlapping + donut hole), Xor.
        let rect_a = Path::rectangle(Rect::from_xywh(0.0, 0.0, 60.0, 60.0));
        let rect_b = Path::rectangle(Rect::from_xywh(30.0, 30.0, 60.0, 60.0));

        let union = rect_a.op(&rect_b, PathOp::Union).expect("union");
        assert!(union.contains(Point::new(10.0, 10.0)));
        assert!(union.contains(Point::new(45.0, 45.0)));
        assert!(union.contains(Point::new(80.0, 80.0)));
        assert!(!union.contains(Point::new(80.0, 10.0)));

        let inter = rect_a.op(&rect_b, PathOp::Intersect).expect("intersect");
        assert!(!inter.contains(Point::new(10.0, 10.0)));
        assert!(inter.contains(Point::new(45.0, 45.0)));
        assert!(!inter.contains(Point::new(80.0, 80.0)));

        let xor = rect_a.op(&rect_b, PathOp::Xor).expect("xor");
        assert!(xor.contains(Point::new(10.0, 10.0)));
        assert!(!xor.contains(Point::new(45.0, 45.0)));
        assert!(xor.contains(Point::new(80.0, 80.0)));

        // Disconnected concentric Difference (donut with hole).
        let outer = Path::rectangle(Rect::from_xywh(0.0, 0.0, 100.0, 100.0));
        let inner = Path::oval(Rect::from_xywh(25.0, 25.0, 50.0, 50.0));
        let donut = outer.op(&inner, PathOp::Difference).expect("donut");
        assert!(
            donut.contains(Point::new(10.0, 50.0)),
            "donut ring is inside"
        );
        assert!(
            !donut.contains(Point::new(50.0, 50.0)),
            "donut center hole is outside"
        );
    }

    #[test]
    fn negative_and_non_finite_corners_clean_or_preserve_non_finiteness() {
        let box_rect = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
        // Negative corner `TL = (-30, -30)` with `TR = BR = BL = (20, 20)` must
        // clean to sharp `TL = 0` before fitting rather than producing a negative fit factor.
        let neg_rse = RSuperellipse::from_rect_and_corners(
            box_rect,
            flui_foundation::geometry::Radius::circular(-30.0),
            flui_foundation::geometry::Radius::circular(20.0),
            flui_foundation::geometry::Radius::circular(20.0),
            flui_foundation::geometry::Radius::circular(20.0),
        );
        let neg_path = Path::from_rsuperellipse(neg_rse);
        assert!(neg_path.is_finite());
        for cmd in neg_path.commands() {
            let pts: &[Point<f64>] = match &cmd {
                PathCommand::MoveTo(p) | PathCommand::LineTo(p) => std::slice::from_ref(p),
                PathCommand::QuadraticTo(c, p) => &[*c, *p],
                PathCommand::CubicTo(c1, c2, p) => &[*c1, *c2, *p],
                PathCommand::Close => &[],
            };
            for pt in pts {
                assert!(
                    pt.x >= -1e-6 && pt.x <= 100.0 + 1e-6 && pt.y >= -1e-6 && pt.y <= 100.0 + 1e-6,
                    "negative corner radius produced out-of-bounds contour point: {pt:?}"
                );
            }
        }

        // Non-finite corner radius (`NaN`) must keep the generated Path non-finite.
        let nan_rrect = RRect::from_rect_and_corners(
            box_rect,
            flui_foundation::geometry::Radius::new(f64::NAN, 10.0),
            flui_foundation::geometry::Radius::circular(10.0),
            flui_foundation::geometry::Radius::circular(10.0),
            flui_foundation::geometry::Radius::circular(10.0),
        );
        assert!(!Path::from_rrect(nan_rrect).is_finite());

        let nan_rse = RSuperellipse::from_rect_and_corners(
            box_rect,
            flui_foundation::geometry::Radius::new(f64::NAN, 10.0),
            flui_foundation::geometry::Radius::circular(10.0),
            flui_foundation::geometry::Radius::circular(10.0),
            flui_foundation::geometry::Radius::circular(10.0),
        );
        assert!(!Path::from_rsuperellipse(nan_rse).is_finite());
    }

    #[test]
    fn add_arc_bounds_sweep_and_rejects_non_finite_inputs() {
        let rect = Rect::from_xywh(0.0, 0.0, 40.0, 40.0);

        let mut huge = Path::new();
        huge.add_arc(rect, 0.0, 1e12);
        assert!(huge.is_finite());
        assert!(
            huge.commands().len() <= 16,
            "clamped sweep must emit a bounded number of curves, got {}",
            huge.commands().len()
        );

        let mut neg_huge = Path::new();
        neg_huge.add_arc(rect, 0.0, -1e12);
        assert!(neg_huge.is_finite());
        assert!(neg_huge.commands().len() <= 16);

        let mut inf_sweep = Path::new();
        inf_sweep.add_arc(rect, 0.0, f64::INFINITY);
        assert!(!inf_sweep.is_finite());

        let mut nan_start = Path::new();
        nan_start.add_arc(rect, f64::NAN, 1.0);
        assert!(!nan_start.is_finite());

        let mut huge_rect = Path::new();
        huge_rect.add_arc(Rect::from_ltrb(-1e308, 0.0, 1e308, 10.0), 0.0, 1.0);
        assert!(!huge_rect.is_finite());

        let mut giant_finite_arc = Path::new();
        giant_finite_arc.add_arc(Rect::from_xywh(0.0, 0.0, 1e60, 1e60), 0.0, 1.0);
        assert!(giant_finite_arc.is_finite());
        assert!(giant_finite_arc.commands().len() <= 16);

        let mut giant_oval = Path::new();
        giant_oval.add_oval(Rect::from_xywh(0.0, 0.0, 1e200, 1e200));
        assert!(giant_oval.is_finite());
        assert!(giant_oval.commands().len() <= 16);

        let mut shifted_oval = Path::new();
        shifted_oval.add_oval(Rect::from_ltrb(1e308, 0.0, 1.5e308, 10.0));
        assert!(shifted_oval.is_finite());
        assert!(shifted_oval.commands().len() <= 16);

        let mut overflow_oval = Path::new();
        overflow_oval.add_oval(Rect::from_ltrb(-1e308, 0.0, 1e308, 10.0));
        assert!(!overflow_oval.is_finite());

        let mut nan_oval = Path::new();
        nan_oval.add_oval(Rect::from_xywh(f64::NAN, 0.0, 10.0, 10.0));
        assert!(!nan_oval.is_finite());
    }

    #[test]
    fn conic_to_with_large_finite_weight_stays_finite() {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.conic_to(Point::new(50.0, 100.0), Point::new(100.0, 0.0), 1e308);
        assert!(
            path.is_finite(),
            "large finite conic weight must not overflow to Inf/NaN"
        );
    }
}
