//! Primitive shape record methods: rect, rrect, circle, oval, drrect, arc.

use crate::pipelines::variants::{self, PipelineKey};
use flui_foundation::geometry::{Point, RRect, Rect};
use flui_painting::{paint::BlendMode, paint::Paint, paint::PaintStyle};

use super::{
    super::{
        command_ir::DrawItem, command_ir::DrawRun, command_ir::DrawSegment,
        state_stack::GpuStateStack, vertex::Vertex,
    },
    DrawBatcher, ShaderGeometry,
};

// Preserve local extents before f32 packing, including reflected geometry.
fn affine_rect_instance(
    segment: &DrawSegment,
    state: &GpuStateStack,
    bounds: Rect<f64>,
    color: flui_painting::styling::Color,
    radii: [f32; 4],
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
    let values = [
        matrix.x_axis.x,
        matrix.x_axis.y,
        matrix.y_axis.x,
        matrix.y_axis.y,
        origin.x,
        origin.y,
        bounds.width(),
        bounds.height(),
    ];
    if values
        .iter()
        .any(|&value| !(value as f32).is_finite() || (value != 0.0 && value as f32 == 0.0))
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
            [0.0, 0.0, bounds.width() as f32, bounds.height() as f32],
            color,
            radii,
            [
                values[0] as f32,
                values[1] as f32,
                values[2] as f32,
                values[3] as f32,
            ],
            [origin.x as f32, origin.y as f32],
        ),
    )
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
                let mut instance = if state.is_translate_scale() {
                    // Baked-AABB fast path: positive-scale SrcOver, baking the
                    // transform into the bounds (scale+translate only) with
                    // the identity affine. Output is byte-identical to the
                    // pre-affine instanced path.
                    let top_left = state.apply_transform(Point::new(rect.left(), rect.top()));
                    let bottom_right =
                        state.apply_transform(Point::new(rect.right(), rect.bottom()));
                    let device_rect = if paint.anti_alias {
                        Rect::from_ltrb(top_left.x, top_left.y, bottom_right.x, bottom_right.y)
                    } else {
                        let snapped =
                            flui_foundation::geometry::snap_device_edges(Rect::from_min_max(
                                Point::new(
                                    flui_foundation::geometry::DeviceCoord::from_raw(top_left.x),
                                    flui_foundation::geometry::DeviceCoord::from_raw(top_left.y),
                                ),
                                Point::new(
                                    flui_foundation::geometry::DeviceCoord::from_raw(
                                        bottom_right.x,
                                    ),
                                    flui_foundation::geometry::DeviceCoord::from_raw(
                                        bottom_right.y,
                                    ),
                                ),
                            ));
                        Rect::from_ltrb(
                            snapped.left().get(),
                            snapped.top().get(),
                            snapped.right().get(),
                            snapped.bottom().get(),
                        )
                    };
                    crate::record::instancing::RectInstance::rect(device_rect, color)
                } else {
                    // Affine instanced path: rotated/skewed SrcOver rect.
                    //
                    // Pass the local-space bounds and the full 2x3 affine to
                    // the GPU. The vertex shader applies `device = M*local + t`;
                    // the fragment SDF evaluates in local space, so `fwidth(dist)`
                    // gives ~1-device-px AA under any affine.
                    let Some(instance) =
                        affine_rect_instance(segment, state, rect, color, [0.0; 4])
                    else {
                        return;
                    };
                    instance
                };
                if !paint.anti_alias {
                    instance = instance.aliased();
                }
                let clip_id = Self::intern_state_clip(segment, draw_order, state);
                let _ = segment.rect_batch.add(instance.with_clip_id(clip_id));
                segment.record_run(
                    DrawRun::Rect(
                        segment.rect_batch.len().saturating_sub(1)..segment.rect_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                // Scissor is the active damage/clip region, matching the
                // axis-aligned path. The shape is bounded by its own quad and
                // SDF; a per-shape AABB scissor is unnecessary and (because
                // the quad is expanded by a ~1.5px AA fringe) would clip the
                // outer fringe at the shape's extreme corners.
                DrawSegment::push_scissor_region(
                    &mut segment.rect_scissors,
                    state.current_scissor(),
                );
            } else {
                // Slow path: any non-SrcOver blend mode.
                //
                // Routing: tile-safe and advanced modes → SSAA tile (AA'd);
                // coverage-destructive modes → tessellated (aliased, correct).
                // See `variants::is_tile_safe_for_ssaa` for the mode table.
                let tl = state.apply_transform(Point::new(rect.left(), rect.top()));
                let tr = state.apply_transform(Point::new(rect.right(), rect.top()));
                let br = state.apply_transform(Point::new(rect.right(), rect.bottom()));
                let bl = state.apply_transform(Point::new(rect.left(), rect.bottom()));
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
                    // Coverage-destructive: Clear/Src/SrcIn/DstIn/SrcOut/DstATop/Modulate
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
            // Stroked rect — tessellate (less common, fallback path).
            self.prime_tessellator_scale(state);
            if Self::shades_with_gradient_pipeline(paint) {
                let tessellated = self.tessellator.tessellate_rect_stroke(rect, paint);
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
            if let Ok((vertices, indices)) = self.tessellator.tessellate_rect_stroke(rect, paint) {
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
            // Per-corner max radius (x and y components of each corner's radii).
            let radius_top_left = rrect.top_left.x.max(rrect.top_left.y);
            let radius_top_right = rrect.top_right.x.max(rrect.top_right.y);
            let radius_bottom_right = rrect.bottom_right.x.max(rrect.bottom_right.y);
            let radius_bottom_left = rrect.bottom_left.x.max(rrect.bottom_left.y);

            // Only translation preserves the local radii unchanged. Scaling,
            // reflection and rotation retain the original local shape through
            // the affine, so corner identities and curvature remain correct.
            let matrix = state.current_transform_matrix().m;
            let translation_only = state.is_translate_scale()
                && matrix[0] == 1.0
                && matrix[5] == 1.0
                && matrix[1] == 0.0
                && matrix[4] == 0.0;
            let radii = [
                radius_top_left as f32,
                radius_top_right as f32,
                radius_bottom_right as f32,
                radius_bottom_left as f32,
            ];
            let mut instance = if translation_only {
                let top_left =
                    state.apply_transform(Point::new(rrect.rect.left(), rrect.rect.top()));
                let device_rect = if paint.anti_alias {
                    Rect::from_xywh(
                        top_left.x,
                        top_left.y,
                        rrect.rect.width(),
                        rrect.rect.height(),
                    )
                } else {
                    let snapped = flui_foundation::geometry::snap_device_edges(Rect::from_min_max(
                        Point::new(
                            flui_foundation::geometry::DeviceCoord::from_raw(top_left.x),
                            flui_foundation::geometry::DeviceCoord::from_raw(top_left.y),
                        ),
                        Point::new(
                            flui_foundation::geometry::DeviceCoord::from_raw(
                                top_left.x + rrect.rect.width(),
                            ),
                            flui_foundation::geometry::DeviceCoord::from_raw(
                                top_left.y + rrect.rect.height(),
                            ),
                        ),
                    ));
                    Rect::from_ltrb(
                        snapped.left().get(),
                        snapped.top().get(),
                        snapped.right().get(),
                        snapped.bottom().get(),
                    )
                };
                crate::record::instancing::RectInstance::rounded_rect_corners(
                    device_rect,
                    color,
                    radii[0],
                    radii[1],
                    radii[2],
                    radii[3],
                )
            } else {
                let Some(instance) = affine_rect_instance(segment, state, rrect.rect, color, radii)
                else {
                    return;
                };
                instance
            };
            if !paint.anti_alias {
                instance = instance.aliased();
            }
            let clip_id = Self::intern_state_clip(segment, draw_order, state);
            let instance = instance.with_clip_id(clip_id);
            let _ = segment.rect_batch.add(instance);
            segment.record_run(
                DrawRun::Rect(segment.rect_batch.len().saturating_sub(1)..segment.rect_batch.len()),
                state.clip_chain_ref(),
            );
            DrawSegment::push_scissor_region(&mut segment.rect_scissors, state.current_scissor());
        } else {
            // Stroked rounded rect — tessellate (fallback).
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
        let circular_corners = corners
            .iter()
            .all(|r| r.x.is_finite() && r.y.is_finite() && (r.x - r.y).abs() <= 1e-6);

        if paint.style == PaintStyle::Fill
            && paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && circular_corners
        {
            let fitted = RRect::from_rect_and_corners(
                rsuperellipse.outer_rect(),
                corners[0],
                corners[1],
                corners[2],
                corners[3],
            )
            .normalized();
            let color = if opacity < 1.0 {
                paint
                    .color
                    .with_opacity(f64::from(paint.color.opacity() * opacity))
            } else {
                paint.color
            };
            let radii = [
                fitted.top_left.x as f32,
                fitted.top_right.x as f32,
                fitted.bottom_right.x as f32,
                fitted.bottom_left.x as f32,
            ];
            let matrix = state.current_transform_matrix().m;
            let translation_only = state.is_translate_scale()
                && matrix[0] == 1.0
                && matrix[5] == 1.0
                && matrix[1] == 0.0
                && matrix[4] == 0.0;
            let mut instance = if translation_only {
                let top_left =
                    state.apply_transform(Point::new(fitted.rect.left(), fitted.rect.top()));
                let device_rect = if paint.anti_alias {
                    Rect::from_xywh(
                        top_left.x,
                        top_left.y,
                        fitted.rect.width(),
                        fitted.rect.height(),
                    )
                } else {
                    let snapped = flui_foundation::geometry::snap_device_edges(Rect::from_min_max(
                        Point::new(
                            flui_foundation::geometry::DeviceCoord::from_raw(top_left.x),
                            flui_foundation::geometry::DeviceCoord::from_raw(top_left.y),
                        ),
                        Point::new(
                            flui_foundation::geometry::DeviceCoord::from_raw(
                                top_left.x + fitted.rect.width(),
                            ),
                            flui_foundation::geometry::DeviceCoord::from_raw(
                                top_left.y + fitted.rect.height(),
                            ),
                        ),
                    ));
                    Rect::from_ltrb(
                        snapped.left().get(),
                        snapped.top().get(),
                        snapped.right().get(),
                        snapped.bottom().get(),
                    )
                };
                crate::record::instancing::RectInstance::rounded_rect_corners(
                    device_rect,
                    color,
                    radii[0],
                    radii[1],
                    radii[2],
                    radii[3],
                )
            } else {
                let Some(instance) =
                    affine_rect_instance(segment, state, fitted.rect, color, radii)
                else {
                    return;
                };
                instance
            }
            .superellipse();
            if !paint.anti_alias {
                instance = instance.aliased();
            }
            let clip_id = Self::intern_state_clip(segment, draw_order, state);
            let _ = segment.rect_batch.add(instance.with_clip_id(clip_id));
            segment.record_run(
                DrawRun::Rect(segment.rect_batch.len().saturating_sub(1)..segment.rect_batch.len()),
                state.clip_chain_ref(),
            );
            DrawSegment::push_scissor_region(&mut segment.rect_scissors, state.current_scissor());
            return;
        }

        let path = flui_painting::paint::Path::from_rsuperellipse(rsuperellipse);
        if opacity < 1.0 && paint.style == PaintStyle::Fill && !paint.has_shader() {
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

        // Shader/gradient fill — dispatch before any opacity or color work.
        // Advanced blend modes are handled inside dispatch_shader.
        if paint.style == PaintStyle::Fill && paint.has_shader() {
            let bounds = Rect::from_xywh(
                center.x - f64::from(radius),
                center.y - f64::from(radius),
                f64::from(radius * 2.0),
                f64::from(radius * 2.0),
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
                let m = state.current_transform();
                let instance = if state.is_axis_aligned() {
                    // Baked fast path: axis-aligned SrcOver, pre-baking the device-space
                    // center and encoding the per-axis scale as diag(sx, sy).
                    let transformed_center = state.apply_transform(center);
                    let sx = m.x_axis.x.hypot(m.x_axis.y);
                    let sy = m.y_axis.x.hypot(m.y_axis.y);
                    crate::record::instancing::CircleInstance::new(
                        transformed_center,
                        radius,
                        color,
                        [sx, sy],
                    )
                } else {
                    // Affine instanced path: rotated/skewed SrcOver circle.
                    //
                    // Encode the circle as a unit sphere (radius=1, center=origin) with
                    // the full affine M_world * r baked into the linear columns so the
                    // vertex shader places the device-space circle correctly.
                    // The fragment evaluates `length(unit_pos) - 1.0`; fwidth gives
                    // ~1-device-px AA at any scale/rotation.
                    let linear_cols = [
                        m.x_axis.x * radius,
                        m.x_axis.y * radius,
                        m.y_axis.x * radius,
                        m.y_axis.y * radius,
                    ];
                    // Translation: M_world * center_local + t_world.
                    // center is already in local space (pre-transform coordinates).
                    let tx = m.x_axis.x * (center.x as f32)
                        + m.y_axis.x * (center.y as f32)
                        + m.w_axis.x;
                    let ty = m.x_axis.y * (center.x as f32)
                        + m.y_axis.y * (center.y as f32)
                        + m.w_axis.y;
                    crate::record::instancing::CircleInstance::with_affine_transform(
                        linear_cols,
                        color,
                        [tx, ty],
                    )
                };
                let clip_id = Self::intern_state_clip(segment, draw_order, state);
                let _ = segment.circle_batch.add(instance.with_clip_id(clip_id));
                segment.record_run(
                    DrawRun::Circle(
                        segment.circle_batch.len().saturating_sub(1)..segment.circle_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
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

        let center = rect.center();
        let rx = rect.width() / 2.0;
        let ry = rect.height() / 2.0;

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
            // M_world * diag(rx, ry).  Works for both axis-aligned and rotated ovals.
            let m = state.current_transform();

            // Combined linear: M_w * diag(rx, ry).
            // x-col of M_w scaled by rx; y-col of M_w scaled by ry.
            let linear_cols = [
                m.x_axis.x * (rx as f32),
                m.x_axis.y * (rx as f32),
                m.y_axis.x * (ry as f32),
                m.y_axis.y * (ry as f32),
            ];
            // Translation: M_w * center_local + t_w.
            let cx = center.x;
            let cy = center.y;
            let tx = m.x_axis.x * (cx as f32) + m.y_axis.x * (cy as f32) + m.w_axis.x;
            let ty = m.x_axis.y * (cx as f32) + m.y_axis.y * (cy as f32) + m.w_axis.y;

            let clip_id = Self::intern_state_clip(segment, draw_order, state);
            let instance = crate::record::instancing::CircleInstance::with_affine_transform(
                linear_cols,
                color,
                [tx, ty],
            )
            .with_clip_id(clip_id);
            let _ = segment.circle_batch.add(instance);
            segment.record_run(
                DrawRun::Circle(
                    segment.circle_batch.len().saturating_sub(1)..segment.circle_batch.len(),
                ),
                state.clip_chain_ref(),
            );
            DrawSegment::push_scissor_region(&mut segment.circle_scissors, state.current_scissor());
        } else if paint.style == PaintStyle::Fill {
            // Non-SrcOver fill: tile-safe and advanced modes → SSAA (AA'd);
            // coverage-destructive modes → tessellated (aliased, correct).
            let mode = paint.blend_mode;
            let fill_paint = Paint::fill(color).with_blend_mode(mode);
            let radii = Point::new(rect.width() / 2.0, rect.height() / 2.0);
            self.prime_tessellator_scale(state);
            if let Ok((vertices, indices)) =
                self.tessellator
                    .tessellate_ellipse(center, radii, &fill_paint)
            {
                let device_area = rect.width() * rect.height() * f64::from(state.area_scale());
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
    /// paints the tessellated ring.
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

        self.prime_tessellator_scale(state);
        if Self::shades_with_gradient_pipeline(paint) {
            let tessellated = self.tessellator.tessellate_drrect(&outer, &inner, paint);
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
        match self.tessellator.tessellate_drrect(&outer, &inner, paint) {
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

        // No instanced arc carries a shader: a gradient paints the
        // tessellated fill or stroke, whatever the blend mode.
        if Self::shades_with_gradient_pipeline(paint) {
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

        let center = rect.center();
        let rx = rect.width() / 2.0;
        let ry = rect.height() / 2.0;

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
            let m = state.current_transform();
            let det = m.x_axis.x * m.y_axis.y - m.x_axis.y * m.y_axis.x;
            if paint.blend_mode == BlendMode::SrcOver && use_center && det >= 0.0 {
                // Encode the arc as a unit circle under M_world * diag(rx, ry)
                // (elliptical when rx != ry, mirroring `oval`). The center goes
                // into transform_translate (never scaled by M). Angles parameterise
                // the unit circle, so they map to elliptical-arc angles.
                let linear_cols = [
                    m.x_axis.x * (rx as f32),
                    m.x_axis.y * (rx as f32),
                    m.y_axis.x * (ry as f32),
                    m.y_axis.y * (ry as f32),
                ];
                // Translation: M_world * center_local + t_world.
                let cx = center.x;
                let cy = center.y;
                let tx = m.x_axis.x * (cx as f32) + m.y_axis.x * (cy as f32) + m.w_axis.x;
                let ty = m.x_axis.y * (cx as f32) + m.y_axis.y * (cy as f32) + m.w_axis.y;
                let instance = crate::record::instancing::ArcInstance::with_affine_transform(
                    linear_cols,
                    start_angle,
                    sweep_angle,
                    color,
                    [tx, ty],
                );
                let _ = segment.arc_batch.add(instance);
                segment.record_run(
                    DrawRun::Arc(
                        segment.arc_batch.len().saturating_sub(1)..segment.arc_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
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
                        let device_area =
                            rect.width() * rect.height() * f64::from(state.area_scale());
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
