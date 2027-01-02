//! Arc-length parameterization (`PathMeasure` and `ContourMeasure`) over `Path` contours.

use flui_foundation::geometry::{Point, RRect, Vec2};
use kurbo::{MeasuredCurve, ParamCurve, PathEl, PathSeg};

use super::{CURVE_TOLERANCE, LocalSegment, Path, PathFillType, from_kurbo};

/// Exact arc-length of one elliptical quadrant `(rx, ry)` (`rx > 0`, `ry > 0`) via symmetric
/// 8-point Gauss-Legendre quadrature over `[0, pi/2]` (4 `sin_cos` evaluations on the stack,
/// zero heap allocations).
fn quarter_ellipse_length(rx: f64, ry: f64) -> f64 {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
    if rx == ry {
        return FRAC_PI_2 * rx;
    }
    const NODES_WEIGHTS: [(f64, f64); 4] = [
        (0.183_434_642_495_649_8, 0.362_683_783_378_362),
        (0.525_532_409_916_329, 0.313_706_645_877_887_3),
        (0.796_666_477_413_626_7, 0.222_381_034_453_374_48),
        (0.960_289_856_497_536_3, 0.101_228_536_290_376_26),
    ];
    let mut sum = 0.0;
    for (u, w) in NODES_WEIGHTS {
        let (s, c) = (FRAC_PI_4 * (1.0 + u)).sin_cos();
        let pair = (rx * c).hypot(ry * s) + (rx * s).hypot(ry * c);
        sum += w * pair;
    }
    FRAC_PI_4 * sum
}

/// Allocation-free perimeter of `rrect` as [`Path::from_rrect`] lays its contour down:
/// four normalized corner quadrants joined by the four straight sides.
#[must_use]
pub fn rrect_perimeter(rrect: RRect) -> f64 {
    if !rrect.is_finite() {
        return 0.0;
    }
    let fitted = if rrect.is_rect() {
        RRect::from_rect(rrect.rect)
    } else {
        rrect.normalized()
    };
    let rect = fitted.bounding_rect();
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let (tl, tr, br, bl) = (
        fitted.top_left,
        fitted.top_right,
        fitted.bottom_right,
        fitted.bottom_left,
    );

    let start = (l + tl.x, t);
    let mut cur = start;
    let mut total = 0.0;

    total += ((r - tr.x) - cur.0).hypot(t - cur.1);
    cur = if tr.x > 0.0 && tr.y > 0.0 {
        total += quarter_ellipse_length(tr.x, tr.y);
        (r, t + tr.y)
    } else {
        (r - tr.x, t)
    };

    total += (r - cur.0).hypot((b - br.y) - cur.1);
    cur = if br.x > 0.0 && br.y > 0.0 {
        total += quarter_ellipse_length(br.x, br.y);
        (r - br.x, b)
    } else {
        (r, b - br.y)
    };

    total += ((l + bl.x) - cur.0).hypot(b - cur.1);
    cur = if bl.x > 0.0 && bl.y > 0.0 {
        total += quarter_ellipse_length(bl.x, bl.y);
        (l, b - bl.y)
    } else {
        (l + bl.x, b)
    };

    total += (l - cur.0).hypot((t + tl.y) - cur.1);
    cur = if tl.x > 0.0 && tl.y > 0.0 {
        total += quarter_ellipse_length(tl.x, tl.y);
        (l + tl.x, t)
    } else {
        (l, t + tl.y)
    };

    total += (start.0 - cur.0).hypot(start.1 - cur.1);
    if total.is_finite() { total } else { 0.0 }
}

/// Measured segment entry inside one [`ContourMeasure`].
struct MeasuredSegment {
    local: LocalSegment,
    /// The local copy by arc length, so a query looks its point up instead of solving for the
    /// curve parameter. `None` for a line, and where the local copy is too short for a table.
    by_length: Option<MeasuredCurve>,
    start_distance: f64,
    end_distance: f64,
    closing: bool,
}

/// Arc-length measurement and tangent/subpath query table for a single contour of a [`Path`].
pub struct ContourMeasure {
    segments: Vec<MeasuredSegment>,
    total_length: f64,
    closed: bool,
    fill_type: PathFillType,
}

impl std::fmt::Debug for ContourMeasure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContourMeasure")
            .field("length", &self.total_length)
            .field("closed", &self.closed)
            .field("fill_type", &self.fill_type)
            .field("segment_count", &self.segments.len())
            .finish()
    }
}

impl ContourMeasure {
    /// Total arc length of this contour in logical pixels.
    #[inline]
    #[must_use]
    pub fn length(&self) -> f64 {
        self.total_length
    }

    /// Whether this contour was closed (`Close` or ending at its start).
    #[inline]
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Evaluate the `(position, unit_tangent)` at `distance` (`0.0..=self.length()`)
    /// along this contour. Distances outside `[0, length]` clamp to the endpoints.
    #[must_use]
    pub fn position_and_tangent_at(&self, distance: f64) -> Option<(Point<f64>, Vec2<f64>)> {
        if !distance.is_finite() || self.segments.is_empty() || self.total_length <= 0.0 {
            return None;
        }
        let d = distance.clamp(0.0, self.total_length);
        // Binary-search the first segment with `end_distance >= d`.
        let idx = self
            .segments
            .partition_point(|seg| seg.end_distance < d)
            .min(self.segments.len() - 1);
        let seg = &self.segments[idx];
        let seg_len = seg.end_distance - seg.start_distance;
        let share = if seg_len > 0.0 {
            ((d - seg.start_distance) / seg_len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (local, tangent) = seg.at(share);
        // The ends come from the segment itself: the local copy can round them away.
        let pos = if share <= 0.0 {
            seg.local.original.start()
        } else if share >= 1.0 {
            seg.local.original.end()
        } else {
            kurbo::Point::new(
                local.x * seg.local.unit + seg.local.origin.x,
                local.y * seg.local.unit + seg.local.origin.y,
            )
        };
        let (pos, tangent) = (from_kurbo(pos), Vec2::new(tangent.x, tangent.y));
        Some((pos, tangent))
    }

    /// Extract the sub-contour between `start_distance` and `end_distance` (`0.0..=length()`).
    #[must_use]
    pub fn extract(&self, start_distance: f64, end_distance: f64) -> Path {
        if !start_distance.is_finite()
            || !end_distance.is_finite()
            || self.total_length <= 0.0
            || self.segments.is_empty()
        {
            return Path::with_fill_type(self.fill_type);
        }
        let d0 = start_distance.clamp(0.0, self.total_length);
        let d1 = end_distance.clamp(0.0, self.total_length);
        if d1 <= d0 {
            return Path::with_fill_type(self.fill_type);
        }

        let whole_closed = self.closed && d0 <= 0.0 && d1 >= self.total_length;
        let mut out = kurbo::BezPath::new();
        let mut started = false;
        for (idx, seg) in self.segments.iter().enumerate() {
            let lo = d0.max(seg.start_distance);
            let hi = d1.min(seg.end_distance);
            if hi <= lo {
                continue;
            }
            let seg_len = seg.end_distance - seg.start_distance;
            let t0 = if lo <= seg.start_distance || seg_len <= 0.0 {
                0.0
            } else {
                seg.local.param_at(lo - seg.start_distance)
            };
            let t1 = if hi >= seg.end_distance || seg_len <= 0.0 {
                1.0
            } else {
                seg.local.param_at(hi - seg.start_distance)
            };
            let piece = seg.local.subsegment(t0, t1);
            if !started {
                out.move_to(piece.start());
                started = true;
            }
            let is_last = idx + 1 == self.segments.len();
            if !(whole_closed && is_last && seg.closing) {
                out.push(piece.as_path_el());
            }
        }
        if whole_closed && started {
            out.close_path();
        }
        let built = Path::from_bezpath_internal(out, self.fill_type);
        if built.is_finite() {
            built
        } else {
            Path::with_fill_type(self.fill_type)
        }
    }
}

impl MeasuredSegment {
    /// The point of the local copy at `share` (`0.0..=1.0`) of its length, and the unit tangent
    /// there.
    fn at(&self, share: f64) -> (kurbo::Point, kurbo::Vec2) {
        if let Some(curve) = &self.by_length {
            let frame = curve.frame(share * curve.length());
            return (frame.point, frame.tangent);
        }
        let (start, end) = (self.local.curve.start(), self.local.curve.end());
        let chord = end - start;
        let length = chord.hypot();
        let tangent = if length > 0.0 && length.is_finite() {
            chord / length
        } else {
            kurbo::Vec2::new(1.0, 0.0)
        };
        (start.lerp(end, share), tangent)
    }
}

/// `curve` by arc length, within [`CURVE_TOLERANCE`]. `None` for a line, whose length its ends
/// already share out evenly.
fn by_length(curve: PathSeg) -> Option<MeasuredCurve> {
    if matches!(curve, PathSeg::Line(_)) {
        return None;
    }
    let path = [PathEl::MoveTo(curve.start()), curve.as_path_el()];
    MeasuredCurve::from_path(path, CURVE_TOLERANCE).next()
}

/// Multi-contour arc-length measurement table for a [`Path`].
#[derive(Debug)]
pub struct PathMeasure {
    contours: Vec<ContourMeasure>,
    total_length: f64,
    fill_type: PathFillType,
}

impl PathMeasure {
    /// Build an arc-length measurement table over all non-degenerate contours of `path`.
    #[must_use]
    pub fn new(path: &Path) -> Self {
        let fill_type = path.fill_type();
        if !path.is_finite() {
            return Self {
                contours: Vec::new(),
                total_length: 0.0,
                fill_type,
            };
        }
        let raw_segments = path.segments();
        let mut contours = Vec::new();
        let mut current_segs: Vec<MeasuredSegment> = Vec::new();
        let mut cursor = 0.0_f64;
        let mut current_closed = false;

        for seg in raw_segments {
            if seg.starts_contour {
                if !current_segs.is_empty() {
                    if cursor > 0.0 && cursor.is_finite() {
                        contours.push(ContourMeasure {
                            segments: std::mem::take(&mut current_segs),
                            total_length: cursor,
                            closed: current_closed,
                            fill_type,
                        });
                    } else {
                        current_segs.clear();
                    }
                }
                cursor = 0.0;
                current_closed = false;
            }
            let local = LocalSegment::new(seg.curve);
            let len = local.length();
            if len > 0.0 && len.is_finite() {
                let next = cursor + len;
                current_segs.push(MeasuredSegment {
                    by_length: by_length(local.curve),
                    local,
                    start_distance: cursor,
                    end_distance: next,
                    closing: seg.closing,
                });
                cursor = next;
            }
            if seg.ends_closed_contour {
                current_closed = true;
            }
        }
        if !current_segs.is_empty() && cursor > 0.0 && cursor.is_finite() {
            contours.push(ContourMeasure {
                segments: current_segs,
                total_length: cursor,
                closed: current_closed,
                fill_type,
            });
        }

        let total_length: f64 = contours.iter().map(ContourMeasure::length).sum();
        Self {
            contours,
            total_length: if total_length.is_finite() {
                total_length
            } else {
                0.0
            },
            fill_type,
        }
    }

    /// Total arc length summed across all contours.
    #[inline]
    #[must_use]
    pub fn total_length(&self) -> f64 {
        self.total_length
    }

    /// Measured contours in order.
    #[inline]
    #[must_use]
    pub fn contours(&self) -> &[ContourMeasure] {
        &self.contours
    }

    /// Evaluate `(position, unit_tangent)` at `distance` (`0.0..=total_length()`)
    /// across the concatenated contours of the path.
    #[must_use]
    pub fn position_and_tangent_at(&self, distance: f64) -> Option<(Point<f64>, Vec2<f64>)> {
        if !distance.is_finite() || self.contours.is_empty() || self.total_length <= 0.0 {
            return None;
        }
        let mut remaining = distance.clamp(0.0, self.total_length);
        for (idx, contour) in self.contours.iter().enumerate() {
            if remaining <= contour.length() || idx + 1 == self.contours.len() {
                return contour.position_and_tangent_at(remaining);
            }
            remaining -= contour.length();
        }
        None
    }

    /// Extract the sub-path between `start_distance` and `end_distance` (`0.0..=total_length()`)
    /// across all contours.
    #[must_use]
    pub fn extract(&self, start_distance: f64, end_distance: f64) -> Path {
        let fill_type = self.fill_type;
        if !start_distance.is_finite()
            || !end_distance.is_finite()
            || self.total_length <= 0.0
            || self.contours.is_empty()
        {
            return Path::with_fill_type(fill_type);
        }
        let d0 = start_distance.clamp(0.0, self.total_length);
        let d1 = end_distance.clamp(0.0, self.total_length);
        if d1 <= d0 {
            return Path::with_fill_type(fill_type);
        }

        let mut combined = kurbo::BezPath::new();
        let mut offset = 0.0;
        for contour in &self.contours {
            let c_start = offset;
            let c_end = offset + contour.length();
            offset = c_end;
            let lo = d0.max(c_start);
            let hi = d1.min(c_end);
            if hi > lo {
                let piece = contour.extract(lo - c_start, hi - c_start);
                combined.extend(piece.geometry().elements().iter().copied());
            }
        }
        Path::from_bezpath_internal(combined, fill_type)
    }
}
