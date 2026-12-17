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
//! - `ceil(3k)` half-radius (`kernel_radius`), which keeps 99.7% of the kernel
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
    /// - Kernel half-radius: `ceil(3k)`, `kernel_radius(σ)`.
    /// - Kernel half-radius: `ceil(3σ)`, `kernel_radius(σ)`.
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

    /// An opaque black plane with a white half-plane from `edge` rightwards,
    /// both reaching far past `size`, under a layer `filter`, rendered at
    /// `size`. The content is opaque wherever the blur reads, so the frame's
    /// white clear shows nowhere and the red channel is the blurred step.
    fn render_edge(
        renderer: &crate::HeadlessRenderer,
        filter: flui_painting::paint::ImageFilter,
        edge: f64,
        size: (u32, u32),
    ) -> Vec<u8> {
        let mut builder = flui_layer::SceneBuilder::new();
        builder.push_image_filter(filter);
        let mut canvas = flui_painting::Canvas::new();
        let (top, bottom) = (-3000.0, f64::from(size.1) + 3000.0);
        canvas.draw_rect(
            Rect::from_ltrb(edge - 3000.0, top, edge, bottom),
            &Paint::fill(Color::BLACK).with_anti_alias(false),
        );
        canvas.draw_rect(
            Rect::from_ltrb(edge, top, edge + 3000.0, bottom),
            &Paint::fill(Color::WHITE).with_anti_alias(false),
        );
        builder.add_picture(canvas.finish());
        builder.pop();
        renderer
            .render_scene(&builder.build(), size)
            .expect("a blurred edge renders")
    }

    /// The red channel of row `y` of an RGBA8 frame `width` pixels wide.
    fn red_row(pixels: &[u8], width: u32, y: u32) -> Vec<u8> {
        (0..width)
            .map(|x| pixels[((y * width + x) * 4) as usize])
            .collect()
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

    /// A sigma of 11.9 takes the truncated Gaussian and 12.1 the Dual
    /// Kawase pyramid, and each draws the width of its sigma within one
    /// 8-bit step: a width `δ` off moves the edge by `255 φ(1) δ / σ` levels
    /// where it moves most, so each drawn width stays within `σ / (255 φ(1))`
    /// of the width the ideal edge rounded to 8 bits has. An animated sigma
    /// then crosses 12 without a jump.
    #[test]
    fn sigma_11_9_and_12_1_draw_one_width() {
        use flui_painting::paint::{ImageFilter, TileMode};

        const NORMAL_DENSITY_AT_ONE: f64 = 0.241_970_724_519_143_37;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        assert!(
            crate::filters::blur::kawase_pyramid_plan(11.9, 11.9, TileMode::Decal, (256, 256))
                .is_none()
                && crate::filters::blur::kawase_pyramid_plan(
                    12.1,
                    12.1,
                    TileMode::Decal,
                    (256, 256)
                )
                .is_some(),
            "precondition: the two sigmas take the two routes"
        );
        let size = (256_u32, 64_u32);
        let edge = 128.0;
        let mut widths = Vec::new();
        for sigma in [11.9_f64, 12.1] {
            let drawn: Vec<f64> = red_row(
                &render_edge(
                    &renderer,
                    ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Decal),
                    edge,
                    size,
                ),
                size.0,
                32,
            )
            .into_iter()
            .map(f64::from)
            .collect();
            assert!(
                drawn[100] < 32.0 && drawn[128] > 100.0 && drawn[156] > 220.0,
                "precondition: sigma {sigma} blurs the edge: {:?}",
                &drawn[96..160]
            );
            let ideal: Vec<f64> = (0..size.0)
                .map(|x| (255.0 * normal_cdf((f64::from(x) + 0.5 - edge) / sigma)).round())
                .collect();
            let (drawn_width, ideal_width) = (edge_width(&drawn), edge_width(&ideal));
            let step = sigma / (255.0 * NORMAL_DENSITY_AT_ONE);
            assert!(
                (drawn_width - ideal_width).abs() <= step,
                "sigma {sigma} draws width {drawn_width:.3} where its edge has {ideal_width:.3}, more than one 8-bit step ({step:.3}) apart"
            );
            widths.push(drawn_width);
        }
        assert!(
            widths[1] > widths[0],
            "a larger sigma draws a wider edge: {widths:?}"
        );
    }

    /// A blur of sigma 100 on 10 halves its input four times along the wide
    /// axis and not at all along the narrow one, and draws both sigmas: a
    /// step across the wide axis follows the Gaussian profile of sigma 100,
    /// and across the narrow axis that of sigma 10.
    #[test]
    fn a_blur_of_sigma_100_on_10_draws_both_sigmas() {
        use flui_painting::paint::{ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let size = (512, 64);
        let edge = 256.0;
        for (sigma_x, sigma_y, samples) in [
            (100.0, 10.0, (56..456).step_by(20)),
            (10.0, 100.0, (226..286).step_by(3)),
        ] {
            let row = red_row(
                &render_edge(
                    &renderer,
                    ImageFilter::blur_with_tile_mode(sigma_x, sigma_y, TileMode::Decal),
                    edge,
                    size,
                ),
                size.0,
                32,
            );
            let misses: Vec<(u32, u8, u8)> = samples
                .filter_map(|x: u32| {
                    let expected = 255.0 * normal_cdf((f64::from(x) + 0.5 - edge) / sigma_x);
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a channel in 0..=255"
                    )]
                    let expected = expected.round() as u8;
                    let actual = row[x as usize];
                    (actual.abs_diff(expected) > 4).then_some((x, actual, expected))
                })
                .collect();
            assert!(
                misses.is_empty(),
                "sigma ({sigma_x}, {sigma_y}): the edge misses its profile at (x, drawn, expected): {misses:?}"
            );
        }
    }

    /// `Repeat` over content wider than the viewport tiles the content's
    /// period: a stripe pattern 96 pixels wide from x = -40 blurred across
    /// by sigma 4 in a 64-pixel viewport matches the CPU oracle that wraps
    /// each tap into that period, where the pattern's right edge sits inside
    /// the viewport and its left edge outside it.
    #[test]
    fn repeat_over_content_wider_than_the_viewport_matches_its_oracle() {
        use flui_painting::paint::{ImageFilter, TileMode};

        const LEFT: i32 = -40;
        const PERIOD: i32 = 96;
        const STRIPE: i32 = 8;
        const SIGMA: f64 = 4.0;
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
        let mut builder = flui_layer::SceneBuilder::new();
        builder.push_image_filter(ImageFilter::blur_with_tile_mode(
            SIGMA,
            0.0,
            TileMode::Repeat,
        ));
        let mut canvas = flui_painting::Canvas::new();
        for index in 0..PERIOD / STRIPE {
            let [r, g, b, _] = stripe_color(index);
            canvas.draw_rect(
                Rect::from_xywh(
                    f64::from(LEFT + index * STRIPE),
                    -8.0,
                    f64::from(STRIPE),
                    80.0,
                ),
                &Paint::fill(Color::rgb(r, g, b)).with_anti_alias(false),
            );
        }
        builder.add_picture(canvas.finish());
        builder.pop();
        let pixels = renderer
            .render_scene(&builder.build(), (64, 64))
            .expect("a periodic blur renders");

        let radius = i32::try_from(kernel_radius(SIGMA as f32)).expect("a small radius");
        let mut misses = Vec::new();
        for x in 0..64_i32 {
            let mut acc = [0.0_f64; 3];
            let mut tally = 0.0;
            for k in -radius..=radius {
                let wrapped = (x + k - LEFT).rem_euclid(PERIOD);
                let texel = stripe_color(wrapped / STRIPE);
                let kernel_sigma = ImageFilter::blur_kernel_sigma(SIGMA);
                let weight = (-0.5 * f64::from(k * k) / (kernel_sigma * kernel_sigma)).exp();
                for (sum, channel) in acc.iter_mut().zip(texel) {
                    *sum += weight * f64::from(channel);
                }
                tally += weight;
            }
            let offset = usize::try_from((32 * 64 + x) * 4).expect("a pixel of the frame");
            for (channel, sum) in acc.iter().enumerate() {
                let expected = sum / tally;
                let actual = f64::from(pixels[offset + channel]);
                if (actual - expected).abs() > 3.0 {
                    misses.push((x, channel, pixels[offset + channel], expected.round()));
                }
            }
        }
        assert!(
            misses.is_empty(),
            "the Repeat blur misses its oracle at (x, channel, drawn, expected): {misses:?}"
        );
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
