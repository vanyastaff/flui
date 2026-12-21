//! Primitive shape record methods: rect, rrect, circle, oval, drrect, arc.

use crate::pipelines::variants::PipelineKey;
use flui_foundation::geometry::{Point, RRect, Rect};
use flui_painting::{paint::BlendMode, paint::Paint, paint::PaintStyle};

use super::{
    super::{
        command_ir::DrawRun,
        command_ir::DrawSegment,
        state_stack::{Fitted, GpuStateStack, NotSnapped},
        vertex::Vertex,
    },
    DrawBatcher, RecordTarget, ShaderGeometry,
    corners::{BoxCorners, FillCorners},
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
        || (paint.stroke_join == flui_painting::paint::StrokeJoin::Miter
            && paint.stroke_miter_limit < std::f64::consts::SQRT_2)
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
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rect: Rect<f64>,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        // Shader/gradient fill — dispatch before any opacity or color work.
        // Advanced blend modes are handled inside dispatch_shader:
        // an isolated DrawSegment is pushed as DrawItem::AdvancedShape so the
        // replay loop can dst-read blend without coupling the gradient path to
        // the tessellator funnel (add_tessellated_with_key). A shader paint
        // with a mask filter never reaches here: the painter draws the shader
        // through the blurred coverage (`draw_mask_blurred_shader`).
        if paint.style == PaintStyle::Fill
            && paint.has_shader()
            && Self::dispatch_shader(
                target,
                state,
                rect,
                paint,
                ShaderGeometry::circular([0.0; 4]),
            )
        {
            return;
        }

        if let Some(mask_filter) = paint.mask_filter
            && !paint.has_shader()
        {
            if paint.style == PaintStyle::Fill {
                if rect.is_finite() && !(rect.width() > 0.0 && rect.height() > 0.0) {
                    return;
                }
                if paint.blend_mode == BlendMode::SrcOver
                    && Self::try_draw_analytic_mask_blur(
                        target.segment,
                        state,
                        &RRect::from_rect_circular(rect, 0.0),
                        0,
                        paint.color,
                        mask_filter,
                    )
                {
                    return;
                }
            }
            self.draw_path(
                target,
                state,
                &flui_painting::paint::Path::rectangle(rect),
                paint,
            );
            return;
        }

        if paint.style == PaintStyle::Fill {
            let color = paint.color;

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
                        let Some(instance) = affine_rect_instance(
                            target.segment,
                            state,
                            rect,
                            color,
                            [0.0; 4],
                            route,
                        ) else {
                            return;
                        };
                        instance
                    }
                };
                if !paint.anti_alias {
                    instance = instance.aliased();
                }
                let clip_id = Self::intern_state_clip(target, state);
                let _ = target
                    .segment
                    .rect_batch
                    .add_budgeted(&mut target.segment.budget, instance.with_clip_id(clip_id));
                target.segment.record_run(
                    DrawRun::Rect(
                        target.segment.rect_batch.len().saturating_sub(1)
                            ..target.segment.rect_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
                    &mut target.segment.budget,
                    &mut target.segment.rect_scissors,
                    state.current_scissor(),
                );
            } else {
                // Slow path: any non-SrcOver blend mode, tessellated. Its edges
                // are smoothed by the four-sample pass it draws in (ADR-0454 §2);
                // an advanced mode is isolated for its dst-read
                // (`DrawItem::AdvancedShape`).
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
                Self::add_tessellated_with_key(
                    target,
                    state,
                    vertices,
                    &indices,
                    PipelineKey::from_paint(paint),
                    crate::pipelines::variants::SingleCoverage::NotNeeded,
                );
            }
        } else {
            // A stroke's ink goes through the grid as a ring (ADR-0425 §4); the
            // ring is tessellated as a fill whatever the paint's style. A dash, a
            // bevel or a stroke wider than its rectangle is tessellated as a stroke
            // between pixels.
            let route = match rect_stroke_ink(rect, paint) {
                Ok((outer, inner)) => match state.fit_ring(outer.rect, inner.rect) {
                    Ok(fitted) => {
                        self.draw_placed_ring(target, state, (outer, inner), Ok(fitted), paint);
                        return;
                    }
                    Err(route) => route,
                },
                Err(route) => route,
            };
            self.prime_tessellator_scale(state);
            // A tessellated stroke thinner than a pixel follows the stroke rule
            // (ADR-0454 §5); a fill passes through it unchanged.
            let paint_cow = super::paths::effective_stroke_paint(paint, state);
            let paint = paint_cow.as_ref();
            if Self::shades_with_gradient_pipeline(paint) {
                let tessellated = self.tessellator.tessellate_rect_stroke(rect, paint, route);
                Self::draw_shaded_tessellation(
                    &mut self.scratch_positions,
                    target,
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
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    PipelineKey::from_paint(paint),
                    Self::classify_tessellated_coverage(paint, state),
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
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rrect: RRect,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        // Every route below — shader, tessellated, instanced, stroke — draws
        // the radii fitted to the box exactly as `RRect::contains` hit-tests
        // them and the clip mask clips them.
        let rrect = rrect.normalized();

        // Shader/gradient fill — dispatch before any opacity or color work.
        // Advanced blend modes are handled inside dispatch_shader.
        if paint.style == PaintStyle::Fill && paint.has_shader() {
            let corners = [
                rrect.top_left,
                rrect.top_right,
                rrect.bottom_right,
                rrect.bottom_left,
            ]
            .map(|radius| {
                if radius.x > 0.0 && radius.y > 0.0 {
                    radius
                } else {
                    flui_foundation::geometry::Radius::ZERO
                }
            });
            if Self::dispatch_shader(
                target,
                state,
                rrect.bounding_rect(),
                paint,
                ShaderGeometry::RoundedBox {
                    radii_x: corners.map(|radius| radius.x as f32),
                    radii_y: corners.map(|radius| radius.y as f32),
                },
            ) {
                return;
            }
        }

        if let Some(mask_filter) = paint.mask_filter
            && !paint.has_shader()
        {
            if paint.style == PaintStyle::Fill {
                if rrect.rect.is_finite()
                    && !(rrect.rect.width() > 0.0 && rrect.rect.height() > 0.0)
                {
                    return;
                }
                if paint.blend_mode == BlendMode::SrcOver
                    && Self::try_draw_analytic_mask_blur(
                        target.segment,
                        state,
                        &rrect,
                        0,
                        paint.color,
                        mask_filter,
                    )
                {
                    return;
                }
            }
            self.draw_path(
                target,
                state,
                &flui_painting::paint::Path::from_rrect(rrect),
                paint,
            );
            return;
        }

        if paint.style == PaintStyle::Fill {
            let color = paint.color;

            // The instanced fast path renders with a hardcoded SrcOver pipeline.
            // A non-SrcOver blend mode must route through the tessellated path.
            if paint.blend_mode != BlendMode::SrcOver {
                // Non-SrcOver rrect: tessellated, its edges smoothed by the
                // four-sample pass it draws in (ADR-0454 §2).
                let mode = paint.blend_mode;
                let fill_paint = Paint::fill(color).with_blend_mode(mode);
                self.prime_tessellator_scale(state);
                match self.tessellator.tessellate_rrect(rrect, &fill_paint) {
                    Ok((vertices, indices)) => {
                        let key = PipelineKey::from_paint(&fill_paint);
                        Self::submit_transformed_geometry(
                            target,
                            state,
                            vertices.iter().copied(),
                            indices,
                            key,
                            crate::pipelines::variants::SingleCoverage::NotNeeded,
                        );
                    }
                    Err(e) => {
                        tracing::warn!("Failed to tessellate blended rrect: {}", e);
                    }
                }
                return;
            }

            // SrcOver rrect: preserve local curvature through non-translation
            // transforms, each corner the ellipse it is.
            let corners = BoxCorners::of_normalized(
                rrect.rect,
                [
                    rrect.top_left,
                    rrect.top_right,
                    rrect.bottom_right,
                    rrect.bottom_left,
                ],
            );
            Self::record_rounded_box_fill(
                target,
                state,
                rrect.rect,
                color,
                FillCorners::Arcs(corners),
                paint.anti_alias,
            );
        } else {
            if let Some(outer) = super::bands::stroke_band_outer(&rrect, paint)
                && Self::try_record_concentric_band(
                    target,
                    state,
                    &outer,
                    paint.stroke_width,
                    paint,
                )
            {
                return;
            }
            if let Some(width) = super::bands::contour_stroke_width(&rrect, paint)
                && Self::try_record_elliptical_stroke(target, state, &rrect, width, paint)
            {
                return;
            }
            // Any other stroke of a rounded rect tessellates.
            self.prime_tessellator_scale(state);
            // A tessellated stroke thinner than a pixel follows the stroke rule
            // (ADR-0454 §5); a fill passes through it unchanged.
            let paint_cow = super::paths::effective_stroke_paint(paint, state);
            let paint = paint_cow.as_ref();
            if Self::shades_with_gradient_pipeline(paint) {
                let tessellated = self.tessellator.tessellate_rrect(rrect, paint);
                Self::draw_shaded_tessellation(
                    &mut self.scratch_positions,
                    target,
                    state,
                    tessellated,
                    paint,
                    "rrect stroke",
                );
                return;
            }
            if let Ok((vertices, indices)) = self.tessellator.tessellate_rrect(rrect, paint) {
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    PipelineKey::from_paint(paint),
                    Self::classify_tessellated_coverage(paint, state),
                );
            }
        }
    }

    fn record_rounded_box_fill(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rect: Rect<f64>,
        color: flui_painting::styling::Color,
        corners: FillCorners,
        anti_alias: bool,
    ) {
        use crate::record::instancing::{EllipticalRectInstance, FittedPlacement, RectInstance};
        if !(rect.width() > 0.0 && rect.height() > 0.0 && rect.is_finite()) {
            return;
        }
        // An elliptical box is placed as a circular one with no radii, whose
        // placement its own instance takes.
        let (radii, superellipse, elliptical) = match corners {
            FillCorners::Arcs(BoxCorners::Circular(radii)) => (radii, false, None),
            FillCorners::Arcs(BoxCorners::Elliptical { x, y }) => ([0.0; 4], false, Some((x, y))),
            FillCorners::Superellipse(radii) => (radii, true, None),
        };
        // From a recorded radius to the units of the instance's bounds.
        let mut radius_scale = 1.0;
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
                    target.segment.budget.record_error(
                        crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::Unrepresentable {
                                context: "shape rect packing",
                            },
                        ),
                    );
                    return;
                }
                let scale = state
                    .ctm()
                    .pixel_frame()
                    .expect("BUG: a fitted rectangle is fitted on a Direct grid")
                    .scale();
                let placement = FittedPlacement::new(&fitted, scale);
                radius_scale = placement.radius_scale();
                RectInstance::rounded_rect_corners(&placement, color, radii)
            }
            Err(route) => {
                let Some(instance) =
                    affine_rect_instance(target.segment, state, rect, color, radii, route)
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
        if let Some((x, y)) = elliptical {
            let instance = EllipticalRectInstance::placed_as(&instance, radius_scale, x, y);
            Self::record_elliptical_rect(target, state, instance);
            return;
        }
        let clip_id = Self::intern_state_clip(target, state);
        let _ = target
            .segment
            .rect_batch
            .add_budgeted(&mut target.segment.budget, instance.with_clip_id(clip_id));
        target.segment.record_run(
            DrawRun::Rect(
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

    /// Record a filled or stroked rounded superellipse (`n = 4` squircle).
    ///
    /// Circular-corner `SrcOver` solid fills batch into `segment.rect_batch` via the
    /// `sdRoundedSuperellipse` SDF path (`RectInstance::superellipse`); shader fills,
    /// non-`SrcOver` blends, elliptical corners, and strokes route through
    /// `Path::from_rsuperellipse`.
    pub(crate) fn draw_rsuperellipse(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rsuperellipse: flui_foundation::geometry::RSuperellipse,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        let corners = [
            rsuperellipse.tl_radius(),
            rsuperellipse.tr_radius(),
            rsuperellipse.br_radius(),
            rsuperellipse.bl_radius(),
        ];

        if let Some(mask_filter) = paint.mask_filter
            && !paint.has_shader()
        {
            if paint.style == PaintStyle::Fill {
                let outer = rsuperellipse.outer_rect();
                if outer.is_finite() && !(outer.width() > 0.0 && outer.height() > 0.0) {
                    return;
                }
                let rrect = RRect::from_rect_and_corners(
                    outer, corners[0], corners[1], corners[2], corners[3],
                );
                if paint.blend_mode == BlendMode::SrcOver
                    && Self::try_draw_analytic_mask_blur(
                        target.segment,
                        state,
                        &rrect,
                        crate::record::effects::shadow::SHADOW_FLAG_SUPERELLIPSE,
                        paint.color,
                        mask_filter,
                    )
                {
                    return;
                }
            }
            let path = flui_painting::paint::Path::from_rsuperellipse(rsuperellipse);
            self.draw_path(target, state, &path, paint);
            return;
        }

        if paint.style == PaintStyle::Fill
            && paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && crate::record::instancing::is_direct_circular_box(
                rsuperellipse.outer_rect(),
                corners,
            )
        {
            let color = paint.color;
            let radii = [
                corners[0].x as f32,
                corners[1].x as f32,
                corners[2].x as f32,
                corners[3].x as f32,
            ];
            Self::record_rounded_box_fill(
                target,
                state,
                rsuperellipse.outer_rect(),
                color,
                FillCorners::Superellipse(radii),
                paint.anti_alias,
            );
            return;
        }

        let path = flui_painting::paint::Path::from_rsuperellipse(rsuperellipse);
        self.draw_path(target, state, &path, paint);
    }

    /// Record a filled circle or a stroked circle.
    ///
    /// Shader/gradient fills are dispatched first: when `paint.style` is
    /// `Fill` and `paint.has_shader()`, `dispatch_shader` is called with
    /// `[radius; 4]` corner radii and the center±radius bounding rect, then
    /// returns early. A gradient stroke paints its tessellated outline.
    pub(crate) fn draw_circle(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        center: Point<f64>,
        radius: f32,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        if !center.x.is_finite() || !center.y.is_finite() || !radius.is_finite() {
            target
                .segment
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
                target,
                state,
                bounds,
                paint,
                ShaderGeometry::circular([radius; 4]),
            ) {
                return;
            }
        }

        if let Some(mask_filter) = paint.mask_filter
            && !paint.has_shader()
        {
            let r = f64::from(radius);
            let bounds = Rect::from_ltrb(center.x - r, center.y - r, center.x + r, center.y + r);
            if paint.style == PaintStyle::Fill
                && paint.blend_mode == BlendMode::SrcOver
                && Self::try_draw_analytic_mask_blur(
                    target.segment,
                    state,
                    &RRect::from_rect_circular(bounds, r),
                    0,
                    paint.color,
                    mask_filter,
                )
            {
                return;
            }
            self.draw_path(
                target,
                state,
                &flui_painting::paint::Path::circle(center, r),
                paint,
            );
            return;
        }

        if paint.style == PaintStyle::Fill {
            let color = paint.color;

            // The instanced fast path renders with a hardcoded SrcOver pipeline;
            // non-SrcOver blend modes route through tessellation.
            if paint.blend_mode == BlendMode::SrcOver {
                let m = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
                let affine = match crate::record::clip_geometry::ValidatedAffine::try_new(m) {
                    Ok(affine) => affine,
                    Err(error) => {
                        target
                            .segment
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
                            target.segment.budget.record_error(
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
                            target.segment.budget.record_error(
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
                        target.segment.budget.record_error(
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
                let clip_id = Self::intern_state_clip(target, state);
                let _ = target
                    .segment
                    .circle_batch
                    .add_budgeted(&mut target.segment.budget, instance.with_clip_id(clip_id));
                target.segment.record_run(
                    DrawRun::Circle(
                        target.segment.circle_batch.len().saturating_sub(1)
                            ..target.segment.circle_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
                    &mut target.segment.budget,
                    &mut target.segment.circle_scissors,
                    state.current_scissor(),
                );
            } else {
                // Slow path: non-SrcOver, tessellated.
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
                        let key = PipelineKey::from_paint(&fill_paint);
                        Self::submit_transformed_geometry(
                            target,
                            state,
                            vertices.iter().copied(),
                            indices,
                            key,
                            crate::pipelines::variants::SingleCoverage::NotNeeded,
                        );
                    }
                    Err(e) => {
                        tracing::warn!("Failed to tessellate circle: {}", e);
                    }
                }
            }
        } else {
            self.prime_tessellator_scale(state);
            // A tessellated stroke thinner than a pixel follows the stroke rule
            // (ADR-0454 §5); a fill passes through it unchanged.
            let paint_cow = super::paths::effective_stroke_paint(paint, state);
            let paint = paint_cow.as_ref();
            if Self::shades_with_gradient_pipeline(paint) {
                let tessellated = self.tessellator.tessellate_circle(center, radius, paint);
                Self::draw_shaded_tessellation(
                    &mut self.scratch_positions,
                    target,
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
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    PipelineKey::from_paint(paint),
                    Self::classify_tessellated_coverage(paint, state),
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
    /// Stroked ovals and non-SrcOver fills are tessellated and draw in a
    /// four-sample pass (ADR-0454 §2).
    /// A gradient paints the tessellated fill or stroke.
    ///
    /// Instanced ovals keep their recorded position in the ordered run stream.
    pub(crate) fn draw_oval(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rect: Rect<f64>,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        if !rect.is_finite() {
            target
                .segment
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
            // A tessellated stroke thinner than a pixel follows the stroke rule
            // (ADR-0454 §5); a fill passes through it unchanged.
            let paint_cow = super::paths::effective_stroke_paint(paint, state);
            let paint = paint_cow.as_ref();
            let tessellated =
                self.tessellator
                    .tessellate_ellipse(center, Point::new(rx, ry), paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                target,
                state,
                tessellated,
                paint,
                "oval",
            );
            return;
        }

        let color = paint.color;

        if let Some(mask_filter) = paint.mask_filter
            && !paint.has_shader()
        {
            if paint.style == PaintStyle::Fill
                && paint.blend_mode == BlendMode::SrcOver
                && Self::try_draw_analytic_mask_blur(
                    target.segment,
                    state,
                    &RRect::from_rect_elliptical(rect, rx, ry),
                    0,
                    color,
                    mask_filter,
                )
            {
                return;
            }
            self.draw_path(
                target,
                state,
                &flui_painting::paint::Path::oval(rect),
                paint,
            );
            return;
        }

        if paint.style == PaintStyle::Fill && paint.blend_mode == BlendMode::SrcOver {
            // Instanced affine SDF path: encode the ellipse as a unit circle under
            // M_world * diag(rx, ry) in f64 before f32 packing so extreme opposite
            // scale/extent factors do not prematurely underflow or overflow in f32.
            let m = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
            let affine = match crate::record::clip_geometry::ValidatedAffine::try_new(m) {
                Ok(affine) => affine,
                Err(error) => {
                    target
                        .segment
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
                target.segment.budget.record_error(
                    crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "oval affine packing",
                        },
                    ),
                );
                return;
            }

            let clip_id = Self::intern_state_clip(target, state);
            let instance = crate::record::instancing::CircleInstance::with_affine_transform(
                linear_cols,
                color,
                [tx, ty],
            )
            .with_clip_id(clip_id);
            let _ = target
                .segment
                .circle_batch
                .add_budgeted(&mut target.segment.budget, instance);
            target.segment.record_run(
                DrawRun::Circle(
                    target.segment.circle_batch.len().saturating_sub(1)
                        ..target.segment.circle_batch.len(),
                ),
                state.clip_chain_ref(),
            );
            DrawSegment::push_scissor_region(
                &mut target.segment.budget,
                &mut target.segment.circle_scissors,
                state.current_scissor(),
            );
        } else if paint.style == PaintStyle::Fill {
            // Non-SrcOver fill: tessellated, its edges smoothed by the four-sample
            // pass it draws in (ADR-0454 §2).
            let mode = paint.blend_mode;
            let fill_paint = Paint::fill(color).with_blend_mode(mode);
            let radii = Point::new(rx, ry);
            self.prime_tessellator_scale(state);
            if let Ok((vertices, indices)) =
                self.tessellator
                    .tessellate_ellipse(center, radii, &fill_paint)
            {
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    PipelineKey::from_paint(&fill_paint),
                    crate::pipelines::variants::SingleCoverage::NotNeeded,
                );
            }
        } else {
            let radii = Point::new(rect.width() / 2.0, rect.height() / 2.0);
            self.prime_tessellator_scale(state);
            // A tessellated stroke thinner than a pixel follows the stroke rule
            // (ADR-0454 §5); a fill passes through it unchanged.
            let paint_cow = super::paths::effective_stroke_paint(paint, state);
            let paint = paint_cow.as_ref();
            if let Ok((vertices, indices)) =
                self.tessellator.tessellate_ellipse(center, radii, paint)
            {
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    PipelineKey::from_paint(paint),
                    Self::classify_tessellated_coverage(paint, state),
                );
            }
        }
    }

    /// Record a double rounded rectangle (ring with inner cutout). A solid
    /// `SrcOver` fill is one instance: a `RectInstance` band when the inner
    /// shape is the outer one deflated by one width with circular corners,
    /// else an `EllipticalRectInstance` ring when the inner shape nests in the
    /// outer one. A concentric band the `RectInstance` refuses (fitted sides
    /// of unequal width, sides too thin to stay apart), a gradient and any
    /// other ring paint the tessellated ring.
    /// The two shapes' bounds go through the grid as a ring (ADR-0425 §4); the
    /// corner curves stay as recorded.
    pub(crate) fn draw_drrect(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        outer: RRect,
        inner: RRect,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        let solid_fill = paint.style == PaintStyle::Fill && super::bands::solid_source_over(paint);
        let band_width = super::bands::concentric_band_width(&outer, &inner);
        if solid_fill
            && let Some(width) = band_width
            && Self::try_record_concentric_band(target, state, &outer, width, paint)
        {
            return;
        }
        let placed = state.fit_ring(outer.rect, inner.rect);
        if solid_fill
            && band_width.is_none()
            && Self::try_record_elliptical_ring(target, state, (outer, inner), placed, paint)
        {
            return;
        }
        self.draw_placed_ring(target, state, (outer, inner), placed, paint);
    }

    /// Record the ring between `shapes.0` and `shapes.1`, whose bounds went
    /// through the grid as `placed`.
    fn draw_placed_ring(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        (outer, inner): (RRect, RRect),
        placed: Result<(Fitted, Fitted), NotSnapped>,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        self.prime_tessellator_scale(state);
        if Self::shades_with_gradient_pipeline(paint) {
            let tessellated = self
                .tessellator
                .tessellate_drrect(&outer, &inner, placed, paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                target,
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
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    PipelineKey::from_paint(paint),
                    Self::classify_tessellated_coverage(paint, state),
                );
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
    /// flip). Reflected arcs fall back to tessellation.
    ///
    /// Stroked arcs and non-SrcOver fills are tessellated and draw in a
    /// four-sample pass (ADR-0454 §2). A gradient paints the tessellated fill or
    /// stroke.
    #[expect(
        clippy::too_many_arguments,
        reason = "the batcher, its record target and its state are disjoint FramePainter borrows; \
                  the arc's rect, angles, centre flag and paint each shape the draw"
    )]
    pub(crate) fn draw_arc(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rect: Rect<f64>,
        start_angle: f32,
        sweep_angle: f32,
        use_center: bool,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        if !rect.is_finite() || !start_angle.is_finite() || !sweep_angle.is_finite() {
            target
                .segment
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
                target.segment.budget.record_error(
                    crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "arc extent",
                        },
                    ),
                );
                return;
            }
            self.prime_tessellator_scale(state);
            // A tessellated stroke thinner than a pixel follows the stroke rule
            // (ADR-0454 §5); a fill passes through it unchanged.
            let paint_cow = super::paths::effective_stroke_paint(paint, state);
            let paint = paint_cow.as_ref();
            let tessellated =
                self.tessellator
                    .tessellate_arc(rect, start_angle, sweep_angle, use_center, paint);
            Self::draw_shaded_tessellation(
                &mut self.scratch_positions,
                target,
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
            let color = paint.color;

            // Instanced affine SDF path conditions (else → tessellate, its edges
            // smoothed by the four-sample pass it draws in):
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
                        target
                            .segment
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
                    target.segment.budget.record_error(
                        crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::Unrepresentable {
                                context: "arc affine packing",
                            },
                        ),
                    );
                    return;
                }
                let instance = crate::record::instancing::ArcInstance::with_affine_transform(
                    linear_cols,
                    start_angle,
                    sweep_angle,
                    color,
                    [tx, ty],
                );
                let clip_id = Self::intern_state_clip(target, state);
                let _ = target
                    .segment
                    .arc_batch
                    .add_budgeted(&mut target.segment.budget, instance.with_clip_id(clip_id));
                target.segment.record_run(
                    DrawRun::Arc(
                        target.segment.arc_batch.len().saturating_sub(1)
                            ..target.segment.arc_batch.len(),
                    ),
                    state.clip_chain_ref(),
                );
                DrawSegment::push_scissor_region(
                    &mut target.segment.budget,
                    &mut target.segment.arc_scissors,
                    state.current_scissor(),
                );
            } else {
                // Slow path: non-pie (use_center=false segment), reflection, or
                // non-SrcOver blend — tessellate in local space and bake the full
                // transform into vertex positions.
                //
                // The tessellated geometry draws in a four-sample pass, which
                // smooths its edges in every blend mode (ADR-0454 §2).
                if !rect.width().is_finite() || !rect.height().is_finite() {
                    target.segment.budget.record_error(
                        crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::Unrepresentable {
                                context: "arc extent",
                            },
                        ),
                    );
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
                        let key = PipelineKey::from_paint(&fill_paint);
                        Self::submit_transformed_geometry(
                            target,
                            state,
                            vertices.iter().copied(),
                            indices,
                            key,
                            crate::pipelines::variants::SingleCoverage::NotNeeded,
                        );
                    }
                    Err(e) => {
                        tracing::error!("Failed to tessellate filled arc: {}", e);
                    }
                }
            }
        } else {
            if !rect.width().is_finite() || !rect.height().is_finite() {
                target.segment.budget.record_error(
                    crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "arc extent",
                        },
                    ),
                );
                return;
            }
            self.prime_tessellator_scale(state);
            // A tessellated stroke thinner than a pixel follows the stroke rule
            // (ADR-0454 §5); a fill passes through it unchanged.
            let paint_cow = super::paths::effective_stroke_paint(paint, state);
            let paint = paint_cow.as_ref();
            match self
                .tessellator
                .tessellate_arc(rect, start_angle, sweep_angle, use_center, paint)
            {
                Ok((vertices, indices)) => {
                    Self::submit_transformed_geometry(
                        target,
                        state,
                        vertices.iter().copied(),
                        indices,
                        PipelineKey::from_paint(paint),
                        Self::classify_tessellated_coverage(paint, state),
                    );
                }
                Err(e) => {
                    tracing::error!("Failed to tessellate stroked arc: {}", e);
                }
            }
        }
    }
}
