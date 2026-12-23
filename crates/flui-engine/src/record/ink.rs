//! The device pixels a recorded draw reaches: the box of each instance and
//! mesh, as its geometry and as every fragment its vertex stage may shade.

use crate::record::command_ir::{DrawRun, DrawSegment, GradientRun, ScissorRect, spans_within};

/// Which box of a draw is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// The shape itself, with no anti-aliasing fringe.
    Geometry,
    /// Every pixel the draw may change: the shape and the fringe its shader
    /// covers past it.
    Ink,
}

impl Reach {
    pub(crate) fn of(self, (geometry, ink): ([f32; 4], [f32; 4])) -> [f32; 4] {
        match self {
            Self::Geometry => geometry,
            Self::Ink => ink,
        }
    }
}

/// The box `[min_x, min_y, max_x, max_y]` of a local rectangle
/// `[x, y, w, h]` under a 2x2 column-major linear part
/// `[m00, m10, m01, m11]` and a translation; `None` when an input or an edge
/// of the result is not finite.
///
/// Each row of the affine takes its extremes at an end of each side, so the
/// box needs no corner.
pub(crate) fn transform_quad_aabb(
    rect: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
) -> Option<[f32; 4]> {
    let [left, top, width, height] = rect;
    let (right, bottom) = (left + width, top + height);
    let [m00, m10, m01, m11] = transform;
    let [tx, ty] = translate;
    // A finite side times a finite coefficient is never NaN, so `min` and
    // `max` below lose none, and an overflow reaches the box.
    if !all_finite([left, top, right, bottom]) || !all_finite(transform) {
        return None;
    }
    let row = |across: f32, down: f32, shift: f32| {
        let (from_left, from_right) = (across * left, across * right);
        let (from_top, from_bottom) = (down * top, down * bottom);
        [
            from_left.min(from_right) + from_top.min(from_bottom) + shift,
            from_left.max(from_right) + from_top.max(from_bottom) + shift,
        ]
    };
    let ([min_x, max_x], [min_y, max_y]) = (row(m00, m01, tx), row(m10, m11, ty));
    let out = [min_x, min_y, max_x, max_y];
    all_finite(out).then_some(out)
}

/// Whether every value is finite, with no branch between them.
fn all_finite(values: [f32; 4]) -> bool {
    values
        .iter()
        .fold(true, |finite, value| finite & value.is_finite())
}

/// Exact axis-aligned bounding box `[min_x, min_y, max_x, max_y]` of a circle
/// of `radius` mapped by the column-major 2x2 matrix `[m00, m10, m01, m11]`
/// and translated to `center`.
///
/// By Cauchy-Schwarz, the extreme projection of `{M * u : ||u||_2 <= r}` along
/// each device axis is the Euclidean row norm `||(m00, m01)||_2 * r` and
/// `||(m10, m11)||_2 * r` (up to `sqrt(2)` tighter per axis than the L1 bound
/// `(|m00| + |m01|) * r` on rotated circles).
pub(crate) fn transformed_circle_aabb(
    center: [f32; 2],
    transform: [f32; 4],
    radius: f32,
) -> Option<[f32; 4]> {
    if !center.iter().all(|v| v.is_finite())
        || !transform.iter().all(|v| v.is_finite())
        || !radius.is_finite()
    {
        return None;
    }
    let r = radius.abs();
    let [m00, m10, m01, m11] = transform;
    let rx = m00.hypot(m01) * r;
    let ry = m10.hypot(m11) * r;
    let [cx, cy] = center;
    let out = [cx - rx, cy - ry, cx + rx, cy + ry];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// The box of a quad's corners; `None` when one is not finite.
pub(crate) fn quad_corners_aabb(corners: [[f32; 2]; 4]) -> Option<[f32; 4]> {
    points_aabb(corners.into_iter())
}

/// Unpadded geometric box and conservative rasterized ink box of an SDF rounded
/// box or superellipse (`rect_instanced.wgsl`, `gradients/*.wgsl`,
/// `image_shader.wgsl`, `fragment_program_host.wgsl`).
///
/// The vertex stage expands the local box outward by `1.5 / max(|col_i|, 1e-6)`
/// along each column of the 2x2 linear matrix `M = [m00, m10, m01, m11]`, so no
/// fragment outside `raw ± (1.5 * (|m00|/|c0| + |m01|/|c1|), 1.5 * (|m10|/|c0| + |m11|/|c1|))`
/// is ever shaded, even for rotated subpixel-thin shapes (`subpixelShape`) or
/// heavily sheared transforms (where `qx` or `qy` reaches `3.0` device px).
/// Conformal axis-aligned integer-grid boxes at least two device pixels across
/// each axis with no thin stroke write zero alpha outside `raw`.
pub(crate) fn sdf_box_bounds(
    bounds: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
    stroke_width: f32,
) -> Option<([f32; 4], [f32; 4])> {
    if !stroke_width.is_finite() {
        return None;
    }
    let raw = transform_quad_aabb(bounds, transform, translate)?;
    let [m00, m10, m01, m11] = transform;
    let col0_len = m00.hypot(m10);
    let col1_len = m01.hypot(m11);
    let axis_aligned = (m10 == 0.0 && m01 == 0.0) || (m00 == 0.0 && m11 == 0.0);
    let exact_integer_grid = axis_aligned
        && col0_len > 0.0
        && (col0_len - col1_len).abs() <= 1e-6 * col0_len
        && bounds[2].abs() * col0_len >= 2.0
        && bounds[3].abs() * col1_len >= 2.0
        && (stroke_width == 0.0 || stroke_width * col0_len >= 1.0)
        && raw.iter().all(|v| v.fract() == 0.0);
    if exact_integer_grid {
        return Some((raw, raw));
    }
    let col0_safe = col0_len.max(1e-6);
    let col1_safe = col1_len.max(1e-6);
    let qx = 1.5 * (m00.abs() / col0_safe + m01.abs() / col1_safe) + 0.01;
    let qy = 1.5 * (m10.abs() / col0_safe + m11.abs() / col1_safe) + 0.01;
    let padded = [raw[0] - qx, raw[1] - qy, raw[2] + qx, raw[3] + qy];
    padded
        .iter()
        .all(|v| v.is_finite())
        .then_some((raw, padded))
}

/// Unpadded geometric ellipse AABB and conservative rasterized ink AABB of an
/// SDF circle (`subpixel_grow = true`, `circle_instanced.wgsl`) or pie-slice
/// arc (`subpixel_grow = false`, `arc_instanced.wgsl`).
///
/// Conformal transforms keep Euclidean rotation invariance (including
/// `subpixelShape` axis growth when thinner than a device pixel); sheared or
/// anisotropic transforms fall back to the exact expanded vertex quad.
pub(crate) fn circle_bounds(
    center: [f32; 2],
    transform: [f32; 4],
    radius: f32,
    subpixel_grow: bool,
) -> Option<([f32; 4], [f32; 4])> {
    let raw = transformed_circle_aabb(center, transform, radius)?;
    let r_safe = radius.abs().max(1e-6);
    let [m00, m10, m01, m11] = transform;
    let col0_len = m00.hypot(m10);
    let col1_len = m01.hypot(m11);
    let col0_safe = col0_len.max(1e-6);
    let col1_safe = col1_len.max(1e-6);
    let qx = 1.5 * (m00.abs() / col0_safe + m01.abs() / col1_safe) + 0.01;
    let qy = 1.5 * (m10.abs() / col0_safe + m11.abs() / col1_safe) + 0.01;
    let quad_rx = (m00.abs() + m01.abs()) * r_safe + qx;
    let quad_ry = (m10.abs() + m11.abs()) * r_safe + qy;

    let det = (m00 * m11 - m01 * m10).abs();
    let conformal = det > 1e-6
        && (m00 * m01 + m10 * m11).abs() <= 1e-4 * (col0_len * col1_len)
        && (col0_len - col1_len).abs() <= 1e-4 * col0_len.max(col1_len);
    let (rx, ry) = if conformal {
        let (r_gx, r_gy) = if subpixel_grow {
            (
                r_safe.max(0.5 * col1_len / det),
                r_safe.max(0.5 * col0_len / det),
            )
        } else {
            (r_safe, r_safe)
        };
        let gx = (m00 * r_gx).hypot(m01 * r_gy) + 1.01;
        let gy = (m10 * r_gx).hypot(m11 * r_gy) + 1.01;
        (gx.min(quad_rx), gy.min(quad_ry))
    } else {
        (quad_rx, quad_ry)
    };
    let [cx, cy] = center;
    let padded = [cx - rx, cy - ry, cx + rx, cy + ry];
    padded
        .iter()
        .all(|v| v.is_finite())
        .then_some((raw, padded))
}

/// Where a gradient instance puts its box.
struct GradientPlacement {
    bounds: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
}

/// The part `unit_ltrb` of the unit square takes in a box of `size` at
/// `origin`, as `[x, y, width, height]`.
pub(crate) fn scaled_unit_rect(
    origin: [f32; 2],
    size: [f32; 2],
    unit_ltrb: [f32; 4],
) -> Option<[f32; 4]> {
    let [min_u, min_v, max_u, max_v] = unit_ltrb;
    let out = [
        origin[0] + min_u * size[0],
        origin[1] + min_v * size[1],
        (max_u - min_u) * size[0],
        (max_v - min_v) * size[1],
    ];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

impl DrawSegment {
    /// Hands `visit` the box `[left, top, right, bottom]` of each draw of
    /// `run`, in device pixels, and the scissor it draws under; `None` once an
    /// edge is not finite.
    pub(crate) fn visit_boxes(
        &self,
        run: &DrawRun,
        reach: Reach,
        visit: &mut impl FnMut([f32; 4], ScissorRect),
    ) -> Option<()> {
        const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
        match run {
            DrawRun::Rect(range) => {
                for (piece, region) in spans_within(&self.rect_scissors, range.clone()) {
                    for rect in &self.rect_batch.instances[piece] {
                        let boxes = sdf_box_bounds(
                            rect.bounds,
                            rect.transform,
                            rect.transform_translate,
                            rect.stroke_width,
                        )?;
                        visit(reach.of(boxes), region.scissor);
                    }
                }
            }
            DrawRun::EllipticalRect(range) => {
                for (piece, region) in spans_within(&self.elliptical_rect_scissors, range.clone()) {
                    for rect in &self.elliptical_rect_batch.instances[piece] {
                        let boxes = sdf_box_bounds(
                            rect.bounds,
                            rect.transform,
                            rect.transform_translate,
                            rect.stroke_width,
                        )?;
                        visit(reach.of(boxes), region.scissor);
                    }
                }
            }
            DrawRun::Circle(range) => {
                for (piece, region) in spans_within(&self.circle_scissors, range.clone()) {
                    for circle in &self.circle_batch.instances[piece] {
                        let boxes = circle_bounds(
                            circle.transform_translate,
                            circle.transform,
                            circle.center_radius[2].max(1e-6),
                            true,
                        )?;
                        visit(reach.of(boxes), region.scissor);
                    }
                }
            }
            DrawRun::Arc(range) => {
                for (piece, region) in spans_within(&self.arc_scissors, range.clone()) {
                    for arc in &self.arc_batch.instances[piece] {
                        let boxes = circle_bounds(
                            arc.transform_translate,
                            arc.transform,
                            arc.center_radius[2],
                            false,
                        )?;
                        visit(reach.of(boxes), region.scissor);
                    }
                }
            }
            DrawRun::Shadow(range) => {
                for (piece, region) in spans_within(&self.shadow_scissors, range.clone()) {
                    for shadow in &self.shadow_batch.instances[piece] {
                        let reached = transform_quad_aabb(shadow.bounds, IDENTITY, [0.0; 2])?;
                        visit(reached, region.scissor);
                    }
                }
            }
            DrawRun::LinearGradient(range) => self.visit_gradient_boxes(
                &self.linear_gradient_runs,
                range,
                &self.linear_gradient_batch.instances,
                |quad| GradientPlacement {
                    bounds: quad.bounds,
                    transform: quad.transform,
                    translate: [quad.transform_translate[0], quad.transform_translate[1]],
                },
                reach,
                visit,
            )?,
            DrawRun::RadialGradient(range) => self.visit_gradient_boxes(
                &self.radial_gradient_runs,
                range,
                &self.radial_gradient_batch.instances,
                |quad| GradientPlacement {
                    bounds: quad.bounds,
                    transform: quad.transform,
                    translate: [quad.transform_translate[0], quad.transform_translate[1]],
                },
                reach,
                visit,
            )?,
            DrawRun::SweepGradient(range) => self.visit_gradient_boxes(
                &self.sweep_gradient_runs,
                range,
                &self.sweep_gradient_batch.instances,
                |quad| GradientPlacement {
                    bounds: quad.bounds,
                    transform: quad.transform,
                    translate: [quad.transform_translate[0], quad.transform_translate[1]],
                },
                reach,
                visit,
            )?,
            DrawRun::Tess(range) => {
                for batch in &self.tess_batches[range.clone()] {
                    if batch.index_count == 0 {
                        continue;
                    }
                    let start = batch.index_start as usize;
                    let corners = self.indices[start..start + batch.index_count as usize]
                        .iter()
                        .map(|&index| self.vertices[index as usize].position);
                    visit(points_aabb(corners)?, batch.scissor);
                }
            }
            DrawRun::ResidentMesh(range) => {
                for batch in &self.resident_mesh_batches[range.clone()] {
                    let [left, top, right, bottom] = batch.mesh_bounds;
                    for draw in self.mesh_instances(batch) {
                        let [m00, m01, m10, m11, tx, ty] = draw.affine;
                        let drawn = transform_quad_aabb(
                            [left, top, right - left, bottom - top],
                            [m00, m01, m10, m11],
                            [tx, ty],
                        )?;
                        visit(drawn, batch.scissor);
                    }
                }
            }
            DrawRun::CachedImage(range) => {
                for draw in &self.cached_images[range.clone()] {
                    visit(quad_corners_aabb(draw.instance.corners())?, draw.scissor);
                }
            }
            DrawRun::ExternalImage(range) => {
                for (_, instance, scissor, _) in &self.external_images[range.clone()] {
                    visit(quad_corners_aabb(instance.corners())?, *scissor);
                }
            }
            DrawRun::Glyph(range) => {
                for (piece, region) in spans_within(&self.glyph_scissors, range.clone()) {
                    for glyph in &self.glyph_batch.instances[piece] {
                        let drawn = transform_quad_aabb(
                            glyph.dst_rect,
                            glyph.transform,
                            [glyph.origin[0], glyph.origin[1]],
                        )?;
                        visit(drawn, region.scissor);
                    }
                }
            }
        }
        Some(())
    }

    /// [`Self::visit_boxes`] of the gradient `spans` in `range`: the box of a
    /// span's mesh where it draws one, else of each instance's quad.
    fn visit_gradient_boxes<T>(
        &self,
        spans: &[GradientRun],
        range: &std::ops::Range<usize>,
        instances: &[T],
        placement: impl Fn(&T) -> GradientPlacement,
        reach: Reach,
        visit: &mut impl FnMut([f32; 4], ScissorRect),
    ) -> Option<()> {
        for (piece, span) in spans_within(spans, range.clone()) {
            for instance in &instances[piece] {
                let GradientPlacement {
                    bounds,
                    transform,
                    translate,
                } = placement(instance);
                let Some(mesh) = &span.mesh else {
                    let boxes = sdf_box_bounds(bounds, transform, translate, 0.0)?;
                    visit(reach.of(boxes), span.scissor);
                    continue;
                };
                if mesh.is_empty() {
                    continue;
                }
                let corners = self.gradient_mesh_indices[mesh.start as usize..mesh.end as usize]
                    .iter()
                    .map(|&index| self.gradient_mesh_vertices[index as usize]);
                let [x, y, width, height] = bounds;
                let local = scaled_unit_rect([x, y], [width, height], points_aabb(corners)?)?;
                visit(
                    transform_quad_aabb(local, transform, translate)?,
                    span.scissor,
                );
            }
        }
        Some(())
    }
}

/// The box of `points`; `None` when there is none or one is not finite.
pub(crate) fn points_aabb(mut points: impl Iterator<Item = [f32; 2]>) -> Option<[f32; 4]> {
    let finite = |[x, y]: &[f32; 2]| x.is_finite() && y.is_finite();
    let [x, y] = points.next().filter(finite)?;
    points.try_fold([x, y, x, y], |[left, top, right, bottom], point| {
        let [x, y] = Some(point).filter(finite)?;
        Some([left.min(x), top.min(y), right.max(x), bottom.max(y)])
    })
}

#[cfg(test)]
mod tests {
    use super::{transform_quad_aabb, transformed_circle_aabb};

    #[test]
    fn rotated_circle_aabb_uses_exact_euclidean_extents() {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        // 45-degree rotation scaled by radius 100 folded into linear columns.
        let transform = [100.0 * s, 100.0 * s, -100.0 * s, 100.0 * s];
        let aabb = transformed_circle_aabb([200.0, 150.0], transform, 1.0)
            .expect("finite rotated circle AABB");
        assert!((aabb[0] - 100.0).abs() < 1e-4);
        assert!((aabb[1] - 50.0).abs() < 1e-4);
        assert!((aabb[2] - 300.0).abs() < 1e-4);
        assert!((aabb[3] - 250.0).abs() < 1e-4);

        // Non-uniform `rotate(30 deg) * scale(100, 40)` separates row norms
        // `(sqrt(7900), sqrt(3700))` from transposed column norms `(100, 40)`.
        let (sin30, cos30) = std::f32::consts::FRAC_PI_6.sin_cos();
        let anisotropic = [100.0 * cos30, 100.0 * sin30, -40.0 * sin30, 40.0 * cos30];
        let rx = 7900.0_f32.sqrt();
        let ry = 3700.0_f32.sqrt();
        let aniso_aabb = transformed_circle_aabb([0.0, 0.0], anisotropic, 1.0)
            .expect("finite anisotropic rotated ellipse AABB");
        assert!((aniso_aabb[0] + rx).abs() < 1e-3);
        assert!((aniso_aabb[1] + ry).abs() < 1e-3);
        assert!((aniso_aabb[2] - rx).abs() < 1e-3);
        assert!((aniso_aabb[3] - ry).abs() < 1e-3);
    }

    #[test]
    fn quad_aabb_handles_identity_affine_and_non_finite_inputs() {
        assert_eq!(
            transform_quad_aabb([10.0, 20.0, 30.0, 40.0], [1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
            Some([10.0, 20.0, 40.0, 60.0])
        );
        // 90-degree CCW rotation: (x, y) -> (-y, x) + (100, 50)
        assert_eq!(
            transform_quad_aabb([0.0, 0.0, 20.0, 10.0], [0.0, 1.0, -1.0, 0.0], [100.0, 50.0]),
            Some([90.0, 50.0, 100.0, 70.0])
        );
        assert_eq!(
            transform_quad_aabb([0.0, 0.0, f32::NAN, 10.0], [1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
            None
        );
        assert_eq!(
            transform_quad_aabb(
                [0.0, 0.0, f32::NAN, 10.0],
                [0.0, 1.0, -1.0, 0.0],
                [10.0, 20.0]
            ),
            None
        );
        assert_eq!(
            transformed_circle_aabb([10.0, 20.0], [1.0, 0.0, 0.0, f32::INFINITY], 0.0),
            None
        );
        // Finite `left + width` overflowing to `+INFINITY` multiplied by `0.0`
        // produces `NaN` on corners 1 and 3 and must not be swallowed by `min`/`max`.
        assert_eq!(
            transform_quad_aabb(
                [2.0e38, 0.0, 2.0e38, 10.0],
                [0.0, 0.0, 0.0, 1.0],
                [5.0, 5.0]
            ),
            None
        );
    }
}
