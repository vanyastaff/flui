//! Path types for vector drawing.
//!
//! A [`Path`] is a sequence of contours made of lines and quadratic and cubic Bézier curves,
//! plus a [`PathFillType`]. Its geometry is a `kurbo::BezPath` (ADR-0098 §7): containment is
//! kurbo's exact winding number, bounds are the curves' tight bounds, and rectangles, ovals
//! and arcs are built as curves at one fixed construction tolerance. No kurbo type appears in
//! the public API; [`PathCommand`] is FLUI's element vocabulary.

use std::sync::{Arc, OnceLock};

use kurbo::{Affine, PathEl, Shape};

use crate::display_list::fingerprint::{Fingerprint, Sink};
use crate::paint::PathFillType;
use flui_foundation::geometry::{Offset, Point, Rect};

mod mapped;
mod measure;
mod ops;
mod pen;
mod segment;
#[cfg(feature = "serde")]
mod serialized;
mod shape;
mod svg;

pub use measure::{ContourMeasure, PathMeasure, rrect_perimeter};
pub use ops::PathOp;
pub use svg::SvgPathError;
pub(crate) use svg::read_curves;

use segment::LocalSegment;
#[cfg(feature = "serde")]
use serialized::PathRepr;
use shape::ShapeHint;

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

/// Shared Bézier curve storage and its lazily computed tight bounding box.
#[derive(Default)]
struct PathCurves {
    bez: kurbo::BezPath,
    bounds: OnceLock<Rect<f64>>,
}

impl Clone for PathCurves {
    fn clone(&self) -> Self {
        Self {
            bez: self.bez.clone(),
            bounds: OnceLock::new(),
        }
    }
}

impl PathCurves {
    fn new(bez: kurbo::BezPath) -> Self {
        Self {
            bez,
            bounds: OnceLock::new(),
        }
    }

    #[inline]
    fn bounds(&self) -> Rect<f64> {
        *self.bounds.get_or_init(|| {
            let bounds = self.bez.bounding_box();
            Rect::from_ltrb(bounds.x0, bounds.y0, bounds.x1, bounds.y1)
        })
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
/// [`Self::contains`], a dashed stroke or an edit), and a [`Self::translate`] of such a path only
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
    curves: OnceLock<Arc<PathCurves>>,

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

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Path>() == 144);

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
            finite: elements_are_finite(curves.bez.elements()),
            curves: OnceLock::from(curves),
            ..path
        }
    }

    /// The curves of `hint`'s shape as its constructor's builders lay them down, moved by
    /// `offset` as [`Self::translate`] moves built curves.
    fn build(hint: ShapeHint, offset: Offset<f64>) -> Arc<PathCurves> {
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
            let inner = Arc::make_mut(&mut built);
            let _ = inner.bounds.take();
            inner
                .bez
                .apply_affine(Affine::translate((offset.dx, offset.dy)));
        }
        built
    }

    /// The curves, built on the first read of a path that left them unbuilt.
    fn geometry(&self) -> &kurbo::BezPath {
        &self
            .curves
            .get_or_init(|| Self::build(self.hint, self.offset))
            .bez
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
                self.hint.fingerprint(fp);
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
        self.shape().fingerprint(fp);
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
        let inner = Arc::make_mut(&mut curves);
        let _ = inner.bounds.take();
        let geometry = &mut inner.bez;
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
            Some(curves) => curves.bez.elements().is_empty(),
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
        let Some(curves) = self.curves.get() else {
            return self.shape().bounds();
        };
        curves.bounds()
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
            curves: OnceLock::from(Arc::new(PathCurves::new(path))),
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
            curves: OnceLock::from(Arc::new(PathCurves::new(geometry))),
            hint: ShapeHint::None,
            offset: Offset::ZERO,
            fill_type,
        }
    }

    /// Build a [`PathMeasure`] table for arc-length queries (`position_and_tangent_at`, `extract`).
    ///
    /// The table costs several queries to build and makes each one cheap, so what moves along a
    /// path keeps one measure across its frames.
    #[must_use]
    pub fn measure(&self) -> PathMeasure {
        PathMeasure::new(self)
    }

    /// Combine `self` and `other` with boolean set operation `op`.
    ///
    /// Returns `None` if either path has a non-finite coordinate or one beyond
    /// ±1e9, or if the two paths flatten to more than 8192 line segments
    /// together (a very large curve, or many small contours).
    #[must_use]
    pub fn op(&self, other: &Self, op: PathOp) -> Option<Self> {
        ops::compute_path_op(self, other, op)
    }

    /// Whether every point of the geometry is finite: a flag every edit keeps current, so
    /// asking costs nothing.
    #[must_use]
    #[inline]
    pub(crate) fn is_finite(&self) -> bool {
        self.finite
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::geometry::{RRect, RSuperellipse};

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

    #[test]
    fn cached_compute_bounds_invalidates_on_in_place_and_shared_edits() {
        let mut path = Path::new();
        path.move_to(Point::new(10.0, 20.0));
        path.cubic_to(
            Point::new(30.0, 80.0),
            Point::new(70.0, 80.0),
            Point::new(90.0, 20.0),
        );
        let initial = path.compute_bounds();
        assert_eq!(initial.left(), 10.0);
        assert_eq!(initial.right(), 90.0);
        assert_eq!(path.compute_bounds(), initial);

        // Mutating while `Arc::strong_count == 1` must clear the cached bounds in place.
        path.line_to(Point::new(250.0, 300.0));
        let grown = path.compute_bounds();
        assert_eq!(grown.right(), 250.0);
        assert_eq!(grown.bottom(), 300.0);

        // Mutating a clone detaches copy-on-write without disturbing the original's cached box.
        let mut branched = path.clone();
        branched.line_to(Point::new(500.0, 600.0));
        assert_eq!(path.compute_bounds(), grown);
        assert_eq!(branched.compute_bounds().right(), 500.0);
        assert_eq!(branched.compute_bounds().bottom(), 600.0);
    }

    #[test]
    fn unbuilt_rrect_length_uses_analytic_perimeter_without_building_curves() {
        let rrect = RRect::from_rect_and_corners(
            Rect::from_xywh(4.0, 8.0, 120.0, 64.0),
            flui_foundation::geometry::Radius::new(18.0, 10.0),
            flui_foundation::geometry::Radius::circular(12.0),
            flui_foundation::geometry::Radius::new(24.0, 16.0),
            flui_foundation::geometry::Radius::ZERO,
        );
        let unbuilt = Path::from_rrect(rrect).translate(Offset::new(5.0, -3.0));
        let len = unbuilt.length();
        assert!(
            unbuilt.curves.get().is_none(),
            "Path::length on an unbuilt RRect must not materialize BezPath curves"
        );
        let measured = Path::from_rrect(rrect).measure().total_length();
        assert!(
            (len - measured).abs() / measured < 1e-4,
            "analytic length {len} disagreed with PathMeasure {measured}"
        );
    }
}
