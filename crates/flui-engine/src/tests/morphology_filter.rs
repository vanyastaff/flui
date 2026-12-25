//! Readbacks of the dilate and erode filter.
//!
//! Both read premultiplied channels as they are, and transparency past the
//! content they are drawn from, not its edge.

#[cfg(all(test, feature = "testing"))]
mod gpu_tests {
    use std::sync::Arc;

    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;
    use flui_painting::styling::Color;

    use crate::{
        painter::FramePainter,
        record::command_ir::{ImageFilterPass, ImageFilterSpec, MorphOp},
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
    /// - The passes across and down expand the content by `ceil(radius)`.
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

    /// Dilated and eroded, a picture of translucent cells of different colours
    /// is the extreme of each premultiplied channel over the kernel's window,
    /// texel for texel, whatever passes its radii take along each axis.
    #[test]
    fn a_morphology_is_the_extreme_of_its_window() {
        const WIDTH: u32 = 128;
        const HEIGHT: u32 = 96;
        /// Where the picture lies: clear of the surface's edges, and an odd
        /// number of texels from them.
        const CONTENT: [u32; 4] = [9, 7, 119, 89];

        let (device, queue) = acquire_test_device_and_queue();
        let draw = |radius: [f32; 2], op: MorphOp| {
            let (surface_tex, surface_view) = crate::tests::support::create_sampleable_target(
                &device,
                "Morphology Window Surface",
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
            painter.save_layer_with_image_filter(ImageFilterSpec::Chain(smallvec::smallvec![
                ImageFilterPass::Morph { radius, op }
            ]));
            // Cells of 5 by 3 texels, each channel from a multiplicative hash of its place.
            for (row, y) in (CONTENT[1]..CONTENT[3]).step_by(3).enumerate() {
                for (column, x) in (CONTENT[0]..CONTENT[2]).step_by(5).enumerate() {
                    let cell = (row as u32 * 64 + column as u32 + 1).wrapping_mul(0x9E37_79B1);
                    let [red, green, blue, alpha] = cell.to_be_bytes();
                    let width = 5.min(CONTENT[2] - x);
                    let height = 3.min(CONTENT[3] - y);
                    painter.draw_rect(
                        Rect::from_xywh(
                            f64::from(x),
                            f64::from(y),
                            f64::from(width),
                            f64::from(height),
                        ),
                        &Paint::fill(Color::rgba(red, green, blue, alpha.max(40)))
                            .with_anti_alias(false),
                    );
                }
            }
            painter.restore_layer();
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            painter
                .render(
                    crate::device::RenderTarget::sampleable(&surface_view, &surface_tex),
                    &mut encoder,
                )
                .expect("a morphology renders");
            queue.submit(encoder.finish());
            crate::tests::support::readback_pixels(&device, &queue, &surface_tex, WIDTH, HEIGHT)
        };
        let content = draw([0.0, 0.0], MorphOp::Dilate);
        let [x, y] = [CONTENT[0] as usize, CONTENT[1] as usize];
        assert_ne!(content[y * WIDTH as usize + x], [0; 4]);
        assert_eq!(content[y * WIDTH as usize + x - 1], [0; 4]);

        // One, two and three passes an axis, and none along one of them.
        for radius in [
            [1.0, 5.0],
            [13.0, 2.0],
            [40.0, 30.0],
            [70.0, 6.0],
            [0.0, 7.0],
        ] {
            for op in [MorphOp::Dilate, MorphOp::Erode] {
                let extreme = |a: u8, b: u8| match op {
                    MorphOp::Dilate => a.max(b),
                    MorphOp::Erode => a.min(b),
                };
                let neutral = match op {
                    MorphOp::Dilate => 0,
                    MorphOp::Erode => 255,
                };
                let along = |read: &[[u8; 4]], reach: i64, step: [i64; 2]| -> Vec<[u8; 4]> {
                    let [width, height] = [i64::from(WIDTH), i64::from(HEIGHT)];
                    (0..width * height)
                        .map(|at| {
                            (-reach..=reach).fold([neutral; 4], |acc, tap| {
                                let x = at % width + tap * step[0];
                                let y = at / width + tap * step[1];
                                let inside = (0..width).contains(&x) && (0..height).contains(&y);
                                let texel = if inside {
                                    read[(y * width + x) as usize]
                                } else {
                                    [0; 4]
                                };
                                std::array::from_fn(|channel| extreme(acc[channel], texel[channel]))
                            })
                        })
                        .collect()
                };
                let across = along(&content, radius[0] as i64, [1, 0]);
                let expected = along(&across, radius[1] as i64, [0, 1]);
                let drawn = draw(radius, op);
                let wrong = (0..expected.len()).find(|&at| drawn[at] != expected[at]);
                assert!(
                    wrong.is_none(),
                    "{op:?} by {radius:?}: {:?} is {:?} and not {:?}",
                    wrong.map(|at| (at % WIDTH as usize, at / WIDTH as usize)),
                    wrong.map(|at| drawn[at]),
                    wrong.map(|at| expected[at])
                );
                // An erosion whose window is wider than the picture leaves none of it.
                let picture = f64::from(CONTENT[2] - CONTENT[0]);
                let window = 2.0 * f64::from(radius[0]) + 1.0;
                let shows = op == MorphOp::Dilate || window <= picture;
                assert!(
                    expected != content && expected.iter().any(|texel| *texel != [0; 4]) == shows,
                    "{op:?} by {radius:?} changes the picture, and leaves some of it: {shows}"
                );
            }
        }
    }
}
