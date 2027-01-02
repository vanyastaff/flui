//! Primitive shape record methods: rect, rrect, circle, oval, drrect, arc.

use crate::shaders::keys::PipelineKey;
use flui_foundation::geometry::{Point, RRect, Rect};
use flui_painting::{paint::BlendMode, paint::Paint, paint::PaintStyle, paint::Path};

use super::{
    super::{
        command_ir::DrawRun,
        command_ir::DrawSegment,
        state_stack::{GpuStateStack, GridRect, NotSnapped},
        vertex::Vertex,
    },
    DrawBatcher, RecordTarget, ShaderGeometry,
    corners::{BoxCorners, FillCorners},
};

/// The fill a shape's path is drawn with where the shape's own instance does
/// not draw it, in another blend mode or as another form: the paint's colour,
/// whatever else its shader says.
fn solid_fill_of(paint: &Paint) -> Paint {
    Paint::fill(paint.color)
        .with_blend_mode(paint.blend_mode)
        .with_anti_alias(paint.anti_alias)
        .with_shared_edges(paint.shares_edges)
}

/// Whether an arc of the ellipse in `rect` over `sweep_angle` has anything to draw.
pub(crate) fn arc_draws(rect: Rect<f64>, sweep_angle: f32) -> bool {
    rect.max.x > rect.min.x && rect.max.y > rect.min.y && sweep_angle != 0.0
}

/// The arc of the ellipse in `rect` from `start_angle` over `sweep_angle`, both in radians, as
/// a path: closed through the centre with `use_center`, a segment under its chord as a fill
/// without it.
pub(crate) fn arc_path(
    rect: Rect<f64>,
    start_angle: f32,
    sweep_angle: f32,
    use_center: bool,
) -> flui_painting::paint::Path {
    let (start, sweep) = (f64::from(start_angle), f64::from(sweep_angle));
    if !use_center {
        return Path::arc(rect, start, sweep);
    }
    let mut sector = Path::new();
    sector.move_to(rect.center());
    sector.add_arc(rect, start, sweep);
    sector.close();
    sector
}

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
fn fitted_corners(grid_rect: &crate::record::state_stack::GridRect) -> [Point<f64>; 4] {
    let device = grid_rect.device();
    [
        Point::new(device.left(), device.top()),
        Point::new(device.right(), device.top()),
        Point::new(device.right(), device.bottom()),
        Point::new(device.left(), device.bottom()),
    ]
}

/// The rectangles a stroke of `rect` lies between: `rect` moved out and in by half of `width`.
fn stroke_edges(rect: Rect<f64>, width: f64) -> (Rect<f64>, Rect<f64>) {
    let half = width * 0.5;
    let moved = |by: f64| {
        Rect::from_ltrb(
            rect.left() - by,
            rect.top() - by,
            rect.right() + by,
            rect.bottom() + by,
        )
    };
    (moved(half), moved(-half))
}

/// The rectangle and the width a dashed or bevelled stroke of `rect` is drawn with, so that both
/// edges of its ink lie on the grid (ADR-0425 §4). `None` where the ink is not placed on the grid,
/// and where the two edges fit to sides of different widths, which one stroke cannot draw: the
/// stroke then stays between pixels.
fn fitted_stroke(state: &GpuStateStack, rect: Rect<f64>, width: f64) -> Option<(Rect<f64>, f64)> {
    if !(width > 0.0 && rect.width() > width && rect.height() > width) {
        return None;
    }
    let (outer, inner) = stroke_edges(rect, width);
    let (outer, inner) = state.fit_ring(outer, inner).ok()?;
    let (outer, inner) = (outer.local(), inner.local());
    let sides = [
        inner.left() - outer.left(),
        inner.top() - outer.top(),
        outer.right() - inner.right(),
        outer.bottom() - inner.bottom(),
    ];
    let [side, ..] = sides;
    // Mapped back from whole device pixels, equal sides differ in their last bits.
    let alike = sides
        .iter()
        .all(|other| (other - side).abs() <= side * 1e-6);
    alike.then(|| {
        let half = side * 0.5;
        let centre = Rect::from_ltrb(
            outer.left() + half,
            outer.top() + half,
            outer.right() - half,
            outer.bottom() - half,
        );
        (centre, side)
    })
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
        || !(paint.stroke_join == flui_painting::paint::StrokeJoin::Round
            || super::bands::miters_square_corners(paint))
        || !(rect.width() > width && rect.height() > width)
    {
        return Err(NotSnapped::Shape);
    }
    let (outer_rect, inner_rect) = stroke_edges(rect, width);
    let outer = if paint.stroke_join == flui_painting::paint::StrokeJoin::Round {
        RRect::from_rect_circular(outer_rect, width * 0.5)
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
        // A draw under a mode the device does not draw in place never reaches here
        // (`FramePainter::mix_apart`). A shader paint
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
                        target,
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
            self.draw_path(target, state, &Path::rectangle(rect), paint);
            return;
        }

        if paint.style == PaintStyle::Fill {
            let color = paint.color;

            // The instanced path has one pipeline, of `SrcOver`. Another mode draws
            // its shape as triangles, whose pipeline is the mode's
            // (`PipelineKey::from_paint`).
            if paint.blend_mode == BlendMode::SrcOver {
                // Every rectangle parallel to the axes goes through the grid
                // (ADR-0425 §4): its fitted device rectangle is baked under the
                // identity affine. Anti-aliasing selects the aliased flag only;
                // a fitted edge has coverage 0 or 1 either way.
                let mut instance = match state.fit_edges(rect) {
                    Ok(grid_rect) => {
                        crate::record::instancing::RectInstance::rect(&grid_rect, color)
                    }
                    Err(NotSnapped::Thin) if !(rect.width() > 0.0 && rect.height() > 0.0) => {
                        return;
                    }
                    // Off the grid or thinner than a device pixel: the local
                    // bounds and the full 2x3 affine go to the GPU. The vertex
                    // shader applies `device = M*local + t`; the fragment SDF
                    // evaluates in local space, so the map's inverse gives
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
                Self::push_rect_instance(target, state, instance);
            } else {
                // The instanced pipelines blend source-over. Under another mode a
                // rectangle on the grid is two triangles cut to pixels, which any pass
                // draws (`TessEdges::OnPixels`), and one between pixels is its path.
                let grid_rect = match state.fit_edges(rect) {
                    Ok(grid_rect) => grid_rect,
                    Err(_) if !(rect.width() > 0.0 && rect.height() > 0.0) => return,
                    Err(_) => {
                        self.draw_path(
                            target,
                            state,
                            &Path::rectangle(rect),
                            &solid_fill_of(paint),
                        );
                        return;
                    }
                };
                let [tl, tr, br, bl] = fitted_corners(&grid_rect);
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
                    crate::device::samples::SingleCoverage::NotNeeded,
                    crate::record::command_ir::TessEdges::OnPixels,
                );
            }
        } else {
            // A stroke's ink is a ring: one instance, or its path where both its
            // edges go through the grid (ADR-0425 §4) and its sides are whole
            // pixels. A dash and a bevel are the stroke of the rectangle whose ink lies on
            // the grid. A stroke wider than its rectangle and
            // a ring between pixels are the stroke of the rectangle's own path, which
            // knows how wide it is where that is less than a pixel.
            if let Ok((outer, inner)) = rect_stroke_ink(rect, paint) {
                let placed = state.fit_ring(outer.rect, inner.rect);
                if Self::try_record_ring(target, state, (outer, inner), placed, paint) {
                    return;
                }
                if placed.is_ok() {
                    self.draw_ring_path(target, state, (outer, inner), placed, paint);
                    return;
                }
            }
            if let Some((centre, width)) = fitted_stroke(state, rect, paint.stroke_width) {
                let path = Path::rectangle(centre);
                let paint = paint.clone().with_stroke_width(width);
                self.draw_path(target, state, &path, &paint);
                return;
            }
            let path = Path::rectangle(rect);
            self.draw_path(target, state, &path, paint);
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
        // A mode the device does not draw in place is handled inside dispatch_shader.
        if paint.style == PaintStyle::Fill && paint.has_shader() {
            let corners = [
                rrect.top_left,
                rrect.top_right,
                rrect.bottom_right,
                rrect.bottom_left,
            ];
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
                        target,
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
            self.draw_path(target, state, &Path::from_rrect(rrect), paint);
            return;
        }

        if paint.style == PaintStyle::Fill {
            let color = paint.color;

            // The instanced path has one pipeline, of `SrcOver`. Another mode draws
            // the path of the shape, whose pipeline is the mode's
            // (`PipelineKey::from_paint`).
            if paint.blend_mode != BlendMode::SrcOver {
                let path = Path::from_rrect(rrect);
                self.draw_path(target, state, &path, &solid_fill_of(paint));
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
            if let Some((outer, inner)) = super::bands::mitred_stroke_ring(&rrect, paint) {
                let placed = state.fit_ring(outer.rect, inner.rect);
                if Self::try_record_elliptical_ring(target, state, (outer, inner), placed, paint) {
                    return;
                }
            }
            if let Some(width) = super::bands::contour_stroke_width(&rrect, paint)
                && Self::try_record_elliptical_stroke(target, state, &rrect, width, paint)
            {
                return;
            }
            // As a dashed stroke of a rectangle, on the grid, and its dashes stretched as its
            // contour is, so a pattern that closed on it still does.
            if let Some(dashes) = &paint.dash_pattern
                && let Some((centre, width)) = fitted_stroke(state, rrect.rect, paint.stroke_width)
            {
                let placed = RRect {
                    rect: centre,
                    ..rrect
                };
                let stretch = rrect_perimeter(placed) / rrect_perimeter(rrect);
                let intervals = dashes.intervals.iter().map(|on| on * stretch).collect();
                let paint = (paint.clone().with_stroke_width(width))
                    .with_dash(intervals, dashes.phase * stretch);
                self.draw_path(target, state, &Path::from_rrect(placed), &paint);
                return;
            }
            let path = Path::from_rrect(rrect);
            self.draw_path(target, state, &path, paint);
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
            Ok(grid_rect) => {
                let device = grid_rect.device();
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
                let placement = FittedPlacement::new(&grid_rect, scale);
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
        Self::push_rect_instance(target, state, instance);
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
                        target,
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
            let path = Path::from_rsuperellipse(rsuperellipse);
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

        let path = Path::from_rsuperellipse(rsuperellipse);
        self.draw_path(target, state, &path, paint);
    }

    /// Records the filled ellipse of `radii` about `centre`, both in local units, as a rounded
    /// box ([`RectInstance::disc`](crate::record::instancing::RectInstance::disc)). The map
    /// takes the radii in `f64`, so a scale and a radius at opposite ends of `f32` do not
    /// overflow it; what still does is refused as `context`.
    fn record_disc(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        centre: Point<f64>,
        radii: [f64; 2],
        paint: &Paint,
        context: &'static str,
    ) {
        use crate::{error::GeometryError, record::command_ir::RecordError};

        let m = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        let affine = match crate::record::clip_geometry::ValidatedAffine::try_new(m) {
            Ok(affine) => affine,
            Err(error) => {
                target
                    .segment
                    .budget
                    .record_error(RecordError::Geometry(error));
                return;
            }
        };
        if affine.is_empty() {
            return;
        }
        let [rx, ry] = radii;
        let columns = [
            m.x_axis.x * rx,
            m.x_axis.y * rx,
            m.y_axis.x * ry,
            m.y_axis.y * ry,
        ];
        let device = m * glam::dvec4(centre.x, centre.y, 0.0, 1.0);
        match crate::record::instancing::RectInstance::disc(
            columns,
            [device.x, device.y],
            paint.color,
        ) {
            Some(instance) if paint.anti_alias => {
                Self::push_rect_instance(target, state, instance);
            }
            Some(instance) => Self::push_rect_instance(target, state, instance.aliased()),
            None => target.segment.budget.record_error(RecordError::Geometry(
                GeometryError::Unrepresentable { context },
            )),
        }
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
        // A mode the device does not draw in place is handled inside dispatch_shader.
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
                    target,
                    state,
                    &RRect::from_rect_circular(bounds, r),
                    0,
                    paint.color,
                    mask_filter,
                )
            {
                return;
            }
            self.draw_path(target, state, &Path::circle(center, r), paint);
            return;
        }

        if paint.style == PaintStyle::Fill {
            // The instanced path has one pipeline, of `SrcOver`. Another mode draws
            // the path of the shape, whose pipeline is the mode's
            // (`PipelineKey::from_paint`).
            if paint.blend_mode == BlendMode::SrcOver {
                let r = f64::from(radius);
                Self::record_disc(
                    target,
                    state,
                    center,
                    [r, r],
                    paint,
                    "circle affine packing",
                );
            } else {
                let path = Path::circle(center, f64::from(radius));
                self.draw_path(target, state, &path, &solid_fill_of(paint));
            }
        } else {
            let path = Path::circle(center, f64::from(radius));
            self.draw_path(target, state, &path, paint);
        }
    }

    /// Record a filled or stroked oval (ellipse).
    ///
    /// A `SrcOver` fill is one rounded box whose radius is half its side ([`Self::record_disc`]);
    /// a stroke, another mode's fill and one a gradient paints are the oval's path
    /// ([`Self::draw_path`]).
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

        // No instanced ellipse carries a shader: a gradient paints the path's
        // fill or stroke, whatever the blend mode.
        if Self::shades_with_gradient_pipeline(paint) {
            let path = Path::oval(rect);
            self.draw_path(target, state, &path, paint);
            return;
        }

        let color = paint.color;

        if let Some(mask_filter) = paint.mask_filter
            && !paint.has_shader()
        {
            if paint.style == PaintStyle::Fill
                && paint.blend_mode == BlendMode::SrcOver
                && Self::try_draw_analytic_mask_blur(
                    target,
                    state,
                    &RRect::from_rect_elliptical(rect, rx, ry),
                    0,
                    color,
                    mask_filter,
                )
            {
                return;
            }
            self.draw_path(target, state, &Path::oval(rect), paint);
            return;
        }

        if paint.style == PaintStyle::Fill && paint.blend_mode == BlendMode::SrcOver {
            Self::record_disc(
                target,
                state,
                center,
                [rx, ry],
                paint,
                "oval affine packing",
            );
        } else if paint.style == PaintStyle::Fill {
            let path = Path::oval(rect);
            self.draw_path(target, state, &path, &solid_fill_of(paint));
        } else {
            let path = Path::oval(rect);
            self.draw_path(target, state, &path, paint);
        }
    }

    /// Record a double rounded rectangle (ring with inner cutout). A solid
    /// `SrcOver` fill is one instance: a `RectInstance` band when the inner
    /// shape is the outer one deflated by one width with circular corners,
    /// else an `EllipticalRectInstance` ring when the inner shape nests in the
    /// outer one. A concentric band the `RectInstance` refuses (fitted sides
    /// of unequal width, sides too thin to stay apart), a gradient and any
    /// other ring are the ring's path ([`super::rings::ring_path`]). The two shapes' bounds go
    /// through the grid as a ring (ADR-0425 §4); the corner curves stay as recorded. A stroke and a
    /// mask blur never come here: the painter draws them as paths ([`super::rings::stroked_or_blurred_ring`]).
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
        let placed = state.fit_ring(outer.rect, inner.rect);
        if !Self::try_record_ring(target, state, (outer, inner), placed, paint) {
            self.draw_ring_path(target, state, (outer, inner), placed, paint);
        }
    }

    /// Records the band of a border whose sides differ.
    pub(crate) fn draw_border(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        band: &flui_painting::BorderBand,
    ) {
        if target.segment.recording_result().is_ok() {
            Self::record_border(target, state, band);
        }
    }

    /// Records the ring `outer` less `inner`, whose bounds went through the grid as
    /// `placed`, as the one instance that covers it; `false` where none does.
    fn try_record_ring(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        (outer, inner): (RRect, RRect),
        placed: Result<(GridRect, GridRect), NotSnapped>,
        paint: &Paint,
    ) -> bool {
        super::bands::solid_source_over(paint)
            && match super::bands::concentric_band_width(&outer, &inner) {
                Some(width) => {
                    Self::try_record_concentric_band(target, state, &outer, width, paint)
                }
                None => {
                    Self::try_record_elliptical_ring(target, state, (outer, inner), placed, paint)
                }
            }
    }

    /// Draws the ring `outer` less `inner` as a path, filled whatever the paint's
    /// style.
    fn draw_ring_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        (outer, inner): (RRect, RRect),
        placed: Result<(GridRect, GridRect), NotSnapped>,
        paint: &Paint,
    ) {
        let Some(ring) = super::rings::ring_path(&outer, &inner, placed) else {
            return;
        };
        let fill = if Self::shades_with_gradient_pipeline(paint) {
            let mut fill = paint.clone().with_style(PaintStyle::Fill);
            fill.mask_filter = None;
            fill
        } else {
            solid_fill_of(paint)
        };
        self.draw_path(target, state, &ring, &fill);
    }

    /// Record a filled or stroked arc (pie-slice or arc segment).
    ///
    /// # Instanced path
    ///
    /// All SrcOver filled arcs — including rotated and skewed ones — are
    /// routed through the affine instanced SDF path, which uses:
    ///   - radial AA over the slope of the map (radius-independent ~1 device-px)
    ///   - screen-space angular AA via half-plane SDFs (resolution-independent)
    ///
    /// Reflection guard: `det < 0` means the transform contains a reflection,
    /// which negates the sector direction in the shader (the angular half-planes
    /// flip). Reflected arcs are drawn as paths.
    ///
    /// Stroked arcs, non-SrcOver fills and those a gradient paints are the arc's
    /// path ([`Self::draw_path`]).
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
        if !arc_draws(rect, sweep_angle) {
            return;
        }

        let path = || arc_path(rect, start_angle, sweep_angle, use_center);
        // No instanced arc carries a shader: a gradient paints the path's fill
        // or stroke, whatever the blend mode. The painter draws a mask blur as the path.
        if Self::shades_with_gradient_pipeline(paint) {
            self.draw_path(target, state, &path(), paint);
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

            // Instanced affine SDF path conditions (else → the path of the arc):
            // - SrcOver only — the instanced pipeline is hardcoded SrcOver; other
            //   blend modes draw the path.
            // - `use_center` only — the SDF shader carves a PIE SECTOR through the
            //   origin. A `use_center == false` arc is a circular SEGMENT (endpoints
            //   joined by a straight chord, NOT through the center): a different
            //   shape the shader does not model.
            // - Non-reflected (`det >= 0`) — the angular sector is carved in local
            //   space and mapped by M; the math handles reflection, but the
            //   reflected path is untested, so it is drawn as a path.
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
                self.draw_path(target, state, &path(), &solid_fill_of(paint));
            }
        } else {
            self.draw_path(target, state, &path(), paint);
        }
    }

    /// Appends `instance` to the rect batch under the state's clip.
    pub(super) fn push_rect_instance(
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
}

/// Exact arc-length of one elliptical quadrant `(rx, ry)` (`rx > 0`, `ry > 0`) via symmetric
/// 8-point Gauss-Legendre quadrature over `[0, pi/2]` (4 `sin_cos` evaluations on the stack,
/// zero heap allocations).
fn quarter_ellipse_length(rx: f64, ry: f64) -> f64 {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
    if rx == ry {
        return FRAC_PI_2 * rx;
    }
    const NODES_WEIGHTS: [(f64, f64); 4] = [
        (0.183_434_642_495_649_8, 0.362_683_783_378_362),
        (0.525_532_409_916_329, 0.313_706_645_877_887_3),
        (0.796_666_477_413_626_7, 0.222_381_034_453_374_48),
        (0.960_289_856_497_536_3, 0.101_228_536_290_376_26),
    ];
    let mut sum = 0.0;
    for (u, w) in NODES_WEIGHTS {
        let (s, c) = (FRAC_PI_4 * (1.0 + u)).sin_cos();
        let pair = (rx * c).hypot(ry * s) + (rx * s).hypot(ry * c);
        sum += w * pair;
    }
    FRAC_PI_4 * sum
}

/// Allocation-free perimeter of `rrect` as [`Path::from_rrect`] lays its contour down:
/// four normalized corner quadrants joined by the four straight sides.
fn rrect_perimeter(rrect: RRect) -> f64 {
    if !rrect.is_finite() {
        return 0.0;
    }
    let fitted = if rrect.is_rect() {
        RRect::from_rect(rrect.rect)
    } else {
        rrect.normalized()
    };
    let rect = fitted.bounding_rect();
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let (tl, tr, br, bl) = (
        fitted.top_left,
        fitted.top_right,
        fitted.bottom_right,
        fitted.bottom_left,
    );

    let start = (l + tl.x, t);
    let mut cur = start;
    let mut total = 0.0;

    total += ((r - tr.x) - cur.0).hypot(t - cur.1);
    cur = if tr.x > 0.0 && tr.y > 0.0 {
        total += quarter_ellipse_length(tr.x, tr.y);
        (r, t + tr.y)
    } else {
        (r - tr.x, t)
    };

    total += (r - cur.0).hypot((b - br.y) - cur.1);
    cur = if br.x > 0.0 && br.y > 0.0 {
        total += quarter_ellipse_length(br.x, br.y);
        (r - br.x, b)
    } else {
        (r, b - br.y)
    };

    total += ((l + bl.x) - cur.0).hypot(b - cur.1);
    cur = if bl.x > 0.0 && bl.y > 0.0 {
        total += quarter_ellipse_length(bl.x, bl.y);
        (l, b - bl.y)
    } else {
        (l + bl.x, b)
    };

    total += (l - cur.0).hypot((t + tl.y) - cur.1);
    cur = if tl.x > 0.0 && tl.y > 0.0 {
        total += quarter_ellipse_length(tl.x, tl.y);
        (l + tl.x, t)
    } else {
        (l, t + tl.y)
    };

    total += (start.0 - cur.0).hypot(start.1 - cur.1);
    total
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Offset, RRect, Radius, Rect};
    use flui_painting::paint::Path;

    use super::{GpuStateStack, fitted_stroke, rrect_perimeter};

    /// Red-check: drop the comparison of the sides, and a stroke drawn at the width of its left
    /// side ends a pixel away from where the ink's far edge fits to.
    /// ```diff
    /// src/record/batches/shapes.rs
    /// -        .all(|other| (other - side).abs() <= side * 1e-6);
    /// +        .all(|_| true);
    /// ```
    #[test]
    fn a_stroke_whose_sides_fit_to_different_widths_is_left_as_recorded() {
        let state = GpuStateStack::new();
        let stroke = |right: f64| {
            fitted_stroke(&state, Rect::from_ltrb(10.0, 10.0, right, 20.0), 1.5)
                .map(|(centre, width)| (centre.left(), centre.right(), width))
        };
        // Ink from 9.25 to 20.75, its inner edges at 10.75 and 19.25.
        assert_eq!(stroke(20.0), Some((10.0, 20.0, 2.0)));
        // The far side lies between 19.55 and 21.05, one pixel once fitted.
        assert_eq!(stroke(20.3), None);
    }

    /// Red-check: fit the scaled translation in place of the fraction, and the far one differs.
    /// ```diff
    /// src/record/ctm.rs
    /// -        self.whole[axis] + fit(self.scale[axis] * x + self.fraction[axis])
    /// +        self.whole[axis] + fit(self.scale[axis] * x + self.whole[axis] + self.fraction[axis])
    /// ```
    #[test]
    fn a_fitted_stroke_moves_by_whole_pixels_with_its_box() {
        let stroke = |by: f64| {
            let mut state = GpuStateStack::new();
            state.translate(Offset::new(by, by));
            fitted_stroke(&state, Rect::from_ltrb(10.0, 10.0, 20.0, 20.0), 2.0)
                .map(|(centre, width)| (centre.left() + by, width))
        };
        for by in [0.25, 0.5, 0.75] {
            let near = stroke(by).expect("sides of one width");
            assert_eq!(near, ((10.0 + by + 0.5).floor(), 2.0), "{by} across");
            assert_eq!(
                stroke(by + 300.0),
                Some((near.0 + 300.0, 2.0)),
                "{by} across"
            );
        }
    }

    #[test]
    fn rrect_perimeter_matches_path_measure_across_asymmetric_zero_and_negative_corners() {
        let box_rect = Rect::from_xywh(12.5, -8.25, 140.0, 92.0);
        let cases = [
            // Plain sharp rectangle.
            RRect::from_rect(box_rect),
            // Uniform circular corners.
            RRect::from_rect_circular(box_rect, 16.0),
            // Oversized pill radii requiring normalization.
            RRect::from_rect_circular(box_rect, 9999.0),
            // Four distinct elliptical corners, including zero and negative radii.
            RRect::from_rect_and_corners(
                box_rect,
                Radius::new(28.0, 11.0),
                Radius::new(0.0, 15.0),
                Radius::new(42.0, 31.0),
                Radius::new(-10.0, 18.0),
            ),
            // Four distinct active elliptical corners of steep aspect ratios.
            RRect::from_rect_and_corners(
                box_rect,
                Radius::new(50.0, 6.0),
                Radius::new(8.0, 38.0),
                Radius::new(33.0, 19.5),
                Radius::new(14.25, 44.0),
            ),
        ];

        for (idx, rrect) in cases.into_iter().enumerate() {
            let fast = rrect_perimeter(rrect);
            let measured = Path::from_rrect(rrect).measure().total_length();
            let rel_err = (fast - measured).abs() / measured.max(1.0);
            assert!(
                rel_err < 1e-4,
                "case {idx}: rrect_perimeter={fast} disagreed with PathMeasure={measured} (rel_err={rel_err})"
            );
        }
    }
}
