//! GPU readback acceptance gate for the Gaussian blur filter pass.
//!
//! ## Test inventory
//!
//! | # | Gate | Requirement |
//! |---|------|-------------|
//! | B1 | GPU | Half-alpha disc: no dark halo — premultiplied-direct discriminator (G2/G3) |
//! | B2 | GPU | Anisotropic: sigma_x=8/sigma_y=2 → H-spread ≫ V-spread |
//! | B3 | GPU | Oracle match ±3 LSB on an opaque-colour content rect |
//! | B4 | GPU | Zero-sigma identity (ABSOLUTE — not GPU==oracle) |
//! | B5 | GPU | grown_bounds halo extent: pixels at col=3 or col=57 are non-zero for sigma=4 |
//!
//! ## Premultiplied-direct invariant
//!
//! The Gaussian kernel operates on **premultiplied** RGBA in **sRGB-encoded** space.
//! NO unpremultiply step, NO linearise — matching Impeller
//! `gaussian_blur_filter_contents.cc:935` (`apply_unpremultiply=false`).
//!
//! B1 is the discriminating test: a half-alpha white disc blurred premul-direct
//! should produce a smooth luminous halo, NOT a dark ring.  The dark-halo artefact
//! appears when unpremultiplying before the Gaussian and repremultiplying after.
//!
//! ## CPU oracle
//!
//! [`blur_oracle_premul`] mirrors the WGSL shader exactly:
//! - Premultiplied-direct (no unpremul/repremul)
//! - `exp(-0.5·i²/k²)` Gaussian weights over the kernel sigma `k` (`ImageFilter::blur_kernel_sigma`), running-sum renormalised
//! - `ceil(3k)` half-radius cut at `MAX_BLUR_RADIUS` (`kernel_radius`), which keeps 99.7% of the kernel
//! - Decal: H pass decals at content rect; V pass decals at texture edge
//! - Anisotropic: H pass uses `sigma_x`, V pass uses `sigma_y`

#[cfg(all(test, feature = "testing"))]
mod gpu_tests {
    use std::sync::Arc;

    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;
    use flui_painting::styling::Color;

    use crate::{
        painter::FramePainter, record::command_ir::ImageFilterSpec, record::effects::kernel_radius,
    };

    // ── Harness constants ─────────────────────────────────────────────────────

    const SURFACE_WIDTH: u32 = 64;
    const SURFACE_HEIGHT: u32 = 64;
    const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// An image filter consumes the whole ordered subtree, including children
    /// isolated by another compositing layer and siblings flushed before it.
    #[test]
    fn image_filters_keep_nested_opacity_and_both_siblings() {
        use flui_layer::SceneBuilder;
        use flui_painting::{Canvas, paint::ImageFilter};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let cases = [
            ("blur", ImageFilter::blur(1.0)),
            ("dilate", ImageFilter::dilate(1.0)),
            (
                "compose",
                ImageFilter::Compose(vec![ImageFilter::blur(1.0), ImageFilter::dilate(1.0)]),
            ),
        ];
        let mut failures = Vec::new();
        for (name, filter) in cases {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let picture = |x, color| {
                    let mut canvas = Canvas::new();
                    canvas.draw_rect(Rect::from_xywh(x, 16.0, 12.0, 32.0), &Paint::fill(color));
                    canvas.finish()
                };
                let mut builder = SceneBuilder::new();
                builder.push_image_filter(filter);
                builder.add_picture(picture(4.0, Color::rgb(255, 0, 0)));
                builder.push_opacity(0.5);
                builder.add_picture(picture(24.0, Color::rgb(0, 0, 255)));
                builder.pop();
                builder.add_picture(picture(44.0, Color::rgb(0, 255, 0)));
                let pixels = renderer
                    .render_scene(&builder.build(), (64, 64))
                    .expect("an image-filter subtree must rasterize");
                crate::tests::readback_dump::dump_rgba_png(
                    &format!("nested_image_filter_{name}"),
                    64,
                    64,
                    &pixels,
                );
                let sample = |x: usize| {
                    let offset = (32 * 64 + x) * 4;
                    [
                        pixels[offset],
                        pixels[offset + 1],
                        pixels[offset + 2],
                        pixels[offset + 3],
                    ]
                };
                let before = sample(10);
                let nested = sample(30);
                let after = sample(50);
                assert!(
                    before[0] > 240 && before[1] < 16,
                    "first sibling vanished: {before:?}"
                );
                assert!(
                    nested[0] > 110 && nested[0] < 145 && nested[2] > 240,
                    "nested group opacity was lost: {nested:?}"
                );
                assert!(
                    after[0] < 16 && after[1] > 240,
                    "last sibling vanished: {after:?}"
                );
            }));
            if result.is_err() {
                failures.push(name);
            }
        }
        assert!(
            failures.is_empty(),
            "image-filter rows failed: {failures:?}"
        );
    }

    // ── Harness helpers ───────────────────────────────────────────────────────

    fn acquire_test_device_and_queue() -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        crate::tests::support::test_device_and_queue("BlurFilter Test Device")
    }

    fn create_surface(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
        crate::tests::support::create_sampleable_target(
            device,
            "BlurFilter Test Surface",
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
    fn center_rect(edge_margin_px: u32) -> Rect<f64> {
        let margin = edge_margin_px as f32;
        Rect::from_xywh(
            f64::from(margin),
            f64::from(margin),
            f64::from(SURFACE_WIDTH as f32 - 2.0 * margin),
            f64::from(SURFACE_HEIGHT as f32 - 2.0 * margin),
        )
    }

    // ── CPU oracle ────────────────────────────────────────────────────────────

    /// CPU oracle for separable Gaussian blur operating **premultiplied-direct**
    /// on a flat pixel grid.
    ///
    /// ## Contract (matches the WGSL shader exactly)
    ///
    /// - Premultiplied-direct: NO unpremultiply/repremultiply step.
    /// - Weights: `exp(-0.5 × i² / k²)` with `k` the kernel sigma
    ///   (`ImageFilter::blur_kernel_sigma`), running-sum renormalised (divide by
    ///   the sum of the weights, not by the theoretical integral).
    /// - Kernel half-radius: `kernel_radius(σ)`, `ceil(3k)` cut at
    ///   `MAX_BLUR_RADIUS`.
    /// - Decal: H pass decals at `content_rect_px`; V pass decals at surface edge.
    /// - Anisotropic: H pass uses `sigma_x`, V pass uses `sigma_y`.
    ///
    /// ## Anti-co-vacuous design
    ///
    /// The oracle is intentionally faithful (not trivial) so that:
    /// - B1 (dark-halo) would FAIL if the oracle used unpremul/repremul.
    /// - B3 (oracle match) would FAIL if the GPU diverged from the oracle.
    /// - B4 (zero-sigma) is verified with ABSOLUTE values, not oracle comparison.
    fn blur_oracle_premul(
        source_pixels: &[[u8; 4]],
        surface_width: u32,
        surface_height: u32,
        sigma_x: f32,
        sigma_y: f32,
        content_rect_px: (u32, u32, u32, u32), // (left, top, right_exclusive, bottom_exclusive)
    ) -> Vec<[u8; 4]> {
        #[expect(clippy::cast_possible_truncation, reason = "a test sigma is small")]
        let kernel_sigma = |sigma: f32| {
            flui_painting::paint::ImageFilter::blur_kernel_sigma(f64::from(sigma)) as f32
        };
        let grid_w = surface_width as usize;
        let grid_h = surface_height as usize;

        let content_left = content_rect_px.0 as i32;
        let content_top = content_rect_px.1 as i32;
        let content_right = content_rect_px.2 as i32;
        let content_bottom = content_rect_px.3 as i32;

        // H pass: scan horizontally with sigma_x.
        // Decal at content_rect (only samples within content bounds are read;
        // outside → transparent black).  Mirrors the WGSL H-pass decal guard.
        let h_radius = kernel_radius(sigma_x) as i32;
        let mut h_pass: Vec<[f32; 4]> = vec![[0.0; 4]; grid_w * grid_h];

        for row in 0..grid_h {
            for col in 0..grid_w {
                if sigma_x <= 0.0 {
                    // Degenerate case: identity if sample is in content.
                    let row_i = row as i32;
                    let col_i = col as i32;
                    if row_i >= content_top
                        && row_i < content_bottom
                        && col_i >= content_left
                        && col_i < content_right
                    {
                        let p = source_pixels[row * grid_w + col];
                        h_pass[row * grid_w + col] = [
                            f32::from(p[0]),
                            f32::from(p[1]),
                            f32::from(p[2]),
                            f32::from(p[3]),
                        ];
                    }
                    continue;
                }
                let sigma_sq = kernel_sigma(sigma_x).powi(2);
                let mut acc = [0.0_f32; 4];
                let mut tally = 0.0_f32;
                for dx in -h_radius..=h_radius {
                    let sample_col = col as i32 + dx;
                    let sample_row = row as i32;
                    // Decal: outside content rect → transparent black.
                    let texel = if sample_row >= content_top
                        && sample_row < content_bottom
                        && sample_col >= content_left
                        && sample_col < content_right
                        && sample_row >= 0
                        && sample_row < grid_h as i32
                        && sample_col >= 0
                        && sample_col < grid_w as i32
                    {
                        let p = source_pixels[sample_row as usize * grid_w + sample_col as usize];
                        [
                            f32::from(p[0]),
                            f32::from(p[1]),
                            f32::from(p[2]),
                            f32::from(p[3]),
                        ]
                    } else {
                        [0.0; 4]
                    };
                    let weight = (-0.5 * (dx * dx) as f32 / sigma_sq).exp();
                    acc.iter_mut()
                        .zip(texel.iter())
                        .for_each(|(accumulated, &texel_channel)| {
                            *accumulated += texel_channel * weight;
                        });
                    tally += weight;
                }
                if tally > 0.0 {
                    for channel_acc in &mut acc {
                        *channel_acc /= tally;
                    }
                }
                h_pass[row * grid_w + col] = acc;
            }
        }

        // V pass: scan vertically with sigma_y.
        // Decal at surface edge ([0..grid_h) × [0..grid_w)) — reads the full H
        // halo, including diagonal corners.  Mirrors the WGSL V-pass decal guard.
        let v_radius = kernel_radius(sigma_y) as i32;
        let mut v_pass: Vec<[u8; 4]> = vec![[0; 4]; grid_w * grid_h];

        for row in 0..grid_h {
            for col in 0..grid_w {
                if sigma_y <= 0.0 {
                    // Degenerate case: identity (read H pass directly).
                    let h_pixel = h_pass[row * grid_w + col];
                    v_pass[row * grid_w + col] = [
                        h_pixel[0].round().clamp(0.0, 255.0) as u8,
                        h_pixel[1].round().clamp(0.0, 255.0) as u8,
                        h_pixel[2].round().clamp(0.0, 255.0) as u8,
                        h_pixel[3].round().clamp(0.0, 255.0) as u8,
                    ];
                    continue;
                }
                let sigma_sq = kernel_sigma(sigma_y).powi(2);
                let mut acc = [0.0_f32; 4];
                let mut tally = 0.0_f32;
                for dy in -v_radius..=v_radius {
                    let sample_row = row as i32 + dy;
                    let sample_col = col as i32;
                    // Decal: outside surface edge → transparent black.
                    let texel = if sample_row >= 0
                        && sample_row < grid_h as i32
                        && sample_col >= 0
                        && sample_col < grid_w as i32
                    {
                        h_pass[sample_row as usize * grid_w + sample_col as usize]
                    } else {
                        [0.0; 4]
                    };
                    let weight = (-0.5 * (dy * dy) as f32 / sigma_sq).exp();
                    acc.iter_mut()
                        .zip(texel.iter())
                        .for_each(|(accumulated, &texel_channel)| {
                            *accumulated += texel_channel * weight;
                        });
                    tally += weight;
                }
                if tally > 0.0 {
                    for channel_acc in &mut acc {
                        *channel_acc /= tally;
                    }
                }
                v_pass[row * grid_w + col] = [
                    acc[0].round().clamp(0.0, 255.0) as u8,
                    acc[1].round().clamp(0.0, 255.0) as u8,
                    acc[2].round().clamp(0.0, 255.0) as u8,
                    acc[3].round().clamp(0.0, 255.0) as u8,
                ];
            }
        }

        v_pass
    }

    // ── B1: No dark halo — premultiplied-direct discriminator (G2 / G3) ───────

    // ── B2: Anisotropy — sigma_x=8/sigma_y=2 → H-spread ≫ V-spread ──────────

    // ── B3: Oracle match ±3 LSB ───────────────────────────────────────────────

    /// B3: A Gaussian blur of an opaque colour rect must match the CPU oracle
    /// (running-sum renormalised, premul-direct) to within ±3 u8 units per channel.
    ///
    /// ±3 u8 tolerates:
    /// - Bilinear sub-pixel interpolation in the GPU shader (not in the oracle).
    /// - f32/f16 precision differences between GPU and CPU.
    ///
    /// This test verifies the GPU shader computes the correct weights AND the
    /// half-radius the CPU hands it, `ceil(3k)` for the kernel sigma `k` (a
    /// `√3·sigma` radius would produce a visibly different output).
    ///
    /// **Fails if:** the shader uses the wrong sigma constant, wrong weight formula,
    /// wrong renormalisation, or diverges from the oracle premul contract.
    #[test]
    fn blur_oracle_match_within_3_lsb() {
        const SIGMA: f32 = 4.0;
        const CONTENT_MARGIN_PX: u32 = 12;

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

        let content_rect = center_rect(CONTENT_MARGIN_PX);
        let source_color = Color::rgba(180, 120, 60, 255);

        let mut painter = build_painter(Arc::clone(&device), Arc::clone(&queue));
        painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
            sigma_x: SIGMA,
            sigma_y: SIGMA,
            tile_mode: flui_painting::paint::TileMode::Decal,
        });
        painter.draw_rect(content_rect, &Paint::fill(source_color));
        painter.restore_layer();

        let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
        painter
            .render(
                crate::frame::FrameDestination::sampleable(&surface_view, &surface_tex),
                &mut encoder,
            )
            .expect("B3 oracle-match blur render must succeed");
        queue.submit(encoder.finish());

        let gpu_pixels = readback_pixels(&device, &queue, &surface_tex);

        // Build oracle source grid: interior of content rect has the source color
        // (premultiplied — opaque so premul == straight); outside is transparent.
        let margin_u = CONTENT_MARGIN_PX as usize;
        let left = margin_u;
        let top = margin_u;
        let right = SURFACE_WIDTH as usize - margin_u;
        let bottom = SURFACE_HEIGHT as usize - margin_u;
        // The independently authored opaque source above lands exactly on these
        // framebuffer bytes; the blur oracle does not reuse Color conversion.
        let source_premul: [u8; 4] = [180, 120, 60, 255];

        let source_grid: Vec<[u8; 4]> = (0..SURFACE_HEIGHT as usize)
            .flat_map(|row| {
                (0..SURFACE_WIDTH as usize).map(move |col| {
                    if row >= top && row < bottom && col >= left && col < right {
                        source_premul
                    } else {
                        [0, 0, 0, 0]
                    }
                })
            })
            .collect();

        let oracle = blur_oracle_premul(
            &source_grid,
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
            SIGMA,
            SIGMA,
            (left as u32, top as u32, right as u32, bottom as u32),
        );

        // Compare oracle vs GPU for every non-border pixel.
        let w = SURFACE_WIDTH as usize;
        let h = SURFACE_HEIGHT as usize;
        let mut fail_count = 0usize;
        let mut max_diff = 0u8;

        for row in 2..(h - 2) {
            for col in 2..(w - 2) {
                let pixel_index = row * w + col;
                let gpu = gpu_pixels[pixel_index];
                let oracle_px = oracle[pixel_index];
                for channel in 0..4 {
                    let diff = u8::try_from(
                        (i16::from(gpu[channel]) - i16::from(oracle_px[channel])).unsigned_abs(),
                    )
                    .expect("diff of two u8 values fits u8");
                    if diff > max_diff {
                        max_diff = diff;
                    }
                    if diff > 3 {
                        fail_count += 1;
                    }
                }
            }
        }

        assert_eq!(
            fail_count, 0,
            "B3: {fail_count} pixels exceeded ±3 u8 oracle tolerance; \
             max diff = {max_diff}. GPU and CPU oracle must agree within ±3 u8."
        );
    }

    #[test]
    fn dual_kawase_large_sigma_preserves_energy_and_monotone_falloff() {
        use flui_painting::paint::{ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };

        // 256x256 surface with sigma=20 activates a 3-level Dual Kawase pyramid.
        let plan =
            crate::filters::blur::kawase_pyramid_plan(20.0, 20.0, TileMode::Decal, (256, 256));
        assert!(
            plan.is_some(),
            "sigma=20 on 256x256 must select Dual Kawase"
        );

        // 1. Clamp mode over a full-bleed opaque rect preserves exact interior luminance (energy = 1.0).
        let mut clamp_builder = flui_layer::SceneBuilder::new();
        clamp_builder.push_image_filter(ImageFilter::blur_with_tile_mode(
            20.0,
            20.0,
            TileMode::Clamp,
        ));
        let mut canvas = flui_painting::Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 256.0, 256.0),
            &Paint::fill(Color::rgba(180, 120, 60, 255)),
        );
        clamp_builder.add_picture(canvas.finish());
        clamp_builder.pop();
        let clamp_bytes = renderer
            .render_scene(&clamp_builder.build(), (256, 256))
            .expect("Dual Kawase Clamp scene renders");
        let center_idx = (128 * 256 + 128) * 4;
        let edge_idx = (4 * 256 + 4) * 4;
        for idx in [center_idx, edge_idx] {
            let px = &clamp_bytes[idx..idx + 4];
            assert!(
                px[0].abs_diff(180) <= 2
                    && px[1].abs_diff(120) <= 2
                    && px[2].abs_diff(60) <= 2
                    && px[3].abs_diff(255) <= 2,
                "Dual Kawase Clamp must preserve uniform energy at byte {idx}: {px:?}"
            );
        }

        // 2. Decal mode over a centered 96x96 white square on a black ground produces a smooth radial falloff.
        let mut decal_builder = flui_layer::SceneBuilder::new();
        let mut bg_canvas = flui_painting::Canvas::new();
        bg_canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 256.0, 256.0),
            &Paint::fill(Color::BLACK),
        );
        decal_builder.add_picture(bg_canvas.finish());
        decal_builder.push_image_filter(ImageFilter::blur(20.0));
        let mut sq_canvas = flui_painting::Canvas::new();
        sq_canvas.draw_rect(
            Rect::from_xywh(80.0, 80.0, 96.0, 96.0),
            &Paint::fill(Color::WHITE),
        );
        decal_builder.add_picture(sq_canvas.finish());
        decal_builder.pop();
        let decal_bytes = renderer
            .render_scene(&decal_builder.build(), (256, 256))
            .expect("Dual Kawase Decal scene renders");
        let luma_at = |x: usize, y: usize| decal_bytes[(y * 256 + x) * 4];
        let l_center = luma_at(128, 128);
        let l_border = luma_at(80, 128);
        let l_halo = luma_at(64, 128);
        let l_far = luma_at(16, 128);
        assert!(
            l_center > l_border && l_border > l_halo && l_halo > l_far && l_halo > 10 && l_far < 5,
            "Dual Kawase Decal falloff must be monotone: center={l_center}, border={l_border}, halo={l_halo}, far={l_far}"
        );
    }

    #[test]
    fn blur_tile_modes_address_backdrop_and_foreground_edges_distinctly() {
        use flui_layer::{BackdropFilterLayer, Layer, LayerTree};
        use flui_painting::paint::{BlendMode, ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };

        // Backdrop at x=0 with a 4px white bar at x=0..4 over transparent ground:
        // Decal attenuates x=0 because negative taps read 0, whereas Clamp repeats x=0..3.
        let run_backdrop = |mode: TileMode| -> [u8; 4] {
            let mut root_canvas = flui_painting::Canvas::new();
            root_canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, 4.0, 64.0),
                &Paint::fill(Color::WHITE),
            );
            let mut tree = LayerTree::new(Layer::from(flui_layer::PictureLayer::new(
                root_canvas.finish(),
            )));
            tree.push_child(
                tree.root(),
                Layer::from(BackdropFilterLayer::new(
                    ImageFilter::blur_with_tile_mode(4.0, 0.0, mode),
                    BlendMode::Src,
                    Rect::from_xywh(0.0, 0.0, 32.0, 64.0),
                )),
            );
            let bytes = renderer
                .render_layer_tree(&tree, (64, 64))
                .expect("backdrop tile mode renders");
            let off = (32 * 64) * 4;
            [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]
        };

        let decal_edge = run_backdrop(TileMode::Decal);
        let clamp_edge = run_backdrop(TileMode::Clamp);
        assert!(
            u16::from(clamp_edge[3]) > u16::from(decal_edge[3]) + 60,
            "Clamp must preserve edge alpha where Decal fades at viewport border: clamp={clamp_edge:?}, decal={decal_edge:?}"
        );

        // Foreground Repeat vs Mirror on an asymmetric two-color 16px block (left=Red, right=Blue) at x=16..32:
        // Just left of x=16 (at x=14):
        // - Repeat wraps to the right side of the block (Blue dominant).
        // - Mirror reflects across x=16 to the left side of the block (Red dominant).
        let run_foreground = |mode: TileMode| -> [u8; 4] {
            let mut builder = flui_layer::SceneBuilder::new();
            builder.push_clip_rect(
                Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                flui_painting::paint::Clip::HardEdge,
            );
            builder.push_image_filter(ImageFilter::blur_with_tile_mode(2.0, 0.0, mode));
            let mut canvas = flui_painting::Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(16.0, 16.0, 8.0, 32.0),
                &Paint::fill(Color::rgb(255, 0, 0)).with_anti_alias(false),
            );
            canvas.draw_rect(
                Rect::from_xywh(24.0, 16.0, 8.0, 32.0),
                &Paint::fill(Color::rgb(0, 0, 255)).with_anti_alias(false),
            );
            builder.add_picture(canvas.finish());
            builder.pop();
            builder.pop();
            let bytes = renderer
                .render_scene(&builder.build(), (64, 64))
                .expect("foreground tiled blur renders");
            let off = (32 * 64 + 13) * 4;
            [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]
        };

        let repeat_px = run_foreground(TileMode::Repeat);
        let mirror_px = run_foreground(TileMode::Mirror);
        assert!(
            u16::from(repeat_px[2]) > u16::from(repeat_px[0]) + 80,
            "Repeat just left of x=16 must wrap to the right (blue) half: {repeat_px:?}"
        );
        assert!(
            u16::from(mirror_px[0]) > u16::from(mirror_px[2]) + 80,
            "Mirror just left of x=16 must reflect the left (red) half: {mirror_px:?}"
        );
    }

    /// The axis a test pattern varies along.
    #[derive(Clone, Copy, Debug)]
    enum Across {
        X,
        Y,
    }

    /// An opaque black plane with a white half-plane from `edge` on along
    /// `across`, both reaching far past `size`, under a layer `filter`,
    /// rendered at `size`. The content is opaque wherever the blur reads, so
    /// the frame's white clear shows nowhere and the red channel is the
    /// blurred step.
    fn render_edge(
        renderer: &crate::HeadlessRenderer,
        filter: flui_painting::paint::ImageFilter,
        across: Across,
        edge: f64,
        size: (u32, u32),
    ) -> Vec<u8> {
        let mut builder = flui_layer::SceneBuilder::new();
        builder.push_image_filter(filter);
        let mut canvas = flui_painting::Canvas::new();
        let far = f64::from(size.0.max(size.1)) + 3000.0;
        let (black, white) = match across {
            Across::X => (
                Rect::from_ltrb(edge - far, -far, edge, far),
                Rect::from_ltrb(edge, -far, edge + far, far),
            ),
            Across::Y => (
                Rect::from_ltrb(-far, edge - far, far, edge),
                Rect::from_ltrb(-far, edge, far, edge + far),
            ),
        };
        canvas.draw_rect(black, &Paint::fill(Color::BLACK).with_anti_alias(false));
        canvas.draw_rect(white, &Paint::fill(Color::WHITE).with_anti_alias(false));
        builder.add_picture(canvas.finish());
        builder.pop();
        renderer
            .render_scene(&builder.build(), size)
            .expect("a blurred edge renders")
    }

    /// The red channel of an RGBA8 frame of `size` along `across`: the row
    /// `at` for `X`, the column `at` for `Y`.
    fn red_line(pixels: &[u8], size: (u32, u32), across: Across, at: u32) -> Vec<u8> {
        let red = |x: u32, y: u32| pixels[((y * size.0 + x) * 4) as usize];
        match across {
            Across::X => (0..size.0).map(|x| red(x, at)).collect(),
            Across::Y => (0..size.1).map(|y| red(at, y)).collect(),
        }
    }

    /// The standard normal distribution function, from Abramowitz and
    /// Stegun 7.1.26 (error below 1.5e-7), for the edge profiles below.
    fn normal_cdf(x: f64) -> f64 {
        let z = x.abs() / std::f64::consts::SQRT_2;
        let t = 1.0 / (1.0 + 0.327_591_1 * z);
        let poly = t
            * (0.254_829_592
                + t * (-0.284_496_736
                    + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
        let erf = 1.0 - poly * (-z * z).exp();
        if x >= 0.0 {
            f64::midpoint(1.0, erf)
        } else {
            f64::midpoint(1.0, -erf)
        }
    }

    /// The width an edge row draws: the standard deviation of its slope,
    /// which is the sigma of a Gaussian edge.
    fn edge_width(row: &[f64]) -> f64 {
        let slope: Vec<f64> = row.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let total: f64 = slope.iter().sum();
        let at = |index: usize| {
            #[expect(clippy::cast_precision_loss, reason = "a column of a test frame")]
            let at = index as f64;
            at
        };
        let mean = slope
            .iter()
            .enumerate()
            .map(|(i, s)| s * at(i))
            .sum::<f64>()
            / total;
        let variance = slope
            .iter()
            .enumerate()
            .map(|(i, s)| s * (at(i) - mean).powi(2))
            .sum::<f64>()
            / total;
        variance.sqrt()
    }

    /// An animated sigma draws one width across each change of route: from
    /// the truncated Gaussian to the Dual Kawase pyramid past 12, from one
    /// pyramid depth to the next, and from depth 5 to the Gaussian over a
    /// halved input past 66.4. Each width stays within one 8-bit step of the
    /// width of the ideal edge rounded to 8 bits, and across each change the
    /// width per sigma moves by less than one 8-bit level where the edge moves
    /// most: a change `Δ` in width per sigma moves the edge by `255 φ(1) Δ`
    /// levels there. A Gaussian pass that weights its taps by the sigma
    /// itself, unwidened for its truncation, draws 1.7% narrower than the
    /// pyramid at 12, past that level; a pyramid at its largest tap offset
    /// draws 0.5% to 0.9% wider than the next depth on a desktop GPU and
    /// 1.3% on lavapipe at 16.5, inside it.
    #[test]
    fn an_animated_sigma_draws_one_width_across_each_route_change() {
        use flui_painting::paint::{ImageFilter, TileMode};

        const NORMAL_DENSITY_AT_ONE: f64 = 0.241_970_724_519_143_37;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let size = (1024_u32, 64_u32);
        let edge = 512.0;
        let depth = |sigma: f64| {
            #[expect(clippy::cast_possible_truncation, reason = "a sigma below 100")]
            let sigma = sigma as f32;
            crate::filters::blur::kawase_pyramid_plan(sigma, sigma, TileMode::Decal, (1024, 1024))
                .map(|(levels, _)| levels)
        };
        for (below, above, routes) in [
            (11.9_f64, 12.1_f64, (None, Some(3))),
            (16.4, 16.6, (Some(3), Some(4))),
            (33.0, 33.3, (Some(4), Some(5))),
            (66.3, 66.5, (Some(5), None)),
        ] {
            assert_eq!(
                (depth(below), depth(above)),
                routes,
                "precondition: sigmas {below} and {above} take the routes on each side of a change"
            );
            let mut width_per_sigma = Vec::new();
            for sigma in [below, above] {
                let drawn: Vec<f64> = red_line(
                    &render_edge(
                        &renderer,
                        ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Decal),
                        Across::X,
                        edge,
                        size,
                    ),
                    size,
                    Across::X,
                    32,
                )
                .into_iter()
                .map(f64::from)
                .collect();
                let ideal: Vec<f64> = (0..size.0)
                    .map(|x| (255.0 * normal_cdf((f64::from(x) + 0.5 - edge) / sigma)).round())
                    .collect();
                let (drawn_width, ideal_width) = (edge_width(&drawn), edge_width(&ideal));
                let step = sigma / (255.0 * NORMAL_DENSITY_AT_ONE);
                assert!(
                    (drawn_width - ideal_width).abs() <= step,
                    "sigma {sigma} draws width {drawn_width:.3} where its edge has {ideal_width:.3}, more than one 8-bit step ({step:.3}) apart"
                );
                width_per_sigma.push(drawn_width / sigma);
            }
            assert!(
                (width_per_sigma[0] - width_per_sigma[1]).abs()
                    < 1.0 / (255.0 * NORMAL_DENSITY_AT_ONE),
                "sigmas {below} and {above} draw {width_per_sigma:?} of their sigma: the edge jumps by an 8-bit level or more where the route changes"
            );
        }
    }

    /// A blur of sigma 100 on 10 halves its input four times along the wide
    /// axis and not at all along the narrow one, and draws both sigmas: a
    /// step across each axis follows the Gaussian profile of that axis's
    /// sigma, for the wide axis along x and along y.
    #[test]
    fn a_blur_of_sigma_100_on_10_draws_both_sigmas() {
        use flui_painting::paint::{ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let size = (512, 512);
        let edge = 256.0;
        for (sigma_x, sigma_y) in [(100.0, 10.0), (10.0, 100.0)] {
            for (across, sigma) in [(Across::X, sigma_x), (Across::Y, sigma_y)] {
                let line = red_line(
                    &render_edge(
                        &renderer,
                        ImageFilter::blur_with_tile_mode(sigma_x, sigma_y, TileMode::Decal),
                        across,
                        edge,
                        size,
                    ),
                    size,
                    across,
                    256,
                );
                let samples = if sigma > 50.0 {
                    (56..456).step_by(20)
                } else {
                    (226..286).step_by(3)
                };
                let misses: Vec<(u32, u8, u8)> = samples
                    .filter_map(|at: u32| {
                        let expected = 255.0 * normal_cdf((f64::from(at) + 0.5 - edge) / sigma);
                        #[expect(
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss,
                            reason = "a channel in 0..=255"
                        )]
                        let expected = expected.round() as u8;
                        let actual = line[at as usize];
                        (actual.abs_diff(expected) > 4).then_some((at, actual, expected))
                    })
                    .collect();
                assert!(
                    misses.is_empty(),
                    "sigma ({sigma_x}, {sigma_y}) across {across:?}: the edge misses its profile at (position, drawn, expected): {misses:?}"
                );
            }
        }
    }

    /// Every pixel a blur over a halved input writes lies inside the
    /// footprint the damage closure declares for it. Sigma 20 on 2 halves
    /// the input once along the wide axis, and the halo there shows past the
    /// 36 texels a full-resolution pass reads, so a closure that left out the
    /// halved route's reach would leave halo pixels outside the damage.
    #[test]
    fn a_halved_blur_writes_inside_its_damage_footprint() {
        use flui_foundation::geometry::Matrix4;
        use flui_layer::{Closure, ImageFilterLayer, Layer, read_closure};
        use flui_painting::paint::{ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let size = 256_u32;
        let content = Rect::from_xywh(120.0, 120.0, 16.0, 16.0);
        for (sigma_x, sigma_y) in [(20.0, 2.0), (2.0, 20.0)] {
            let filter = ImageFilter::blur_with_tile_mode(sigma_x, sigma_y, TileMode::Decal);
            let Closure::Bounded { writes, .. } = read_closure(
                &Layer::from(ImageFilterLayer::new(filter.clone())),
                &Matrix4::IDENTITY,
                content,
            ) else {
                panic!("a Decal blur's closure is bounded");
            };
            let mut builder = flui_layer::SceneBuilder::new();
            builder.push_image_filter(filter);
            let mut canvas = flui_painting::Canvas::new();
            canvas.draw_rect(content, &Paint::fill(Color::BLACK).with_anti_alias(false));
            builder.add_picture(canvas.finish());
            builder.pop();
            let pixels = renderer
                .render_scene(&builder.build(), (size, size))
                .expect("a halved blur renders");
            let written = |x: u32, y: u32| pixels[((y * size + x) * 4) as usize] < 255;
            let past_a_full_pass = if sigma_x > sigma_y {
                (136 + 40, 128)
            } else {
                (128, 136 + 40)
            };
            assert!(
                written(past_a_full_pass.0, past_a_full_pass.1),
                "({sigma_x}, {sigma_y}): the halo stops short of 40 px past its content, where a full-resolution pass no longer reads"
            );
            let outside: Vec<(u32, u32)> = (0..size)
                .flat_map(|y| (0..size).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    written(x, y)
                        && !writes.contains(flui_foundation::geometry::Point::new(
                            f64::from(x) + 0.5,
                            f64::from(y) + 0.5,
                        ))
                })
                .take(8)
                .collect();
            assert!(
                outside.is_empty(),
                "({sigma_x}, {sigma_y}) writes outside its footprint {writes:?} at {outside:?}"
            );
        }
    }

    /// A blur over a halved input tiles, reflects or clamps at its content's
    /// edges along each axis. Content 64 pixels square in a 128-pixel
    /// viewport, black in its first half and white in its second along one
    /// axis, blurred by sigma 20, which a periodic tile mode never draws with
    /// the pyramid and which halves the input once, matches the CPU Gaussian
    /// over the content tiled (`Repeat`), reflected (`Mirror`) or clamped
    /// (`Clamp`) at its edges, within four levels.
    #[test]
    fn a_halved_blur_tiles_at_its_content() {
        use flui_painting::paint::{ImageFilter, TileMode};

        const SIGMA: f64 = 20.0;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let content = |at: i32, mode: TileMode| -> f64 {
            let from_start = at - 32;
            let inside = match mode {
                TileMode::Repeat => from_start.rem_euclid(64),
                TileMode::Mirror => {
                    let folded = from_start.rem_euclid(128);
                    if folded >= 64 { 127 - folded } else { folded }
                }
                _ => from_start.clamp(0, 63),
            };
            if inside >= 32 { 255.0 } else { 0.0 }
        };
        let kernel_sigma = ImageFilter::blur_kernel_sigma(SIGMA);
        for mode in [TileMode::Repeat, TileMode::Mirror, TileMode::Clamp] {
            for across in [Across::X, Across::Y] {
                let mut builder = flui_layer::SceneBuilder::new();
                builder.push_image_filter(ImageFilter::blur_with_tile_mode(SIGMA, SIGMA, mode));
                let mut canvas = flui_painting::Canvas::new();
                canvas.draw_rect(
                    Rect::from_xywh(32.0, 32.0, 64.0, 64.0),
                    &Paint::fill(Color::BLACK).with_anti_alias(false),
                );
                let white = match across {
                    Across::X => Rect::from_xywh(64.0, 32.0, 32.0, 64.0),
                    Across::Y => Rect::from_xywh(32.0, 64.0, 64.0, 32.0),
                };
                canvas.draw_rect(white, &Paint::fill(Color::WHITE).with_anti_alias(false));
                builder.add_picture(canvas.finish());
                builder.pop();
                let pixels = renderer
                    .render_scene(&builder.build(), (128, 128))
                    .expect("a halved blur renders");
                let line = red_line(&pixels, (128, 128), across, 64);
                let misses: Vec<(i32, u8, f64)> = (0..128_i32)
                    .filter_map(|at| {
                        let (mut sum, mut weights) = (0.0, 0.0);
                        for k in -70..=70_i32 {
                            let weight =
                                (-0.5 * f64::from(k * k) / (kernel_sigma * kernel_sigma)).exp();
                            sum += weight * content(at + k, mode);
                            weights += weight;
                        }
                        let expected = sum / weights;
                        let drawn = line[at.unsigned_abs() as usize];
                        ((f64::from(drawn) - expected).abs() > 4.0).then_some((
                            at,
                            drawn,
                            expected.round(),
                        ))
                    })
                    .take(8)
                    .collect();
                assert!(
                    misses.is_empty(),
                    "{mode:?} across {across:?}: the blur misses its oracle at (position, drawn, expected): {misses:?}"
                );
            }
        }
    }

    /// A periodic blur over content longer than the viewport tiles the
    /// content's whole period. Each row lays stripes from -40 along one axis
    /// with the pattern's far edge inside a 64-pixel viewport, blurs them
    /// along that axis by sigma 4, and matches the CPU oracle that wraps
    /// (`Repeat`) or reflects (`Mirror`) each tap into the period. The chained
    /// row puts a colour matrix before the blur, so the blur is not the
    /// chain's first pass.
    #[test]
    fn a_periodic_blur_tiles_the_whole_period_of_its_input() {
        use flui_painting::paint::{ColorMatrix, ImageFilter, TileMode};

        struct Row {
            name: &'static str,
            along: Across,
            mode: TileMode,
            period: i32,
            swap_red_and_blue_first: bool,
        }
        const LEFT: i32 = -40;
        const STRIPE: i32 = 8;
        const SIGMA: f64 = 4.0;
        let rows = [
            Row {
                name: "repeat along x",
                along: Across::X,
                mode: TileMode::Repeat,
                period: 96,
                swap_red_and_blue_first: false,
            },
            Row {
                name: "repeat along y",
                along: Across::Y,
                mode: TileMode::Repeat,
                period: 96,
                swap_red_and_blue_first: false,
            },
            Row {
                name: "mirror along x",
                along: Across::X,
                mode: TileMode::Mirror,
                period: 56,
                swap_red_and_blue_first: false,
            },
            Row {
                name: "mirror along y",
                along: Across::Y,
                mode: TileMode::Mirror,
                period: 56,
                swap_red_and_blue_first: false,
            },
            Row {
                name: "repeat along x after a colour matrix",
                along: Across::X,
                mode: TileMode::Repeat,
                period: 96,
                swap_red_and_blue_first: true,
            },
        ];
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let stripe_color = |index: i32| -> [u8; 4] {
            let channel = |value: i32| u8::try_from(value % 256).expect("a channel in 0..=255");
            [
                channel(index * 21),
                channel(255 - index * 21),
                channel(index * 53),
                255,
            ]
        };
        let swap_red_and_blue = ColorMatrix::new([
            0.0, 0.0, 1.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, 0.0, //
            1.0, 0.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 1.0, 0.0,
        ]);
        let radius = i32::try_from(kernel_radius(SIGMA as f32)).expect("a small radius");
        let kernel_sigma = ImageFilter::blur_kernel_sigma(SIGMA);
        for row in rows {
            let blur = match row.along {
                Across::X => ImageFilter::blur_with_tile_mode(SIGMA, 0.0, row.mode),
                Across::Y => ImageFilter::blur_with_tile_mode(0.0, SIGMA, row.mode),
            };
            let mut builder = flui_layer::SceneBuilder::new();
            builder.push_image_filter(if row.swap_red_and_blue_first {
                ImageFilter::Compose(vec![ImageFilter::matrix(swap_red_and_blue), blur])
            } else {
                blur
            });
            let mut canvas = flui_painting::Canvas::new();
            for index in 0..row.period / STRIPE {
                let [r, g, b, _] = stripe_color(index);
                let start = f64::from(LEFT + index * STRIPE);
                let stripe = match row.along {
                    Across::X => Rect::from_xywh(start, -8.0, f64::from(STRIPE), 80.0),
                    Across::Y => Rect::from_xywh(-8.0, start, 80.0, f64::from(STRIPE)),
                };
                canvas.draw_rect(
                    stripe,
                    &Paint::fill(Color::rgb(r, g, b)).with_anti_alias(false),
                );
            }
            builder.add_picture(canvas.finish());
            builder.pop();
            let pixels = renderer
                .render_scene(&builder.build(), (64, 64))
                .unwrap_or_else(|error| panic!("{}: the blur renders: {error:?}", row.name));

            let mut misses = Vec::new();
            for at in 0..64_i32 {
                let mut acc = [0.0_f64; 3];
                let mut tally = 0.0;
                for k in -radius..=radius {
                    let offset = (at + k - LEFT).rem_euclid(2 * row.period);
                    let tile = match row.mode {
                        TileMode::Mirror if offset >= row.period => 2 * row.period - 1 - offset,
                        _ => offset % row.period,
                    };
                    let [r, g, b, _] = stripe_color(tile / STRIPE);
                    let texel = if row.swap_red_and_blue_first {
                        [b, g, r]
                    } else {
                        [r, g, b]
                    };
                    let weight = (-0.5 * f64::from(k * k) / (kernel_sigma * kernel_sigma)).exp();
                    for (sum, channel) in acc.iter_mut().zip(texel) {
                        *sum += weight * f64::from(channel);
                    }
                    tally += weight;
                }
                let (x, y) = match row.along {
                    Across::X => (at, 32),
                    Across::Y => (32, at),
                };
                let offset = usize::try_from((y * 64 + x) * 4).expect("a pixel of the frame");
                for (channel, sum) in acc.iter().enumerate() {
                    let expected = sum / tally;
                    let actual = f64::from(pixels[offset + channel]);
                    if (actual - expected).abs() > 3.0 {
                        misses.push((at, channel, pixels[offset + channel], expected.round()));
                    }
                }
            }
            assert!(
                misses.is_empty(),
                "{}: the blur misses its oracle at (position, channel, drawn, expected): {misses:?}",
                row.name
            );
        }
    }

    /// A `Repeat` blur whose period is far longer than its demand still
    /// draws: the frame stays near the viewport rather than growing to the
    /// period, which would pass the texture limit. A strip 50 000 pixels long
    /// of one colour, its right end inside the viewport, blurs to that colour
    /// wherever the strip covers the viewport, along either axis.
    #[test]
    fn a_repeat_blur_over_a_long_strip_still_draws() {
        use flui_painting::paint::{ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let along_x = Rect::from_ltrb(-49_960.0, -8.0, 40.0, 72.0);
        let along_y = Rect::from_ltrb(-8.0, -49_960.0, 72.0, 40.0);
        for (strip, blur) in [
            (
                along_x,
                ImageFilter::blur_with_tile_mode(4.0, 0.0, TileMode::Repeat),
            ),
            (
                along_y,
                ImageFilter::blur_with_tile_mode(0.0, 4.0, TileMode::Repeat),
            ),
        ] {
            let mut builder = flui_layer::SceneBuilder::new();
            builder.push_image_filter(blur);
            let mut canvas = flui_painting::Canvas::new();
            canvas.draw_rect(
                strip,
                &Paint::fill(Color::rgb(40, 120, 200)).with_anti_alias(false),
            );
            builder.add_picture(canvas.finish());
            builder.pop();
            let pixels = renderer
                .render_scene(&builder.build(), (64, 64))
                .unwrap_or_else(|error| panic!("{strip:?}: the long strip draws: {error:?}"));
            for (x, y) in [(0, 0), (20, 20), (39, 39), (0, 39), (39, 0)] {
                let offset = (y * 64 + x) * 4;
                let drawn = &pixels[offset..offset + 4];
                assert!(
                    drawn[0].abs_diff(40) <= 1
                        && drawn[1].abs_diff(120) <= 1
                        && drawn[2].abs_diff(200) <= 1,
                    "{strip:?}: ({x}, {y}) draws {drawn:?}, not the strip's colour"
                );
            }
        }
    }

    // ── B4: Zero-sigma identity (ABSOLUTE) ───────────────────────────────────

    // ── B5: grown_bounds halo extent ─────────────────────────────────────────

    // ── B6: Off-origin readback — grown-bounds sizing discriminator ─────────

    // ── B7: Intermediate-size producer assertion (sub-viewport, content-AABB) ──

    // ── B8: Clip-detection (content-AABB MUST NOT under-estimate) ──────────────

    // ── B9: Circle content AABB — radius factor must be included ─────────────

    // ── B10: Gradient fallback: segment_content_aabb returns None for gradient kinds ──

    // ── B11: Rect-only layer still fires optimization after gradient gate ─────

    // ── B12: Clipped rect in sub-viewport filter layer — non-identity scissor rebase ──
}

#[cfg(all(test, feature = "testing"))]
mod foreground;
