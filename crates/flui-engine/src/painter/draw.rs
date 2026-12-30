//! The drawing API of `FramePainter`: one `draw_*` method per primitive (rect,
//! rrect, circle, oval, arc, line, path, paragraph, image, shadow, vertices,
//! texture), each recording into the current segment through `DrawBatcher`.
//!
//! These are inherent methods, not a trait: `LayerDispatcher`'s per-command
//! methods, the engine's tests and its benches are the callers, and there is
//! no second painter for a trait to abstract.
//!
//! GPU rendering routinely converts between f32/u8/u32/i32 for pixel
//! coordinates, color channels, and buffer indices. These truncations are
//! intentional.

use crate::record::batches::{arc_draws, arc_path, stroked_or_blurred_ring};
use flui_painting::paint::{BlendMode, Paint, Shader};

#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports `FramePainter` only under `testing`, for the benches"
    )
)]
impl super::FramePainter {
    /// Draw a filled or stroked rectangle.
    ///
    /// The rectangle is batched into the current draw segment as a
    /// `RectInstance` and submitted at the next `render` call.  The
    /// current transform and scissor are baked into the instance; no GPU state
    /// switch is needed between adjacent same-mode rect calls.
    ///
    /// `paint.style` determines fill vs stroke; `paint.color` and
    /// `paint.blend_mode` are applied at composite time.
    pub fn draw_rect(
        &mut self,
        rect: flui_foundation::geometry::Rect<f64>,
        paint: &flui_painting::paint::Paint,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::draw_rect: rect={:?}, paint={:?}",
            rect,
            paint
        );
        if self.draw_mask_blurred_shader(rect, is_stroke(paint), paint, |painter, mask| {
            painter.draw_path(&flui_painting::paint::Path::rectangle(rect), mask);
        }) {
            return;
        }

        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_rect(rect, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_rect(&mut target, state, rect, paint);
    }

    /// Draw a filled or stroked rounded rectangle.
    ///
    /// `rrect` carries the axis-aligned bounds and per-corner radii. A solid
    /// `SrcOver` fill is batched as a `RectInstance` when its corners are
    /// circular and no longer than half the shorter side, and as an
    /// `EllipticalRectInstance` otherwise; the SDF evaluator in
    /// `rect_instanced.wgsl` or `rect_elliptical.wgsl` cuts the rounded
    /// boundary in the fragment shader, so no tessellation is needed. A solid
    /// `SrcOver` stroke takes the same instances: a `RectInstance` band on
    /// circular corners, an `EllipticalRectInstance` on any other corners
    /// that are all rounded or under a round join (ADR-0427 §1).
    pub(crate) fn draw_rrect(
        &mut self,
        rrect: flui_foundation::geometry::RRect,
        paint: &flui_painting::paint::Paint,
    ) {
        if self.draw_mask_blurred_shader(
            rrect.bounding_rect(),
            is_stroke(paint),
            paint,
            |painter, mask| {
                painter.draw_path(&flui_painting::paint::Path::from_rrect(rrect), mask);
            },
        ) {
            return;
        }
        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_rrect(rrect, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_rrect(&mut target, state, rrect, paint);
    }

    /// Draw a filled or stroked rounded superellipse (`n = 4` squircle).
    pub(crate) fn draw_rsuperellipse(
        &mut self,
        rsuperellipse: flui_foundation::geometry::RSuperellipse,
        paint: &flui_painting::paint::Paint,
    ) {
        if self.draw_mask_blurred_shader(
            rsuperellipse.outer_rect(),
            is_stroke(paint),
            paint,
            |painter, mask| {
                painter.draw_path(
                    &flui_painting::paint::Path::from_rsuperellipse(rsuperellipse),
                    mask,
                );
            },
        ) {
            return;
        }
        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_rsuperellipse(rsuperellipse, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_rsuperellipse(&mut target, state, rsuperellipse, paint);
    }

    /// Draw a filled or stroked circle.
    ///
    /// A filled circle is one rounded box whose radius is half its side
    /// (`RectInstance::disc`), whose distance field is exact at any scale. `radius` is in
    /// local units.
    pub(crate) fn draw_circle(
        &mut self,
        center: flui_foundation::geometry::Point<f64>,
        radius: f32,
        paint: &flui_painting::paint::Paint,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::draw_circle: center={:?}, radius={}, paint={:?}",
            center,
            radius,
            paint
        );
        let r = f64::from(radius);
        if r > 0.0
            && self.draw_mask_blurred_shader(
                flui_foundation::geometry::Rect::from_ltrb(
                    center.x - r,
                    center.y - r,
                    center.x + r,
                    center.y + r,
                ),
                is_stroke(paint),
                paint,
                |painter, mask| {
                    painter.draw_path(&flui_painting::paint::Path::circle(center, r), mask);
                },
            )
        {
            return;
        }

        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_circle(center, radius, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_circle(&mut target, state, center, radius, paint);
    }

    /// Draw a filled or stroked oval (axis-aligned ellipse).
    ///
    /// The bounding rectangle `rect` defines the ellipse axes. A filled oval is drawn as a
    /// circle is ([`Self::draw_circle`]), under the map that stretches it to `rect`.
    pub(crate) fn draw_oval(
        &mut self,
        rect: flui_foundation::geometry::Rect<f64>,
        paint: &flui_painting::paint::Paint,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::draw_oval: rect={:?}, paint={:?}",
            rect,
            paint
        );
        if self.draw_mask_blurred_shader(rect, is_stroke(paint), paint, |painter, mask| {
            painter.draw_path(&flui_painting::paint::Path::oval(rect), mask);
        }) {
            return;
        }

        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_oval(rect, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_oval(&mut target, state, rect, paint);
    }

    /// Draw an arc segment.
    ///
    /// `rect` is the bounding box of the full ellipse; `start_angle` and
    /// `sweep_angle` are in radians (measured clockwise from the positive X
    /// axis in screen space).  When `use_center` is `true` the arc is closed
    /// with two radii back to the center (pie-slice); otherwise only the arc
    /// itself is drawn.  The shape is batched as an `ArcInstance` via the
    /// analytical arc-SDF pipeline.
    pub(crate) fn draw_arc(
        &mut self,
        rect: flui_foundation::geometry::Rect<f64>,
        start_angle: f32,
        sweep_angle: f32,
        use_center: bool,
        paint: &flui_painting::paint::Paint,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::draw_arc: rect={:?}, start={}, sweep={}, use_center={}, paint={:?}",
            rect,
            start_angle,
            sweep_angle,
            use_center,
            paint
        );

        // No instance blurs an arc: its path does, a shader through the blur included.
        // `DrawBatcher::draw_arc` refuses an arc that is not finite, blurred or not.
        let is_finite = rect.is_finite() && start_angle.is_finite() && sweep_angle.is_finite();
        if paint.mask_filter.is_some() && is_finite && arc_draws(rect, sweep_angle) {
            let arc = arc_path(rect, start_angle, sweep_angle, use_center);
            self.draw_path(&arc, paint);
            return;
        }

        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_arc(rect, start_angle, sweep_angle, use_center, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_arc(
            &mut target,
            state,
            rect,
            start_angle,
            sweep_angle,
            use_center,
            paint,
        );
    }

    /// Draw a double rounded rectangle (annular ring / bordered shape).
    ///
    /// Fills `outer` less `inner`, or strokes the contours of both; a stroke and a
    /// blurred ring are drawn as paths. A solid `SrcOver` fill whose inner shape
    /// is the outer one's concentric band on circular corners is a
    /// `RectInstance`, and such a band the `RectInstance` refuses (fitted
    /// sides of unequal width, or sides too thin to stay apart) tessellates;
    /// any other ring whose inner shape provably nests in the outer one is an
    /// `EllipticalRectInstance`; the rest tessellate the difference
    /// (ADR-0427 §1).
    pub(crate) fn draw_drrect(
        &mut self,
        outer: flui_foundation::geometry::RRect,
        inner: flui_foundation::geometry::RRect,
        paint: &flui_painting::paint::Paint,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::draw_drrect: outer={:?}, inner={:?}, paint={:?}",
            outer,
            inner,
            paint
        );

        if is_stroke(paint) || paint.mask_filter.is_some() {
            if let Some(ring) = stroked_or_blurred_ring(&outer, &inner, paint.style) {
                self.draw_path(&ring, paint);
            }
            return;
        }

        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_drrect(outer, inner, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_drrect(&mut target, state, outer, inner, paint);
    }

    /// Draw the band of a border whose sides differ, one `EllipticalRectInstance`.
    pub(crate) fn draw_border(&mut self, band: &flui_painting::BorderBand) {
        let super::RecordBorrows {
            mut target, state, ..
        } = self.recording();
        super::DrawBatcher::draw_border(&mut target, state, band);
    }

    /// Draw a line segment from `p1` to `p2`.
    ///
    /// Undashed `SrcOver` solid lines (`Butt`, `Square`, `Round` caps and `0.0`
    /// hairlines) batch into `rect_batch` (`rect_instanced.wgsl`); dashed,
    /// shader-filled, or non-`SrcOver` lines route through `Tessellator`.
    /// `paint.color` sets the stroke color; `paint.style` is ignored (lines are
    /// always stroked).
    pub(crate) fn draw_line(
        &mut self,
        p1: flui_foundation::geometry::Point<f64>,
        p2: flui_foundation::geometry::Point<f64>,
        paint: &flui_painting::paint::Paint,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::draw_line: p1={:?}, p2={:?}, paint={:?}",
            p1,
            p2,
            paint
        );
        // A line is a stroke whatever the paint's style.
        if self.draw_mask_blurred_shader(
            flui_foundation::geometry::Rect::from_ltrb(p1.x, p1.y, p2.x, p2.y),
            true,
            paint,
            |painter, mask| painter.draw_line(p1, p2, mask),
        ) {
            return;
        }

        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_line(p1, p2, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_line(&mut target, state, p1, p2, paint);
    }

    /// Whether a stroked draw under `paint` and the current transform and clip
    /// classifies as [`crate::device::samples::SingleCoverage::Required`]
    /// (ADR-0481 §1).
    pub(crate) fn stroke_requires_single_coverage(
        &self,
        paint: &flui_painting::paint::Paint,
    ) -> bool {
        crate::record::batches::DrawBatcher::stroke_requires_single_coverage(
            paint,
            &self.state,
            self.blends,
        )
    }

    /// Draws a shaped paragraph with its top-left at `position` (local
    /// pixels); `fill` paints every glyph without a fill of its own.
    ///
    /// Glyphs are placed under the current transform, clip, and opacity and
    /// recorded into the current segment like any other primitive; bitmaps
    /// not yet in the atlas are rasterised now.
    pub fn draw_paragraph(
        &mut self,
        paragraph: &flui_painting::ShapedParagraph,
        position: flui_foundation::geometry::Point<f64>,
        fill: impl Into<flui_painting::GlyphFill>,
    ) {
        let fill = fill.into();
        tracing::trace!(
            lines = paragraph.line_count(),
            ?position,
            ?fill,
            "FramePainter::draw_paragraph"
        );
        let how = self.glyph_draw(crate::record::batches::GlyphInk::Text);
        let super::RecordBorrows {
            mut target,
            state,
            glyph_atlas,
            ..
        } = self.recording();
        let drawn = crate::record::batches::DrawBatcher::draw_paragraph(
            &mut target,
            state,
            glyph_atlas,
            paragraph,
            position,
            &fill,
            how,
        );
        self.note_paragraph(drawn);
    }

    /// Draws the shadow `paragraph`'s glyphs cast, the paragraph's top-left
    /// at `position` (the shadow's offset included): every glyph's coverage
    /// in `color`, a colour glyph's too, blurred by `sigma` logical pixels
    /// (ADR-0309 §3).
    ///
    /// The blur is a layer image filter of what the transform makes of `sigma`,
    /// each deviation at most `BlurAxis::MAX_SIGMA`; a sigma the filter cannot
    /// weigh draws the shadow sharp. The layer opens and closes around the
    /// glyphs within this call, and the shadow never records an error.
    pub(crate) fn draw_paragraph_shadow(
        &mut self,
        paragraph: &flui_painting::ShapedParagraph,
        position: flui_foundation::geometry::Point<f64>,
        color: flui_painting::styling::Color,
        sigma: flui_painting::BlurSigma,
    ) {
        tracing::trace!(
            lines = paragraph.line_count(),
            ?position,
            ?color,
            sigma = sigma.get(),
            "FramePainter::draw_paragraph_shadow"
        );
        let blur = self
            .state
            .carried_blur(f64::from(sigma.get()))
            .and_then(text_shadow_blur);
        if let Some(spec) = blur.clone() {
            self.save_layer_with_image_filter(spec);
        }
        let how = self.glyph_draw(crate::record::batches::GlyphInk::Silhouette);
        let super::RecordBorrows {
            mut target,
            state,
            glyph_atlas,
            ..
        } = self.recording();
        let drawn = crate::record::batches::DrawBatcher::draw_paragraph(
            &mut target,
            state,
            glyph_atlas,
            paragraph,
            position,
            &flui_painting::GlyphFill::Color(color),
            how,
        );
        self.note_paragraph(drawn);
        if blur.is_some() {
            self.restore_layer();
        }
    }

    /// Draw an arbitrary path.
    ///
    /// A path made as one shape is the draw of that shape (`record::path_shape::PathShape`), a
    /// rectangle, an oval, a rounded rectangle, or a rounded superellipse with circular corners,
    /// under every paint but one: a smooth fill that sets `Paint::shares_edges`, which takes the
    /// path route below as any other path does.
    ///
    /// An anti-aliased fill in a colour or a gradient is drawn as tiles of its
    /// contour at one sample (ADR-0512, ADR-0522), a stroke as the tiles of its
    /// outline (ADR-0520). A path the tiles refuse, one whose paint sets
    /// `Paint::shares_edges` and one with an image are cut into triangles by
    /// lyon and drawn at four samples. Under a mode the device does not draw in
    /// place the path is a layer of its own, mixed with a copy of what is under
    /// it (`FramePainter::mix_apart`).
    ///
    /// Tessellation quality is governed by the current CTM scale (see
    /// `GpuStateStack::max_scale`).
    ///
    /// A paint with both a shader and a mask filter draws the shader through
    /// the path's blurred coverage, as a rectangle, a rounded rectangle, a
    /// rounded superellipse, a circle, an oval and a line do
    /// (`draw_mask_blurred_shader`, ADR-0455 §2).
    pub fn draw_path(
        &mut self,
        path: &flui_painting::paint::Path,
        paint: &flui_painting::paint::Paint,
    ) {
        if self.draw_mask_blurred_shader(
            path.compute_bounds(),
            is_stroke(paint),
            paint,
            |painter, mask| painter.draw_path(path, mask),
        ) {
            return;
        }
        // A `Material` fills its surface with the path of its shape and strokes its border along
        // it, and a screen holds dozens of them: as a path each is tiles of its contour with a
        // draw of its own, as its shape it is an analytic instance in the single-sample pass of
        // its neighbours. A clip to the path reads the same shape, so the fill, the stroke and
        // the clip end at one edge. `Path` leaves a rounded shape this route draws unbuilt
        // (`ShapeHint::may_defer`). An analytic instance covers a pixel of a shared edge as tiles
        // do, so it is not for a fill that shares its edges (ADR-0512 §5).
        let shares_edges = paint.shares_edges
            && paint.anti_alias
            && paint.style == flui_painting::paint::PaintStyle::Fill;
        if !shares_edges {
            use crate::record::path_shape::PathShape;
            match PathShape::of(path) {
                Some(PathShape::Rect(rect)) => return self.draw_rect(rect, paint),
                Some(PathShape::RRect(rrect)) => return self.draw_rrect(rrect, paint),
                Some(PathShape::RSuperellipse(rse)) => return self.draw_rsuperellipse(rse, paint),
                Some(PathShape::Oval(bounds)) => return self.draw_oval(bounds, paint),
                None => {}
            }
        }
        if self.mix_apart(paint.blend_mode, is_shaded(paint), |painter| {
            painter.draw_path(path, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_path(&mut target, state, path, paint);
    }

    /// Draw an image with an explicit blend mode.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_image(
        &mut self,
        image: &flui_painting::paint::Image,
        dst_rect: flui_foundation::geometry::Rect<f64>,
        blend_mode: flui_painting::paint::BlendMode,
    ) {
        if self.mix_apart(blend_mode, false, |painter| {
            painter.draw_image(image, dst_rect, BlendMode::SrcOver);
        }) {
            return;
        }
        let super::RecordBorrows {
            mut target,
            state,
            resources,
            ..
        } = self.recording();
        crate::record::batches::DrawBatcher::draw_image(
            &mut target,
            state,
            resources.texture_cache_and_memory_mut(),
            image,
            dst_rect,
            blend_mode,
        );
    }

    /// Draw an in-bounds texel region under the current affine transform.
    ///
    /// Filtering applies to decoded straight channels before Paint tint/alpha.
    /// Invalid geometry omits the complete operation; quota failures remain
    /// sticky.
    #[expect(
        clippy::too_many_arguments,
        reason = "The source rectangle and optional fitted tile preserve the recorded image operation"
    )]
    pub(crate) fn draw_image_region(
        &mut self,
        image: &flui_painting::paint::Image,
        src: flui_foundation::geometry::Rect<f64>,
        dst: flui_foundation::geometry::Rect<f64>,
        tile: Option<flui_foundation::geometry::Rect<f64>>,
        repeat: flui_painting::paint::ImageRepeat,
        filter: Option<flui_painting::paint::ColorFilter>,
        paint: Option<&flui_painting::paint::Paint>,
    ) {
        if self.mix_apart(
            paint.map_or(BlendMode::SrcOver, |paint| paint.blend_mode),
            false,
            |painter| {
                painter.draw_image_region(
                    image,
                    src,
                    dst,
                    tile,
                    repeat,
                    filter,
                    paint.map(over).as_ref(),
                );
            },
        ) {
            return;
        }
        let super::RecordBorrows {
            mut target,
            state,
            resources,
            ..
        } = self.recording();
        crate::record::batches::DrawBatcher::draw_image_region(
            &mut target,
            state,
            resources.texture_cache_and_memory_mut(),
            image,
            src,
            dst,
            tile,
            repeat,
            filter,
            paint,
        );
    }

    pub(crate) fn draw_image_nine_slice_painted(
        &mut self,
        image: &flui_painting::paint::Image,
        centre: flui_foundation::geometry::Rect<f64>,
        dst: flui_foundation::geometry::Rect<f64>,
        paint: Option<&flui_painting::paint::Paint>,
    ) {
        if self.mix_apart(
            paint.map_or(BlendMode::SrcOver, |paint| paint.blend_mode),
            false,
            |painter| {
                painter.draw_image_nine_slice_painted(image, centre, dst, paint.map(over).as_ref());
            },
        ) {
            return;
        }
        let super::RecordBorrows {
            mut target,
            state,
            resources,
            ..
        } = self.recording();
        crate::record::batches::DrawBatcher::draw_image_nine_slice_painted(
            &mut target,
            state,
            resources.texture_cache_and_memory_mut(),
            image,
            centre,
            dst,
            paint,
        );
    }

    /// Draws the sprites of `image`, each colour combined with its sprite by
    /// `color_blend` and the result composited by `paint`'s blend mode.
    pub(crate) fn draw_atlas_painted(
        &mut self,
        image: &flui_painting::paint::Image,
        sprites: &[flui_foundation::geometry::Rect<f64>],
        transforms: &[flui_foundation::geometry::Matrix4],
        colors: Option<&[flui_painting::styling::Color]>,
        color_blend: flui_painting::paint::BlendMode,
        paint: Option<&flui_painting::paint::Paint>,
    ) {
        if self.mix_apart(
            paint.map_or(BlendMode::SrcOver, |paint| paint.blend_mode),
            false,
            |painter| {
                painter.draw_atlas_painted(
                    image,
                    sprites,
                    transforms,
                    colors,
                    color_blend,
                    paint.map(over).as_ref(),
                );
            },
        ) {
            return;
        }
        let super::RecordBorrows {
            mut target,
            state,
            resources,
            ..
        } = self.recording();
        crate::record::batches::DrawBatcher::draw_atlas_painted(
            &mut target,
            state,
            resources.texture_cache_and_memory_mut(),
            image,
            sprites,
            transforms,
            colors,
            color_blend,
            paint,
        );
    }

    /// Draw a tiled image with an explicit blend mode.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_image_repeat(
        &mut self,
        image: &flui_painting::paint::Image,
        dst: flui_foundation::geometry::Rect<f64>,
        repeat: flui_painting::paint::ImageRepeat,
        blend_mode: flui_painting::paint::BlendMode,
    ) {
        if self.mix_apart(blend_mode, false, |painter| {
            painter.draw_image_repeat(image, dst, repeat, BlendMode::SrcOver);
        }) {
            return;
        }
        let super::RecordBorrows {
            mut target,
            state,
            resources,
            ..
        } = self.recording();
        crate::record::batches::DrawBatcher::draw_image_repeat(
            &mut target,
            state,
            resources.texture_cache_and_memory_mut(),
            image,
            dst,
            repeat,
            blend_mode,
        );
    }

    /// Draw a color-filtered image with an explicit GPU-level blend mode.
    ///
    /// `filter` bakes a per-pixel CPU operation first; `blend_mode` composites the
    /// result against the framebuffer (GPU).  Pass `BlendMode::SrcOver` for the
    /// default behaviour — the two blend modes are independent (see
    /// `DrawBatcher::draw_image_filtered` for the boundary contract).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_image_filtered(
        &mut self,
        image: &flui_painting::paint::Image,
        dst: flui_foundation::geometry::Rect<f64>,
        filter: flui_painting::paint::ColorFilter,
        blend_mode: flui_painting::paint::BlendMode,
    ) {
        if self.mix_apart(blend_mode, false, |painter| {
            painter.draw_image_filtered(image, dst, filter, BlendMode::SrcOver);
        }) {
            return;
        }
        let super::RecordBorrows {
            mut target,
            state,
            resources,
            ..
        } = self.recording();
        crate::record::batches::DrawBatcher::draw_image_filtered(
            &mut target,
            state,
            resources.texture_cache_and_memory_mut(),
            image,
            dst,
            filter,
            blend_mode,
        );
    }

    /// Draw a path shadow.
    ///
    /// `elevation` is in logical pixels: the shadow is the path's silhouette
    /// blurred by a Gaussian of `sigma = elevation` and moved half an elevation
    /// down, in `color` at 32% of its alpha. A rectangle, oval, rounded
    /// rectangle or rounded superellipse is one analytic instance; any other
    /// path, convex or not, is blurred on the GPU (ADR-0428).
    pub fn draw_shadow(
        &mut self,
        path: &flui_painting::paint::Path,
        color: flui_painting::styling::Color,
        elevation: f32,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::draw_shadow: elevation={}, color={:?}",
            elevation,
            color
        );

        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_shadow(&mut target, state, path, color, elevation);
    }

    /// Draw the shadow of a box on `side` of its edge, at `offset`, blurred by `sigma`, in
    /// `color` as authored.
    pub(crate) fn draw_box_shadow(
        &mut self,
        silhouette: flui_foundation::geometry::RRect,
        side: flui_painting::BoxShadowSide,
        offset: flui_foundation::geometry::Offset<f64>,
        sigma: flui_painting::BlurSigma,
        color: flui_painting::styling::Color,
    ) {
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_box_shadow(&mut target, state, (silhouette, side), offset, sigma, color);
    }

    /// Draw `mesh` (ADR-0457 §2): a strip or a fan expands to a triangle list
    /// here, and a mesh with texture coordinates under an image shader samples
    /// the image, combined with its vertex colours by `blend_mode`.
    pub(crate) fn draw_vertices(
        &mut self,
        mesh: &flui_painting::VertexMesh,
        blend_mode: flui_painting::paint::VertexBlendMode,
        paint: &flui_painting::paint::Paint,
    ) {
        if self.mix_apart(paint.blend_mode, paint.shader.is_some(), |painter| {
            painter.draw_vertices(mesh, blend_mode, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_vertices(&mut target, state, mesh, blend_mode, paint);
    }

    /// Fill `rect` with a gradient over a grid of points, which are in units of it.
    pub(crate) fn draw_mesh_gradient(
        &mut self,
        mesh: &flui_painting::styling::MeshGradient,
        rect: flui_foundation::geometry::Rect<f64>,
        paint: &flui_painting::paint::Paint,
    ) {
        if self.mix_apart(paint.blend_mode, true, |painter| {
            painter.draw_mesh_gradient(mesh, rect, &over(paint));
        }) {
            return;
        }
        let super::RecordBorrows {
            mut target, state, ..
        } = self.recording();
        crate::record::batches::DrawBatcher::draw_mesh_gradient(
            &mut target,
            state,
            mesh,
            rect,
            paint,
        );
    }

    /// Draw the lines of `mesh` as wide as `width` in `color`.
    pub(crate) fn draw_line_mesh(
        &mut self,
        mesh: &flui_painting::LineMesh,
        width: &flui_painting::LineWidth,
        color: flui_painting::styling::Color,
    ) {
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_line_mesh(&mut target, state, mesh, width, color);
    }

    /// Fill the areas of `mesh` with `color`.
    pub(crate) fn draw_area_mesh(
        &mut self,
        mesh: &flui_painting::AreaMesh,
        color: flui_painting::styling::Color,
    ) {
        let super::RecordBorrows {
            batcher,
            mut target,
            state,
            ..
        } = self.recording();
        batcher.draw_area_mesh(&mut target, state, mesh, color);
    }

    /// Draw a registered external texture with explicit per-draw sampling.
    ///
    /// `FilterQuality::None` uses nearest; Low, Medium and High currently use
    /// linear filtering (no mipmap or anisotropy promise). Registration metadata
    /// never overrides this choice. Allocation, dimensions and alpha policy are
    /// captured now; later update/unregister affects subsequent recording only.
    /// Writes into that same allocation remain visible (this is not a texel copy).
    /// Invalid ID, nonfinite/invalid rectangles or opacity outside `[0, 1]` latch
    /// a typed frame error returned by rendering. Finish the failed frame before
    /// beginning another. `src` is an optional positive in-bounds texel rectangle.
    pub fn draw_texture(
        &mut self,
        texture_id: flui_painting::paint::TextureId,
        dst: flui_foundation::geometry::Rect<f64>,
        src: Option<flui_foundation::geometry::Rect<f64>>,
        filter_quality: flui_painting::paint::FilterQuality,
        opacity: f32,
    ) {
        self.draw_texture_from_registry(texture_id, dst, src, filter_quality, opacity, None);
    }

    pub(crate) fn draw_texture_from_registry(
        &mut self,
        texture_id: flui_painting::paint::TextureId,
        dst: flui_foundation::geometry::Rect<f64>,
        src: Option<flui_foundation::geometry::Rect<f64>>,
        filter_quality: flui_painting::paint::FilterQuality,
        opacity: f32,
        registry: Option<&crate::resources::external_textures::ExternalTextureRegistry>,
    ) {
        let sampling = match filter_quality {
            flui_painting::paint::FilterQuality::None => {
                crate::resources::external_textures::ExternalSampling::Nearest
            }
            _ => crate::resources::external_textures::ExternalSampling::Linear,
        };
        self.record_external_texture(texture_id, dst, src, Some(sampling), opacity, registry);
    }

    /// Draw using the resource's registered sampling policy.
    ///
    /// Alpha, crop, opacity and allocation lifetime follow [`Self::draw_texture`].
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_texture_with_resource_sampling(
        &mut self,
        texture_id: flui_painting::paint::TextureId,
        dst: flui_foundation::geometry::Rect<f64>,
        src: Option<flui_foundation::geometry::Rect<f64>>,
        opacity: f32,
    ) {
        self.record_external_texture(texture_id, dst, src, None, opacity, None);
    }

    fn record_external_texture(
        &mut self,
        texture_id: flui_painting::paint::TextureId,
        dst: flui_foundation::geometry::Rect<f64>,
        src: Option<flui_foundation::geometry::Rect<f64>>,
        sampling: Option<crate::resources::external_textures::ExternalSampling>,
        opacity: f32,
        registry: Option<&crate::resources::external_textures::ExternalTextureRegistry>,
    ) {
        use crate::error::ExternalTextureError;
        if self.current_segment.recording_result().is_err() {
            return;
        }
        let result = (|| {
            let lease = registry
                .unwrap_or_else(|| self.resources.external_texture_registry())
                .get(texture_id)
                .map(|entry| entry.lease().clone())
                .ok_or_else(|| ExternalTextureError::Unknown {
                    id: texture_id.get(),
                })?;
            if !lease.is_for_domain(&self.domain) {
                return Err(ExternalTextureError::ForeignOwner);
            }
            if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                return Err(ExternalTextureError::InvalidOpacity);
            }
            let valid_rect = |rect: flui_foundation::geometry::Rect<f64>| {
                [rect.left(), rect.top(), rect.right(), rect.bottom()]
                    .into_iter()
                    .all(f64::is_finite)
                    && rect.width().is_finite()
                    && rect.height().is_finite()
                    && rect.width() > 0.0
                    && rect.height() > 0.0
            };
            if !valid_rect(dst) {
                return Err(ExternalTextureError::InvalidDestination);
            }
            if let Some(rect) = src {
                let (width, height) = lease.size();
                if !valid_rect(rect)
                    || rect.left() < 0.0
                    || rect.top() < 0.0
                    || rect.right() > f64::from(width)
                    || rect.bottom() > f64::from(height)
                {
                    return Err(ExternalTextureError::InvalidSourceRect);
                }
            }
            let effective = sampling.unwrap_or_else(|| lease.descriptor().sampling);
            Ok((lease, effective))
        })();
        match result {
            Ok((lease, effective)) => {
                let super::RecordBorrows {
                    mut target, state, ..
                } = self.recording();
                crate::record::batches::DrawBatcher::draw_texture(
                    &mut target,
                    state,
                    lease,
                    effective,
                    crate::record::batches::ExternalTexturePlacement { dst, src, opacity },
                );
            }
            Err(error) => self.current_segment.record_external_error(error),
        }
    }
}

/// The layer filter that draws the blur of a text shadow, `blur` on the device, each deviation at
/// most the renderer's largest; `None` when the shadow is drawn sharp.
fn text_shadow_blur(
    blur: flui_painting::paint::DeviceKernel,
) -> Option<crate::record::command_ir::ImageFilterSpec> {
    let [sigma_x, sigma_y] =
        crate::record::filter_chain::pass_lengths(blur, flui_painting::paint::BlurAxis::MAX_SIGMA);
    let spec = crate::record::command_ir::ImageFilterSpec::Blur {
        sigma_x,
        sigma_y,
        correlation: blur.correlation() as f32,
        tile_mode: flui_painting::paint::TileMode::Decal,
    };
    match spec.validate() {
        Ok(()) => Some(spec),
        Err(error) => {
            tracing::warn!(?error, "a text shadow's blur is drawn sharp");
            None
        }
    }
}

/// Whether `paint` strokes the geometry it draws.
fn is_stroke(paint: &flui_painting::paint::Paint) -> bool {
    paint.style == flui_painting::paint::PaintStyle::Stroke
}

/// `paint` under `SrcOver`, for what [`FramePainter::mix_apart`](super::FramePainter::mix_apart) records.
fn over(paint: &Paint) -> Paint {
    paint.clone().with_blend_mode(BlendMode::SrcOver)
}

/// Whether an image or a program fills what `paint` draws, not a colour or a gradient.
fn is_shaded(paint: &Paint) -> bool {
    matches!(paint.shader, Some(Shader::Image(_) | Shader::Fragment(_)))
}
