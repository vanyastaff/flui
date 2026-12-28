//! Arc-length parameterization (`PathMeasure` and `ContourMeasure`) over `Path` contours.

use flui_foundation::geometry::{Point, Vec2};
use kurbo::{ParamCurve, ParamCurveDeriv};

use super::{LocalSegment, Path, PathFillType, from_kurbo};

/// Measured segment entry inside one [`ContourMeasure`].
struct MeasuredSegment {
    local: LocalSegment,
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
        let seg_len = (seg.end_distance - seg.start_distance).max(0.0);
        let t = if seg_len <= 0.0 || d <= seg.start_distance {
            0.0
        } else if d >= seg.end_distance {
            1.0
        } else {
            seg.local.param_at(d - seg.start_distance)
        };

        let pos_kurbo = if t <= 0.0 {
            seg.local.original.start()
        } else if t >= 1.0 {
            seg.local.original.end()
        } else {
            let local_pt = seg.local.curve.eval(t);
            kurbo::Point::new(
                local_pt.x * seg.local.unit + seg.local.origin.x,
                local_pt.y * seg.local.unit + seg.local.origin.y,
            )
        };
        let pos = from_kurbo(pos_kurbo);
        let tangent = segment_unit_tangent(seg.local.curve, t);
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

fn segment_unit_tangent(curve: kurbo::PathSeg, t: f64) -> Vec2<f64> {
    let raw = match curve {
        kurbo::PathSeg::Line(line) => line.p1 - line.p0,
        kurbo::PathSeg::Quad(quad) => {
            let d = quad.deriv().eval(t).to_vec2();
            if d.hypot() > 1e-12 {
                d
            } else {
                // The control point stands on the end `t` names, and the curve leaves that end
                // along the chord.
                quad.p2 - quad.p0
            }
        }
        kurbo::PathSeg::Cubic(cubic) => {
            let d = cubic.deriv().eval(t).to_vec2();
            if d.hypot() > 1e-12 {
                d
            } else {
                // Coincident control-point cusp endpoint fallback.
                let fallback_t = if t < 0.5 {
                    (t + 1e-4).min(1.0)
                } else {
                    (t - 1e-4).max(0.0)
                };
                cubic.deriv().eval(fallback_t).to_vec2()
            }
        }
    };
    let len = raw.hypot();
    if len > 1e-15 && len.is_finite() {
        Vec2::new(raw.x / len, raw.y / len)
    } else {
        Vec2::new(1.0, 0.0)
    }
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
