//! The `draw_*` methods, each recording one [`DrawOp`] under the current
//! transform (`Canvas::record`).
//!
//! Each paint goes through `Canvas::intern_paint`: a draw with a paint the canvas has met
//! shares its allocation. A `Path` shares the caller's commands, which are copied when either
//! side changes them.

use std::sync::Arc;

use crate::{
    paint::{Image, Path, VertexBlendMode},
    styling::Color,
};
use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Rect};

use super::Canvas;
use crate::display_list::{
    AreaMesh, BlendMode, BorderBand, ColorFilter, DrawOp, DrawnLines, FilterQuality,
    ImageRegionPlacement, ImageRepeat, LineMesh, LineStroke, NestedRRects, Paint, PointMode,
    TextureId,
};
use crate::display_list::{BlurSigma, BoxShadowSide, GlyphFill, ShapedParagraph};

impl Canvas {
    // ===== Drawing Primitives =====

    /// Draws a line.
    pub fn draw_line(&mut self, p1: Point<f64>, p2: Point<f64>, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record(DrawOp::Line { p1, p2, paint });
    }

    /// Draws a rectangle.
    pub fn draw_rect(&mut self, rect: Rect<f64>, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record(DrawOp::Rect { rect, paint });
    }

    /// Draws a rounded rectangle.
    pub fn draw_rrect(&mut self, rrect: RRect, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record_with(rrect, |rrect| DrawOp::RRect { rrect, paint });
    }

    /// Draws a rounded superellipse (`n = 4` squircle).
    pub fn draw_rsuperellipse(&mut self, rsuperellipse: RSuperellipse, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record_with(rsuperellipse, |rsuperellipse| DrawOp::RSuperellipse {
            rsuperellipse,
            paint,
        });
    }

    /// Draws a circle.
    ///
    /// # Panics
    ///
    /// In debug builds, panics if `radius` is negative. A NaN radius is
    /// refused at record, like every non-finite value (ADR-0306 §4).
    pub fn draw_circle(&mut self, center: Point<f64>, radius: f64, paint: &Paint) {
        debug_assert!(
            radius.is_nan() || radius >= 0.0,
            "Circle radius must be non-negative, got: {radius}"
        );

        let paint = self.intern_paint(paint);
        self.record(DrawOp::Circle {
            center,
            radius,
            paint,
        });
    }

    /// Draws an oval (ellipse) inscribed in the given rectangle.
    pub fn draw_oval(&mut self, rect: Rect<f64>, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record(DrawOp::Oval { rect, paint });
    }

    /// Draws an arbitrary path.
    pub fn draw_path(&mut self, path: &Path, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record_with(path.clone(), |path| DrawOp::Path { path, paint });
    }

    /// Draws a shaped paragraph with its top-left at `offset`.
    ///
    /// `paragraph` is the very paragraph the caller measured
    /// (`TextPainter::paint` hands over its cache's `Arc`), so line breaks,
    /// truncation, and the ellipsis paint exactly as they were laid out.
    /// `fill`, a colour or a gradient, paints every glyph without a span fill of its own.
    pub fn draw_paragraph(
        &mut self,
        paragraph: &Arc<ShapedParagraph>,
        offset: Offset<f64>,
        fill: impl Into<GlyphFill>,
    ) {
        self.record(DrawOp::Paragraph {
            paragraph: Arc::clone(paragraph),
            offset,
            fill: fill.into(),
        });
    }

    /// Draws the shadow `paragraph`'s glyphs cast, with the paragraph's
    /// top-left at `offset` (the shadow's offset included): every glyph's
    /// coverage in `color`, blurred by `sigma` (ADR-0309 §3).
    ///
    /// `TextPainter::paint` records one per shadow of a span, before the
    /// paragraph itself. A non-finite `offset` records nothing and is counted
    /// in [`DisplayList::refused`](crate::DisplayList::refused).
    pub fn draw_paragraph_shadow(
        &mut self,
        paragraph: &Arc<ShapedParagraph>,
        offset: Offset<f64>,
        color: Color,
        sigma: BlurSigma,
    ) {
        self.record(DrawOp::ParagraphShadow {
            paragraph: Arc::clone(paragraph),
            offset,
            color,
            sigma,
        });
    }

    /// Draws an image.
    pub fn draw_image(&mut self, image: Image, dst: Rect<f64>, paint: Option<&Paint>) {
        let paint = self.intern_optional_paint(paint);
        self.record(DrawOp::Image { image, dst, paint });
    }

    /// Draws an in-bounds source texel rectangle into a logical destination.
    ///
    /// The engine omits invalid regions or non-finite/non-affine placement.
    pub fn draw_image_region(
        &mut self,
        image: Image,
        src: Rect<f64>,
        dst: Rect<f64>,
        paint: Option<&Paint>,
    ) {
        self.draw_image_region_effects(image, src, dst, None, ImageRepeat::NoRepeat, None, paint);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Records the complete fitted image operation"
    )]
    pub(crate) fn draw_image_region_effects(
        &mut self,
        image: Image,
        src: Rect<f64>,
        dst: Rect<f64>,
        tile: Option<Rect<f64>>,
        repeat: ImageRepeat,
        filter: Option<ColorFilter>,
        paint: Option<&Paint>,
    ) {
        let paint = self.intern_optional_paint(paint);
        let region = ImageRegionPlacement {
            src,
            dst,
            tile,
            repeat,
            filter,
        };
        self.record_with(region, |region| DrawOp::ImageRegion {
            image,
            region,
            paint,
        });
    }

    /// Draws an image with tiling/repeat.
    pub fn draw_image_repeat(
        &mut self,
        image: Image,
        dst: Rect<f64>,
        repeat: ImageRepeat,
        paint: Option<&Paint>,
    ) {
        let paint = self.intern_optional_paint(paint);
        self.record(DrawOp::ImageRepeat {
            image,
            dst,
            repeat,
            paint,
        });
    }

    /// Draws an image with 9-slice/9-patch scaling.
    pub fn draw_image_nine_slice(
        &mut self,
        image: Image,
        center_slice: Rect<f64>,
        dst: Rect<f64>,
        paint: Option<&Paint>,
    ) {
        let paint = self.intern_optional_paint(paint);
        self.record_with(
            crate::display_list::ImageNineSlicePlacement::new(center_slice, dst),
            |placement| DrawOp::ImageNineSlice {
                image,
                placement,
                paint,
            },
        );
    }

    /// Draws an image with a color filter applied.
    pub fn draw_image_filtered(
        &mut self,
        image: Image,
        dst: Rect<f64>,
        filter: ColorFilter,
        paint: Option<&Paint>,
    ) {
        let paint = self.intern_optional_paint(paint);
        self.record_with(filter, |filter| DrawOp::ImageFiltered {
            image,
            dst,
            filter,
            paint,
        });
    }

    /// Draws a GPU texture referenced by ID.
    pub fn draw_texture(
        &mut self,
        texture_id: TextureId,
        dst: Rect<f64>,
        src: Option<Rect<f64>>,
        filter_quality: FilterQuality,
        opacity: f64,
    ) {
        self.record_with(
            crate::display_list::TexturePlacement::new(
                dst,
                src,
                filter_quality,
                opacity.clamp(0.0, 1.0),
            ),
            |placement| DrawOp::Texture {
                texture_id,
                placement,
            },
        );
    }

    /// Leaves a hole over `dst` where the system's view `view` shows through
    /// ([`DrawOp::NativeView`], ADR-0577). What is drawn afterwards lies over the view.
    pub fn draw_native_view(&mut self, view: NativeViewId, dst: Rect<f64>) {
        self.record(DrawOp::NativeView { view, dst });
    }

    /// Draws the shadow of a path lifted by `elevation`: its silhouette blurred by a
    /// Gaussian of one elevation, half an elevation down, at 32% of the alpha of `color`
    /// (ADR-0428). A box decoration's shadow is [`Self::draw_box_shadow`].
    ///
    /// # Panics
    ///
    /// In debug builds, panics if `elevation` is negative. A NaN elevation is
    /// refused at record, like every non-finite value (ADR-0306 §4).
    pub fn draw_shadow(&mut self, path: &Path, color: Color, elevation: f64) {
        debug_assert!(
            elevation.is_nan() || elevation >= 0.0,
            "Shadow elevation must be non-negative, got: {elevation}"
        );

        self.record_with(path.clone(), |path| DrawOp::Shadow {
            path,
            color,
            elevation,
        });
    }

    /// Draws the shadow of a box on `side` of its edge, `offset` from it,
    /// blurred by `sigma`, in `color` as authored ([`DrawOp::BoxShadow`]).
    ///
    /// Outside, `silhouette` is the shape the shadow is of, its spread already
    /// applied, and all of it is drawn, the part under the box included.
    /// Inside, `silhouette` is the box that cuts the shadow: a padding box. Its corners are fitted
    /// to its sides ([`RRect::normalized`]).
    pub fn draw_box_shadow(
        &mut self,
        silhouette: RRect,
        side: BoxShadowSide,
        offset: Offset<f64>,
        sigma: BlurSigma,
        color: Color,
    ) {
        // One that is not finite stays so, and is refused.
        let silhouette = if side != BoxShadowSide::Outer && silhouette.is_finite() {
            silhouette.normalized()
        } else {
            silhouette
        };
        self.draw_shadow_of(silhouette, side, offset, sigma, color);
    }

    /// [`Self::draw_box_shadow`] of a silhouette that has the corners it is drawn with.
    pub(crate) fn draw_shadow_of(
        &mut self,
        silhouette: RRect,
        side: BoxShadowSide,
        offset: Offset<f64>,
        sigma: BlurSigma,
        color: Color,
    ) {
        self.record_with(silhouette, |silhouette| DrawOp::BoxShadow {
            silhouette,
            side,
            offset,
            sigma,
            color,
        });
    }

    /// Draws an arc segment.
    pub fn draw_arc(
        &mut self,
        rect: Rect<f64>,
        start_angle: f64,
        sweep_angle: f64,
        use_center: bool,
        paint: &Paint,
    ) {
        let paint = self.intern_paint(paint);
        self.record(DrawOp::Arc {
            rect,
            start_angle,
            sweep_angle,
            use_center,
            paint,
        });
    }

    /// Draws the difference between two rounded rectangles: a ring, or a border. A stroke paint
    /// follows the contours of both instead.
    ///
    /// The corners of both are fitted to their sides ([`RRect::normalized`]), but for a corner of
    /// `inner` beside a square one, longer than a side of `inner` and no longer than the same
    /// corner of `outer`: a band leaves such a corner of one as tall as its box, and the side cuts
    /// its arc. So `inner` is derived from an `outer` whose corners are fitted.
    pub fn draw_drrect(&mut self, outer: RRect, inner: RRect, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record_with(NestedRRects::new(outer, inner), |rrects| DrawOp::DRRect {
            rrects,
            paint,
        });
    }

    /// Draws the band of a border whose sides differ.
    pub(crate) fn draw_border(&mut self, band: BorderBand) {
        self.record_with(band, |band| DrawOp::Border { band });
    }

    /// Draws a sequence of points with the specified mode.
    pub fn draw_points_with_mode(
        &mut self,
        mode: PointMode,
        points: Vec<Point<f64>>,
        paint: &Paint,
    ) {
        let paint = self.intern_paint(paint);
        self.record(DrawOp::Points {
            mode,
            points,
            paint,
        });
    }

    /// Draws `mesh`, as Flutter's `Canvas.drawVertices(vertices, blendMode, paint)`.
    ///
    /// Where the paint has a shader, each fragment reads it at its interpolated
    /// texture coordinate (its position, where the mesh has none) and combines
    /// it with its interpolated vertex colour by `blend_mode`;
    /// [`VertexBlendMode::Modulate`] tints the shader by the colours. A
    /// gradient takes the coordinate as a point of the canvas, an image as one
    /// from the corner of the mesh's bounds, each as it reads a point of any
    /// shape, and a fragment program as its `uv`, which spans the mesh's
    /// bounds. Without colours the shader is drawn alone; without a
    /// shader the vertex colours are drawn, or the paint's colour where the
    /// mesh has none. The paint's blend mode composites the result.
    ///
    /// Indices are `u32`, so one mesh may name more than 65 536 vertices; an
    /// index at or past the vertex count is refused by the engine with a typed
    /// error, which leaves the display list it is in out of the frame
    /// (ADR-0457 §2, ADR-0463 §2).
    pub fn draw_vertices(
        &mut self,
        mesh: crate::display_list::VertexMesh,
        blend_mode: VertexBlendMode,
        paint: &Paint,
    ) {
        let paint = self.intern_paint(paint);
        self.record_with(mesh, |mesh| DrawOp::Vertices {
            mesh,
            blend_mode,
            paint,
        });
    }

    /// Draws the lines of `mesh` by `stroke`, in `color`: as wide as a [`LineWidth`](crate::LineWidth)
    /// says, or that wide and by a [`LinePattern`](crate::LinePattern) of dashes or arrows.
    ///
    /// The points lie on the GPU from the first draw on, so a frame that draws the mesh under another
    /// transform, in another width, pattern or colour sends none of them ([`LineMesh`]).
    ///
    /// Each pixel is drawn once where two segments of a line meet, and once for each line where two
    /// cross or one comes back within its own width: a colour that is not opaque shows those places,
    /// unless the draw stands in a layer of its own ([`Self::save_layer`]). Nothing is recorded where
    /// nothing would be drawn: of a mesh without a line, in no width or in a transparent colour.
    pub fn draw_line_mesh(&mut self, mesh: &LineMesh, stroke: impl Into<LineStroke>, color: Color) {
        let stroke = stroke.into();
        // A width that is no number is refused below, and counted.
        let shows = !mesh.is_empty() && !stroke.width.is_none() && color.alpha_f32() > 0.0;
        if !shows && stroke.width.is_finite() {
            return;
        }
        let lines = DrawnLines::new(mesh.clone(), stroke);
        self.record_with(lines, |lines| DrawOp::LineMesh { lines, color });
    }

    /// Fills the areas of `mesh` with `color`.
    ///
    /// The points and the triangles lie on the GPU from the first draw on, so a frame that draws the
    /// mesh under another transform or in another colour sends none of them ([`AreaMesh`]). An edge is
    /// smooth to the outside alone: a pixel whose centre is in an area is filled whole.
    ///
    /// Areas that meet or cross are one in the colour, whatever its alpha: one that is not opaque is
    /// drawn as a layer of its own ([`Self::save_layer`]). Nothing is recorded of a mesh without an area or
    /// in a transparent colour.
    pub fn draw_area_mesh(&mut self, mesh: &AreaMesh, color: Color) {
        if mesh.is_empty() || color.alpha_f32() <= 0.0 {
            return;
        }
        let is_layer = !color.is_opaque();
        if is_layer {
            self.save_layer_opacity(None, f64::from(color.alpha_f32()));
        }
        let opaque = color.with_alpha(255);
        self.record_with(mesh.clone(), |areas| DrawOp::AreaMesh {
            areas,
            color: opaque,
        });
        if is_layer {
            self.restore();
        }
    }

    /// Fills `rect` with `mesh`, whose points are in units of it: `0.0` stands on its left or top side
    /// and `1.0` on its right or bottom one.
    ///
    /// Patches whose points stand outside `rect` are drawn there: clip to the box where they should
    /// not be. The paint gives its alpha and its blend mode; its colour, its shader and its style
    /// have no part.
    pub fn draw_mesh_gradient(
        &mut self,
        mesh: &crate::styling::MeshGradient,
        rect: Rect<f64>,
        paint: &Paint,
    ) {
        let paint = self.intern_paint(paint);
        self.record_with(mesh.clone(), |mesh| DrawOp::MeshGradient {
            rect,
            mesh,
            paint,
        });
    }

    /// Fills entire canvas with a color (respects clipping).
    pub fn draw_color(&mut self, color: Color, blend_mode: BlendMode) {
        self.record(DrawOp::Color { color, blend_mode });
    }

    /// Fills entire canvas with a paint (respects clipping).
    pub fn draw_paint(&mut self, paint: &Paint) {
        let paint = self.intern_paint(paint);
        self.record(DrawOp::Paint { paint });
    }

    /// Draws multiple sprites from a texture atlas, none with smooth sides: sprites side by side leave
    /// no seam, and one that is turned has stepped sides.
    ///
    /// `sprites[i]` is drawn under `transforms[i]`. If `colors` is `Some`,
    /// `blend_mode` combines `colors[i]` with the i-th sprite, the sprite as
    /// the source and the colour as the destination: `Modulate` tints the
    /// sprite, `Src` draws it alone, `Dst` draws the colour where the sprite
    /// lies. The paint's blend mode composites the result. The renderer
    /// (`flui-engine`) draws nothing of an atlas whose lengths differ; a
    /// debug assertion catches the mismatch here.
    pub fn draw_atlas(
        &mut self,
        image: Image,
        sprites: Vec<Rect<f64>>,
        transforms: Vec<Matrix4>,
        colors: Option<Vec<Color>>,
        blend_mode: BlendMode,
        paint: Option<&Paint>,
    ) {
        debug_assert_eq!(
            sprites.len(),
            transforms.len(),
            "Canvas::draw_atlas sprites and transforms length mismatch"
        );
        if let Some(ref c) = colors {
            debug_assert_eq!(
                sprites.len(),
                c.len(),
                "Canvas::draw_atlas sprites and colors length mismatch"
            );
        }

        let paint = self.intern_optional_paint(paint);
        self.record_with(
            crate::display_list::SpriteAtlas::new(sprites, transforms, colors, blend_mode),
            |atlas| DrawOp::Atlas {
                image,
                atlas,
                paint,
            },
        );
    }

    /// Draws a `3D-in-2D` PBR [`Scene3d`](crate::scene3d::Scene3d) into `dst`.
    ///
    /// The scene is drawn into an image of its own, with a depth buffer, the
    /// samples it asks for and the shadows its lights cast, and the
    /// image is composited into the 2D canvas under the current clip stack and
    /// layer effects.
    pub fn draw_scene3d(&mut self, dst: Rect<f64>, scene: crate::scene3d::Scene3d) {
        self.record_with(
            crate::display_list::SpatialPlacement::Scene3d(Arc::new(scene)),
            |spatial| DrawOp::Spatial { dst, spatial },
        );
    }

    /// Draws a `2D-in-3D` [`CardScene3d`](crate::scene3d::CardScene3d)
    /// card group into `dst` with perspective `Mat4` projection, shared
    /// `Depth32Float` Z-testing across intersecting cards, and order-independent transparency.
    pub fn draw_card_scene3d(&mut self, dst: Rect<f64>, cards: crate::scene3d::CardScene3d) {
        self.record_with(
            crate::display_list::SpatialPlacement::CardScene3d(Arc::new(cards)),
            |spatial| DrawOp::Spatial { dst, spatial },
        );
    }
}
