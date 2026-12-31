//! The pen: the verbs that append lines, curves and whole contours to a path.

use flui_foundation::geometry::{Point, Rect};
use kurbo::{PathEl, Shape};

use super::{CURVE_TOLERANCE, Path, to_kurbo};

impl Path {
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
