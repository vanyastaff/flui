//! The segments a stroke traces, measured by arc length and cut into parts.

use flui_foundation::geometry::RRect;
use kurbo::{Affine, ParamCurve, ParamCurveArclen, PathEl};

use super::measure::rrect_perimeter;
use super::shape::ShapeHint;
use super::{CURVE_TOLERANCE, Path};

/// One segment a stroke traces, with its place in its contour.
#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub(super) curve: kurbo::PathSeg,
    /// The first segment after a `MoveTo`.
    pub(super) starts_contour: bool,
    /// The edge a `Close` draws back to the contour's start.
    pub(super) closing: bool,
    /// The last segment of a closed contour: its closing edge, or its last drawn segment
    /// when the contour already ended at its start.
    pub(super) ends_closed_contour: bool,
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
pub(super) struct LocalSegment {
    /// The segment as the path holds it.
    pub(super) original: kurbo::PathSeg,
    pub(super) curve: kurbo::PathSeg,
    /// Where the local origin sits in path space.
    pub(super) origin: kurbo::Vec2,
    /// The local copy's unit, in path units.
    pub(super) unit: f64,
}

impl LocalSegment {
    pub(super) fn new(segment: kurbo::PathSeg) -> Self {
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

    pub(super) fn length(&self) -> f64 {
        self.curve.arclen(CURVE_TOLERANCE) * self.unit
    }

    /// The curve parameter at arclength `length` from the start.
    pub(super) fn param_at(&self, length: f64) -> f64 {
        self.curve.inv_arclen(length / self.unit, CURVE_TOLERANCE)
    }

    /// The part between parameters `t0` and `t1`, back in path space. An unscaled segment is
    /// subdivided as the path holds it, so its points stay exact.
    pub(super) fn subsegment(&self, t0: f64, t1: f64) -> kurbo::PathSeg {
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
    /// The path's segments in order.
    ///
    /// A closed contour contributes its closing line, so the segments trace exactly what a
    /// stroke draws.
    pub(super) fn segments(&self) -> Vec<Segment> {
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
        if self.curves.get().is_none() {
            match self.shape() {
                ShapeHint::None => return 0.0,
                ShapeHint::Rect(rect) => return rrect_perimeter(RRect::from_rect(rect)),
                ShapeHint::RRect(rrect) => return rrect_perimeter(rrect),
                ShapeHint::Oval(_) | ShapeHint::RSuperellipse(_) => {}
            }
        }
        let mut length = 0.0;
        let mut contour_start = kurbo::Point::ZERO;
        let mut pen = kurbo::Point::ZERO;
        for element in self.geometry().elements() {
            let curve = match *element {
                PathEl::MoveTo(p) => {
                    contour_start = p;
                    pen = p;
                    continue;
                }
                PathEl::LineTo(p) => kurbo::PathSeg::Line(kurbo::Line::new(pen, p)),
                PathEl::QuadTo(c, p) => kurbo::PathSeg::Quad(kurbo::QuadBez::new(pen, c, p)),
                PathEl::CurveTo(c1, c2, p) => {
                    kurbo::PathSeg::Cubic(kurbo::CubicBez::new(pen, c1, c2, p))
                }
                PathEl::ClosePath => {
                    let line = kurbo::Line::new(pen, contour_start);
                    pen = contour_start;
                    if line.p0 == line.p1 {
                        continue;
                    }
                    kurbo::PathSeg::Line(line)
                }
            };
            pen = curve.end();
            length += segment_length(curve);
        }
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
}
