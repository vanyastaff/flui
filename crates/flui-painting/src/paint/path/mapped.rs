//! Paths mapped point by point: through a matrix, or towards another path.

use kurbo::PathEl;

use super::Path;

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

impl Path {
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
}
