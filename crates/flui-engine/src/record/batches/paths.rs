//! Path, vertices, line, and shadow record methods: draw_path, draw_vertices, line, draw_shadow.

use crate::pipelines::variants::{self, PipelineKey};
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{paint::BlendMode, paint::Paint, paint::PaintStyle};
use flui_painting::{paint::Path, styling::Color};

use super::{
    super::{
        command_ir::{DrawItem, DrawSegment},
        state_stack::GpuStateStack,
        vertex::Vertex,
    },
    DrawBatcher, ShaderGeometry,
};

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
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        if paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && paint.dash_pattern.is_none()
            && Self::try_draw_sdf_line(segment, draw_order, state, p1, p2, paint)
        {
            return;
        }

        self.prime_tessellator_scale(state);
        if Self::shades_with_gradient_pipeline(paint) {
            let tessellated = self.tessellator.tessellate_line(p1, p2, paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                segment,
                draw_order,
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
                    segment,
                    draw_order,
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

    /// Record a multi-layer approximated drop shadow for `path`.
    ///
    /// # State mutation
    ///
    /// This method takes `state: &mut GpuStateStack` because each blur layer
    /// applies a per-layer translate via `state.save()` / `state.translate()`
    /// / `state.restore()`.  The save/restore balance is maintained strictly:
    /// every iteration pushes exactly one save and pops it before the next
    /// iteration.  The net depth change across the entire call is zero, so the
    /// frame-boundary `debug_assert_balanced` remains satisfied.
    ///
    /// # Algorithm
    ///
    /// Material Design-style multi-pass approximation: the shadow path is
    /// tessellated `num_layers` times (≤ 8) with geometrically decreasing alpha
    /// to simulate radial blur.  The tessellator scale is primed **once** before
    /// the loop — the per-layer `translate` does not change scale, so the
    /// flatten tolerance captured before the loop is correct for every layer.
    ///
    /// `draw_shadow` does not read opacity — no opacity baking is performed.
    pub(crate) fn draw_shadow(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &mut GpuStateStack,
        path: &Path,
        color: Color,
        elevation: f32,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        let blur_radius = elevation.max(0.0);
        let offset_y = elevation / 2.0;

        if blur_radius < 0.1 {
            return;
        }

        // Rounded-rectangle shadows (Material Card / FAB / Dialog / Chip, …)
        // take the analytical single-pass Gaussian path: one instance, a soft
        // correct penumbra. The multi-layer translated-fill fallback below
        // bands and hardens exactly at the low elevations Material uses most —
        // a 1.0-elevation card otherwise gets a single ~0.75px-offset copy,
        // i.e. no visible soft shadow at all.
        if let Some(rrect) = path.analytic_shadow_rrect() {
            Self::draw_analytic_rrect_shadow(segment, state, &rrect, color, elevation);
            return;
        }

        // Max 8 layers for performance.
        let num_layers = (blur_radius / 2.0).ceil().min(8.0) as usize;

        if num_layers == 0 {
            return;
        }

        let alpha_per_layer = color.opacity() / num_layers as f32;

        // Prime the tessellator's flatten tolerance to the current CTM scale so
        // shadow curves don't facet on HiDPI / scaled frames. The per-layer
        // `translate` below only shifts the path (no scale change), so the scale
        // captured here is correct for every layer. Without this, the shadow
        // path would tessellate at whatever `max_scale` a previous draw left
        // behind (stale-scale hazard).
        self.prime_tessellator_scale(state);

        for i in 0..num_layers {
            let offset_scale = (i as f32 + 1.0) / num_layers as f32;
            let current_blur = blur_radius * offset_scale;

            let shadow_alpha = alpha_per_layer * (1.0 - offset_scale * 0.5);
            let shadow_color = color.with_opacity(f64::from(shadow_alpha));
            let shadow_paint = Paint::fill(shadow_color);

            // Push a per-layer translate so the tessellated geometry is baked
            // at the offset position (`submit_transformed_geometry` reads the
            // CTM at call time — shape.wgsl has no model matrix).
            state.save();
            state.translate(Offset::new(
                f64::from(current_blur * 0.5),
                f64::from(offset_y + current_blur * 0.5),
            ));

            match self
                .tessellator
                .tessellate_flui_path_fill(path, &shadow_paint)
            {
                Ok((vertices, indices)) => {
                    Self::submit_transformed_geometry(
                        segment,
                        draw_order,
                        state,
                        vertices.iter().copied(),
                        indices,
                        PipelineKey::alpha_blend(),
                    );
                }
                Err(e) => {
                    tracing::error!("Failed to tessellate shadow path: {}", e);
                }
            }

            state.restore();
        }
    }

    /// Emit a rounded-rectangle drop shadow through the analytical Gaussian
    /// pipeline (`shadow.wgsl`). The world transform is baked into device space
    /// here — the shadow instance shader carries no model matrix — so the rect,
    /// corner radius, blur, and offset are all pre-scaled by the CTM.
    ///
    /// The elevation → (blur, offset, alpha) curve is a deliberately tuned
    /// approximation of a Material penumbra, not a 1:1 Skia ambient+key-light
    /// reproduction — shadow shaping is a sanctioned leapfrog area.
    fn draw_analytic_rrect_shadow(
        segment: &mut DrawSegment,
        state: &GpuStateStack,
        rrect: &flui_foundation::geometry::RRect,
        color: Color,
        elevation: f32,
    ) {
        let scale = state.max_scale();

        // Bake the CTM into the rectangle's endpoint coordinates.
        // An axis-aligned reflection or half-turn reverses these endpoints
        // on either axis, but the analytical SDF needs a positive extent.
        let top_left = state.apply_transform(Point::new(rrect.rect.left(), rrect.rect.top()));
        let bottom_right =
            state.apply_transform(Point::new(rrect.rect.right(), rrect.rect.bottom()));
        let ordered = |a: f64, b: f64| (a.min(b), a.max(b));
        let ((left, right), (top, bottom)) = if state.is_axis_aligned() {
            (
                ordered(top_left.x, bottom_right.x),
                ordered(top_left.y, bottom_right.y),
            )
        } else {
            ((top_left.x, bottom_right.x), (top_left.y, bottom_right.y))
        };
        let rect_pos = [left, top];
        let rect_size = [right - left, bottom - top];
        let corner_radius = rrect.top_left.x * f64::from(scale);

        // Elevation → shadow shape, in the same device space as `rect_pos`.
        let blur_sigma = elevation * scale;
        let offset = glam::Vec2::new(0.0, elevation * 0.5 * scale);

        // Material's `shadowColor` is opaque black, but a real elevation shadow
        // is a translucent penumbra — soften the core to a Material-like alpha.
        let shadow_color = color.with_opacity(f64::from(color.opacity()) * 0.32);

        let params = crate::record::effects::ShadowParams::new(offset, blur_sigma, shadow_color);
        Self::draw_shadow_rect(
            segment,
            state,
            (rect_pos).map(|v| v as f32),
            (rect_size).map(|v| v as f32),
            corner_radius as f32,
            &params,
        );
    }

    /// Record an analytical single-pass inner shadow clipped to `silhouette` (`shadow.wgsl`).
    #[expect(
        clippy::too_many_arguments,
        reason = "borrow-seam design: segment/state/opacity are disjoint FramePainter fields"
    )]
    pub(crate) fn draw_inset_shadow(
        segment: &mut DrawSegment,
        state: &GpuStateStack,
        opacity: f32,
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

        let silhouette = silhouette.normalized();
        let scale = f64::from(state.max_scale());
        if !(scale > 0.0 && scale.is_finite()) {
            return;
        }

        let top_left =
            state.apply_transform(Point::new(silhouette.rect.left(), silhouette.rect.top()));
        let bottom_right = state.apply_transform(Point::new(
            silhouette.rect.right(),
            silhouette.rect.bottom(),
        ));
        let ordered = |a: f64, b: f64| (a.min(b), a.max(b));
        let ((left, right), (top, bottom)) = if state.is_axis_aligned() {
            (
                ordered(top_left.x, bottom_right.x),
                ordered(top_left.y, bottom_right.y),
            )
        } else {
            ((top_left.x, bottom_right.x), (top_left.y, bottom_right.y))
        };
        let outer_w = right - left;
        let outer_h = bottom - top;
        if !(outer_w > 0.0 && outer_h > 0.0 && outer_w.is_finite() && outer_h.is_finite()) {
            return;
        }

        let shifted = state.apply_transform(Point::new(
            silhouette.rect.left() + offset.dx,
            silhouette.rect.top() + offset.dy,
        ));
        let dev_offset_x = shifted.x - top_left.x;
        let dev_offset_y = shifted.y - top_left.y;
        let spread_dev = spread * scale;
        let blur_sigma = (f64::from(sigma.get()) * scale) as f32;
        if blur_sigma <= 1e-5
            && dev_offset_x.abs() <= 1e-6
            && dev_offset_y.abs() <= 1e-6
            && spread_dev <= 0.0
        {
            return;
        }

        let mean_corner = 0.25
            * (silhouette.top_left.x.max(silhouette.top_left.y)
                + silhouette.top_right.x.max(silhouette.top_right.y)
                + silhouette.bottom_right.x.max(silhouette.bottom_right.y)
                + silhouette.bottom_left.x.max(silhouette.bottom_left.y));
        let outer_r = (mean_corner * scale).clamp(0.0, 0.5 * outer_w.min(outer_h));
        let inner_w = (outer_w - 2.0 * spread_dev).max(0.0);
        let inner_h = (outer_h - 2.0 * spread_dev).max(0.0);
        let inner_r = if inner_w > 0.0 && inner_h > 0.0 {
            (outer_r - spread_dev).clamp(0.0, 0.5 * inner_w.min(inner_h))
        } else {
            0.0
        };

        let tinted = if opacity < 1.0 {
            color.with_opacity(f64::from(color.opacity() * opacity))
        } else {
            color
        };
        let params = crate::record::effects::ShadowParams::new(
            glam::Vec2::new(dev_offset_x as f32, dev_offset_y as f32),
            blur_sigma,
            tinted,
        );
        let instance = crate::record::instancing::ShadowInstance::new_inset(
            [left as f32, top as f32],
            [outer_w as f32, outer_h as f32],
            outer_r as f32,
            [inner_w as f32, inner_h as f32],
            inner_r as f32,
            &params,
        );
        let _ = segment.shadow_batch.add(instance);
        segment.record_run(
            super::super::command_ir::DrawRun::Shadow(
                segment.shadow_batch.len().saturating_sub(1)..segment.shadow_batch.len(),
            ),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(&mut segment.shadow_scissors, state.current_scissor());
    }

    fn try_draw_sdf_line(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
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

        let scale = f64::from(state.max_scale().max(f32::EPSILON));
        let effective_width = if paint.stroke_width <= 0.0 {
            1.0 / scale
        } else {
            paint.stroke_width
        };
        if !(effective_width > 0.0 && effective_width.is_finite()) {
            return false;
        }

        let dx = p2.x - p1.x;
        let dy = p2.y - p1.y;
        let seg_len = dx.hypot(dy);
        if !seg_len.is_finite() {
            return false;
        }
        if seg_len <= 1e-9 && paint.stroke_cap == flui_painting::paint::StrokeCap::Butt {
            return true;
        }

        let (ux, uy) = if seg_len > 1e-9 {
            (dx / seg_len, dy / seg_len)
        } else {
            (1.0, 0.0)
        };
        let (nx, ny) = (-uy, ux);
        let half_w = effective_width * 0.5;
        let ext = match paint.stroke_cap {
            flui_painting::paint::StrokeCap::Butt => 0.0,
            flui_painting::paint::StrokeCap::Round | flui_painting::paint::StrokeCap::Square => {
                half_w
            }
        };
        let len_total = seg_len + 2.0 * ext;
        let corner_r = if paint.stroke_cap == flui_painting::paint::StrokeCap::Round {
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
        let linear = [
            combined.x_axis.x as f32,
            combined.x_axis.y as f32,
            combined.y_axis.x as f32,
            combined.y_axis.y as f32,
        ];
        let trans = [combined.w_axis.x as f32, combined.w_axis.y as f32];
        let w_f32 = len_total as f32;
        let h_f32 = effective_width as f32;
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
        );
        if !paint.anti_alias {
            instance = instance.aliased();
        }
        let clip_id = Self::intern_state_clip(segment, draw_order, state);
        let _ = segment.rect_batch.add(instance.with_clip_id(clip_id));
        segment.record_run(
            super::super::command_ir::DrawRun::Rect(
                segment.rect_batch.len().saturating_sub(1)..segment.rect_batch.len(),
            ),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(&mut segment.rect_scissors, state.current_scissor());
        true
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
    ///
    /// `draw_path` does not read opacity — no opacity baking is performed,
    /// consistent with the other record methods in this module.
    pub(crate) fn draw_path(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        // Snapshot world scale once: it drives flatten-tolerance in the tessellator
        // AND the cache-key bucket, so a single read guarantees they can never desync
        // (scale-1 geometry must not be reused at scale 8, which would facet).
        let max_scale = state.max_scale();
        self.tessellator.set_max_scale(max_scale);

        if Self::shades_with_gradient_pipeline(paint) {
            self.draw_shaded_path(segment, draw_order, state, path, paint, max_scale);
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
                        segment,
                        draw_order,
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
        //      - tile-safe (SrcOver, Dst, DstOver, DstOut, SrcATop, Xor, Plus):
        //        transparent SSAA padding is a no-op → composite with fixed-function
        //        premul blend at `blend_state_for(mode)`.
        //      - advanced (is_advanced()): dst-reading separable/non-separable modes
        //        → composite via `flush_advanced_layer` with the 1× tile as foreground.
        //      Coverage-destructive modes (Clear, Src, SrcIn, DstIn, SrcOut, DstATop,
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
                    &mut self.pool,
                    segment,
                    draw_order,
                    state,
                    vertices,
                    cached_indices,
                    blend,
                );
            } else {
                // Bake current_transform into vertices: shape.wgsl has no model matrix.
                Self::submit_transformed_geometry(
                    segment,
                    draw_order,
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
                let positions: Vec<[f32; 2]> = vertices.iter().map(|v| v.position).collect();
                self.path_cache.insert(&key, positions, indices.to_vec());

                if let Some(blend) = ssaa_blend {
                    Self::submit_transformed_and_divert_to_ssaa(
                        &mut self.pool,
                        segment,
                        draw_order,
                        state,
                        vertices.iter().copied(),
                        indices,
                        blend,
                    );
                } else {
                    Self::submit_transformed_geometry(
                        segment,
                        draw_order,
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
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        max_scale: f32,
    ) {
        let positions_of = |vertices: &[Vertex]| -> Vec<[f32; 2]> {
            vertices.iter().map(|v| v.position).collect::<Vec<_>>()
        };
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
                    Self::draw_shaded_mesh(
                        segment,
                        draw_order,
                        state,
                        &self.scratch_positions,
                        indices,
                        paint,
                    );
                }
                Err(e) => {
                    tracing::warn!("Failed to tessellate dashed shaded path stroke: {}", e);
                }
            }
            return;
        }

        let key = self.path_cache.key(path, paint, max_scale);
        if let Some((positions, indices)) = self.path_cache.get(&key) {
            Self::draw_shaded_mesh(segment, draw_order, state, positions, indices, paint);
            return;
        }
        let result = if paint.style == PaintStyle::Fill {
            self.tessellator.tessellate_flui_path_fill(path, paint)
        } else {
            self.tessellator.tessellate_flui_path_stroke(path, paint)
        };
        match result {
            Ok((vertices, indices)) => {
                let positions = positions_of(vertices);
                Self::draw_shaded_mesh(segment, draw_order, state, &positions, indices, paint);
                self.path_cache.insert(&key, positions, indices.to_vec());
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
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        tessellated: Result<(&'a [Vertex], &'a [u32]), impl std::fmt::Display>,
        paint: &Paint,
        shape: &str,
    ) {
        match tessellated {
            Ok((vertices, indices)) => {
                scratch_positions.clear();
                scratch_positions.extend(vertices.iter().map(|v| v.position));
                Self::draw_shaded_mesh(
                    segment,
                    draw_order,
                    state,
                    scratch_positions,
                    indices,
                    paint,
                );
            }
            Err(e) => {
                tracing::warn!("Failed to tessellate shaded {shape}: {e}");
            }
        }
    }

    /// Paint local-space triangles with `paint`'s gradient shader; the
    /// triangles are the coverage.
    fn draw_shaded_mesh(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        positions: &[[f32; 2]],
        indices: &[u32],
        paint: &Paint,
    ) {
        let handled = Self::dispatch_shader(
            segment,
            draw_order,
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
        pool: &mut super::SegmentPool,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        blend: BlendMode,
    ) {
        if segment.recording_result().is_err() {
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
        Self::divert_path_to_ssaa(pool, segment, draw_order, state, vertices, indices, blend);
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
    ///
    /// `draw_vertices` does not read opacity — no opacity baking is performed,
    /// consistent with the other record methods in this module.
    #[expect(
        clippy::too_many_arguments,
        reason = "borrow-seam design: segment/draw_order/state are disjoint FramePainter fields \
                  passed as separate borrows; vertex geometry slices are all necessary"
    )]
    pub(crate) fn draw_vertices(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        vertices: &[Point<f64>],
        colors: Option<&[Color]>,
        tex_coords: Option<&[Point<f64>]>,
        indices: &[u16],
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        #[cfg(debug_assertions)]
        tracing::trace!(
            "DrawBatcher::draw_vertices: vertices={}, indices={}",
            vertices.len(),
            indices.len()
        );

        // Validate input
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
            segment,
            draw_order,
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
