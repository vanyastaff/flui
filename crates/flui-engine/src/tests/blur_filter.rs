//! Readbacks of the blur (ADR-0506): what it draws is the Gaussian of its
//! sigma over its input as the tile mode extends it, on a layer and on a
//! backdrop, whatever route its passes take.
//!
//! The expected values come from [`gaussian`], a plain f64 convolution of the
//! same line of pixels, so no test here repeats a rule of the renderer. A
//! blur works on premultiplied colour as it is encoded: a filter that divided
//! by alpha on the way would ring a half transparent shape in dark.

#[cfg(all(test, feature = "testing"))]
mod gpu_tests {
    use std::sync::Arc;

    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;
    use flui_painting::styling::Color;

    use crate::{painter::FramePainter, record::command_ir::ImageFilterSpec, tests::gaussian};

    // ── Harness constants ─────────────────────────────────────────────────────

    const SURFACE_WIDTH: u32 = 64;
    const SURFACE_HEIGHT: u32 = 64;
    const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// An image filter consumes the whole ordered subtree, including children
    /// isolated by another compositing layer and siblings flushed before it.
    #[test]
    fn image_filters_keep_nested_opacity_and_both_siblings() {
        use flui_layer::SceneBuilder;
        use flui_painting::{
            Canvas,
            paint::{FilterLength, ImageFilter},
        };

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let cases = [
            ("blur", ImageFilter::blur(FilterLength::new(1.0))),
            ("dilate", ImageFilter::dilate(FilterLength::new(1.0))),
            (
                "compose",
                ImageFilter::Compose(vec![
                    ImageFilter::blur(FilterLength::new(1.0)),
                    ImageFilter::dilate(FilterLength::new(1.0)),
                ]),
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

    /// A half transparent colour over nothing blurs to the Gaussian of its
    /// premultiplied channels, across by one sigma and down by another: every
    /// pixel of the surface, the corners of the halo included, where the
    /// product of the two profiles is all that shows.
    #[test]
    fn a_blurred_rect_is_the_product_of_two_gaussian_edges() {
        const LEFT: usize = 13;
        const RIGHT: usize = 50;
        const TOP: usize = 12;
        const BOTTOM: usize = 41;
        // The premultiplied bytes of rgba(180, 120, 60, 128).
        const FILLED: [f64; 4] = [90.0, 60.0, 30.0, 128.0];

        let (device, queue) = acquire_test_device_and_queue();
        for (sigma_x, sigma_y) in [(2.0, 2.0), (4.0, 4.0), (8.0, 2.0), (1.0, 7.0), (0.0, 5.0)] {
            let (surface_tex, surface_view) = create_surface(&device);
            clear_surface(&device, &queue, &surface_view, wgpu::Color::TRANSPARENT);
            let mut painter = build_painter(Arc::clone(&device), Arc::clone(&queue));
            painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
                sigma_x,
                sigma_y,
                correlation: 0.0,
                tile_mode: flui_painting::paint::TileMode::Decal,
            });
            painter.draw_rect(
                Rect::from_ltrb(LEFT as f64, TOP as f64, RIGHT as f64, BOTTOM as f64),
                &Paint::fill(Color::rgba(180, 120, 60, 128)),
            );
            painter.restore_layer();
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            painter
                .render(
                    crate::device::RenderTarget::sampleable(&surface_view, &surface_tex),
                    &mut encoder,
                )
                .expect("a blurred rect renders");
            queue.submit(encoder.finish());
            let drawn = readback_pixels(&device, &queue, &surface_tex);

            let profile = |start: usize, end: usize, sigma: f32| -> Vec<f64> {
                (0..64)
                    .map(|at| {
                        gaussian::blurred(
                            &vec![1.0; end - start],
                            flui_painting::paint::TileMode::Decal,
                            f64::from(sigma),
                            at - start as i64,
                        )
                    })
                    .collect()
            };
            let across = profile(LEFT, RIGHT, sigma_x);
            let down = profile(TOP, BOTTOM, sigma_y);
            let mut worst = (0.0, (0, 0), 0);
            for (index, pixel) in drawn.iter().enumerate() {
                let (x, y) = (index % 64, index / 64);
                for channel in 0..4 {
                    let expected = FILLED[channel] * across[x] * down[y];
                    let miss = (f64::from(pixel[channel]) - expected).abs();
                    if miss > worst.0 {
                        worst = (miss, (x, y), channel);
                    }
                }
            }
            assert!(
                worst.0 <= drawn_within(f64::from(sigma_x.max(sigma_y))),
                "sigma ({sigma_x}, {sigma_y}): {worst:?} is the largest miss, its pixel and channel"
            );
        }
    }

    /// How far a drawn channel may lie from the exact Gaussian of a blur whose
    /// wider axis has this `sigma`, in 8-bit levels. The shape of the drawn
    /// kernel differs from a Gaussian's by up to 0.6 of a level at the edge
    /// between black and white, for every sigma from 2 on. Each pass, and the
    /// composite after them, rounds its texels to 8 bits: an error spread evenly
    /// over a level, of a deviation of its twelfth's root. The errors add up,
    /// and four deviations of their sum is the most a device is allowed.
    fn drawn_within(sigma: f64) -> f64 {
        let passes = 2 * flui_painting::paint::BlurAxis::of(sigma).halvings() + 2;
        0.6 + 4.0 * (f64::from(passes + 1) / 12.0).sqrt()
    }

    #[test]
    fn blur_tile_modes_address_backdrop_and_foreground_edges_distinctly() {
        use flui_layer::{BackdropFilterLayer, Layer, LayerTree};
        use flui_painting::paint::{BlendMode, FilterLength, ImageFilter, TileMode};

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
                    ImageFilter::blur_with_tile_mode(
                        FilterLength::new(4.0),
                        FilterLength::new(0.0),
                        mode,
                    ),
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
            builder.push_image_filter(ImageFilter::blur_with_tile_mode(
                FilterLength::new(2.0),
                FilterLength::new(0.0),
                mode,
            ));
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
    pub(super) fn normal_cdf(x: f64) -> f64 {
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

    /// The width a rising edge `row` of 8-bit levels draws: half the way
    /// between the points where it passes the levels a Gaussian edge has one
    /// sigma before and after its middle, which is the sigma of such an edge.
    fn edge_width(row: &[f64]) -> f64 {
        let [before, after] = [-1.0, 1.0].map(|sigmas| {
            let level = 255.0 * normal_cdf(sigmas);
            let next = row
                .iter()
                .position(|&at| at >= level)
                .expect("the edge rises past the level");
            let (low, high) = (row[next - 1], row[next]);
            #[expect(clippy::cast_precision_loss, reason = "a column of a test frame")]
            let start = (next - 1) as f64;
            start + (level - low) / (high - low)
        });
        (after - before) / 2.0
    }

    /// An animated sigma draws one width where the blur halves its input
    /// once more. Each width stays within one 8-bit step of the width the
    /// ideal edge shows at the same pixels, not rounded: rounding alone moves
    /// a wide edge's width by a third of a step. From one side of a threshold
    /// to the other the width per sigma moves by less than one 8-bit level
    /// where the edge moves most: a change `Δ` in width per sigma moves the
    /// edge by `255 φ(1) Δ` levels there.
    #[test]
    fn an_animated_sigma_draws_one_width_across_each_halving() {
        use flui_painting::paint::{BlurAxis, FilterLength, ImageFilter, TileMode};

        const NORMAL_DENSITY_AT_ONE: f64 = 0.241_970_724_519_143_37;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let size = (1024_u32, 16_u32);
        let edge = 512.0;
        for (halvings, threshold) in [(1, 3.24), (2, 6.6), (3, 13.25), (4, 26.5), (5, 53.1)] {
            let [below, above] = [threshold * 0.995, threshold * 1.005];
            assert_eq!(
                [below, above].map(|sigma| BlurAxis::of(sigma).halvings()),
                [halvings - 1, halvings],
                "precondition: {threshold} is where halving {halvings} starts"
            );
            let width_per_sigma = [below, above].map(|sigma| {
                let drawn: Vec<f64> = red_line(
                    &render_edge(
                        &renderer,
                        ImageFilter::blur_with_tile_mode(FilterLength::new(sigma), FilterLength::new(sigma), TileMode::Decal),
                        Across::X,
                        edge,
                        size,
                    ),
                    size,
                    Across::X,
                    8,
                )
                .into_iter()
                .map(f64::from)
                .collect();
                let ideal: Vec<f64> = (0..size.0)
                    .map(|x| 255.0 * normal_cdf((f64::from(x) + 0.5 - edge) / sigma))
                    .collect();
                let (drawn_width, ideal_width) = (edge_width(&drawn), edge_width(&ideal));
                let step = sigma / (255.0 * NORMAL_DENSITY_AT_ONE);
                assert!(
                    (drawn_width - ideal_width).abs() <= step,
                    "sigma {sigma} draws width {drawn_width:.3} where its edge has {ideal_width:.3}, more than one 8-bit step ({step:.3}) apart"
                );
                drawn_width / sigma
            });
            assert!(
                (width_per_sigma[0] - width_per_sigma[1]).abs()
                    < 1.0 / (255.0 * NORMAL_DENSITY_AT_ONE),
                "around {threshold} the blur draws {width_per_sigma:?} of its sigma: the edge jumps by an 8-bit level or more where it halves once more"
            );
        }
    }

    /// A blur of sigma 100 on 10 halves its input five times along the wide
    /// axis and twice along the narrow one, and draws both sigmas: a step
    /// across each axis follows the Gaussian profile of that axis's sigma,
    /// for the wide axis along x and along y.
    #[test]
    fn a_blur_of_sigma_100_on_10_draws_both_sigmas() {
        use flui_painting::paint::{FilterLength, ImageFilter, TileMode};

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
                        ImageFilter::blur_with_tile_mode(
                            FilterLength::new(sigma_x),
                            FilterLength::new(sigma_y),
                            TileMode::Decal,
                        ),
                        across,
                        edge,
                        size,
                    ),
                    size,
                    across,
                    256,
                );
                let misses: Vec<(usize, u8, f64)> = line
                    .iter()
                    .enumerate()
                    .filter_map(|(at, &drawn)| {
                        let expected = 255.0 * normal_cdf((at as f64 + 0.5 - edge) / sigma);
                        ((f64::from(drawn) - expected).abs() > drawn_within(sigma_x.max(sigma_y)))
                            .then_some((at, drawn, expected))
                    })
                    .take(8)
                    .collect();
                assert!(
                    misses.is_empty(),
                    "sigma ({sigma_x}, {sigma_y}) across {across:?}: the edge misses its profile at (position, drawn, expected): {misses:?}"
                );
            }
        }
    }

    /// Every pixel a blur over a halved input writes lies inside the
    /// footprint the damage closure declares for it, for content at each
    /// place on the texels of three halvings. The halo is seen two sigmas
    /// past its content, so a blur that wrote nothing there would not pass.
    #[test]
    fn a_halved_blur_writes_inside_its_damage_footprint() {
        use flui_foundation::geometry::Matrix4;
        use flui_layer::{Closure, ImageFilterLayer, Layer, read_closure};
        use flui_painting::paint::{FilterLength, ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let size = 256_u32;
        for (sigma_x, sigma_y) in [(20.0, 2.0), (2.0, 20.0)] {
            for place in 0..8_u32 {
                let start = 120 + place;
                let content = Rect::from_xywh(f64::from(start), f64::from(start), 16.0, 16.0);
                let filter = ImageFilter::blur_with_tile_mode(
                    FilterLength::new(sigma_x),
                    FilterLength::new(sigma_y),
                    TileMode::Decal,
                );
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
                let (far, near) = (start + 16 + 40, start + 8);
                let halo = if sigma_x > sigma_y {
                    (far, near)
                } else {
                    (near, far)
                };
                assert!(
                    written(halo.0, halo.1),
                    "({sigma_x}, {sigma_y}): the halo stops short of 40 px past its content"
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
                    "({sigma_x}, {sigma_y}) at {start} writes outside its footprint {writes:?} at {outside:?}"
                );
            }
        }
    }

    const TILE_MODES: [flui_painting::paint::TileMode; 4] = [
        flui_painting::paint::TileMode::Decal,
        flui_painting::paint::TileMode::Clamp,
        flui_painting::paint::TileMode::Repeat,
        flui_painting::paint::TileMode::Mirror,
    ];

    /// The shades of a line `length` pixels long with a step three pixels
    /// from each end, which a wrong read past an edge shows at once.
    fn stepped(length: usize) -> Vec<f64> {
        (0..length)
            .map(|at| match at {
                0..3 => 0.0,
                _ if at < length / 2 => 255.0,
                _ if at + 3 < length => 40.0,
                _ => 255.0,
            })
            .collect()
    }

    /// Fills `rect` with `shades`, one a pixel along `along`.
    fn paint_shades(
        canvas: &mut flui_painting::Canvas,
        rect: Rect<f64>,
        along: Across,
        shades: &[f64],
    ) {
        let mut start = 0;
        for run in shades.chunk_by(|a, b| a == b) {
            let [from, to] = [start, start + run.len()].map(|at| at as f64);
            let strip = match along {
                Across::X => Rect::from_ltrb(
                    rect.left() + from,
                    rect.top(),
                    rect.left() + to,
                    rect.bottom(),
                ),
                Across::Y => Rect::from_ltrb(
                    rect.left(),
                    rect.top() + from,
                    rect.right(),
                    rect.top() + to,
                ),
            };
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a shade in 0..=255"
            )]
            let shade = run[0] as u8;
            canvas.draw_rect(
                strip,
                &Paint::fill(Color::rgb(shade, shade, shade)).with_anti_alias(false),
            );
            start += run.len();
        }
    }

    /// The largest miss of `drawn` from `expected`, with its position, or
    /// `None` where every pixel lies [`drawn_within`] a blur of `sigma`.
    fn worst_miss(
        drawn: &[u8],
        sigma: f64,
        expected: impl Fn(i64) -> f64,
    ) -> Option<(usize, u8, f64)> {
        drawn
            .iter()
            .enumerate()
            .map(|(at, &drawn)| (at, drawn, expected(at as i64)))
            .max_by(|a, b| {
                let miss =
                    |(_, drawn, expected): &(usize, u8, f64)| (f64::from(*drawn) - expected).abs();
                miss(a).total_cmp(&miss(b))
            })
            .filter(|(_, drawn, expected)| {
                (f64::from(*drawn) - expected).abs() > drawn_within(sigma)
            })
    }

    /// A layer's blur extends its content at the content's own edges: content
    /// of an even and of an odd length, its first pixel on an odd one, under
    /// each tile mode, for sigmas that halve the input from no times to four.
    #[test]
    fn a_layers_blur_extends_its_content_at_its_edges() {
        use flui_painting::paint::{FilterLength, ImageFilter};

        const START: i64 = 33;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        for length in [64_usize, 77] {
            let shades = stepped(length);
            for tile_mode in TILE_MODES {
                for sigma in [2.0, 3.3, 5.0, 10.0, 30.0] {
                    for along in [Across::X, Across::Y] {
                        let (blur, size, rect) = match along {
                            Across::X => (
                                ImageFilter::blur_with_tile_mode(
                                    FilterLength::new(sigma),
                                    FilterLength::new(1.0),
                                    tile_mode,
                                ),
                                (144, 32),
                                Rect::from_xywh(START as f64, -8.0, length as f64, 48.0),
                            ),
                            Across::Y => (
                                ImageFilter::blur_with_tile_mode(
                                    FilterLength::new(1.0),
                                    FilterLength::new(sigma),
                                    tile_mode,
                                ),
                                (32, 144),
                                Rect::from_xywh(-8.0, START as f64, 48.0, length as f64),
                            ),
                        };
                        let mut builder = flui_layer::SceneBuilder::new();
                        builder.push_image_filter(blur);
                        let mut canvas = flui_painting::Canvas::new();
                        paint_shades(&mut canvas, rect, along, &shades);
                        builder.add_picture(canvas.finish());
                        builder.pop();
                        let pixels = renderer
                            .render_scene(&builder.build(), size)
                            .expect("a blurred layer renders");
                        // The frame's white ground shows where a `Decal` blur
                        // fades out.
                        let ground: Vec<f64> = vec![255.0; length];
                        let miss = worst_miss(&red_line(&pixels, size, along, 16), sigma, |at| {
                            let at = at - START;
                            let shade = gaussian::blurred(&shades, tile_mode, sigma, at);
                            let covered = gaussian::blurred(&ground, tile_mode, sigma, at);
                            shade + 255.0 - covered
                        });
                        assert_eq!(
                            miss, None,
                            "{length} px, {tile_mode:?}, sigma {sigma} along {along:?}: the largest miss as (position, drawn, expected)"
                        );
                    }
                }
            }
        }
    }

    /// A backdrop's blur extends the attachment at its edges, whether its
    /// last pass ends at a texel a pixel or leaves the last doubling to the
    /// composite: attachments of an even and of an odd length, each tile
    /// mode, one axis blurred far wider than the other.
    #[test]
    fn a_backdrops_blur_extends_the_attachment_at_its_edges() {
        use flui_layer::{BackdropFilterLayer, Layer, LayerTree, PictureLayer};
        use flui_painting::paint::{BlendMode, FilterLength, ImageFilter};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        for length in [192_u32, 193] {
            let shades = stepped(length as usize);
            for tile_mode in TILE_MODES {
                for sigma in [2.0, 3.3, 5.0, 10.0, 30.0] {
                    for along in [Across::X, Across::Y] {
                        let (blur, size) = match along {
                            Across::X => (
                                ImageFilter::blur_with_tile_mode(
                                    FilterLength::new(sigma),
                                    FilterLength::new(1.0),
                                    tile_mode,
                                ),
                                (length, 32),
                            ),
                            Across::Y => (
                                ImageFilter::blur_with_tile_mode(
                                    FilterLength::new(1.0),
                                    FilterLength::new(sigma),
                                    tile_mode,
                                ),
                                (32, length),
                            ),
                        };
                        let whole = Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1));
                        let mut canvas = flui_painting::Canvas::new();
                        paint_shades(&mut canvas, whole, along, &shades);
                        let mut tree =
                            LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
                        tree.push_child(
                            tree.root(),
                            Layer::from(BackdropFilterLayer::new(blur, BlendMode::Src, whole)),
                        );
                        let pixels = renderer
                            .render_layer_tree(&tree, size)
                            .expect("a blurred backdrop renders");
                        let miss = worst_miss(&red_line(&pixels, size, along, 16), sigma, |at| {
                            gaussian::blurred(&shades, tile_mode, sigma, at)
                        });
                        assert_eq!(
                            miss, None,
                            "{length} px, {tile_mode:?}, sigma {sigma} along {along:?}: the largest miss as (position, drawn, expected)"
                        );
                    }
                }
            }
        }
    }

    /// A panel that slides over still content draws the same pixels wherever
    /// it lies: the texels of every halving are counted from the root, not
    /// from the panel, so a blurred background does not shimmer under it.
    #[test]
    fn a_panel_sliding_over_still_content_draws_the_same_pixels() {
        use flui_layer::{BackdropFilterLayer, Layer, LayerTree, PictureLayer};
        use flui_painting::paint::{BlendMode, FilterLength, ImageFilter, TileMode};

        const SIDE: u32 = 192;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        // Bars of 3 and 5 pixels, so that a halving on another grid mixes
        // others of them.
        let bars: Vec<f64> = (0..SIDE)
            .map(|at| if at % 8 < 3 { 0.0 } else { 255.0 })
            .collect();
        for sigma in [2.0, 5.0, 10.0, 20.0] {
            let frame = |left: f64| {
                let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
                let mut canvas = flui_painting::Canvas::new();
                paint_shades(&mut canvas, whole, Across::X, &bars);
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 61.0, f64::from(SIDE), 40.0),
                    &Paint::fill(Color::rgb(20, 90, 200)).with_anti_alias(false),
                );
                let mut tree = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
                tree.push_child(
                    tree.root(),
                    Layer::from(BackdropFilterLayer::new(
                        ImageFilter::blur_with_tile_mode(
                            FilterLength::new(sigma),
                            FilterLength::new(sigma),
                            TileMode::Clamp,
                        ),
                        BlendMode::Src,
                        Rect::from_xywh(left, 40.0, 100.0, 80.0),
                    )),
                );
                renderer
                    .render_layer_tree(&tree, (SIDE, SIDE))
                    .expect("a frosted panel renders")
            };
            let still = frame(40.0);
            for step in 1..=8_u32 {
                let moved = frame(40.0 + f64::from(step));
                // What both panels cover.
                let differs = (40..120_u32)
                    .flat_map(|y| (40 + step..140).map(move |x| (y * SIDE + x) as usize * 4))
                    .find(|&at| {
                        still[at..at + 4]
                            .iter()
                            .zip(&moved[at..at + 4])
                            .any(|(a, b)| a.abs_diff(*b) > 1)
                    });
                assert_eq!(
                    differs.map(|at| (at / 4 % SIDE as usize, at / 4 / SIDE as usize)),
                    None,
                    "sigma {sigma}: a pixel changed when the panel moved by {step}"
                );
            }
        }
    }

    /// Blurred panels that slide over their content draw into the textures of
    /// the frame before: no pass's size depends on where its panel lies, and
    /// the pool keeps every texture of the frame, sixty of them and more.
    #[test]
    fn sliding_panels_draw_into_the_textures_of_the_frame_before() {
        use flui_painting::paint::{BlendMode, FilterLength, ImageFilter};

        // Every panel's reach lies inside it, 303 px of a sigma of 60.
        const SIZE: (u32, u32) = (2400, 1600);
        const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let (target, _) = crate::tests::support::create_target(
            &device,
            "sliding panels",
            SIZE.0,
            SIZE.1,
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let mut painter =
            FramePainter::with_shared_device(Arc::clone(&device), queue, FORMAT, SIZE);
        let mut frame = |step: u32| {
            painter.begin_frame().expect("begin");
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 2400.0, 1600.0),
                &Paint::fill(Color::rgb(20, 90, 200)),
            );
            let slid = f64::from(400 + step);
            for (at, dim, sigma) in [
                ((0.0, 0.0), (300.0, 57.0), 40.0),
                ((400.0, 0.0), (171.0, 90.0), 40.0),
                ((0.0, 200.0), (301.0, 80.0), 40.0),
                ((400.0, 200.0), (64.0, 64.0), 20.0),
                ((0.0, 400.0), (400.0, 44.0), 40.0),
                ((500.0, 400.0), (120.0, 91.0), 40.0),
                ((700.0, 200.0), (90.0, 113.0), 60.0),
            ] {
                painter
                    .record_backdrop_filter(
                        Rect::from_xywh(at.0 + slid, at.1 + slid, dim.0, dim.1),
                        &ImageFilter::blur(FilterLength::new(sigma)),
                        BlendMode::SrcOver,
                        None,
                        None,
                    )
                    .expect("a blurred panel records");
            }
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            painter
                .render_to_texture_with_load(
                    &target,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    &mut encoder,
                )
                .expect("the panels render");
            let created = encoder.work().texture_creations;
            painter.submit_encoder(encoder).expect("submit");
            painter.finish_frame();
            created
        };
        let first = frame(0);
        assert!(first > 60, "seven panels draw into {first} textures");
        for step in 1..=32 {
            assert_eq!(frame(step), 0, "textures created {step} px on");
        }
    }

    /// A step before a blur that colours transparency covers its whole frame,
    /// so the blur extends what that step drew and not the content under it.
    #[test]
    fn a_blur_extends_what_a_flooding_step_before_it_drew() {
        use flui_painting::paint::{ColorMatrix, FilterLength, ImageFilter, TileMode};

        const START: i64 = 40;
        const LENGTH: usize = 48;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        // Black of half the content's alpha and half more: 0.5 where there
        // was nothing, 1 over the content.
        let veil = ColorMatrix::new([
            0.0, 0.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 0.5, 0.5,
        ]);
        for tile_mode in [TileMode::Clamp, TileMode::Decal] {
            for sigma in [2.0, 5.0, 12.0] {
                let mut builder = flui_layer::SceneBuilder::new();
                builder.push_image_filter(ImageFilter::Compose(vec![
                    ImageFilter::matrix(veil),
                    ImageFilter::blur_with_tile_mode(
                        FilterLength::new(sigma),
                        FilterLength::new(0.0),
                        tile_mode,
                    ),
                ]));
                let mut canvas = flui_painting::Canvas::new();
                canvas.draw_rect(
                    Rect::from_xywh(START as f64, -8.0, LENGTH as f64, 48.0),
                    &Paint::fill(Color::WHITE).with_anti_alias(false),
                );
                builder.add_picture(canvas.finish());
                builder.pop();
                let size = (128, 32);
                let pixels = renderer
                    .render_scene(&builder.build(), size)
                    .expect("a blur after a flooding matrix renders");
                let miss = worst_miss(&red_line(&pixels, size, Across::X, 16), sigma, |at| {
                    let content = [1.0; LENGTH];
                    let covered = gaussian::blurred(&content, TileMode::Decal, sigma, at - START);
                    255.0 * (1.0 - f64::midpoint(1.0, covered))
                });
                assert_eq!(
                    miss, None,
                    "{tile_mode:?}, sigma {sigma}: the largest miss as (position, drawn, expected)"
                );
            }
        }
    }

    /// A periodic blur over content longer than the viewport tiles the
    /// content's whole period, one of an odd length that starts on an odd
    /// pixel included: `Repeat` wraps to its far end and `Mirror` turns back
    /// at its near one. The chained rows put a colour matrix before the blur,
    /// so the blur is not the chain's first pass.
    #[test]
    fn a_periodic_blur_tiles_the_whole_period_of_its_input() {
        use flui_painting::paint::{ColorMatrix, FilterLength, ImageFilter, TileMode};

        const START: i64 = -41;
        const STRIPE: usize = 7;
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let negate = ColorMatrix::new([
            -1.0, 0.0, 0.0, 0.0, 1.0, //
            0.0, -1.0, 0.0, 0.0, 1.0, //
            0.0, 0.0, -1.0, 0.0, 1.0, //
            0.0, 0.0, 0.0, 1.0, 0.0,
        ]);
        let size = (64, 64);
        for (tile_mode, stripes) in [(TileMode::Repeat, 13), (TileMode::Mirror, 9)] {
            let shades: Vec<f64> = (0..stripes)
                .flat_map(|stripe| [f64::from(stripe * 53 % 256); STRIPE])
                .collect();
            for along in [Across::X, Across::Y] {
                for (sigma, negated) in [(2.0, false), (4.0, false), (4.0, true), (9.0, false)] {
                    let blur = match along {
                        Across::X => ImageFilter::blur_with_tile_mode(
                            FilterLength::new(sigma),
                            FilterLength::new(0.0),
                            tile_mode,
                        ),
                        Across::Y => ImageFilter::blur_with_tile_mode(
                            FilterLength::new(0.0),
                            FilterLength::new(sigma),
                            tile_mode,
                        ),
                    };
                    let mut builder = flui_layer::SceneBuilder::new();
                    builder.push_image_filter(if negated {
                        ImageFilter::Compose(vec![ImageFilter::matrix(negate), blur])
                    } else {
                        blur
                    });
                    let (start, length) = (START as f64, shades.len() as f64);
                    let rect = match along {
                        Across::X => Rect::from_xywh(start, -8.0, length, 80.0),
                        Across::Y => Rect::from_xywh(-8.0, start, 80.0, length),
                    };
                    let mut canvas = flui_painting::Canvas::new();
                    paint_shades(&mut canvas, rect, along, &shades);
                    builder.add_picture(canvas.finish());
                    builder.pop();
                    let pixels = renderer
                        .render_scene(&builder.build(), size)
                        .expect("a periodic blur renders");
                    let miss = worst_miss(&red_line(&pixels, size, along, 32), sigma, |at| {
                        let shade = gaussian::blurred(&shades, tile_mode, sigma, at - START);
                        if negated { 255.0 - shade } else { shade }
                    });
                    assert_eq!(
                        miss, None,
                        "{tile_mode:?}, sigma {sigma} along {along:?}, after a matrix: {negated}: the largest miss as (position, drawn, expected)"
                    );
                }
            }
        }
    }

    /// A `Repeat` blur whose period is far longer than its demand still
    /// draws: the frame stays near the viewport rather than growing to the
    /// period, which would pass the texture limit. A strip 50 000 pixels long
    /// of one colour, its right end inside the viewport, blurs to that colour
    /// wherever the strip covers the viewport, along either axis.
    #[test]
    fn a_repeat_blur_over_a_long_strip_still_draws() {
        use flui_painting::paint::{FilterLength, ImageFilter, TileMode};

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let along_x = Rect::from_ltrb(-49_960.0, -8.0, 40.0, 72.0);
        let along_y = Rect::from_ltrb(-8.0, -49_960.0, 72.0, 40.0);
        for (strip, blur) in [
            (
                along_x,
                ImageFilter::blur_with_tile_mode(
                    FilterLength::new(4.0),
                    FilterLength::new(0.0),
                    TileMode::Repeat,
                ),
            ),
            (
                along_y,
                ImageFilter::blur_with_tile_mode(
                    FilterLength::new(0.0),
                    FilterLength::new(4.0),
                    TileMode::Repeat,
                ),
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
}

#[cfg(all(test, feature = "testing"))]
mod foreground;
#[cfg(all(test, feature = "testing"))]
mod turned;
