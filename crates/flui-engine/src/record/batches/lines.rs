//! Lines: an oriented instance of the rect batch, or a path of one segment.

use flui_foundation::geometry::{Point, Rect};
use flui_painting::paint::{BlendMode, Paint, PaintStyle, Path, StrokeCap};

use super::{
    super::state_stack::{GpuStateStack, NotSnapped},
    DrawBatcher, RecordTarget,
};

impl DrawBatcher {
    /// Record a stroked line segment.
    ///
    /// Undashed `SrcOver` solid lines batch into `segment.rect_batch` as an oriented
    /// SDF quad (`rect_instanced.wgsl`), giving ~1-device-pixel L2-gradient antialiasing
    /// at any angle. Any other line is a path of one segment ([`Self::draw_path`]).
    pub(crate) fn draw_line(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        if ![p1.x, p1.y, p2.x, p2.y, paint.stroke_width]
            .into_iter()
            .all(f64::is_finite)
        {
            return;
        }

        if paint.mask_filter.is_none()
            && paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && paint.dash_pattern.is_none()
            && Self::try_draw_sdf_line(target, state, p1, p2, paint)
        {
            return;
        }

        // A line parallel to an axis stands on whole pixels whatever draws it.
        let fitted = Self::fitted_line(state, p1, p2, paint);
        let (p1, p2, paint) = fitted
            .as_ref()
            .map_or((p1, p2, paint), |(p1, p2, paint)| (*p1, *p2, paint));

        // A line is always stroked whatever `paint.style` holds.
        let stroke: std::borrow::Cow<'_, Paint> = if paint.style == PaintStyle::Stroke {
            std::borrow::Cow::Borrowed(paint)
        } else {
            let mut stroke = paint.clone();
            stroke.style = PaintStyle::Stroke;
            std::borrow::Cow::Owned(stroke)
        };
        let mut line = Path::new();
        line.move_to(p1);
        line.line_to(p2);
        self.draw_path(target, state, &line, &stroke);
    }

    /// The line from `p1` to `p2` as a path has it where a solid one is drawn: its ends and its two edges
    /// on whole device pixels, and its dashes stretched as the line is. `None` for a line that is
    /// parallel to no axis, is thinner than a pixel, or has round ends that are not those of dashes.
    fn fitted_line(
        state: &GpuStateStack,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
    ) -> Option<(Point<f64>, Point<f64>, Paint)> {
        let dashes = paint.dash_pattern.as_ref();
        if dashes.is_none() && paint.stroke_cap == StrokeCap::Round {
            return None;
        }
        // The dashes have the ends of their own; a whole line has those of its ink.
        let cap = paint.stroke_cap;
        let mut paint = paint.clone();
        if dashes.is_some() {
            paint.stroke_cap = StrokeCap::Butt;
        }
        let ink = Self::axis_parallel_ink(p1, p2, &paint)?;
        let placed = state.fit_edges(ink).ok()?.local();
        let centre = placed.center();
        let past = match paint.stroke_cap {
            StrokeCap::Square => placed.width().min(placed.height()) / 2.0,
            _ => 0.0,
        };
        let turned = |from: f64, to: f64, low: f64, high: f64| {
            let (low, high) = (low + past, high - past);
            if from <= to { (low, high) } else { (high, low) }
        };
        let (from, to, length) = if p1.y == p2.y {
            let (from, to) = turned(p1.x, p2.x, placed.left(), placed.right());
            let ends = (Point::new(from, centre.y), Point::new(to, centre.y));
            paint.stroke_width = placed.height();
            (ends.0, ends.1, (p2.x - p1.x).abs())
        } else {
            let (from, to) = turned(p1.y, p2.y, placed.top(), placed.bottom());
            let ends = (Point::new(centre.x, from), Point::new(centre.x, to));
            paint.stroke_width = placed.width();
            (ends.0, ends.1, (p2.y - p1.y).abs())
        };
        paint.stroke_cap = cap;
        if let Some(dashes) = dashes {
            let stretch = ((to.x - from.x).abs() + (to.y - from.y).abs()) / length;
            let intervals = dashes.intervals.iter().map(|on| on * stretch).collect();
            paint = paint.with_dash(intervals, dashes.phase * stretch);
        }
        Some((from, to, paint))
    }

    fn try_draw_sdf_line(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
    ) -> bool {
        if ![p1.x, p1.y, p2.x, p2.y, paint.stroke_width]
            .into_iter()
            .all(f64::is_finite)
        {
            return false;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return false;
        }

        let m00 = matrix.x_axis.x;
        let m01 = matrix.x_axis.y;
        let m10 = matrix.y_axis.x;
        let m11 = matrix.y_axis.y;
        let abs_det = (m00 * m11 - m01 * m10).abs();
        if !abs_det.is_finite() || abs_det <= 1e-18 {
            return false;
        }

        let dx = p2.x - p1.x;
        let dy = p2.y - p1.y;
        let seg_len = dx.hypot(dy);
        if !seg_len.is_finite() {
            return false;
        }
        let dev_dx = m00 * dx + m10 * dy;
        let dev_dy = m01 * dx + m11 * dy;
        let dev_len = dev_dx.hypot(dev_dy);
        if dev_len <= 1e-6 && paint.stroke_cap == flui_painting::paint::StrokeCap::Butt {
            return true;
        }

        // A hairline parallel to an axis with butt or square caps is the one device row or
        // column that holds its centre line (ADR-0425 §4); a square cap reaches half a device
        // pixel past each end, as the quad below draws it.
        let hairline = paint.stroke_width <= 0.0;
        let placed = match (hairline, paint.stroke_cap) {
            (true, flui_painting::paint::StrokeCap::Round) => Some(Err(NotSnapped::Shape)),
            (true, flui_painting::paint::StrokeCap::Butt) => Some(state.fit_hairline(p1, p2, 0.0)),
            (true, flui_painting::paint::StrokeCap::Square) => {
                Some(state.fit_hairline(p1, p2, 0.5))
            }
            (false, _) => Self::axis_parallel_ink(p1, p2, paint).map(|ink| state.fit_edges(ink)),
        };
        let route = match placed {
            Some(placed) => match placed {
                Ok(fitted) => {
                    let mut instance =
                        crate::record::instancing::RectInstance::rect(&fitted, paint.color);
                    if !paint.anti_alias {
                        instance = instance.aliased();
                    }
                    Self::push_rect_instance(target, state, instance);
                    return true;
                }
                Err(route) => route,
            },
            None => NotSnapped::Shape,
        };

        let (w_f32, h_f32, corner_r, linear, trans) = if paint.stroke_width <= 0.0 {
            // ADR-0098 §6: a hairline is 1 device pixel wide in device space, and any
            // Round/Square cap extends 0.5 device pixels along the device stroke axis so
            // anisotropic scales never stretch hairline caps beyond `DrawOp::Line` damage.
            // Normalize `(dev_dx, dev_dy)` directly rather than `d2 - d1` so large translations
            // never cancel low-order mantissa bits of short segments.
            let tx = matrix.w_axis.x;
            let ty = matrix.w_axis.y;
            let d1x = m00 * p1.x + m10 * p1.y + tx;
            let d1y = m01 * p1.x + m11 * p1.y + ty;
            let (dux, duy) = if dev_len > 0.0 {
                (dev_dx / dev_len, dev_dy / dev_len)
            } else {
                (1.0, 0.0)
            };
            let (dnx, dny) = (-duy, dux);
            let ext_dev = match paint.stroke_cap {
                flui_painting::paint::StrokeCap::Butt => 0.0,
                flui_painting::paint::StrokeCap::Round
                | flui_painting::paint::StrokeCap::Square => 0.5,
            };
            let cr = if paint.stroke_cap == flui_painting::paint::StrokeCap::Round {
                0.5_f32
            } else {
                0.0_f32
            };
            (
                (dev_len + 2.0 * ext_dev) as f32,
                1.0_f32,
                cr,
                [dux as f32, duy as f32, dnx as f32, dny as f32],
                [
                    (d1x - dux * ext_dev - dnx * 0.5) as f32,
                    (d1y - duy * ext_dev - dny * 0.5) as f32,
                ],
            )
        } else {
            let (ux, uy) = if seg_len > 0.0 {
                (dx / seg_len, dy / seg_len)
            } else {
                (1.0, 0.0)
            };
            let effective_width = paint.stroke_width;
            if !(effective_width > 0.0 && effective_width.is_finite()) {
                return false;
            }
            let (nx, ny) = (-uy, ux);
            let half_w = effective_width * 0.5;
            let ext = match paint.stroke_cap {
                flui_painting::paint::StrokeCap::Butt => 0.0,
                flui_painting::paint::StrokeCap::Round
                | flui_painting::paint::StrokeCap::Square => half_w,
            };
            let len_total = seg_len + 2.0 * ext;
            let cr = if paint.stroke_cap == flui_painting::paint::StrokeCap::Round {
                half_w as f32
            } else {
                0.0
            };
            let ox = p1.x - ux * ext - nx * half_w;
            let oy = p1.y - uy * ext - ny * half_w;

            let line_frame = glam::DMat4::from_cols(
                glam::dvec4(ux, uy, 0.0, 0.0),
                glam::dvec4(nx, ny, 0.0, 0.0),
                glam::DVec4::Z,
                glam::dvec4(ox, oy, 0.0, 1.0),
            );
            let combined = matrix * line_frame;
            (
                len_total as f32,
                effective_width as f32,
                cr,
                [
                    combined.x_axis.x as f32,
                    combined.x_axis.y as f32,
                    combined.y_axis.x as f32,
                    combined.y_axis.y as f32,
                ],
                [combined.w_axis.x as f32, combined.w_axis.y as f32],
            )
        };
        if !(linear.into_iter().all(f32::is_finite)
            && trans.into_iter().all(f32::is_finite)
            && w_f32 > 0.0
            && w_f32.is_finite()
            && h_f32 > 0.0
            && h_f32.is_finite())
        {
            return false;
        }
        let det = f64::from(linear[0]) * f64::from(linear[3])
            - f64::from(linear[1]) * f64::from(linear[2]);
        if !det.is_finite() || det == 0.0 {
            return false;
        }

        let mut instance = crate::record::instancing::RectInstance::with_affine_transform(
            [0.0, 0.0, w_f32, h_f32],
            paint.color,
            [corner_r; 4],
            linear,
            trans,
            route,
        );
        if !paint.anti_alias {
            instance = instance.aliased();
        }
        Self::push_rect_instance(target, state, instance);
        true
    }

    /// The ink of a line parallel to an axis with a width and butt or square
    /// caps, the rectangle it covers in local space; `None` for an oblique
    /// line, a hairline or round caps, whose ink has no rectangle to fit
    /// (ADR-0425 §4).
    fn axis_parallel_ink(p1: Point<f64>, p2: Point<f64>, paint: &Paint) -> Option<Rect<f64>> {
        let width = paint.stroke_width;
        if width.is_nan()
            || width <= 0.0
            || paint.stroke_cap == flui_painting::paint::StrokeCap::Round
        {
            return None;
        }
        let half = width * 0.5;
        let ext = match paint.stroke_cap {
            flui_painting::paint::StrokeCap::Square => half,
            _ => 0.0,
        };
        if p1.y == p2.y {
            Some(Rect::from_ltrb(
                p1.x.min(p2.x) - ext,
                p1.y - half,
                p1.x.max(p2.x) + ext,
                p1.y + half,
            ))
        } else if p1.x == p2.x {
            Some(Rect::from_ltrb(
                p1.x - half,
                p1.y.min(p2.y) - ext,
                p1.x + half,
                p1.y.max(p2.y) + ext,
            ))
        } else {
            None
        }
    }
}
