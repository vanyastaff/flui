//! The per-command half of [`LayerDispatcher`]: one method per
//! `flui_painting::DrawOp` variant, each recording its command into the
//! [`FramePainter`](crate::painter::FramePainter) under the command's own
//! transform. `dispatch_command` (in `crate::layers::routing`) is the match
//! that routes each variant to its method, so the two are read together.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect};
use flui_painting::{
    paint::{BlendMode, FilterQuality, Image, Paint, Path, PointMode},
    styling::Color,
};

use super::{LayerDispatcher, clip_is_disabled, recorded_clip_op};

impl LayerDispatcher<'_> {
    /// Record a filled or stroked rectangle.
    pub(crate) fn render_rect(&mut self, rect: Rect<f64>, paint: &Paint, transform: &Matrix4) {
        self.with_transform(transform, |painter| {
            painter.draw_rect(rect, paint);
        });
    }

    /// Record a rounded rectangle.
    pub(crate) fn render_rrect(&mut self, rrect: RRect, paint: &Paint, transform: &Matrix4) {
        self.with_transform(transform, |painter| {
            painter.draw_rrect(rrect, paint);
        });
    }

    /// Record a rounded superellipse (`n = 4` squircle).
    pub(crate) fn render_rsuperellipse(
        &mut self,
        rsuperellipse: flui_foundation::geometry::RSuperellipse,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_rsuperellipse(rsuperellipse, paint);
        });
    }

    /// Record a circle.
    pub(crate) fn render_circle(
        &mut self,
        center: Point<f64>,
        radius: f32,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_circle(center, radius, paint);
        });
    }

    /// Record an oval (ellipse).
    pub(crate) fn render_oval(&mut self, rect: Rect<f64>, paint: &Paint, transform: &Matrix4) {
        self.with_transform(transform, |painter| {
            painter.draw_oval(rect, paint);
        });
    }

    /// Record a line segment.
    pub(crate) fn render_line(
        &mut self,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_line(p1, p2, paint);
        });
    }

    /// Record an arbitrary path.
    pub(crate) fn render_path(&mut self, path: &Path, paint: &Paint, transform: &Matrix4) {
        self.with_transform(transform, |painter| {
            painter.draw_path(path, paint);
        });
    }

    /// Record an arc segment.
    pub(crate) fn render_arc(
        &mut self,
        rect: Rect<f64>,
        start_angle: f32,
        sweep_angle: f32,
        use_center: bool,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_arc(rect, start_angle, sweep_angle, use_center, paint);
        });
    }

    /// Record a double rounded rectangle (ring or border).
    pub(crate) fn render_drrect(
        &mut self,
        outer: RRect,
        inner: RRect,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_drrect(outer, inner, paint);
        });
    }

    /// Record the band of a border whose sides differ.
    pub(crate) fn render_border(&mut self, band: &flui_painting::BorderBand, transform: &Matrix4) {
        self.with_transform(transform, |painter| painter.draw_border(band));
    }

    /// Record a set of points; each mode reads `paint` whatever its style.
    ///
    /// - `Points`: a filled disc for a round cap, else a filled square, `stroke_width` across;
    ///   a width of 0 or less is a hairline point one device pixel across (ADR-0098 §6).
    /// - `Lines`: each pair of points is a stroked segment with its own caps.
    /// - `Polygon`: one open polyline, stroked as one path, so each corner takes the paint's
    ///   join and is covered once.
    pub(crate) fn render_points(
        &mut self,
        mode: PointMode,
        points: &[Point<f64>],
        paint: &Paint,
        transform: &Matrix4,
    ) {
        use flui_painting::paint::{PaintStyle, StrokeCap};

        self.with_transform(transform, |painter| match mode {
            PointMode::Points => {
                let width = paint.stroke_width;
                if !width.is_finite() {
                    return;
                }
                if width <= 0.0 {
                    // A hairline segment of no length draws its caps alone, half a device
                    // pixel each way, and has no length for a dash pattern to cut, so the
                    // pattern is dropped; a butt cap would draw nothing, so it is squared.
                    let mut hairline = paint.clone();
                    hairline.style = PaintStyle::Stroke;
                    hairline.stroke_width = 0.0;
                    hairline.dash_pattern = None;
                    if hairline.stroke_cap == StrokeCap::Butt {
                        hairline.stroke_cap = StrokeCap::Square;
                    }
                    for point in points {
                        painter.draw_line(*point, *point, &hairline);
                    }
                    return;
                }
                let mut fill_paint = paint.clone();
                fill_paint.style = PaintStyle::Fill;
                let half = width * 0.5;
                match paint.stroke_cap {
                    StrokeCap::Round => {
                        for point in points {
                            painter.draw_circle(*point, half as f32, &fill_paint);
                        }
                    }
                    StrokeCap::Butt | StrokeCap::Square => {
                        for point in points {
                            let square =
                                Rect::from_xywh(point.x - half, point.y - half, width, width);
                            painter.draw_rect(square, &fill_paint);
                        }
                    }
                }
            }
            PointMode::Lines => {
                if points.len() >= 4 && painter.stroke_requires_single_coverage(paint) {
                    // Fold paired segments into one multi-subpath stroked Path so
                    // crossing segments share one depth step (ADR-0481 §1).
                    let mut lines = Path::new();
                    for &[start, end] in points.as_chunks::<2>().0 {
                        lines.move_to(start);
                        lines.line_to(end);
                    }
                    let mut stroke_paint = paint.clone();
                    stroke_paint.style = PaintStyle::Stroke;
                    painter.draw_path(&lines, &stroke_paint);
                } else {
                    for &[start, end] in points.as_chunks::<2>().0 {
                        painter.draw_line(start, end, paint);
                    }
                }
            }
            PointMode::Polygon => {
                let Some((first, rest)) = points.split_first() else {
                    return;
                };
                if rest.is_empty() {
                    return;
                }
                let mut polyline = Path::new();
                polyline.move_to(*first);
                for point in rest {
                    polyline.line_to(*point);
                }
                let mut stroke_paint = paint.clone();
                stroke_paint.style = PaintStyle::Stroke;
                painter.draw_path(&polyline, &stroke_paint);
            }
        });
    }

    /// Record a shaped paragraph with its top-left at `offset`; `fill`
    /// paints every glyph that carries no fill of its own.
    pub(crate) fn render_paragraph(
        &mut self,
        paragraph: &Arc<flui_painting::ShapedParagraph>,
        offset: Offset<f64>,
        fill: &flui_painting::GlyphFill,
        transform: &Matrix4,
    ) {
        let position = Point::new(offset.dx, offset.dy);
        self.with_transform(transform, |painter| {
            painter.draw_paragraph(paragraph, position, fill.clone());
        });
    }

    /// Record the shadow a shaped paragraph casts, its top-left at `offset`:
    /// every glyph's coverage in `color`, blurred by `sigma` logical pixels
    /// (ADR-0309 §3). A blur the painter cannot draw falls back to a sharp
    /// shadow, never to an error.
    pub(crate) fn render_paragraph_shadow(
        &mut self,
        paragraph: &Arc<flui_painting::ShapedParagraph>,
        offset: Offset<f64>,
        color: Color,
        sigma: flui_painting::BlurSigma,
        transform: &Matrix4,
    ) {
        let position = Point::new(offset.dx, offset.dy);
        self.with_transform(transform, |painter| {
            painter.draw_paragraph_shadow(paragraph, position, color, sigma);
        });
    }

    /// Record an image drawn into a destination rectangle.
    pub(crate) fn render_image(
        &mut self,
        image: &Image,
        dst: Rect<f64>,
        paint: Option<&Paint>,
        transform: &Matrix4,
    ) {
        self.render_image_region(
            image,
            Rect::from_xywh(
                0.0,
                0.0,
                f64::from(image.width()),
                f64::from(image.height()),
            ),
            dst,
            None,
            flui_painting::paint::ImageRepeat::NoRepeat,
            None,
            paint,
            transform,
        );
    }

    /// Record a source texel region, optionally tiled from a fitted logical rect.
    #[expect(
        clippy::too_many_arguments,
        reason = "Carries the complete recorded image operation"
    )]
    pub(crate) fn render_image_region(
        &mut self,
        image: &Image,
        src: Rect<f64>,
        dst: Rect<f64>,
        tile: Option<Rect<f64>>,
        repeat: flui_painting::paint::ImageRepeat,
        filter: Option<flui_painting::paint::ColorFilter>,
        paint: Option<&Paint>,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_image_region(image, src, dst, tile, repeat, filter, paint);
        });
    }

    /// Record a texture atlas with sprites.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors `Canvas::draw_atlas`, whose sprites, transforms and colors are parallel slices"
    )]
    pub(crate) fn render_atlas(
        &mut self,
        image: &Image,
        sprites: &[Rect<f64>],
        transforms: &[Matrix4],
        colors: Option<&[Color]>,
        blend_mode: BlendMode,
        paint: Option<&Paint>,
        transform: &Matrix4,
    ) {
        // `blend_mode` combines each colour with its sprite; the paint's own
        // mode composites the result.
        let unpainted = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::Low);
        let paint = paint.unwrap_or(&unpainted);
        self.with_transform(transform, |painter| {
            painter.draw_atlas_painted(image, sprites, transforms, colors, blend_mode, Some(paint));
        });
    }

    /// Record an image with repeat (tiling).
    pub(crate) fn render_image_repeat(
        &mut self,
        image: &Image,
        dst: Rect<f64>,
        repeat: flui_painting::paint::ImageRepeat,
        paint: Option<&Paint>,
        transform: &Matrix4,
    ) {
        self.render_image_region(
            image,
            Rect::from_xywh(
                0.0,
                0.0,
                f64::from(image.width()),
                f64::from(image.height()),
            ),
            dst,
            None,
            repeat,
            None,
            paint,
            transform,
        );
    }

    /// Record an image with 9-slice (9-patch) scaling.
    pub(crate) fn render_image_nine_slice(
        &mut self,
        image: &Image,
        center_slice: Rect<f64>,
        dst: Rect<f64>,
        paint: Option<&Paint>,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_image_nine_slice_painted(image, center_slice, dst, paint);
        });
    }

    /// Record an image with a color filter applied.
    pub(crate) fn render_image_filtered(
        &mut self,
        image: &Image,
        dst: Rect<f64>,
        filter: flui_painting::paint::ColorFilter,
        paint: Option<&Paint>,
        transform: &Matrix4,
    ) {
        self.render_image_region(
            image,
            Rect::from_xywh(
                0.0,
                0.0,
                f64::from(image.width()),
                f64::from(image.height()),
            ),
            dst,
            None,
            flui_painting::paint::ImageRepeat::NoRepeat,
            Some(filter),
            paint,
            transform,
        );
    }

    /// Record a GPU texture referenced by ID.
    pub(crate) fn render_texture(
        &mut self,
        texture_id: flui_painting::paint::TextureId,
        dst: Rect<f64>,
        src: Option<Rect<f64>>,
        filter_quality: flui_painting::paint::FilterQuality,
        opacity: f32,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_texture(texture_id, dst, src, filter_quality, opacity);
        });
    }

    /// Record the hole a native view shows through.
    pub(crate) fn render_native_view(
        &mut self,
        view: flui_foundation::NativeViewId,
        dst: Rect<f64>,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_native_view(view, dst, transform);
        });
    }

    /// Record a shadow for a path.
    pub(crate) fn render_shadow(
        &mut self,
        path: &Path,
        color: Color,
        elevation: f32,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_shadow(path, color, elevation);
        });
    }

    /// Record the shadow of a box on `side` of its edge.
    pub(crate) fn render_box_shadow(
        &mut self,
        silhouette: RRect,
        side: flui_painting::BoxShadowSide,
        offset: Offset<f64>,
        sigma: flui_painting::BlurSigma,
        color: Color,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_box_shadow(silhouette, side, offset, sigma, color);
        });
    }

    /// Fill the whole active clip or filter demand with a color.
    pub(crate) fn render_color(
        &mut self,
        color: Color,
        blend_mode: BlendMode,
        _transform: &Matrix4,
    ) {
        let target_bounds = self.painter.clip_bounds();
        // `DrawOp::Color` fills the entire active clip/viewport regardless
        // of the current transform; carry the command's blend mode so
        // destructive modes (e.g. `Clear`) punch out the full clipped area.
        let paint = Paint::fill(color).with_blend_mode(blend_mode);
        let saved = self.painter.ctm();
        self.painter.set_ctm(crate::record::ctm::Ctm::IDENTITY);
        self.painter.draw_rect(target_bounds, &paint);
        self.painter.set_ctm(saved);
    }

    /// Fill the whole active clip or filter demand with a paint (shaders, blend modes).
    pub(crate) fn render_paint(&mut self, paint: &Paint, transform: &Matrix4) {
        if paint.shader.is_none() {
            let target_bounds = self.painter.clip_bounds();
            let saved = self.painter.ctm();
            self.painter.set_ctm(crate::record::ctm::Ctm::IDENTITY);
            self.painter.draw_rect(target_bounds, paint);
            self.painter.set_ctm(saved);
        } else {
            self.with_transform(transform, |painter| {
                let target_bounds = painter.clip_bounds();
                // Keep the CTM so local-space shaders evaluate at their authored
                // coordinates while covering the full active domain.
                let ctm = painter.current_transform_matrix();
                let rect = ctm
                    .try_inverse()
                    .map(|inv| inv.transform_rect(&target_bounds))
                    .filter(|r| {
                        r.left().is_finite()
                            && r.top().is_finite()
                            && r.right().is_finite()
                            && r.bottom().is_finite()
                    })
                    .unwrap_or(target_bounds);
                painter.draw_rect(rect, paint);
            });
        }
    }

    /// Record custom vertex geometry.
    pub(crate) fn render_vertices(
        &mut self,
        mesh: &flui_painting::VertexMesh,
        blend_mode: flui_painting::paint::VertexBlendMode,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_vertices(mesh, blend_mode, paint);
        });
    }

    /// Record a gradient over a grid of points, in units of `rect`: `mesh`, or the one a layer above
    /// shows in its place.
    pub(crate) fn render_mesh_gradient(
        &mut self,
        mesh: &flui_painting::styling::MeshGradient,
        rect: Rect<f64>,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        let moving = self.painter.moving_mesh().cloned();
        let mesh = moving.as_ref().unwrap_or(mesh);
        self.with_transform(transform, |painter| {
            painter.draw_mesh_gradient(mesh, rect, paint);
        });
    }

    /// Record the lines of a mesh.
    pub(crate) fn render_line_mesh(
        &mut self,
        lines: &flui_painting::DrawnLines,
        color: Color,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            painter.draw_line_mesh(&lines.mesh, &lines.stroke, color);
        });
    }

    /// Record the areas of a mesh.
    pub(crate) fn render_area_mesh(
        &mut self,
        areas: &flui_painting::AreaMesh,
        color: Color,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| painter.draw_area_mesh(areas, color));
    }

    /// Narrow the clip to a rectangle.
    pub(crate) fn clip_rect(
        &mut self,
        rect: Rect<f64>,
        clip_op: flui_painting::paint::ClipOp,
        clip_behavior: flui_painting::paint::Clip,
        transform: &Matrix4,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        // The `Clip` MODE rides through; the painter decides how each shape
        // honours it (see `FramePainter::clip_rect` for the one that cannot).
        self.with_transform(transform, |painter| {
            painter.clip_rect_operation(rect, clip_behavior, recorded_clip_op(clip_op));
        });
    }

    /// Narrow the clip to a rounded rectangle.
    pub(crate) fn clip_rrect(
        &mut self,
        rrect: RRect,
        clip_op: flui_painting::paint::ClipOp,
        clip_behavior: flui_painting::paint::Clip,
        transform: &Matrix4,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.with_transform(transform, |painter| {
            painter.clip_rrect_operation(rrect, clip_behavior, recorded_clip_op(clip_op));
        });
    }

    /// Narrow the clip to a rounded superellipse: the painter clips to the
    /// squircle itself, never to the rounded rectangle that shares its outer
    /// rect and radii.
    pub(crate) fn clip_rsuperellipse(
        &mut self,
        rsuperellipse: flui_foundation::geometry::RSuperellipse,
        clip_op: flui_painting::paint::ClipOp,
        clip_behavior: flui_painting::paint::Clip,
        transform: &Matrix4,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.with_transform(transform, |painter| {
            painter.clip_rsuperellipse_operation(
                rsuperellipse,
                clip_behavior,
                recorded_clip_op(clip_op),
            );
        });
    }

    /// Narrow the clip to an arbitrary path.
    pub(crate) fn clip_path(
        &mut self,
        path: &Path,
        clip_op: flui_painting::paint::ClipOp,
        clip_behavior: flui_painting::paint::Clip,
        transform: &Matrix4,
    ) {
        // `Clip::None` asks for no clipping, and this is where the three sibling
        // shapes honour it. `Canvas`'s whole `_ext` family refuses the mode
        // before recording a command, so none of the four guards is reachable
        // from the only producer in the tree today. They are the second half
        // of a two-sided invariant, held here so a future producer of
        // `DrawOp::ClipPath` cannot make this the one entry point that
        // honours "do not clip" by clipping. Omitting it from this arm alone
        // would be the asymmetry, not the guard.
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.with_transform(transform, |painter| {
            painter.clip_path_operation(path, clip_behavior, recorded_clip_op(clip_op));
        });
    }

    /// Save the canvas state and open a compositing layer.
    pub(crate) fn save_layer(
        &mut self,
        bounds: Option<Rect<f64>>,
        paint: &Paint,
        transform: &Matrix4,
    ) {
        self.save_state();
        // `bounds` are in the command's local space; the painter maps them
        // through the transform installed here into the layer's device region.
        self.with_transform(transform, |painter| {
            painter.save_layer(bounds, paint);
        });
    }

    /// Restore the canvas state and composite the saved layer.
    pub(crate) fn restore_layer(&mut self, _transform: &Matrix4) {
        self.flush_active_transform();
        self.painter.restore_layer();
        self.restore_state();
    }

    /// Push the current transform and clip state.
    ///
    /// The plain-state sibling of [`Self::save_layer`]: no offscreen target,
    /// no compositing. It marks which clip narrowings [`Self::restore_state`]
    /// undoes.
    pub(crate) fn save_state(&mut self) {
        // A scope captures ambient state, not a preceding command's CTM.
        self.flush_active_transform();
        self.painter.save();
    }

    /// Pop the state pushed by the matching [`Self::save_state`]. An unmatched
    /// pop is a recording bug, which the painter's `restore` reports and
    /// ignores.
    pub(crate) fn restore_state(&mut self) {
        // Clear the command override before restoring the saved scope.
        self.flush_active_transform();
        self.painter.restore();
    }

    /// Record a `3D-in-2D` PBR viewport or `2D-in-3D` perspective card group.
    pub(crate) fn render_spatial(
        &mut self,
        dst: Rect<f64>,
        spatial: &flui_painting::SpatialPlacement,
        transform: &Matrix4,
    ) {
        self.with_transform(transform, |painter| {
            crate::painter::scene3d::record_spatial_draw(painter, dst, spatial, |p, list| {
                let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(p);
                crate::layers::routing::dispatch_commands(list, &mut dispatcher);
            });
        });
    }
}
