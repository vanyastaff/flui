//! Device-pixel bounding-box helpers for recorded 2D primitive batches.
//!
//! Shared between [`super::image_filter`] (which tightens offscreen filter
//! framebuffers to the recorded content's AABB) and [`super::opacity_elision`]
//! (which checks pairwise disjointness and the resolved layer composite region).

use flui_foundation::geometry::Rect;

use crate::record::command_ir::DrawSegment;

/// Transform a local axis-aligned rectangle `[x, y, w, h]` by a 2x2
/// column-major linear matrix `[m00, m10, m01, m11]` plus translation
/// `[tx, ty]`. Returns `[min_x, min_y, max_x, max_y]`, or `None` if any
/// resulting coordinate is non-finite.
pub(super) fn transform_quad_aabb(
    rect: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
) -> Option<[f32; 4]> {
    if !rect.iter().all(|v| v.is_finite())
        || !transform.iter().all(|v| v.is_finite())
        || !translate.iter().all(|v| v.is_finite())
    {
        return None;
    }
    let [left, top, width, height] = rect;
    let [m00, m10, m01, m11] = transform;
    let [tx, ty] = translate;

    let out = if m00 == 1.0 && m10 == 0.0 && m01 == 0.0 && m11 == 1.0 && tx == 0.0 && ty == 0.0 {
        let right = left + width;
        let bottom = top + height;
        [
            left.min(right),
            top.min(bottom),
            left.max(right),
            top.max(bottom),
        ]
    } else {
        let corners = [
            (left, top),
            (left + width, top),
            (left, top + height),
            (left + width, top + height),
        ];
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (px, py) in corners {
            let dx = m00 * px + m01 * py + tx;
            let dy = m10 * px + m11 * py + ty;
            if !dx.is_finite() || !dy.is_finite() {
                return None;
            }
            min_x = min_x.min(dx);
            min_y = min_y.min(dy);
            max_x = max_x.max(dx);
            max_y = max_y.max(dy);
        }
        [min_x, min_y, max_x, max_y]
    };
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// Exact axis-aligned bounding box `[min_x, min_y, max_x, max_y]` of a circle
/// of `radius` mapped by the column-major 2x2 matrix `[m00, m10, m01, m11]`
/// and translated to `center`.
///
/// By Cauchy-Schwarz, the extreme projection of `{M * u : ||u||_2 <= r}` along
/// each device axis is the Euclidean row norm `||(m00, m01)||_2 * r` and
/// `||(m10, m11)||_2 * r` (up to `sqrt(2)` tighter per axis than the L1 bound
/// `(|m00| + |m01|) * r` on rotated circles).
pub(super) fn transformed_circle_aabb(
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

/// Tight device-pixel AABB of known primitive geometry in `segment`, before AA
/// fringe. Returns `None` when `segment` is empty, contains primitive batches
/// without closed-form bounds (shadows, gradients, images), or encounters a
/// non-finite transformed coordinate (so callers fall back safely to bounded
/// required-input support).
pub(super) fn segment_content_aabb(segment: &DrawSegment) -> Option<Rect<f64>> {
    if !segment.shadow_batch.is_empty()
        || !segment.linear_gradient_batch.is_empty()
        || !segment.radial_gradient_batch.is_empty()
        || !segment.sweep_gradient_batch.is_empty()
        || !segment.cached_images.is_empty()
        || !segment.external_images.is_empty()
    {
        return None;
    }

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    let mut union_aabb = |box_ltrb: [f32; 4]| {
        min_x = min_x.min(box_ltrb[0]);
        min_y = min_y.min(box_ltrb[1]);
        max_x = max_x.max(box_ltrb[2]);
        max_y = max_y.max(box_ltrb[3]);
    };

    for v in &segment.vertices {
        let [x, y] = v.position;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        union_aabb([x, y, x, y]);
    }

    for instance in &segment.rect_batch.instances {
        union_aabb(transform_quad_aabb(
            instance.bounds,
            instance.transform,
            instance.transform_translate,
        )?);
    }

    for instance in &segment.elliptical_rect_batch.instances {
        union_aabb(transform_quad_aabb(
            instance.bounds,
            instance.transform,
            instance.transform_translate,
        )?);
    }

    for instance in &segment.circle_batch.instances {
        let radius = instance.center_radius[2].max(1e-6);
        union_aabb(transformed_circle_aabb(
            instance.transform_translate,
            instance.transform,
            radius,
        )?);
    }

    for instance in &segment.arc_batch.instances {
        union_aabb(transformed_circle_aabb(
            instance.transform_translate,
            instance.transform,
            instance.center_radius[2],
        )?);
    }

    for instance in &segment.glyph_batch.instances {
        union_aabb(transform_quad_aabb(
            instance.dst_rect,
            instance.transform,
            [instance.origin[0], instance.origin[1]],
        )?);
    }

    if min_x > max_x {
        return None;
    }

    Some(Rect::from_ltrb(
        f64::from(min_x),
        f64::from(min_y),
        f64::from(max_x),
        f64::from(max_y),
    ))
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
