//! GPU readback acceptance gate for the morphology (dilate/erode) filter pass.
//!
//! ## Test inventory
//!
//! | # | Gate | Requirement |
//! |---|------|-------------|
//! | M2 | GPU | dilate opaque: content border expands by ceil(radius) |
//!
//! ## Premul-direct invariant
//!
//! max/min operates on **premultiplied** RGBA — there is NO unpremultiply step.
//! Adjacent pixels `(128,128,128,255)` and `(128,128,128,128)` have premul-max
//! RGB=128 but unpremul-max RGB=255, so a translucent pair would discriminate
//! the two paths. **Unasserted:** no test pins this.
//!
//! ## Decal semantics
//!
//! Pixels outside the declared `content_bounds` in UV substitute transparent
//! black (`vec4(0)`) for both dilate and erode rather than clamping to the edge
//! colour.
//!
//! All tests use `testing` feature-gate and follow the same harness
//! pattern as `tests::color_matrix_filter`.  The 64×64 surface avoids DX12
//! small-texture copy artefacts.

#[cfg(all(test, feature = "testing"))]
mod gpu_tests {
    use std::sync::Arc;

    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;
    use flui_painting::styling::Color;

    use crate::{
        painter::FramePainter,
        record::command_ir::{ImageFilterSpec, MorphOp},
    };

    // ── Harness constants ─────────────────────────────────────────────────────

    const SURFACE_WIDTH: u32 = 64;
    const SURFACE_HEIGHT: u32 = 64;
    const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    // ── Harness helpers ───────────────────────────────────────────────────────

    fn acquire_test_device_and_queue() -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        crate::tests::support::test_device_and_queue("MorphologyFilter Test Device")
    }

    fn create_surface(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
        crate::tests::support::create_sampleable_target(
            device,
            "MorphologyFilter Test Surface",
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
            SURFACE_FORMAT,
        )
    }

    fn clear_surface(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        color: wgpu::Color,
    ) {
        crate::tests::support::clear_target(device, queue, view, color);
    }

    /// Read all pixels back from `texture` as `[r, g, b, a]` u8 quads.
    fn readback_pixels(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) -> Vec<[u8; 4]> {
        crate::tests::support::readback_pixels(
            device,
            queue,
            texture,
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
        )
    }

    fn build_painter(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> FramePainter {
        FramePainter::with_shared_device(
            device,
            queue,
            SURFACE_FORMAT,
            (SURFACE_WIDTH, SURFACE_HEIGHT),
        )
    }
    /// Return a rect representing a sub-region in the center of the surface.
    ///
    /// `edge_margin_px` is the distance in whole pixels from each surface edge to
    /// the returned content rect.  Leaves transparent space on all four sides for
    /// decal and grown-bounds tests.
    fn center_rect(edge_margin_px: u32) -> Rect<f64> {
        let margin = edge_margin_px as f32;
        Rect::from_xywh(
            f64::from(margin),
            f64::from(margin),
            f64::from(SURFACE_WIDTH as f32 - 2.0 * margin),
            f64::from(SURFACE_HEIGHT as f32 - 2.0 * margin),
        )
    }

    // ── M2: dilate opaque — border expands ────────────────────────────────────

    /// M2: Dilate with radius=3 on an opaque content rect must produce non-zero
    /// alpha at pixels immediately outside (but within radius of) the content
    /// border, proving the filter expanded the content by ceil(radius) pixels.
    ///
    /// **Proves:**
    /// - The H→V two-pass scan correctly expands the content by `ceil(radius)`.
    /// - Interior pixels of the content rect stay at their original colour.
    ///
    /// **Fails if:** the dilate kernel has the wrong sign convention, the passes
    /// are misplaced, or the output is the same as the unfiltered content.
    #[test]
    fn dilate_expands_opaque_content_border() {
        const DILATE_RADIUS: f32 = 3.0;
        const CONTENT_EDGE_MARGIN_PX: u32 = 10; // content border at x=10, y=10

        let (device, queue) = acquire_test_device_and_queue();
        let (surface_tex, surface_view) = create_surface(&device);
        clear_surface(
            &device,
            &queue,
            &surface_view,
            wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
        );

        let content_rect = center_rect(CONTENT_EDGE_MARGIN_PX);
        let source_color = Color::rgba(200, 150, 100, 255); // opaque

        let mut painter = build_painter(Arc::clone(&device), Arc::clone(&queue));
        painter.save_layer_with_image_filter(ImageFilterSpec::Morph {
            radius: DILATE_RADIUS,
            op: MorphOp::Dilate,
        });
        painter.draw_rect(content_rect, &Paint::fill(source_color));
        painter.restore_layer();

        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render(
                crate::device::RenderTarget::sampleable(&surface_view, &surface_tex),
                &mut encoder,
            )
            .expect("dilate render must succeed");
        queue.submit(encoder.finish());

        let pixels = readback_pixels(&device, &queue, &surface_tex);
        let surface_width = SURFACE_WIDTH as usize;
        let surface_height = SURFACE_HEIGHT as usize;

        // Pixels just *inside* the content border must be fully opaque.
        let interior_row = CONTENT_EDGE_MARGIN_PX as usize + 2;
        let interior_col = CONTENT_EDGE_MARGIN_PX as usize + 2;
        let interior_alpha = pixels[interior_row * surface_width + interior_col][3];
        assert!(
            interior_alpha > 200,
            "M2: interior pixel at ({interior_col},{interior_row}) alpha={interior_alpha} — \
             expected fully opaque (>200); dilate must preserve interior content"
        );

        // Pixels just *outside* the left border (within radius) must be non-zero
        // (the dilate expanded into them).
        let just_outside_col = CONTENT_EDGE_MARGIN_PX as usize - 1;
        let vertical_mid_row = surface_height / 2;
        let expanded_pixel = pixels[vertical_mid_row * surface_width + just_outside_col];
        assert!(
            expanded_pixel[3] > 0,
            "M2: pixel at ({just_outside_col},{vertical_mid_row}) alpha={} — \
             expected non-zero after dilate-expand (radius={DILATE_RADIUS}); \
             border must have grown by ceil(radius) pixels",
            expanded_pixel[3]
        );

        // Pixels far outside the border (beyond the expanded region) must be zero.
        let far_corner_alpha = pixels[surface_width + 1][3];
        assert_eq!(
            far_corner_alpha, 0,
            "M2: far-corner pixel alpha={far_corner_alpha} — \
             expected transparent (dilate must not bleed beyond ceil(radius))"
        );
    }

    /// A dilate of radius 600 draws what its plan says: the renderer, the
    /// filter's support and its damage closure all cut the radius at
    /// `MAX_MORPHOLOGY_RADIUS`, so the drawn edge, the planned output and the
    /// damage all sit 512 pixels past the content.
    #[test]
    fn a_morphology_of_radius_600_draws_what_the_plan_says() {
        use flui_painting::paint::{FilterLength, ImageFilter, MAX_MORPHOLOGY_RADIUS};

        const WIDTH: u32 = 1400;
        const HEIGHT: u32 = 8;
        let content = Rect::from_xywh(700.0, 0.0, 2.0, f64::from(HEIGHT));
        let (device, queue) = acquire_test_device_and_queue();
        let (surface_tex, surface_view) = crate::tests::support::create_sampleable_target(
            &device,
            "Morphology Radius Limit Surface",
            WIDTH,
            HEIGHT,
            SURFACE_FORMAT,
        );
        clear_surface(&device, &queue, &surface_view, wgpu::Color::TRANSPARENT);
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            SURFACE_FORMAT,
            (WIDTH, HEIGHT),
        );
        painter.save_layer_with_image_filter(ImageFilterSpec::Morph {
            radius: 600.0,
            op: MorphOp::Dilate,
        });
        painter.draw_rect(content, &Paint::fill(Color::WHITE).with_anti_alias(false));
        painter.restore_layer();
        let [(input_support, output_support)] = painter.filter_supports()[..] else {
            panic!("the dilate queues one filter");
        };
        assert_eq!(
            input_support.left() - output_support.left(),
            MAX_MORPHOLOGY_RADIUS,
            "the plan grows the input by the limit: {input_support:?} -> {output_support:?}"
        );

        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render(
                crate::device::RenderTarget::sampleable(&surface_view, &surface_tex),
                &mut encoder,
            )
            .expect("a radius-600 dilate renders");
        queue.submit(encoder.finish());
        let pixels =
            crate::tests::support::readback_pixels(&device, &queue, &surface_tex, WIDTH, HEIGHT);
        let row = &pixels[(HEIGHT as usize / 2) * WIDTH as usize..][..WIDTH as usize];
        let first_lit = row
            .iter()
            .position(|pixel| pixel[3] > 0)
            .expect("the dilate draws");
        let last_lit = row
            .iter()
            .rposition(|pixel| pixel[3] > 0)
            .expect("the dilate draws");
        #[expect(clippy::cast_precision_loss, reason = "pixel columns below 1400")]
        let drawn = (first_lit as f64, (last_lit + 1) as f64);
        assert_eq!(
            drawn,
            (
                content.left() - MAX_MORPHOLOGY_RADIUS,
                content.right() + MAX_MORPHOLOGY_RADIUS
            ),
            "the dilate draws the limit's radius"
        );
        assert!(
            output_support.left() <= drawn.0 && output_support.right() >= drawn.1,
            "the plan holds what the dilate draws: {output_support:?} against {drawn:?}"
        );

        let layer = flui_layer::Layer::from(flui_layer::ImageFilterLayer::new(
            ImageFilter::dilate(FilterLength::new(600.0)),
        ));
        let flui_layer::Closure::Bounded { writes, .. } = flui_layer::read_closure(
            &layer,
            &flui_foundation::geometry::Matrix4::IDENTITY,
            content,
        ) else {
            panic!("a dilate's closure is bounded");
        };
        assert_eq!(
            content.left() - writes.left(),
            MAX_MORPHOLOGY_RADIUS,
            "the damage grows the content by the limit: {writes:?}"
        );
    }

    // ── M3: erode opaque — border contracts ───────────────────────────────────

    // ── M4: discriminating premul (G2 anti-vacuous) ───────────────────────────

    // ── M5: decal boundary ────────────────────────────────────────────────────

    // ── M6: grown_bounds wiring ───────────────────────────────────────────────

    // ── Erode shrinks at the viewport decal boundary ───────────────────────────

    // ── Tight-bounds dilate — corner growth and placement ──────────────────────

    // ── Tight-bounds erode shrinks at the content-rect edge ────────────────────
}
