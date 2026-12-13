//! Primitive shape record methods: rect, rrect, circle, oval, drrect, arc.

use crate::pipelines::variants::{self, PipelineKey};
use flui_foundation::geometry::{Point, RRect, Rect};
use flui_painting::{paint::BlendMode, paint::Paint, paint::PaintStyle};

use super::{
    super::{
        command_ir::DrawItem,
        command_ir::DrawRun,
        command_ir::DrawSegment,
        state_stack::{Fitted, GpuStateStack, NotSnapped},
        vertex::Vertex,
    },
    DrawBatcher, ShaderGeometry,
};

// Preserve local extents before f32 packing, including reflected geometry.
pub(super) fn affine_rect_instance(
    segment: &mut DrawSegment,
    state: &GpuStateStack,
    bounds: Rect<f64>,
    color: flui_painting::styling::Color,
    radii: [f32; 4],
    route: NotSnapped,
) -> Option<crate::record::instancing::RectInstance> {
    let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
    let admitted = crate::record::clip_geometry::ValidatedAffine::try_new(matrix)
        .and_then(|affine| affine.map_bounds(bounds));
    match admitted {
        Ok(Some(_)) => {}
        Ok(None) => return None,
        Err(error) => {
            segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Geometry(error));
            return None;
        }
    }
    let origin = matrix * glam::dvec4(bounds.left(), bounds.top(), 0.0, 1.0);
    let lx0 = matrix.x_axis.x as f32;
    let ly0 = matrix.x_axis.y as f32;
    let lx1 = matrix.y_axis.x as f32;
    let ly1 = matrix.y_axis.y as f32;
    let ox = origin.x as f32;
    let oy = origin.y as f32;
    let w = bounds.width() as f32;
    let h = bounds.height() as f32;
    let det_f32 = lx0 * ly1 - ly0 * lx1;
    let corners_finite = [
        (ox, oy),
        (ox + lx0 * w, oy + ly0 * w),
        (ox + lx1 * h, oy + ly1 * h),
        (ox + lx0 * w + lx1 * h, oy + ly0 * w + ly1 * h),
    ]
    .into_iter()
    .all(|(cx, cy)| cx.is_finite() && cy.is_finite());
    if !(w > 0.0
        && h > 0.0
        && w.is_finite()
        && h.is_finite()
        && det_f32.is_finite()
        && det_f32 != 0.0
        && corners_finite
        && radii.iter().all(|r| r.is_finite()))
    {
        segment
            .budget
            .record_error(crate::record::command_ir::RecordError::Geometry(
                crate::error::GeometryError::Unrepresentable {
                    context: "shape affine packing",
                },
            ));
        return None;
    }
    Some(
        crate::record::instancing::RectInstance::with_affine_transform(
            [0.0, 0.0, w, h],
            color,
            radii,
            [lx0, ly0, lx1, ly1],
            [ox, oy],
            route,
        ),
    )
}

/// The four device corners of a fitted rectangle, clockwise from the top
/// left: the four-vertex route's rectangle on the grid (ADR-0425 §4).
fn fitted_corners(fitted: &crate::record::state_stack::Fitted) -> [Point<f64>; 4] {
    let device = fitted.device();
    [
        Point::new(device.left(), device.top()),
        Point::new(device.right(), device.top()),
        Point::new(device.right(), device.bottom()),
        Point::new(device.left(), device.bottom()),
    ]
}

/// The four device corners of `rect` under the drawing transform, clockwise
/// from the top left: the four-vertex route between pixels, for `route`.
fn affine_corners(state: &GpuStateStack, rect: Rect<f64>, route: NotSnapped) -> [Point<f64>; 4] {
    let _ = route;
    [
        state.apply_transform(Point::new(rect.left(), rect.top())),
        state.apply_transform(Point::new(rect.right(), rect.top())),
        state.apply_transform(Point::new(rect.right(), rect.bottom())),
        state.apply_transform(Point::new(rect.left(), rect.bottom())),
    ]
}

/// The ink of a stroke of `rect` as two shapes, the ring a fill of their
/// difference covers: the rectangle moved out and in by half the width, the
/// outer corners rounded by half the width under a round join (ADR-0425 §4).
/// `Err(Shape)` for a dash or a bevel, whose ink is no ring of two such
/// shapes, and for a stroke at least as wide as the rectangle on an axis, which
/// leaves no inner shape; `Err(Thin)` for a hairline or a width that is not a
/// positive number.
fn rect_stroke_ink(rect: Rect<f64>, paint: &Paint) -> Result<(RRect, RRect), NotSnapped> {
    let width = paint.stroke_width;
    if width.is_nan() || width <= 0.0 {
        return Err(NotSnapped::Thin);
    }
    if paint.dash_pattern.is_some()
        || paint.stroke_join == flui_painting::paint::StrokeJoin::Bevel
        || !(rect.width() > width && rect.height() > width)
    {
        return Err(NotSnapped::Shape);
    }
    let half = width * 0.5;
    let outer_rect = Rect::from_ltrb(
        rect.left() - half,
        rect.top() - half,
        rect.right() + half,
        rect.bottom() + half,
    );
    let inner_rect = Rect::from_ltrb(
        rect.left() + half,
        rect.top() + half,
        rect.right() - half,
        rect.bottom() - half,
    );
    let outer = if paint.stroke_join == flui_painting::paint::StrokeJoin::Round {
        RRect::from_rect_circular(outer_rect, half)
    } else {
        RRect::from_rect(outer_rect)
    };
    Ok((outer, RRect::from_rect(inner_rect)))
}

// GPU rendering routinely converts between f32/u8/u32 for pixel coordinates,
// color channels, and buffer indices. These truncations are intentional.
impl DrawBatcher {
    /// Record a filled rectangle or a stroked rectangle.
    ///
    /// Shader/gradient fills are dispatched first: when `paint.style` is
    /// `Fill` and `paint.has_shader()`, `dispatch_shader` is called and the
    /// method returns early. A gradient stroke paints its tessellated outline.
    pub(crate) fn draw_rect(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        opacity: f32,
        rect: Rect<f64>,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        // Shader/gradient fill — dispatch before any opacity or color work.
        // Advanced blend modes are handled inside dispatch_shader:
        // an isolated DrawSegment is pushed as DrawItem::AdvancedShape so the
        // replay loop can dst-read blend without coupling the gradient path to
        // the tessellator funnel (add_tessellated_with_key).
        if paint.style == PaintStyle::Fill
            && paint.has_shader()
            && Self::dispatch_shader(
                segment,
                draw_order,
                state,
                rect,
                paint,
                ShaderGeometry::RoundedBox([0.0; 4]),
            )
        {
            return;
        }

        if paint.style == PaintStyle::Fill {
            let color = if opacity < 1.0 {
                paint
                    .color
                    .with_opacity(f64::from(paint.color.opacity() * opacity))
            } else {
                paint.color
            };

            // The instanced fast path renders with a hardcoded SrcOver
            // (ALPHA_BLENDING) pipeline. Non-SrcOver blend modes must route
            // through the tessellated path, whose pipeline is selected per
            // `PipelineKey::from_paint` (fixed-function Porter-Duff).
            if paint.blend_mode == BlendMode::SrcOver {
                // Every rectangle parallel to the axes goes through the grid
                // (ADR-0425 §4): its fitted device rectangle is baked under the
                // identity affine. Anti-aliasing selects the aliased flag only;
                // a fitted edge has coverage 0 or 1 either way.
                let mut instance = match state.fit_edges(rect) {
                    Ok(fitted) => crate::record::instancing::RectInstance::rect(&fitted, color),
                    Err(NotSnapped::Thin) if !(rect.width() > 0.0 && rect.height() > 0.0) => {
                        return;
                    }
                    // Off the grid or thinner than a device pixel: the local
                    // bounds and the full 2x3 affine go to the GPU. The vertex
                    // shader applies `device = M*local + t`; the fragment SDF
                    // evaluates in local space, so `fwidth(dist)` gives
                    // ~1-device-px AA under any affine.
                    Err(route) => {
                        let Some(instance) =
                            affine_rect_instance(segment, state, rect, color, [0.0; 4], route)
                        else {
                            return;
                        };
                        instance
                    }
                };
                if !paint.anti_alias {
                    instance = instance.aliased();
                }
                let clip_id = Self::intern_state_clip(segment, draw_order, state);
                let _ = segment
                    .rect_batch
                    .add_budgeted(&mut segment.budget, instance.with_clip_id(clip_id));
                segment.record_run(
                    DrawRun::Rect(
                        segment.rect_batch.len().saturating_sub(1)..segment.rect_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
                    &mut segment.budget,
                    &mut segment.rect_scissors,
                    state.current_scissor(),
                );
            } else {
                // Slow path: any non-SrcOver blend mode.
                //
                // Routing: tile-safe and advanced modes → SSAA tile (AA'd);
                // coverage-destructive modes → tessellated (aliased, correct).
                // See `variants::is_tile_safe_for_ssaa` for the mode table.
                let [tl, tr, br, bl] = match state.fit_edges(rect) {
                    Ok(fitted) => fitted_corners(&fitted),
                    Err(route) => affine_corners(state, rect, route),
                };
                let rgba = color.to_rgba_f32_array();
                let vertices = [
                    Vertex {
                        position: [(tl.x as f32), (tl.y as f32)],
                        color: rgba,
                        tex_coord: [0.0, 0.0],
                    },
                    Vertex {
                        position: [(tr.x as f32), (tr.y as f32)],
                        color: rgba,
                        tex_coord: [1.0, 0.0],
                    },
                    Vertex {
                        position: [(br.x as f32), (br.y as f32)],
                        color: rgba,
                        tex_coord: [1.0, 1.0],
                    },
                    Vertex {
                        position: [(bl.x as f32), (bl.y as f32)],
                        color: rgba,
                        tex_coord: [0.0, 1.0],
                    },
                ];
                let indices = [0u32, 1, 2, 0, 2, 3];
                let mode = paint.blend_mode;
                let device_area = rect.width() * rect.height() * f64::from(state.area_scale());
                if variants::is_ssaa_eligible(mode, device_area as f32) {
                    // Vertices are already in device-pixel space (apply_transform was
                    // called above). Pass them directly to divert_path_to_ssaa.
                    Self::divert_path_to_ssaa(
                        &mut self.pool,
                        segment,
                        draw_order,
                        state,
                        vertices,
                        &indices,
                        mode,
                    );
                } else {
                    // Coverage-destructive modes or sub-threshold rects: tessellated path.
                    // Coverage-destructive: Clear/Src/SrcIn/DstIn/SrcOut/DstAtop/Modulate
                    // — routing through SSAA tile would zero dst pixels in the tile border.
                    Self::add_tessellated_with_key(
                        segment,
                        draw_order,
                        state,
                        vertices,
                        &indices,
                        PipelineKey::from_paint(paint),
                    );
                }
            }
        } else {
            // A stroke's ink goes through the grid as a ring (ADR-0425 §4); the
            // ring is tessellated as a fill whatever the paint's style. A dash, a
            // bevel or a stroke wider than its rectangle is tessellated as a stroke
            // between pixels.
            let route = match rect_stroke_ink(rect, paint) {
                Ok((outer, inner)) => match state.fit_ring(outer.rect, inner.rect) {
                    Ok(fitted) => {
                        self.draw_placed_ring(
                            segment,
                            draw_order,
                            state,
                            (outer, inner),
                            Ok(fitted),
                            paint,
                        );
                        return;
                    }
                    Err(route) => route,
                },
                Err(route) => route,
            };
            self.prime_tessellator_scale(state);
            if Self::shades_with_gradient_pipeline(paint) {
                let tessellated = self.tessellator.tessellate_rect_stroke(rect, paint, route);
                Self::draw_shaded_tessellation(
                    &mut self.scratch_positions,
                    segment,
                    draw_order,
                    state,
                    tessellated,
                    paint,
                    "rect stroke",
                );
                return;
            }
            if let Ok((vertices, indices)) =
                self.tessellator.tessellate_rect_stroke(rect, paint, route)
            {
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
    }

    /// Record a filled rounded rectangle or a stroked one.
    ///
    /// Shader/gradient fills are dispatched first: when `paint.style` is
    /// `Fill` and `paint.has_shader()`, `dispatch_shader` is called with the
    /// max per-corner radii and returns early. A gradient stroke paints its
    /// tessellated outline.
    pub(crate) fn draw_rrect(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        opacity: f32,
        rrect: RRect,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }
        // Every route below — shader, tessellated, instanced, stroke — draws
        // the radii fitted to the box exactly as `RRect::contains` hit-tests
        // them and the clip mask clips them.
        let rrect = rrect.normalized();

        // Shader/gradient fill — dispatch before any opacity or color work.
        // Advanced blend modes are handled inside dispatch_shader.
        if paint.style == PaintStyle::Fill && paint.has_shader() {
            let corner_radii = [
                rrect.top_left.x.max(rrect.top_left.y),
                rrect.top_right.x.max(rrect.top_right.y),
                rrect.bottom_right.x.max(rrect.bottom_right.y),
                rrect.bottom_left.x.max(rrect.bottom_left.y),
            ];
            if Self::dispatch_shader(
                segment,
                draw_order,
                state,
                rrect.bounding_rect(),
                paint,
                ShaderGeometry::RoundedBox(corner_radii.map(|v| v as f32)),
            ) {
                return;
            }
        }

        if paint.style == PaintStyle::Fill {
            let color = if opacity < 1.0 {
                paint
                    .color
                    .with_opacity(f64::from(paint.color.opacity() * opacity))
            } else {
                paint.color
            };

            // The instanced fast path renders with a hardcoded SrcOver pipeline.
            // A non-SrcOver blend mode must route through the tessellated path.
            if paint.blend_mode != BlendMode::SrcOver {
                // Non-SrcOver rrect routing:
                // - tile-safe or advanced + above area threshold → SSAA tile (AA'd)
                // - coverage-destructive or sub-threshold → tessellated (aliased, correct)
                let mode = paint.blend_mode;
                let fill_paint = Paint::fill(color).with_blend_mode(mode);
                self.prime_tessellator_scale(state);
                match self.tessellator.tessellate_rrect(rrect, &fill_paint) {
                    Ok((vertices, indices)) => {
                        let device_area = rrect.bounding_rect().width()
                            * rrect.bounding_rect().height()
                            * f64::from(state.area_scale());
                        let ssaa_eligible = variants::is_ssaa_eligible(mode, device_area as f32);
                        if ssaa_eligible {
                            Self::submit_transformed_and_divert_to_ssaa(
                                &mut self.pool,
                                segment,
                                draw_order,
                                state,
                                vertices.iter().copied(),
                                indices,
                                mode,
                            );
                        } else {
                            let key = PipelineKey::from_paint(&fill_paint);
                            Self::submit_transformed_geometry(
                                segment,
                                draw_order,
                                state,
                                vertices.iter().copied(),
                                indices,
                                key,
                            );
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Failed to tessellate blended rrect: {}", e);
                    }
                }
                return;
            }

            // SrcOver rrect: preserve local curvature through non-translation transforms.
            let radii = [
                rrect.top_left.x.max(rrect.top_left.y).max(0.0) as f32,
                rrect.top_right.x.max(rrect.top_right.y).max(0.0) as f32,
                rrect.bottom_right.x.max(rrect.bottom_right.y).max(0.0) as f32,
                rrect.bottom_left.x.max(rrect.bottom_left.y).max(0.0) as f32,
            ];
            Self::record_rounded_box_fill(
                segment,
                draw_order,
                state,
                rrect.rect,
                color,
                radii,
                paint.anti_alias,
                false,
            );
        } else {
            if let Some(outer) = super::bands::stroke_band_outer(&rrect, paint)
                && Self::try_record_concentric_band(
                    segment,
                    draw_order,
                    state,
                    &outer,
                    paint.stroke_width,
                    paint,
                )
            {
                return;
            }
            // Any other stroke of a rounded rect tessellates.
            self.prime_tessellator_scale(state);
            if Self::shades_with_gradient_pipeline(paint) {
                let tessellated = self.tessellator.tessellate_rrect(rrect, paint);
                Self::draw_shaded_tessellation(
                    &mut self.scratch_positions,
                    segment,
                    draw_order,
                    state,
                    tessellated,
                    paint,
                    "rrect stroke",
                );
                return;
            }
            if let Ok((vertices, indices)) = self.tessellator.tessellate_rrect(rrect, paint) {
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
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared rounded-box / superellipse SDF batch helper over disjoint recording state"
    )]
    fn record_rounded_box_fill(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        rect: Rect<f64>,
        color: flui_painting::styling::Color,
        radii: [f32; 4],
        anti_alias: bool,
        superellipse: bool,
    ) {
        if !(rect.width() > 0.0 && rect.height() > 0.0 && rect.is_finite()) {
            return;
        }
        let mut instance = match state.fit_edges(rect) {
            // The bounds go through the grid (ADR-0425 §4); the radii keep
            // their recorded values, clamped to the fitted size, and the corner
            // curves stay anti-aliased.
            Ok(fitted) => {
                let device = fitted.device();
                let packed = [
                    device.left() as f32,
                    device.top() as f32,
                    device.right() as f32,
                    device.bottom() as f32,
                ];
                if !(packed.into_iter().all(f32::is_finite) && radii.iter().all(|r| r.is_finite()))
                {
                    segment
                        .budget
                        .record_error(crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::Unrepresentable {
                                context: "shape rect packing",
                            },
                        ));
                    return;
                }
                let scale = state
                    .ctm()
                    .pixel_frame()
                    .expect("BUG: a fitted rectangle is fitted on a Direct grid")
                    .scale();
                crate::record::instancing::RectInstance::rounded_rect_corners(
                    &fitted, scale, color, radii,
                )
            }
            Err(route) => {
                let Some(instance) =
                    affine_rect_instance(segment, state, rect, color, radii, route)
                else {
                    return;
                };
                instance
            }
        };
        if superellipse {
            instance = instance.superellipse();
        }
        if !anti_alias {
            instance = instance.aliased();
        }
        let clip_id = Self::intern_state_clip(segment, draw_order, state);
        let _ = segment
            .rect_batch
            .add_budgeted(&mut segment.budget, instance.with_clip_id(clip_id));
        segment.record_run(
            DrawRun::Rect(segment.rect_batch.len().saturating_sub(1)..segment.rect_batch.len()),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(
            &mut segment.budget,
            &mut segment.rect_scissors,
            state.current_scissor(),
        );
    }

    /// Record a filled or stroked rounded superellipse (`n = 4` squircle).
    ///
    /// Circular-corner `SrcOver` solid fills batch into `segment.rect_batch` via the
    /// `sdRoundedSuperellipse` SDF path (`RectInstance::superellipse`); shader fills,
    /// non-`SrcOver` blends, elliptical corners, and strokes route through
    /// `Path::from_rsuperellipse`.
    pub(crate) fn draw_rsuperellipse(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        opacity: f32,
        rsuperellipse: flui_foundation::geometry::RSuperellipse,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        let corners = [
            rsuperellipse.tl_radius(),
            rsuperellipse.tr_radius(),
            rsuperellipse.br_radius(),
            rsuperellipse.bl_radius(),
        ];

        if paint.style == PaintStyle::Fill
            && paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && crate::record::instancing::is_direct_circular_box(
                rsuperellipse.outer_rect(),
                corners,
            )
        {
            let color = if opacity < 1.0 {
                paint
                    .color
                    .with_opacity(f64::from(paint.color.opacity() * opacity))
            } else {
                paint.color
            };
            let radii = [
                corners[0].x as f32,
                corners[1].x as f32,
                corners[2].x as f32,
                corners[3].x as f32,
            ];
            Self::record_rounded_box_fill(
                segment,
                draw_order,
                state,
                rsuperellipse.outer_rect(),
                color,
                radii,
                paint.anti_alias,
                true,
            );
            return;
        }

        let path = flui_painting::paint::Path::from_rsuperellipse(rsuperellipse);
        if opacity < 1.0 && !paint.has_shader() {
            let mut modulated = paint.clone();
            modulated.color = paint
                .color
                .with_opacity(f64::from(paint.color.opacity() * opacity));
            self.draw_path(segment, draw_order, state, &path, &modulated);
        } else {
            self.draw_path(segment, draw_order, state, &path, paint);
        }
    }

    /// Record a filled circle or a stroked circle.
    ///
    /// Shader/gradient fills are dispatched first: when `paint.style` is
    /// `Fill` and `paint.has_shader()`, `dispatch_shader` is called with
    /// `[radius; 4]` corner radii and the center±radius bounding rect, then
    /// returns early. A gradient stroke paints its tessellated outline.
    #[expect(
        clippy::too_many_arguments,
        reason = "borrow-seam design: segment/draw_order/state/opacity are disjoint FramePainter \
                  fields passed as separate borrows; merging them into a context struct defeats \
                  the disjoint-field borrow split"
    )]
    pub(crate) fn draw_circle(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        opacity: f32,
        center: Point<f64>,
        radius: f32,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }
        if !center.x.is_finite() || !center.y.is_finite() || !radius.is_finite() {
            segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Geometry(
                    crate::error::GeometryError::NonFinite { context: "circle" },
                ));
            return;
        }
        if radius <= 0.0 {
            return;
        }

        // Shader/gradient fill — dispatch before any opacity or color work.
        // Advanced blend modes are handled inside dispatch_shader.
        if paint.style == PaintStyle::Fill && paint.has_shader() {
            let diameter = f64::from(radius) * 2.0;
            let bounds = Rect::from_xywh(
                center.x - f64::from(radius),
                center.y - f64::from(radius),
                diameter,
                diameter,
            );
            if Self::dispatch_shader(
                segment,
                draw_order,
                state,
                bounds,
                paint,
                ShaderGeometry::RoundedBox([radius; 4]),
            ) {
                return;
            }
        }

        if paint.style == PaintStyle::Fill {
            let color = if opacity < 1.0 {
                paint
                    .color
                    .with_opacity(f64::from(paint.color.opacity() * opacity))
            } else {
                paint.color
            };

            // The instanced fast path renders with a hardcoded SrcOver pipeline;
            // non-SrcOver blend modes route through tessellation (aliased unless the
            // shape is large and tile-safe enough for the SSAA tile).
            if paint.blend_mode == BlendMode::SrcOver {
                let m = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
                let affine = match crate::record::clip_geometry::ValidatedAffine::try_new(m) {
                    Ok(affine) => affine,
                    Err(error) => {
                        segment
                            .budget
                            .record_error(crate::record::command_ir::RecordError::Geometry(error));
                        return;
                    }
                };
                if affine.is_empty() {
                    return;
                }
                let r = f64::from(radius);
                let origin = m * glam::dvec4(center.x, center.y, 0.0, 1.0);
                let tx = origin.x as f32;
                let ty = origin.y as f32;
                let instance = if state.is_axis_aligned() {
                    let sx = m.x_axis.x.hypot(m.x_axis.y) as f32;
                    let sy = m.y_axis.x.hypot(m.y_axis.y) as f32;
                    if sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0 {
                        if !(tx.is_finite() && ty.is_finite()) {
                            segment.budget.record_error(
                                crate::record::command_ir::RecordError::Geometry(
                                    crate::error::GeometryError::Unrepresentable {
                                        context: "circle affine packing",
                                    },
                                ),
                            );
                            return;
                        }
                        crate::record::instancing::CircleInstance::new(
                            Point::new(origin.x, origin.y),
                            radius,
                            color,
                            [sx, sy],
                        )
                    } else {
                        let linear_cols = [
                            (m.x_axis.x * r) as f32,
                            (m.x_axis.y * r) as f32,
                            (m.y_axis.x * r) as f32,
                            (m.y_axis.y * r) as f32,
                        ];
                        if !(linear_cols.iter().all(|v| v.is_finite())
                            && tx.is_finite()
                            && ty.is_finite())
                        {
                            segment.budget.record_error(
                                crate::record::command_ir::RecordError::Geometry(
                                    crate::error::GeometryError::Unrepresentable {
                                        context: "circle affine packing",
                                    },
                                ),
                            );
                            return;
                        }
                        crate::record::instancing::CircleInstance::with_affine_transform(
                            linear_cols,
                            color,
                            [tx, ty],
                        )
                    }
                } else {
                    // Affine instanced path: rotated/skewed SrcOver circle.
                    //
                    // Encode the circle as a unit sphere (radius=1, center=origin) with
                    // the full affine M_world * r baked into the linear columns in f64
                    // before f32 conversion so extreme opposite scale/extent factors do
                    // not prematurely overflow or underflow.
                    let linear_cols = [
                        (m.x_axis.x * r) as f32,
                        (m.x_axis.y * r) as f32,
                        (m.y_axis.x * r) as f32,
                        (m.y_axis.y * r) as f32,
                    ];
                    if !(linear_cols.iter().all(|v| v.is_finite())
                        && tx.is_finite()
                        && ty.is_finite())
                    {
                        segment.budget.record_error(
                            crate::record::command_ir::RecordError::Geometry(
                                crate::error::GeometryError::Unrepresentable {
                                    context: "circle affine packing",
                                },
                            ),
                        );
                        return;
                    }
                    crate::record::instancing::CircleInstance::with_affine_transform(
                        linear_cols,
                        color,
                        [tx, ty],
                    )
                };
                let clip_id = Self::intern_state_clip(segment, draw_order, state);
                let _ = segment
                    .circle_batch
                    .add_budgeted(&mut segment.budget, instance.with_clip_id(clip_id));
                segment.record_run(
                    DrawRun::Circle(
                        segment.circle_batch.len().saturating_sub(1)..segment.circle_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
                    &mut segment.budget,
                    &mut segment.circle_scissors,
                    state.current_scissor(),
                );
            } else {
                // Slow path: non-SrcOver — tessellate and maybe divert to SSAA.
                let mode = paint.blend_mode;
                let fill_paint = Paint {
                    color,
                    style: PaintStyle::Fill,
                    blend_mode: mode,
                    ..Paint::default()
                };
                self.prime_tessellator_scale(state);
                match self
                    .tessellator
                    .tessellate_circle(center, radius, &fill_paint)
                {
                    Ok((vertices, indices)) => {
                        let local_area = (radius * 2.0) * (radius * 2.0);
                        let device_area = local_area * state.area_scale();
                        let ssaa_eligible = variants::is_ssaa_eligible(mode, device_area);
                        if ssaa_eligible {
                            Self::submit_transformed_and_divert_to_ssaa(
                                &mut self.pool,
                                segment,
                                draw_order,
                                state,
                                vertices.iter().copied(),
                                indices,
                                mode,
                            );
                        } else {
                            let key = PipelineKey::from_paint(&fill_paint);
                            Self::submit_transformed_geometry(
                                segment,
                                draw_order,
                                state,
                                vertices.iter().copied(),
                                indices,
                                key,
                            );
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Failed to tessellate circle: {}", e);
                    }
                }
            }
        } else {
            self.prime_tessellator_scale(state);
            if Self::shades_with_gradient_pipeline(paint) {
                let tessellated = self.tessellator.tessellate_circle(center, radius, paint);
                Self::draw_shaded_tessellation(
                    &mut self.scratch_positions,
                    segment,
                    draw_order,
                    state,
                    tessellated,
                    paint,
                    "circle stroke",
                );
                return;
            }
            if let Ok((vertices, indices)) =
                self.tessellator.tessellate_circle(center, radius, paint)
            {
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
    }

    /// Record a filled or stroked oval (ellipse).
    ///
    /// SrcOver filled ovals are routed through the affine instanced circle path:
    /// an ellipse with semi-axes `(rx, ry)` is a unit circle scaled by `diag(rx, ry)`
    /// in local space, so the combined affine is `M_world * diag(rx, ry)` — exactly
    /// what `CircleInstance::with_affine_transform` encodes. The fragment evaluates
    /// `length(unit_pos) - 1.0` on the resulting oriented ellipse; `fwidth` gives
    /// ~1-device-px AA for circles and moderate-aspect ellipses. (At extreme aspect
    /// ratios the unit-circle SDF is not the true Euclidean distance to the ellipse,
    /// so the AA band at the thin tips is slightly wider than 1px — same limitation
    /// as `rect_instanced`; acceptable for UI shapes.)
    ///
    /// Stroked ovals stay tessellated (aliased), as do non-SrcOver fills that are
    /// coverage-destructive or too small for the SSAA tile.
    /// A gradient paints the tessellated fill or stroke.
    ///
    /// Instanced ovals keep their recorded position in the ordered run stream.
    pub(crate) fn draw_oval(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        opacity: f32,
        rect: Rect<f64>,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }
        if !rect.is_finite() {
            segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Geometry(
                    crate::error::GeometryError::NonFinite { context: "oval" },
                ));
            return;
        }
        if !(rect.max.x > rect.min.x && rect.max.y > rect.min.y) {
            return;
        }

        let center = Point::new(
            rect.min.x * 0.5 + rect.max.x * 0.5,
            rect.min.y * 0.5 + rect.max.y * 0.5,
        );
        let rx = rect.max.x * 0.5 - rect.min.x * 0.5;
        let ry = rect.max.y * 0.5 - rect.min.y * 0.5;

        // No instanced ellipse carries a shader: a gradient paints the
        // tessellated fill or stroke, whatever the blend mode.
        if Self::shades_with_gradient_pipeline(paint) {
            self.prime_tessellator_scale(state);
            let tessellated =
                self.tessellator
                    .tessellate_ellipse(center, Point::new(rx, ry), paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                segment,
                draw_order,
                state,
                tessellated,
                paint,
                "oval",
            );
            return;
        }

        // Fold the compositor layer opacity into the color (the instanced pipeline
        // has no opacity uniform), mirroring `rect`/`rrect`/`circle`.
        let color = if opacity < 1.0 {
            paint
                .color
                .with_opacity(f64::from(paint.color.opacity() * opacity))
        } else {
            paint.color
        };

        if paint.style == PaintStyle::Fill && paint.blend_mode == BlendMode::SrcOver {
            // Instanced affine SDF path: encode the ellipse as a unit circle under
            // M_world * diag(rx, ry) in f64 before f32 packing so extreme opposite
            // scale/extent factors do not prematurely underflow or overflow in f32.
            let m = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
            let affine = match crate::record::clip_geometry::ValidatedAffine::try_new(m) {
                Ok(affine) => affine,
                Err(error) => {
                    segment
                        .budget
                        .record_error(crate::record::command_ir::RecordError::Geometry(error));
                    return;
                }
            };
            if affine.is_empty() {
                return;
            }
            let linear_cols = [
                (m.x_axis.x * rx) as f32,
                (m.x_axis.y * rx) as f32,
                (m.y_axis.x * ry) as f32,
                (m.y_axis.y * ry) as f32,
            ];
            let origin = m * glam::dvec4(center.x, center.y, 0.0, 1.0);
            let tx = origin.x as f32;
            let ty = origin.y as f32;
            if !(linear_cols.iter().all(|v| v.is_finite()) && tx.is_finite() && ty.is_finite()) {
                segment
                    .budget
                    .record_error(crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "oval affine packing",
                        },
                    ));
                return;
            }

            let clip_id = Self::intern_state_clip(segment, draw_order, state);
            let instance = crate::record::instancing::CircleInstance::with_affine_transform(
                linear_cols,
                color,
                [tx, ty],
            )
            .with_clip_id(clip_id);
            let _ = segment
                .circle_batch
                .add_budgeted(&mut segment.budget, instance);
            segment.record_run(
                DrawRun::Circle(
                    segment.circle_batch.len().saturating_sub(1)..segment.circle_batch.len(),
                ),
                state.clip_chain_ref(),
            );
            DrawSegment::push_scissor_region(
                &mut segment.budget,
                &mut segment.circle_scissors,
                state.current_scissor(),
            );
        } else if paint.style == PaintStyle::Fill {
            // Non-SrcOver fill: tile-safe and advanced modes → SSAA (AA'd);
            // coverage-destructive modes → tessellated (aliased, correct).
            let mode = paint.blend_mode;
            let fill_paint = Paint::fill(color).with_blend_mode(mode);
            let radii = Point::new(rx, ry);
            self.prime_tessellator_scale(state);
            if let Ok((vertices, indices)) =
                self.tessellator
                    .tessellate_ellipse(center, radii, &fill_paint)
            {
                let device_area = 4.0 * rx * ry * f64::from(state.area_scale());
                let ssaa_eligible = variants::is_ssaa_eligible(mode, device_area as f32);
                if ssaa_eligible {
                    Self::submit_transformed_and_divert_to_ssaa(
                        &mut self.pool,
                        segment,
                        draw_order,
                        state,
                        vertices.iter().copied(),
                        indices,
                        mode,
                    );
                } else {
                    Self::submit_transformed_geometry(
                        segment,
                        draw_order,
                        state,
                        vertices.iter().copied(),
                        indices,
                        PipelineKey::from_paint(&fill_paint),
                    );
                }
            }
        } else {
            let radii = Point::new(rect.width() / 2.0, rect.height() / 2.0);
            self.prime_tessellator_scale(state);
            if let Ok((vertices, indices)) =
                self.tessellator.tessellate_ellipse(center, radii, paint)
            {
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
    }

    /// Record a double rounded rectangle (ring with inner cutout). A gradient
    /// paints the tessellated ring. The two shapes' bounds go through the grid
    /// as a ring (ADR-0425 §4); the corner curves stay as recorded.
    pub(crate) fn draw_drrect(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        outer: RRect,
        inner: RRect,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }
        if paint.style == PaintStyle::Fill
            && super::bands::solid_source_over(paint)
            && let Some(width) = super::bands::concentric_band_width(&outer, &inner)
            && Self::try_record_concentric_band(segment, draw_order, state, &outer, width, paint)
        {
            return;
        }
        let placed = state.fit_ring(outer.rect, inner.rect);
        self.draw_placed_ring(segment, draw_order, state, (outer, inner), placed, paint);
    }

    /// Record the ring between `shapes.0` and `shapes.1`, whose bounds went
    /// through the grid as `placed`.
    fn draw_placed_ring(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        (outer, inner): (RRect, RRect),
        placed: Result<(Fitted, Fitted), NotSnapped>,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        self.prime_tessellator_scale(state);
        if Self::shades_with_gradient_pipeline(paint) {
            let tessellated = self
                .tessellator
                .tessellate_drrect(&outer, &inner, placed, paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                segment,
                draw_order,
                state,
                tessellated,
                paint,
                "drrect",
            );
            return;
        }
        match self
            .tessellator
            .tessellate_drrect(&outer, &inner, placed, paint)
        {
            Ok((vertices, indices)) => {
                let mode = paint.blend_mode;
                let device_area = outer.width() * outer.height() * f64::from(state.area_scale());
                if paint.style == PaintStyle::Fill
                    && variants::is_ssaa_eligible(mode, device_area as f32)
                {
                    Self::submit_transformed_and_divert_to_ssaa(
                        &mut self.pool,
                        segment,
                        draw_order,
                        state,
                        vertices.iter().copied(),
                        indices,
                        mode,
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
                tracing::error!("Failed to tessellate DRRect: {}", e);
            }
        }
    }

    /// Record a filled or stroked arc (pie-slice or arc segment).
    ///
    /// # Instanced path
    ///
    /// All SrcOver filled arcs — including rotated and skewed ones — are
    /// routed through the affine instanced SDF path, which uses:
    ///   - fwidth-based radial AA (radius-independent ~1 device-px)
    ///   - screen-space angular AA via half-plane SDFs (resolution-independent)
    ///
    /// Reflection guard: `det < 0` means the transform contains a reflection,
    /// which negates the sector direction in the shader (the angular half-planes
    /// flip). Reflected arcs fall back to tessellation, or to the SSAA tile for a
    /// non-SrcOver fill.
    ///
    /// Stroked arcs stay tessellated (aliased), as do non-SrcOver fills that are
    /// coverage-destructive or too small for the SSAA tile. A gradient paints the
    /// tessellated fill or stroke.
    ///
    /// # Opacity
    ///
    /// Compositor layer opacity is folded into the color alpha before submission
    /// (the instanced pipeline has no opacity uniform), mirroring `oval`/`circle`.
    #[expect(
        clippy::too_many_arguments,
        reason = "borrow-seam design: segment/draw_order/state are disjoint FramePainter fields \
                  passed as separate borrows; arc geometry parameters are all necessary"
    )]
    pub(crate) fn draw_arc(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        opacity: f32,
        rect: Rect<f64>,
        start_angle: f32,
        sweep_angle: f32,
        use_center: bool,
        paint: &Paint,
    ) {
        if segment.recording_result().is_err() {
            return;
        }
        if !rect.is_finite() || !start_angle.is_finite() || !sweep_angle.is_finite() {
            segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Geometry(
                    crate::error::GeometryError::NonFinite { context: "arc" },
                ));
            return;
        }
        if !(rect.max.x > rect.min.x && rect.max.y > rect.min.y) || sweep_angle == 0.0 {
            return;
        }

        // No instanced arc carries a shader: a gradient paints the
        // tessellated fill or stroke, whatever the blend mode.
        if Self::shades_with_gradient_pipeline(paint) {
            if !rect.width().is_finite() || !rect.height().is_finite() {
                segment
                    .budget
                    .record_error(crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "arc extent",
                        },
                    ));
                return;
            }
            self.prime_tessellator_scale(state);
            let tessellated =
                self.tessellator
                    .tessellate_arc(rect, start_angle, sweep_angle, use_center, paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                segment,
                draw_order,
                state,
                tessellated,
                paint,
                "arc",
            );
            return;
        }

        let center = Point::new(
            rect.min.x * 0.5 + rect.max.x * 0.5,
            rect.min.y * 0.5 + rect.max.y * 0.5,
        );
        let rx = rect.max.x * 0.5 - rect.min.x * 0.5;
        let ry = rect.max.y * 0.5 - rect.min.y * 0.5;

        if paint.style == PaintStyle::Fill {
            // Fold compositor layer opacity into the color alpha (the instanced
            // pipeline has no opacity uniform), mirroring `rect`/`circle`/`oval`.
            let color = if opacity < 1.0 {
                paint
                    .color
                    .with_opacity(f64::from(paint.color.opacity() * opacity))
            } else {
                paint.color
            };

            // Instanced affine SDF path conditions (else → tessellate, correct
            // shape, aliased unless the SSAA tile takes it):
            // - SrcOver only — the instanced pipeline is hardcoded SrcOver; other
            //   blend modes route through the tessellated Porter-Duff path.
            // - `use_center` only — the SDF shader carves a PIE SECTOR through the
            //   origin. A `use_center == false` arc is a circular SEGMENT (endpoints
            //   joined by a straight chord, NOT through the center): a different
            //   shape the shader does not model, so it must tessellate.
            // - Non-reflected (`det >= 0`) — the angular sector is carved in local
            //   space and mapped by M; the math handles reflection, but the
            //   reflected path is untested, so we conservatively tessellate it.
            let m = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
            let det = m.x_axis.x * m.y_axis.y - m.x_axis.y * m.y_axis.x;
            if paint.blend_mode == BlendMode::SrcOver && use_center && det >= 0.0 {
                let affine = match crate::record::clip_geometry::ValidatedAffine::try_new(m) {
                    Ok(affine) => affine,
                    Err(error) => {
                        segment
                            .budget
                            .record_error(crate::record::command_ir::RecordError::Geometry(error));
                        return;
                    }
                };
                if affine.is_empty() {
                    return;
                }
                // Encode the arc as a unit circle under M_world * diag(rx, ry) in f64
                // before f32 packing.
                let linear_cols = [
                    (m.x_axis.x * rx) as f32,
                    (m.x_axis.y * rx) as f32,
                    (m.y_axis.x * ry) as f32,
                    (m.y_axis.y * ry) as f32,
                ];
                let origin = m * glam::dvec4(center.x, center.y, 0.0, 1.0);
                let tx = origin.x as f32;
                let ty = origin.y as f32;
                if !(linear_cols.iter().all(|v| v.is_finite()) && tx.is_finite() && ty.is_finite())
                {
                    segment
                        .budget
                        .record_error(crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::Unrepresentable {
                                context: "arc affine packing",
                            },
                        ));
                    return;
                }
                let instance = crate::record::instancing::ArcInstance::with_affine_transform(
                    linear_cols,
                    start_angle,
                    sweep_angle,
                    color,
                    [tx, ty],
                );
                let clip_id = Self::intern_state_clip(segment, draw_order, state);
                let _ = segment
                    .arc_batch
                    .add_budgeted(&mut segment.budget, instance.with_clip_id(clip_id));
                segment.record_run(
                    DrawRun::Arc(
                        segment.arc_batch.len().saturating_sub(1)..segment.arc_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
                    &mut segment.budget,
                    &mut segment.arc_scissors,
                    state.current_scissor(),
                );
            } else {
                // Slow path: non-pie (use_center=false segment), reflection, or
                // non-SrcOver blend — tessellate in local space and bake the full
                // transform into vertex positions.
                //
                // Tile-safe and advanced modes → SSAA (AA'd edges).
                // Coverage-destructive modes + use_center=false + reflections remain
                // tessellated (aliased).
                if !rect.width().is_finite() || !rect.height().is_finite() {
                    segment
                        .budget
                        .record_error(crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::Unrepresentable {
                                context: "arc extent",
                            },
                        ));
                    return;
                }
                let mode = paint.blend_mode;
                let fill_paint = Paint {
                    color,
                    style: PaintStyle::Fill,
                    blend_mode: mode,
                    ..Paint::default()
                };
                self.prime_tessellator_scale(state);
                match self.tessellator.tessellate_arc(
                    rect,
                    start_angle,
                    sweep_angle,
                    use_center,
                    &fill_paint,
                ) {
                    Ok((vertices, indices)) => {
                        let device_area = 4.0 * rx * ry * f64::from(state.area_scale());
                        let ssaa_eligible = mode != BlendMode::SrcOver
                            && variants::is_ssaa_eligible(mode, device_area as f32);
                        if ssaa_eligible {
                            Self::submit_transformed_and_divert_to_ssaa(
                                &mut self.pool,
                                segment,
                                draw_order,
                                state,
                                vertices.iter().copied(),
                                indices,
                                mode,
                            );
                        } else {
                            let key = PipelineKey::from_paint(&fill_paint);
                            Self::submit_transformed_geometry(
                                segment,
                                draw_order,
                                state,
                                vertices.iter().copied(),
                                indices,
                                key,
                            );
                        }
                    }
                    Err(e) => {
                        tracing::error!("Failed to tessellate filled arc: {}", e);
                    }
                }
            }
        } else {
            if !rect.width().is_finite() || !rect.height().is_finite() {
                segment
                    .budget
                    .record_error(crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "arc extent",
                        },
                    ));
                return;
            }
            self.prime_tessellator_scale(state);
            match self
                .tessellator
                .tessellate_arc(rect, start_angle, sweep_angle, use_center, paint)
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
                    tracing::error!("Failed to tessellate stroked arc: {}", e);
                }
            }
        }
    }
}
