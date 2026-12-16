//! Path, vertices, line, and shadow record methods: draw_path, draw_vertices, line, draw_shadow.

use crate::pipelines::variants::{self, PipelineKey};
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{paint::BlendMode, paint::Paint, paint::PaintStyle};
use flui_painting::{paint::Path, styling::Color};

use super::{
    super::{
        command_ir::{DrawItem, DrawSegment, GroupClip, PathShadowOp},
        state_stack::{GpuStateStack, NotSnapped},
        vertex::Vertex,
    },
    DrawBatcher, RecordTarget, ShaderGeometry,
};

/// The blur, offset, style, blend mode and colour of a path shadow or mask
/// blur, in device pixels.
#[derive(Clone, Copy)]
struct PathShadowStyle {
    sigma: f32,
    offset: [f32; 2],
    color: [f32; 4],
    blur_style: flui_painting::paint::BlurStyle,
    blend_mode: BlendMode,
}

struct ShadowAffineFrame {
    bounds: [f32; 4],
    outer_center: [f32; 2],
    local_size: [f32; 2],
    inv_linear: [f32; 4],
}

// GPU rendering routinely converts between f32/u8/u32 for pixel coordinates,
// color channels, and buffer indices. These truncations are intentional.
impl DrawBatcher {
    /// Record a stroked line segment.
    ///
    /// Undashed `SrcOver` solid lines batch into `segment.rect_batch` as an oriented
    /// SDF quad (`rect_instanced.wgsl`), giving ~1-device-pixel L2-gradient antialiasing
    /// at any angle without tessellation. Gradient-shaded, dashed, and non-`SrcOver`
    /// lines route through `lyon` stroke tessellation.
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

        if let Some(filter) = paint.mask_filter {
            self.prime_tessellator_scale(state);
            let sigma = (filter.sigma() as f32) * state.max_scale();
            if sigma.is_finite() && sigma > 0.0 {
                match self.tessellator.tessellate_line(p1, p2, paint) {
                    Ok((vertices, indices)) => Self::divert_path_shadow(
                        target,
                        state,
                        vertices.iter().copied(),
                        indices,
                        PathShadowStyle {
                            sigma,
                            offset: [0.0, 0.0],
                            color: paint.color.to_rgba_f32_array(),
                            blur_style: filter.style(),
                            blend_mode: paint.blend_mode,
                        },
                    ),
                    Err(e) => {
                        tracing::error!("DrawBatcher::line: tessellation failed: {}", e);
                    }
                }
            }
            return;
        }

        if paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && paint.dash_pattern.is_none()
            && Self::try_draw_sdf_line(target, state, p1, p2, paint)
        {
            return;
        }

        self.prime_tessellator_scale(state);
        if Self::shades_with_gradient_pipeline(paint) {
            let tessellated = self.tessellator.tessellate_line(p1, p2, paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                target,
                state,
                tessellated,
                paint,
                "line",
            );
            return;
        }
        match self.tessellator.tessellate_line(p1, p2, paint) {
            Ok((vertices, indices)) => {
                #[cfg(debug_assertions)]
                tracing::trace!(
                    "DrawBatcher::line: {} vertices, {} indices",
                    vertices.len(),
                    indices.len()
                );
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    PipelineKey::from_paint(paint),
                );
            }
            Err(e) => {
                tracing::error!("DrawBatcher::line: tessellation failed: {}", e);
            }
        }
    }

    /// Record a drop shadow for `path`: `sigma = elevation` and an offset of
    /// half an elevation down, both scaled by the transform's largest basis
    /// scale, in a colour of 32% of `color`'s alpha.
    ///
    /// Unedited rectangles, ovals, rounded rectangles and rounded
    /// superellipses take the analytic instance (`shadow.wgsl`); any other
    /// path is tessellated once into a [`DrawItem::PathShadow`], whose replay
    /// blurs its silhouette on the GPU with the same Gaussian (ADR-0428).
    pub(crate) fn draw_shadow(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        color: Color,
        elevation: f32,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        let blur_radius = elevation.max(0.0);

        if blur_radius < 0.1 {
            return;
        }

        // Rounded-rectangle shadows (Material Card / FAB / Dialog / Chip, …)
        // Unedited rectangles, ovals, rounded rectangles, and rounded superellipses
        // take the analytical single-pass Gaussian path (`shadow.wgsl`): one instance
        // with per-corner elliptical radii and exact `n = 2` / `n = 4` distance under
        // the full 2D affine CTM.
        let orient_rect = |rect: flui_foundation::geometry::Rect<f64>| {
            flui_foundation::geometry::Rect::from_ltrb(
                rect.left().min(rect.right()),
                rect.top().min(rect.bottom()),
                rect.left().max(rect.right()),
                rect.top().max(rect.bottom()),
            )
        };
        let analytic_shape = if let Some(rrect) = path.rrect_hint() {
            Some((rrect, 0_u32))
        } else if let Some(rse) = path.rsuperellipse_hint() {
            Some((
                flui_foundation::geometry::RRect::from_rect_and_corners(
                    rse.outer_rect(),
                    rse.tl_radius(),
                    rse.tr_radius(),
                    rse.br_radius(),
                    rse.bl_radius(),
                ),
                crate::record::effects::shadow::SHADOW_FLAG_SUPERELLIPSE,
            ))
        } else if let Some(rect) = path.rect_hint() {
            Some((
                flui_foundation::geometry::RRect::from_rect_circular(orient_rect(rect), 0.0),
                0_u32,
            ))
        } else {
            path.oval_hint().map(|rect| {
                let oriented = orient_rect(rect);
                (
                    flui_foundation::geometry::RRect::from_rect_elliptical(
                        oriented,
                        oriented.width() * 0.5,
                        oriented.height() * 0.5,
                    ),
                    0_u32,
                )
            })
        };
        if let Some((rrect, shape_flag)) = analytic_shape {
            if rrect.rect.width() == 0.0 || rrect.rect.height() == 0.0 {
                return;
            }
            if Self::try_draw_analytic_box_shadow(
                target.segment,
                state,
                &rrect,
                shape_flag,
                color,
                elevation,
            ) {
                return;
            }
        }

        let scale = state.max_scale();
        let sigma = elevation * scale;
        let offset = [0.0, elevation * 0.5 * scale];
        if !(sigma.is_finite() && sigma > 0.0 && offset[1].is_finite()) {
            return;
        }
        let shadow_color = color
            .with_opacity(f64::from(color.opacity()) * 0.32)
            .to_rgba_f32_array();

        // Flatten at the transform's scale so curves do not facet on a scaled frame.
        self.prime_tessellator_scale(state);
        match self
            .tessellator
            .tessellate_flui_path_fill(path, &Paint::fill(Color::WHITE))
        {
            Ok((vertices, indices)) => Self::divert_path_shadow(
                target,
                state,
                vertices.iter().copied(),
                indices,
                PathShadowStyle {
                    sigma,
                    offset,
                    color: shadow_color,
                    blur_style: flui_painting::paint::BlurStyle::Normal,
                    blend_mode: BlendMode::SrcOver,
                },
            ),
            Err(e) => {
                tracing::error!("Failed to tessellate shadow path: {}", e);
            }
        }
    }

    /// Seal the current segment and push the shadow of the silhouette
    /// `vertices` (in the path's local space) as a [`DrawItem::PathShadow`],
    /// on the frame's budget and the pool's recycled buffers.
    fn divert_path_shadow(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        style: PathShadowStyle,
    ) {
        if indices.is_empty() {
            return;
        }
        target.seal();

        let transform = state.current_transform();
        let (m00, m01, m10, m11) = (
            transform.x_axis.x,
            transform.x_axis.y,
            transform.y_axis.x,
            transform.y_axis.y,
        );
        let (tx, ty) = (transform.w_axis.x, transform.w_axis.y);
        let (mut shadow_vertices, mut shadow_indices) =
            target.pool.take_ssaa_buffers(&mut target.segment.budget);
        shadow_vertices.extend(
            &mut target.segment.budget,
            vertices.into_iter().map(|mut v| {
                let [x, y] = v.position;
                v.position = [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty];
                v
            }),
        );
        shadow_indices.extend_from_slice(&mut target.segment.budget, indices);
        let device_bounds = super::vertices_aabb(&shadow_vertices);
        if !(device_bounds.is_finite()
            && device_bounds.width() > 0.0
            && device_bounds.height() > 0.0)
        {
            target
                .pool
                .park_ssaa_buffers(shadow_vertices, shadow_indices);
            return;
        }
        let record_error = target.segment.budget.error();
        let chain = state.clip_chain_ref();
        target.order.push(DrawItem::PathShadow(PathShadowOp {
            vertices: shadow_vertices,
            indices: shadow_indices,
            device_bounds,
            sigma: style.sigma,
            offset: style.offset,
            color: style.color,
            blur_style: style.blur_style,
            blend_mode: style.blend_mode,
            scissor: state.current_scissor(),
            clip: (!chain.is_unclipped()).then(|| GroupClip {
                chain: chain.clone(),
            }),
            attachment_to_root: target.segment.attachment_to_root,
            record_error,
            stage: None,
        }));
    }

    /// Emit an outer box/oval/superellipse drop shadow through `shadow.wgsl` under any
    /// invertible 2D affine CTM (`inv_linear`), preserving all four independent elliptical
    /// corner radii and `n = 4` superellipse silhouettes.
    fn try_draw_analytic_box_shadow(
        segment: &mut DrawSegment,
        state: &GpuStateStack,
        rrect: &flui_foundation::geometry::RRect,
        shape_flag: u32,
        color: Color,
        elevation: f32,
    ) -> bool {
        if !(rrect.rect.width() > 0.0
            && rrect.rect.height() > 0.0
            && rrect.rect.is_finite()
            && elevation.is_finite()
            && elevation >= 0.0)
        {
            return false;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return false;
        }
        let scale = f64::from(state.max_scale());
        if !(scale > 0.0 && scale.is_finite()) {
            return false;
        }

        let Some(fitted) = Self::fit_shadow_rrect(rrect) else {
            return false;
        };
        let sigma_dev = (f64::from(elevation) * scale) as f32;
        let dev_offset = glam::Vec2::new(0.0, elevation * 0.5 * (scale as f32));
        if !(sigma_dev.is_finite() && dev_offset.is_finite()) {
            return false;
        }
        let Some(frame) = Self::shadow_affine_frame(
            &matrix,
            fitted.rect,
            f64::from(sigma_dev) * 3.0,
            (f64::from(dev_offset.x), f64::from(dev_offset.y)),
        ) else {
            return false;
        };
        let (outer_radii_x, outer_radii_y) = Self::clean_shadow_radii(&fitted);
        let shadow_color = color.with_opacity(f64::from(color.opacity()) * 0.32);
        let params = crate::record::effects::ShadowParams::new(dev_offset, sigma_dev, shadow_color);
        let instance = crate::record::instancing::ShadowInstance::with_affine(
            frame.bounds,
            frame.outer_center,
            frame.local_size,
            frame.inv_linear,
            outer_radii_x,
            outer_radii_y,
            [0.0, 0.0],
            0.0,
            shape_flag,
            &params,
        );
        let _ = segment
            .shadow_batch
            .add_budgeted(&mut segment.budget, instance);
        segment.record_run(
            super::super::command_ir::DrawRun::Shadow(
                segment.shadow_batch.len().saturating_sub(1)..segment.shadow_batch.len(),
            ),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(
            &mut segment.budget,
            &mut segment.shadow_scissors,
            state.current_scissor(),
        );
        true
    }

    /// Emit an analytic `MaskFilter` blur for an SDF shape (`rect`, `rrect`,
    /// `circle`, `oval`, `rsuperellipse`) through `ShadowInstance` and
    /// `shadow.wgsl` in zero extra render passes and zero new pipelines
    /// (ADR-0455 §2).
    pub(super) fn try_draw_analytic_mask_blur(
        segment: &mut DrawSegment,
        state: &GpuStateStack,
        rrect: &flui_foundation::geometry::RRect,
        shape_flag: u32,
        color: Color,
        filter: flui_painting::paint::MaskFilter,
    ) -> bool {
        use crate::record::effects::shadow::{
            SHADOW_FLAG_MASK_INNER, SHADOW_FLAG_MASK_OUTER, SHADOW_FLAG_MASK_SOLID,
        };
        use flui_painting::paint::BlurStyle;

        let sigma = filter.sigma();
        if !(rrect.rect.width() > 0.0
            && rrect.rect.height() > 0.0
            && rrect.rect.is_finite()
            && sigma.is_finite()
            && sigma > 0.0)
        {
            return false;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return false;
        }
        let scale = f64::from(state.max_scale());
        if !(scale > 0.0 && scale.is_finite()) {
            return false;
        }
        let Some(fitted) = Self::fit_shadow_rrect(rrect) else {
            return false;
        };
        let sigma_dev = (sigma * scale) as f32;
        if !sigma_dev.is_finite() {
            return false;
        }
        let Some(frame) =
            Self::shadow_affine_frame(&matrix, fitted.rect, f64::from(sigma_dev) * 3.0, (0.0, 0.0))
        else {
            return false;
        };
        let (outer_radii_x, outer_radii_y) = Self::clean_shadow_radii(&fitted);
        let mask_flag = match filter.style() {
            BlurStyle::Normal => 0,
            BlurStyle::Solid => SHADOW_FLAG_MASK_SOLID,
            BlurStyle::Outer => SHADOW_FLAG_MASK_OUTER,
            BlurStyle::Inner => SHADOW_FLAG_MASK_INNER,
        };
        let params = crate::record::effects::ShadowParams::new(glam::Vec2::ZERO, sigma_dev, color);
        let instance = crate::record::instancing::ShadowInstance::with_affine(
            frame.bounds,
            frame.outer_center,
            frame.local_size,
            frame.inv_linear,
            outer_radii_x,
            outer_radii_y,
            [0.0, 0.0],
            0.0,
            shape_flag | mask_flag,
            &params,
        );
        let _ = segment
            .shadow_batch
            .add_budgeted(&mut segment.budget, instance);
        segment.record_run(
            super::super::command_ir::DrawRun::Shadow(
                segment.shadow_batch.len().saturating_sub(1)..segment.shadow_batch.len(),
            ),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(
            &mut segment.budget,
            &mut segment.shadow_scissors,
            state.current_scissor(),
        );
        true
    }

    fn fit_shadow_rrect(
        rrect: &flui_foundation::geometry::RRect,
    ) -> Option<flui_foundation::geometry::RRect> {
        let corners = [
            rrect.top_left,
            rrect.top_right,
            rrect.bottom_right,
            rrect.bottom_left,
        ];
        if !corners
            .into_iter()
            .all(|r| r.x.is_finite() && r.y.is_finite())
        {
            return None;
        }
        let clean = |r: flui_foundation::geometry::Radius<f64>| {
            if r.x > 0.0 && r.y > 0.0 {
                r
            } else {
                flui_foundation::geometry::Radius::ZERO
            }
        };
        Some(
            flui_foundation::geometry::RRect::from_rect_and_corners(
                rrect.rect,
                clean(corners[0]),
                clean(corners[1]),
                clean(corners[2]),
                clean(corners[3]),
            )
            .normalized(),
        )
    }

    fn clean_shadow_radii(fitted: &flui_foundation::geometry::RRect) -> ([f32; 4], [f32; 4]) {
        let clean = |r: flui_foundation::geometry::Radius<f64>| {
            if r.x > 0.0 && r.y > 0.0 && r.x.is_finite() && r.y.is_finite() {
                (r.x as f32, r.y as f32)
            } else {
                (0.0, 0.0)
            }
        };
        let (tl_x, tl_y) = clean(fitted.top_left);
        let (tr_x, tr_y) = clean(fitted.top_right);
        let (br_x, br_y) = clean(fitted.bottom_right);
        let (bl_x, bl_y) = clean(fitted.bottom_left);
        ([tl_x, tr_x, br_x, bl_x], [tl_y, tr_y, br_y, bl_y])
    }

    fn shadow_affine_frame(
        matrix: &glam::DMat4,
        rect: flui_foundation::geometry::Rect<f64>,
        device_expand: f64,
        dev_offset: (f64, f64),
    ) -> Option<ShadowAffineFrame> {
        let m00 = matrix.x_axis.x;
        let m01 = matrix.x_axis.y;
        let m10 = matrix.y_axis.x;
        let m11 = matrix.y_axis.y;
        let tx = matrix.w_axis.x;
        let ty = matrix.w_axis.y;

        let det = m00 * m11 - m01 * m10;
        if !det.is_finite() || det.abs() <= 1e-18 || !device_expand.is_finite() {
            return None;
        }
        let inv_det = 1.0 / det;
        let inv_linear = [
            (m11 * inv_det) as f32,
            (-m01 * inv_det) as f32,
            (-m10 * inv_det) as f32,
            (m00 * inv_det) as f32,
        ];
        if !inv_linear.into_iter().all(f32::is_finite) {
            return None;
        }

        let local_w = rect.width() as f32;
        let local_h = rect.height() as f32;
        if !(local_w > 0.0 && local_h > 0.0 && local_w.is_finite() && local_h.is_finite()) {
            return None;
        }

        let cx_local = rect.left() + rect.width() * 0.5;
        let cy_local = rect.top() + rect.height() * 0.5;
        let outer_center = [
            (m00 * cx_local + m10 * cy_local + tx) as f32,
            (m01 * cx_local + m11 * cy_local + ty) as f32,
        ];
        if !outer_center.into_iter().all(f32::is_finite) {
            return None;
        }

        let corners = [
            (rect.left(), rect.top()),
            (rect.right(), rect.top()),
            (rect.right(), rect.bottom()),
            (rect.left(), rect.bottom()),
        ];
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for (px, py) in corners {
            let dx = m00 * px + m10 * py + tx + dev_offset.0;
            let dy = m01 * px + m11 * py + ty + dev_offset.1;
            let dx_unshifted = m00 * px + m10 * py + tx;
            let dy_unshifted = m01 * px + m11 * py + ty;
            min_x = min_x.min(dx).min(dx_unshifted);
            min_y = min_y.min(dy).min(dy_unshifted);
            max_x = max_x.max(dx).max(dx_unshifted);
            max_y = max_y.max(dy).max(dy_unshifted);
        }
        let margin = 2.0 + device_expand.max(0.0);
        let bounds = [
            (min_x - margin) as f32,
            (min_y - margin) as f32,
            (max_x - min_x + margin * 2.0) as f32,
            (max_y - min_y + margin * 2.0) as f32,
        ];
        if !(bounds.into_iter().all(f32::is_finite) && bounds[2] > 0.0 && bounds[3] > 0.0) {
            return None;
        }
        Some(ShadowAffineFrame {
            bounds,
            outer_center,
            local_size: [local_w, local_h],
            inv_linear,
        })
    }

    /// Record an analytical single-pass inner shadow clipped to `silhouette` (`shadow.wgsl`).
    pub(crate) fn draw_inset_shadow(
        segment: &mut DrawSegment,
        state: &GpuStateStack,
        silhouette: flui_foundation::geometry::RRect,
        offset: Offset<f64>,
        sigma: flui_painting::BlurSigma,
        spread: f64,
        color: Color,
    ) {
        if segment.recording_result().is_err() || color.opacity() <= 0.0 {
            return;
        }
        if ![offset.dx, offset.dy, spread]
            .into_iter()
            .all(f64::is_finite)
        {
            return;
        }
        if !(silhouette.rect.width() > 0.0
            && silhouette.rect.height() > 0.0
            && silhouette.rect.is_finite())
        {
            return;
        }

        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return;
        }

        let scale = f64::from(state.max_scale());
        if !(scale > 0.0 && scale.is_finite()) {
            return;
        }
        let Some(fitted) = Self::fit_shadow_rrect(&silhouette) else {
            return;
        };
        let sigma_dev = (f64::from(sigma.get()) * scale) as f32;
        let dev_offset_x = matrix.x_axis.x * offset.dx + matrix.y_axis.x * offset.dy;
        let dev_offset_y = matrix.x_axis.y * offset.dx + matrix.y_axis.y * offset.dy;
        let dev_offset = glam::Vec2::new(dev_offset_x as f32, dev_offset_y as f32);
        let spread_f32 = spread as f32;
        if !(sigma_dev.is_finite() && dev_offset.is_finite() && spread_f32.is_finite()) {
            return;
        }
        if sigma_dev <= 1e-5
            && dev_offset_x.abs() <= 1e-6
            && dev_offset_y.abs() <= 1e-6
            && spread <= 0.0
        {
            return;
        }

        // Inset shadows clip strictly inside `fitted.rect`, so `device_expand = 0.0`
        // and `dev_offset = (0, 0)` size the quad tightly around the outer silhouette.
        let Some(frame) = Self::shadow_affine_frame(&matrix, fitted.rect, 0.0, (0.0, 0.0)) else {
            return;
        };
        let (outer_radii_x, outer_radii_y) = Self::clean_shadow_radii(&fitted);
        let inner_w = (fitted.rect.width() - 2.0 * spread).max(0.0) as f32;
        let inner_h = (fitted.rect.height() - 2.0 * spread).max(0.0) as f32;
        if !(inner_w.is_finite() && inner_h.is_finite()) {
            return;
        }

        let params = crate::record::effects::ShadowParams::new(dev_offset, sigma_dev, color);
        let instance = crate::record::instancing::ShadowInstance::with_affine(
            frame.bounds,
            frame.outer_center,
            frame.local_size,
            frame.inv_linear,
            outer_radii_x,
            outer_radii_y,
            [inner_w, inner_h],
            spread_f32,
            crate::record::effects::shadow::SHADOW_FLAG_INSET,
            &params,
        );
        let _ = segment
            .shadow_batch
            .add_budgeted(&mut segment.budget, instance);
        segment.record_run(
            super::super::command_ir::DrawRun::Shadow(
                segment.shadow_batch.len().saturating_sub(1)..segment.shadow_batch.len(),
            ),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(
            &mut segment.budget,
            &mut segment.shadow_scissors,
            state.current_scissor(),
        );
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
                    Self::push_line_instance(target, state, instance);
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
        Self::push_line_instance(target, state, instance);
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

    /// Appends a line's instance to the rect batch under the state's clip.
    fn push_line_instance(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        instance: crate::record::instancing::RectInstance,
    ) {
        let clip_id = Self::intern_state_clip(target, state);
        let _ = target
            .segment
            .rect_batch
            .add_budgeted(&mut target.segment.budget, instance.with_clip_id(clip_id));
        target.segment.record_run(
            super::super::command_ir::DrawRun::Rect(
                target.segment.rect_batch.len().saturating_sub(1)..target.segment.rect_batch.len(),
            ),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(
            &mut target.segment.budget,
            &mut target.segment.rect_scissors,
            state.current_scissor(),
        );
    }

    /// Record a filled or stroked path, using the per-frame tessellation cache
    /// to avoid re-tessellating identical paths.
    ///
    /// # Branch ordering (must be preserved for byte-identical output)
    ///
    /// 1. Prime the tessellator flatten-tolerance from the current CTM scale.
    ///    A gradient or solid shader then takes `draw_shaded_path` instead.
    /// 2. **Dashed-stroke early return** — dashes are not cached (the pattern
    ///    affects geometry but is not part of the cache key; caching
    ///    would collide a solid and a dashed stroke of the same path).
    /// 3. **Cache hit** — reconstruct `Vertex`s from UNTRANSFORMED cached
    ///    positions with the *current* `paint.color`, then submit.
    /// 4. **Cache miss** — tessellate fill or stroke, extract untransformed
    ///    positions, store in cache, then submit.
    pub(crate) fn draw_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        // Snapshot world scale once: it drives flatten-tolerance in the tessellator
        // AND the cache-key bucket, so a single read guarantees they can never desync
        // (scale-1 geometry must not be reused at scale 8, which would facet).
        let max_scale = state.max_scale();
        self.tessellator.set_max_scale(max_scale);

        if let Some(filter) = paint.mask_filter {
            if paint.style == PaintStyle::Fill
                && paint.blend_mode == BlendMode::SrcOver
                && !paint.has_shader()
            {
                let orient_rect = |rect: Rect<f64>| {
                    Rect::from_ltrb(
                        rect.left().min(rect.right()),
                        rect.top().min(rect.bottom()),
                        rect.left().max(rect.right()),
                        rect.top().max(rect.bottom()),
                    )
                };
                let analytic_shape = if let Some(rrect) = path.rrect_hint() {
                    Some((rrect, 0_u32))
                } else if let Some(rse) = path.rsuperellipse_hint() {
                    Some((
                        flui_foundation::geometry::RRect::from_rect_and_corners(
                            rse.outer_rect(),
                            rse.tl_radius(),
                            rse.tr_radius(),
                            rse.br_radius(),
                            rse.bl_radius(),
                        ),
                        crate::record::effects::shadow::SHADOW_FLAG_SUPERELLIPSE,
                    ))
                } else if let Some(rect) = path.rect_hint() {
                    Some((
                        flui_foundation::geometry::RRect::from_rect_circular(
                            orient_rect(rect),
                            0.0,
                        ),
                        0_u32,
                    ))
                } else {
                    path.oval_hint().map(|rect| {
                        let oriented = orient_rect(rect);
                        (
                            flui_foundation::geometry::RRect::from_rect_elliptical(
                                oriented,
                                oriented.width() * 0.5,
                                oriented.height() * 0.5,
                            ),
                            0_u32,
                        )
                    })
                };
                if let Some((rrect, shape_flag)) = analytic_shape
                    && rrect.rect.width() > 0.0
                    && rrect.rect.height() > 0.0
                    && Self::try_draw_analytic_mask_blur(
                        target.segment,
                        state,
                        &rrect,
                        shape_flag,
                        paint.color,
                        filter,
                    )
                {
                    return;
                }
            }

            let sigma = (filter.sigma() as f32) * max_scale;
            if sigma.is_finite() && sigma > 0.0 {
                let result = if paint.style == PaintStyle::Fill {
                    self.tessellator.tessellate_flui_path_fill(path, paint)
                } else if let Some(ref dash) = paint.dash_pattern {
                    self.tessellator
                        .tessellate_flui_path_dashed_stroke(path, paint, dash)
                } else {
                    self.tessellator.tessellate_flui_path_stroke(path, paint)
                };
                match result {
                    Ok((vertices, indices)) => Self::divert_path_shadow(
                        target,
                        state,
                        vertices.iter().copied(),
                        indices,
                        PathShadowStyle {
                            sigma,
                            offset: [0.0, 0.0],
                            color: paint.color.to_rgba_f32_array(),
                            blur_style: filter.style(),
                            blend_mode: paint.blend_mode,
                        },
                    ),
                    Err(e) => {
                        tracing::warn!("Failed to tessellate mask-filtered path: {}", e);
                    }
                }
            }
            return;
        }

        if Self::shades_with_gradient_pipeline(paint) {
            self.draw_shaded_path(target, state, path, paint, max_scale);
            return;
        }

        // Dashed strokes cannot use the path cache: the dash pattern affects
        // geometry but is not part of the cache key, so caching would
        // collide a solid and a dashed stroke of the same path.
        if paint.style != PaintStyle::Fill
            && let Some(ref dash) = paint.dash_pattern
        {
            match self
                .tessellator
                .tessellate_flui_path_dashed_stroke(path, paint, dash)
            {
                Ok((vertices, indices)) => {
                    Self::submit_transformed_geometry(
                        target,
                        state,
                        vertices.iter().copied(),
                        indices,
                        PipelineKey::from_paint(paint),
                    );
                }
                Err(e) => {
                    tracing::warn!("Failed to tessellate dashed path stroke: {}", e);
                }
            }
            return;
        }

        // Determine whether this path fill should be SSAA-routed.
        //
        // Closed-form shapes (rect/rrect/circle/oval/arc) never reach `draw_path`
        // — they go through `batches/shapes.rs` → instanced SDF.  So any Fill
        // arriving here IS an arbitrary path.
        //
        // SSAA eligibility:
        //   1. Fill style (not stroke).
        //   2. The blend mode must be either:
        //      - tile-safe (SrcOver, Dst, DstOver, DstOut, SrcAtop, Xor, Plus):
        //        transparent SSAA padding is a no-op → composite with fixed-function
        //        premul blend at `blend_state_for(mode)`.
        //      - advanced (is_advanced()): dst-reading separable/non-separable modes
        //        → composite via `flush_advanced_layer` with the 1× tile as foreground.
        //      Coverage-destructive modes (Clear, Src, SrcIn, DstIn, SrcOut, DstAtop,
        //      Modulate) are kept on the tessellated (aliased) path: routing them
        //      through the SSAA tile would destroy destination pixels in the
        //      transparent tile border, corrupting content outside the shape boundary.
        //   3. Path AABB area ≥ SSAA_AREA_THRESHOLD_PX²: tiny paths yield no
        //      visible AA benefit and pay 5 render passes + 2 texture acquisitions.
        //
        // The AABB is computed lazily (only when style==Fill and the mode qualifies).
        let ssaa_blend: Option<BlendMode> = if paint.style == PaintStyle::Fill
            && variants::is_ssaa_eligible(
                paint.blend_mode,
                path_aabb_area_device_px_sq(path, state),
            ) {
            Some(paint.blend_mode)
        } else {
            None
        };

        // Key from path geometry + paint tessellation parameters + the
        // quantized world scale (so a scale-1 entry is not reused at a
        // larger scale with scale-1 chord density).
        let key = self.path_cache.key(path, paint, max_scale);

        // Check cache for already-tessellated geometry.
        if let Some((positions, cached_indices)) = self.path_cache.get(&key) {
            // Reconstruct full Vertex data with current paint color.
            // The cache stores UNTRANSFORMED positions; bake the current transform now.
            let rgba = paint.color.to_rgba_f32_array();
            let vertices = positions
                .iter()
                .map(|&pos| Vertex::new(pos, rgba, [0.0, 0.0]));
            // `cached_indices` is already `&[u32]` — pass it directly; no allocation needed.

            if let Some(blend) = ssaa_blend {
                Self::submit_transformed_and_divert_to_ssaa(
                    target,
                    state,
                    vertices,
                    cached_indices,
                    blend,
                );
            } else {
                // Bake current_transform into vertices: shape.wgsl has no model matrix.
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices,
                    cached_indices,
                    PipelineKey::from_paint(paint),
                );
            }
            return;
        }

        // Cache miss — tessellate and store.
        let result = if paint.style == PaintStyle::Fill {
            self.tessellator.tessellate_flui_path_fill(path, paint)
        } else {
            self.tessellator.tessellate_flui_path_stroke(path, paint)
        };

        match result {
            Ok((vertices, indices)) => {
                self.scratch_positions.clear();
                self.scratch_positions
                    .extend(vertices.iter().map(|v| v.position));
                self.path_cache
                    .insert_slices(&key, &self.scratch_positions, indices);

                if let Some(blend) = ssaa_blend {
                    Self::submit_transformed_and_divert_to_ssaa(
                        target,
                        state,
                        vertices.iter().copied(),
                        indices,
                        blend,
                    );
                } else {
                    Self::submit_transformed_geometry(
                        target,
                        state,
                        vertices.iter().copied(),
                        indices,
                        PipelineKey::from_paint(paint),
                    );
                }
            }
            Err(e) => {
                tracing::warn!("Failed to tessellate path: {}", e);
            }
        }
    }

    /// Record a path whose paint carries a gradient shader.
    ///
    /// The tessellated outline — fill, stroke or dashed stroke, in local
    /// space — is the coverage; the gradient pipeline evaluates the shader
    /// where it lands, under the current transform, clip and blend mode,
    /// exactly as it does for a rounded box. The outline is aliased, like the
    /// solid tessellated route outside SSAA.
    ///
    /// Undashed outlines share the solid route's path cache: an entry is
    /// local geometry, independent of how it is painted.
    fn draw_shaded_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        max_scale: f32,
    ) {
        if paint.style != PaintStyle::Fill
            && let Some(dash) = &paint.dash_pattern
        {
            match self
                .tessellator
                .tessellate_flui_path_dashed_stroke(path, paint, dash)
            {
                Ok((vertices, indices)) => {
                    self.scratch_positions.clear();
                    self.scratch_positions
                        .extend(vertices.iter().map(|v| v.position));
                    Self::draw_shaded_mesh(target, state, &self.scratch_positions, indices, paint);
                }
                Err(e) => {
                    tracing::warn!("Failed to tessellate dashed shaded path stroke: {}", e);
                }
            }
            return;
        }

        let key = self.path_cache.key(path, paint, max_scale);
        if let Some((positions, indices)) = self.path_cache.get(&key) {
            Self::draw_shaded_mesh(target, state, positions, indices, paint);
            return;
        }
        let result = if paint.style == PaintStyle::Fill {
            self.tessellator.tessellate_flui_path_fill(path, paint)
        } else {
            self.tessellator.tessellate_flui_path_stroke(path, paint)
        };
        match result {
            Ok((vertices, indices)) => {
                self.scratch_positions.clear();
                self.scratch_positions
                    .extend(vertices.iter().map(|v| v.position));
                Self::draw_shaded_mesh(target, state, &self.scratch_positions, indices, paint);
                self.path_cache
                    .insert_slices(&key, &self.scratch_positions, indices);
            }
            Err(e) => {
                tracing::warn!("Failed to tessellate shaded path: {}", e);
            }
        }
    }

    /// Record a closed-form shape's tessellated fallback in local space through
    /// `paint`'s gradient shader rather than its solid colour.
    pub(super) fn draw_shaded_tessellation<'a>(
        scratch_positions: &mut Vec<[f32; 2]>,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        tessellated: Result<(&'a [Vertex], &'a [u32]), impl std::fmt::Display>,
        paint: &Paint,
        shape: &str,
    ) {
        match tessellated {
            Ok((vertices, indices)) => {
                scratch_positions.clear();
                scratch_positions.extend(vertices.iter().map(|v| v.position));
                Self::draw_shaded_mesh(target, state, scratch_positions, indices, paint);
            }
            Err(e) => {
                tracing::warn!("Failed to tessellate shaded {shape}: {e}");
            }
        }
    }

    /// Paint local-space triangles with `paint`'s gradient shader; the
    /// triangles are the coverage.
    fn draw_shaded_mesh(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        positions: &[[f32; 2]],
        indices: &[u32],
        paint: &Paint,
    ) {
        let handled = Self::dispatch_shader(
            target,
            state,
            positions_bounds(positions),
            paint,
            ShaderGeometry::Mesh { positions, indices },
        );
        debug_assert!(
            handled,
            "BUG: dispatch_shader declined a shader shades_with_gradient_pipeline admitted"
        );
    }

    /// Transform vertices by the current CTM, then divert to SSAA.
    ///
    /// Factored out of `draw_path` so the transform+divert sequence is identical
    /// for cache-hit and cache-miss paths.
    ///
    /// `blend` is forwarded to `SsaaPathOp` and determines how the 1× tile is
    /// composited at replay time: tile-safe → `flush_texture_batch_premultiplied`
    /// with `blend_state_for(blend)`; advanced → `flush_advanced_layer`.
    ///
    /// `pub(super)` so the sibling `shapes` module (e.g. `draw_drrect`) can reuse
    /// the identical transform+divert sequence for tessellated fills.
    pub(super) fn submit_transformed_and_divert_to_ssaa(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        blend: BlendMode,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        let transform = state.current_transform();
        let m00 = transform.x_axis.x;
        let m01 = transform.x_axis.y;
        let m10 = transform.y_axis.x;
        let m11 = transform.y_axis.y;
        let tx = transform.w_axis.x;
        let ty = transform.w_axis.y;
        let vertices = vertices.into_iter().map(|mut v| {
            let x = v.position[0];
            let y = v.position[1];
            v.position = [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty];
            v
        });
        Self::divert_path_to_ssaa(target, state, vertices, indices, blend);
    }

    /// Draw indexed triangle geometry with per-vertex color + uv.
    ///
    /// # Validation
    ///
    /// Returns early (silently) on empty input or a color-count mismatch in
    /// debug builds (the mismatch is logged via `tracing::error!`).
    ///
    /// # `tex_coords` parameter
    ///
    /// The per-vertex uv extraction IS implemented (the `tex_coords` slice is
    /// consumed at the per-vertex loop, copied into `Vertex::tex_coord`, and
    /// baked into the GPU vertex buffer).  What is NOT yet wired is the
    /// **texture-binding pipeline path**: `PipelineKey::from_paint(paint)`
    /// returns a solid-color pipeline today, so the uv values reach the vertex
    /// shader but the fragment shader has no texture to sample.  A textured
    /// pipeline-key variant is a follow-up audit item; until then `tex_coords`
    /// callers pre-populate the vertex stream for forward-compat.
    #[expect(
        clippy::too_many_arguments,
        reason = "the batcher, its record target and its state are disjoint FramePainter borrows; \
                  the positions, colours, uvs, indices and paint each feed the mesh"
    )]
    pub(crate) fn draw_vertices(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        vertices: &[Point<f64>],
        colors: Option<&[Color]>,
        tex_coords: Option<&[Point<f64>]>,
        indices: &[u16],
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        #[cfg(debug_assertions)]
        tracing::trace!(
            "DrawBatcher::draw_vertices: vertices={}, indices={}",
            vertices.len(),
            indices.len()
        );

        // Validate input: non-empty, matching color/tex_coord lengths, finite
        // coordinates, and every index within `0..vertices.len()`.
        if vertices.is_empty() || indices.is_empty() {
            return;
        }

        if let Some(colors_arr) = colors
            && colors_arr.len() != vertices.len()
        {
            #[cfg(debug_assertions)]
            tracing::error!(
                "DrawVertices: color count ({}) doesn't match vertex count ({})",
                colors_arr.len(),
                vertices.len()
            );
            return;
        }

        if !vertices
            .iter()
            .all(|pos| pos.x.is_finite() && pos.y.is_finite())
        {
            return;
        }

        if let Some(uvs) = tex_coords
            && (uvs.len() != vertices.len()
                || !uvs.iter().all(|uv| uv.x.is_finite() && uv.y.is_finite()))
        {
            return;
        }

        let vertex_count = vertices.len();
        if !indices.iter().all(|&i| usize::from(i) < vertex_count) {
            #[cfg(debug_assertions)]
            tracing::error!(
                "DrawVertices: index out of bounds for vertex count ({})",
                vertex_count
            );
            return;
        }

        let default_color = paint.color;
        let gpu_vertices = vertices.iter().enumerate().map(|(i, pos)| {
            let color = colors
                .and_then(|c| c.get(i))
                .copied()
                .unwrap_or(default_color);

            let uv = tex_coords
                .and_then(|tc| tc.get(i))
                .map_or([0.0, 0.0], |p| [p.x, p.y]);

            Vertex {
                position: [(pos.x as f32), (pos.y as f32)],
                color: color.to_rgba_f32_array(),
                tex_coord: (uv).map(|v| v as f32),
            }
        });

        self.scratch_indices.clear();
        self.scratch_indices
            .extend(indices.iter().map(|&i| u32::from(i)));

        let pipeline_key = if paint.blend_mode == BlendMode::SrcOver {
            PipelineKey::alpha_blend()
        } else {
            PipelineKey::from_paint(paint)
        };

        Self::submit_transformed_geometry(
            target,
            state,
            gpu_vertices,
            &self.scratch_indices,
            pipeline_key,
        );
    }
}

// ─── Module-level helpers ─────────────────────────────────────────────────────

/// The local-space bounding box of tessellated positions; empty at the origin
/// for no positions.
fn positions_bounds(positions: &[[f32; 2]]) -> Rect<f64> {
    let Some(&[x, y]) = positions.first() else {
        return Rect::ZERO;
    };
    let start = [f64::from(x), f64::from(y), f64::from(x), f64::from(y)];
    let [left, top, right, bottom] = positions.iter().fold(start, |[l, t, r, b], &[x, y]| {
        let (x, y) = (f64::from(x), f64::from(y));
        [l.min(x), t.min(y), r.max(x), b.max(y)]
    });
    Rect::from_ltrb(left, top, right, bottom)
}

/// Compute the device-pixel² area of a path's axis-aligned bounding box,
/// scaled by the current CTM (so the area reflects actual screen size).
///
/// Uses `path.compute_bounds()` — a pure computation over path commands with
/// no tessellation. The CTM area scale is applied via `state.area_scale()` (the
/// absolute determinant of the 2D linear part of the CTM), which is correct for
/// anisotropic transforms. Under uniform scale `s`, `area_scale() == s²`.
///
/// Used exclusively by `draw_path` to decide SSAA eligibility.
fn path_aabb_area_device_px_sq(path: &Path, state: &GpuStateStack) -> f32 {
    let local_bounds = path.compute_bounds();
    let w = local_bounds.width().max(0.0) as f32;
    let h = local_bounds.height().max(0.0) as f32;
    // area_scale() = |det(M_2d)| maps local area → device-pixel² area correctly
    // under rotation, shear, and anisotropic scale. max_scale² overestimates for
    // anisotropic scale (e.g. scale(0.5, 10) → max_scale²=100, area_scale=5).
    w * h * state.area_scale()
}

#[cfg(test)]
mod tests {
    use super::super::SegmentPool;
    use super::*;

    #[test]
    fn draw_vertices_rejects_out_of_bounds_indices_and_non_finite_coords() {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
        };
        let state = GpuStateStack::new();
        let paint = Paint::fill(Color::RED);

        // Out-of-bounds index (99 >= 3) must be rejected without emitting geometry.
        let tri = [
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(0.0, 10.0),
        ];
        batcher.draw_vertices(&mut target, &state, &tri, None, None, &[0, 1, 99], &paint);
        assert!(
            target.segment.vertices.is_empty() && target.segment.tess_batches.is_empty(),
            "out-of-bounds vertex index must be rejected"
        );

        // Non-finite vertex position must be rejected.
        let nan_tri = [
            Point::new(f64::NAN, 0.0),
            Point::new(10.0, 0.0),
            Point::new(0.0, 10.0),
        ];
        batcher.draw_vertices(
            &mut target,
            &state,
            &nan_tri,
            None,
            None,
            &[0, 1, 2],
            &paint,
        );
        assert!(
            target.segment.vertices.is_empty() && target.segment.tess_batches.is_empty(),
            "non-finite vertex position must be rejected"
        );

        // Non-finite tex_coord must be rejected.
        let bad_uv = [
            Point::new(f64::INFINITY, 0.0),
            Point::new(1.0, 0.0),
            Point::new(0.0, 1.0),
        ];
        batcher.draw_vertices(
            &mut target,
            &state,
            &tri,
            None,
            Some(&bad_uv),
            &[0, 1, 2],
            &paint,
        );
        assert!(
            target.segment.vertices.is_empty()
                && target.segment.tess_batches.is_empty()
                && target.order.is_empty(),
            "non-finite tex_coord must be rejected"
        );

        // Mismatched tex_coord length must be rejected.
        let short_uv = [Point::new(0.0, 0.0)];
        batcher.draw_vertices(
            &mut target,
            &state,
            &tri,
            None,
            Some(&short_uv),
            &[0, 1, 2],
            &paint,
        );
        assert!(
            target.segment.vertices.is_empty()
                && target.segment.tess_batches.is_empty()
                && target.order.is_empty(),
            "mismatched tex_coord length must be rejected"
        );
    }

    #[test]
    fn draw_line_rejects_non_finite_inputs_even_on_tessellation_path() {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
        };
        let state = GpuStateStack::new();
        // BlendMode::Plus bypasses `try_draw_sdf_line` and hits `tessellate_line`,
        // sealing any emitted batch into `draw_order`.
        let mut paint = Paint::stroke(Color::BLUE, 2.0);
        paint.blend_mode = BlendMode::Plus;

        batcher.draw_line(
            &mut target,
            &state,
            Point::new(f64::NAN, 0.0),
            Point::new(10.0, 10.0),
            &paint,
        );
        batcher.draw_line(
            &mut target,
            &state,
            Point::new(0.0, 0.0),
            Point::new(f64::INFINITY, 10.0),
            &paint,
        );
        let mut bad_width = paint;
        bad_width.stroke_width = f64::NAN;
        batcher.draw_line(
            &mut target,
            &state,
            Point::new(0.0, 0.0),
            Point::new(10.0, 10.0),
            &bad_width,
        );
        assert!(
            target.segment.vertices.is_empty()
                && target.segment.tess_batches.is_empty()
                && target.order.is_empty(),
            "non-finite line endpoints or stroke_width must emit no geometry"
        );
    }
}
