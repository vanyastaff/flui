//! A backdrop filter runs an image filter chain over one copy of its
//! backdrop, with its lengths in its layer's space (ADR-0468).
use super::*;
use flui_foundation::geometry::Point;
use flui_layer::ImageFilterLayer;
use flui_painting::paint::{ColorMatrix, ImageSampling, ImageTransform};

/// Opaque bands of unequal colours and widths, different along each axis.
fn bands() -> Layer {
    let mut canvas = Canvas::new();
    for (index, x) in (0..SIDE).step_by(6).enumerate() {
        let color = [Color::RED, Color::GREEN, Color::BLUE, Color::WHITE][index % 4];
        canvas.draw_rect(
            Rect::from_xywh(f64::from(x), 0.0, 6.0, f64::from(SIDE)),
            &Paint::fill(color).with_anti_alias(false),
        );
    }
    canvas.draw_rect(
        Rect::from_xywh(0.0, 20.0, f64::from(SIDE), 5.0),
        &Paint::fill(Color::BLACK).with_anti_alias(false),
    );
    Layer::from(PictureLayer::new(canvas.finish()))
}

/// The bands under `filter` as a backdrop filter over the whole surface.
fn as_backdrop(filter: ImageFilter) -> LayerTree {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    tree.push_child(tree.root(), bands());
    tree.push_child(
        tree.root(),
        Layer::from(BackdropFilterLayer::new(
            filter,
            BlendMode::Src,
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        )),
    );
    tree
}

/// The bands drawn through `filter` as a layer filter.
fn as_layer(filter: ImageFilter) -> LayerTree {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let layer = tree.push_child(tree.root(), Layer::from(ImageFilterLayer::new(filter)));
    tree.push_child(layer, bands());
    tree
}

/// The largest channel difference of `a` and `b` over the pixels at least
/// `margin` from every edge, where both are opaque.
fn interior_difference(a: &[u8], b: &[u8], margin: u32) -> u8 {
    let mut worst = 0;
    for y in margin..SIDE - margin {
        for x in margin..SIDE - margin {
            let (a, b) = (pixel(a, x, y), pixel(b, x, y));
            for channel in 0..4 {
                worst = worst.max(a[channel].abs_diff(b[channel]));
            }
        }
    }
    worst
}

/// A backdrop's chain draws what the same chain as a layer filter draws over
/// the same content: a colour step then a blur of unequal axes.
pub(super) fn a_backdrop_chain_equals_the_layer_chain(renderer: &HeadlessRenderer) {
    let chain = ImageFilter::Compose(vec![
        ImageFilter::Matrix(ColorMatrix::new([
            0.2, 0.7, 0.1, 0.0, 0.0, //
            0.0, 0.3, 0.7, 0.0, 0.05, //
            0.9, 0.0, 0.1, 0.0, 0.0, //
            0.0, 0.0, 0.0, 1.0, 0.0,
        ])),
        ImageFilter::blur_directional(3.0, 1.5),
    ]);
    let backdrop = capture(renderer, &as_backdrop(chain.clone()));
    let layer = capture(renderer, &as_layer(chain));
    let plain = capture(renderer, &as_backdrop(ImageFilter::blur(0.0)));
    dump_named("backdrop-chain-backdrop", &backdrop);
    dump_named("backdrop-chain-layer", &layer);
    // Past the blur's reach of an edge both are opaque, so the backdrop's
    // transparent halo and the layer's white below it do not differ.
    let margin = 12;
    assert!(
        interior_difference(&backdrop, &layer, margin) <= 2,
        "the backdrop chain differs from the layer chain"
    );
    assert!(
        interior_difference(&backdrop, &plain, margin) > 40,
        "the chain changes the backdrop"
    );
}

/// A blur after a transform step blurs by the lengths that step maps it to,
/// on both paths: blurring by 4 after a 2x magnifier is 8 device pixels, as
/// blurring by 4 before it is, where a sigma the magnifier left alone would
/// be blurring by 2 before it.
pub(super) fn a_blur_after_a_magnifier_blurs_by_the_magnified_sigma(renderer: &HeadlessRenderer) {
    let magnify =
        || ImageFilter::try_magnify(Point::new(32.0, 32.0), 2.0).expect("a valid magnifier scale");
    let after = ImageFilter::Compose(vec![magnify(), ImageFilter::blur(4.0)]);
    let scaled = ImageFilter::Compose(vec![ImageFilter::blur(4.0), magnify()]);
    let unscaled = ImageFilter::Compose(vec![ImageFilter::blur(2.0), magnify()]);
    for (path, scene) in [
        ("backdrop", as_backdrop as fn(ImageFilter) -> LayerTree),
        ("layer", as_layer),
    ] {
        let after = capture(renderer, &scene(after.clone()));
        let scaled = capture(renderer, &scene(scaled.clone()));
        let unscaled = capture(renderer, &scene(unscaled.clone()));
        dump_named(&format!("backdrop-chain-magnified-{path}"), &after);
        let near = interior_difference(&after, &scaled, 16);
        let far = interior_difference(&after, &unscaled, 16);
        assert!(
            near <= 6 && far > 3 * near.max(4),
            "{path}: a blur of 4 after a 2x magnifier is {near} from a blur of 4 before it and {far} from a blur of 2"
        );
    }
}

/// A morphology under a turn has no axis to run along: refused as a blur
/// under one is, and the renderer draws the next frame.
pub(super) fn a_backdrop_morphology_under_a_turn_is_refused_like_a_blur(
    renderer: &HeadlessRenderer,
) {
    let turned = Matrix4::translation(32.0, 32.0, 0.0)
        * Matrix4::rotation_z(0.3)
        * Matrix4::translation(-32.0, -32.0, 0.0);
    for filter in [
        ImageFilter::Dilate { radius: 2.0 },
        ImageFilter::Erode { radius: 2.0 },
        ImageFilter::blur_directional(4.0, 1.0),
    ] {
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(turned)));
        tree.push_child(tree.root(), bands());
        tree.push_child(
            tree.root(),
            Layer::from(BackdropFilterLayer::new(
                filter.clone(),
                BlendMode::Src,
                Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
            )),
        );
        assert!(
            matches!(
                renderer.render_layer_tree(&tree, (SIDE, SIDE)),
                Err(crate::Error::UnsupportedBackdropFilter { .. })
            ),
            "{filter:?} under a turn"
        );
        expect_pixel(
            &capture(
                renderer,
                &LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN)),
            ),
            (16, 16),
            [0, 255, 0, 255],
        );
    }
    // A quarter turn keeps the axes, so its morphology runs, along the
    // swapped ones.
    let quarter = Matrix4::translation(32.0, 32.0, 0.0)
        * Matrix4::rotation_z(std::f64::consts::FRAC_PI_2)
        * Matrix4::translation(-32.0, -32.0, 0.0);
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(quarter)));
    tree.push_child(tree.root(), bands());
    tree.push_child(
        tree.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::Dilate { radius: 2.0 },
            BlendMode::Src,
            Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
        )),
    );
    renderer
        .render_layer_tree(&tree, (SIDE, SIDE))
        .expect("a morphology under a quarter turn runs");
}

/// A chain past its step or nesting limit is refused before any rect is
/// planned, and the renderer draws the next frame.
pub(super) fn a_backdrop_compose_past_the_step_limit_is_refused_before_planning(
    renderer: &HeadlessRenderer,
) {
    let identity = || ImageFilter::Matrix(ColorMatrix::identity());
    let long = ImageFilter::Compose(vec![identity(); 17]);
    let mut deep = identity();
    for _ in 0..9 {
        deep = ImageFilter::Compose(vec![deep]);
    }
    let growing = ImageFilter::Compose(vec![
        ImageFilter::Transform {
            transform: ImageTransform::try_new(1e150, 0.0, 0.0, 1e150, 0.0, 0.0)
                .expect("a finite transform"),
            sampling: ImageSampling::Linear,
        },
        ImageFilter::blur(1e10),
    ]);
    for (case, filter) in [("long", long), ("deep", deep), ("growing", growing)] {
        assert!(
            matches!(
                renderer.render_layer_tree(&as_backdrop(filter), (SIDE, SIDE)),
                Err(crate::Error::UnsupportedBackdropFilter { .. }
                    | crate::Error::InvalidGeometry(_))
            ),
            "{case} chain"
        );
        expect_pixel(
            &capture(
                renderer,
                &LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN)),
            ),
            (16, 16),
            [0, 255, 0, 255],
        );
    }
    // Sixteen steps in eight nested compositions are within both limits.
    let mut nested = ImageFilter::Compose(vec![identity(); 15]);
    for _ in 0..6 {
        nested = ImageFilter::Compose(vec![nested]);
    }
    let within = ImageFilter::Compose(vec![nested, ImageFilter::blur(1.0)]);
    renderer
        .render_layer_tree(&as_backdrop(within), (SIDE, SIDE))
        .expect("a chain within its limits runs");
}

/// The f64 oracle of a backdrop chain over an attachment seeded with
/// asymmetric premultiplied RGBA: a colour matrix whose lobes the shader
/// clamps to 0..=1, then a blur, under transforms that scale the axes
/// unequally and that turn them.
#[cfg(feature = "testing")]
pub(super) mod oracle {
    use std::sync::Arc;

    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_painting::paint::{BlendMode, ColorMatrix, ImageFilter};

    const EXTENT: u32 = 48;

    /// A colour matrix that mixes the channels unevenly and pushes some of
    /// them, alpha included, below 0 and above 1, so the shader's clamp
    /// decides them.
    fn negative_lobes() -> ColorMatrix {
        ColorMatrix::new([
            1.5, -0.8, 0.0, 0.0, 0.1, //
            -0.5, 1.2, 0.3, 0.0, 0.0, //
            0.2, 0.2, 0.9, 0.0, -0.2, //
            0.0, 0.0, 0.0, 1.6, -0.3,
        ])
    }

    /// Straight colour and alpha that vary at different rates along x and y,
    /// stored premultiplied as the attachment holds them.
    fn seed() -> Vec<[u8; 4]> {
        let mut texels = Vec::new();
        for y in 0..EXTENT {
            for x in 0..EXTENT {
                let alpha = (x * 5 + y * 2) % 256;
                let straight = [(x * 11) % 256, (y * 13) % 256, ((x + 3 * y) * 7) % 256];
                let premultiply = |channel: u32| ((channel * alpha + 127) / 255) as u8;
                texels.push([
                    premultiply(straight[0]),
                    premultiply(straight[1]),
                    premultiply(straight[2]),
                    alpha as u8,
                ]);
            }
        }
        texels
    }

    /// The matrix step: unpremultiply, the rows, clamp each channel to
    /// 0..=1, premultiply, stored as unorm8.
    fn matrix_step(texels: &[[u8; 4]], values: &[f32; 20]) -> Vec<[u8; 4]> {
        texels
            .iter()
            .map(|texel| {
                let alpha = f64::from(texel[3]) / 255.0;
                let straight: [f64; 4] = std::array::from_fn(|channel| {
                    if channel == 3 {
                        alpha
                    } else if alpha > 0.0 {
                        f64::from(texel[channel]) / 255.0 / alpha
                    } else {
                        0.0
                    }
                });
                let out: [f64; 4] = std::array::from_fn(|row| {
                    let weights = &values[row * 5..row * 5 + 5];
                    let sum = (0..4)
                        .map(|column| f64::from(weights[column]) * straight[column])
                        .sum::<f64>()
                        + f64::from(weights[4]);
                    sum.clamp(0.0, 1.0)
                });
                std::array::from_fn(|channel| {
                    let value = if channel == 3 {
                        out[3]
                    } else {
                        out[channel] * out[3]
                    };
                    (value * 255.0).round() as u8
                })
            })
            .collect()
    }

    /// One Gaussian pass of `sigma` device pixels along `axis` over the
    /// surface, transparent past its edges, stored as unorm8.
    fn blur_pass(texels: &[[u8; 4]], sigma: f64, axis: usize) -> Vec<[u8; 4]> {
        if sigma <= 0.0 {
            return texels.to_vec();
        }
        let kernel = ImageFilter::blur_kernel_sigma(sigma);
        let radius = ImageFilter::blur_kernel_radius(sigma) as i64;
        let extent = i64::from(EXTENT);
        let mut out = Vec::with_capacity(texels.len());
        for y in 0..extent {
            for x in 0..extent {
                let mut sum = [0.0_f64; 4];
                let mut weights = 0.0;
                for offset in -radius..=radius {
                    let weight = (-0.5 * (offset * offset) as f64 / (kernel * kernel)).exp();
                    weights += weight;
                    let (sx, sy) = if axis == 0 {
                        (x + offset, y)
                    } else {
                        (x, y + offset)
                    };
                    if (0..extent).contains(&sx) && (0..extent).contains(&sy) {
                        let texel = texels[(sy * extent + sx) as usize];
                        for channel in 0..4 {
                            sum[channel] += weight * f64::from(texel[channel]);
                        }
                    }
                }
                out.push(std::array::from_fn(|channel| {
                    (sum[channel] / weights).round().clamp(0.0, 255.0) as u8
                }));
            }
        }
        out
    }

    /// The seed under the matrix step then a blur of `sigma` device pixels.
    fn expected(values: &[f32; 20], sigma: (f64, f64)) -> Vec<[u8; 4]> {
        let colored = matrix_step(&seed(), values);
        blur_pass(&blur_pass(&colored, sigma.0, 0), sigma.1, 1)
    }

    fn render(matrix: Matrix4, filter: &ImageFilter) -> Option<Vec<[u8; 4]>> {
        let (device, queue) =
            crate::tests::support::try_test_device_and_queue("backdrop chain oracle")?;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("backdrop chain oracle target"),
            size: wgpu::Extent3d {
                width: EXTENT,
                height: EXTENT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let seed: Vec<u8> = seed().into_iter().flatten().collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &seed,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(EXTENT * 4),
                rows_per_image: Some(EXTENT),
            },
            wgpu::Extent3d {
                width: EXTENT,
                height: EXTENT,
                depth_or_array_layers: 1,
            },
        );
        let mut painter = crate::painter::FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (EXTENT, EXTENT),
        );
        painter.begin_frame().expect("begin the oracle frame");
        painter.transform(&matrix);
        // A local rect whose image under every matrix here covers the
        // attachment, so the read and the clip are the whole attachment.
        painter
            .record_backdrop_filter(
                Rect::from_ltrb(-400.0, -400.0, 400.0, 400.0),
                filter,
                BlendMode::Src,
                None,
            )
            .expect("record the backdrop chain");
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
        painter
            .render(
                crate::frame::FrameDestination::sampleable(&view, &texture),
                &mut encoder,
            )
            .expect("render the backdrop chain");
        painter
            .submit_encoder(encoder)
            .expect("submit the backdrop chain");
        painter.finish_frame();
        let bytes =
            crate::tests::support::readback_bytes(&device, &queue, &texture, EXTENT, EXTENT);
        Some(bytes.as_chunks::<4>().0.to_vec())
    }

    #[test]
    fn a_backdrop_chain_matches_its_f64_oracle() {
        let values = negative_lobes().values;
        let chain = |sigma_x, sigma_y| {
            ImageFilter::Compose(vec![
                ImageFilter::Matrix(negative_lobes()),
                ImageFilter::blur_directional(sigma_x, sigma_y),
            ])
        };
        let center = f64::from(EXTENT) / 2.0;
        let about_center = |linear: Matrix4| {
            Matrix4::translation(center, center, 0.0)
                * linear
                * Matrix4::translation(-center, -center, 0.0)
        };
        let cases = [
            ("identity", Matrix4::IDENTITY, chain(3.0, 1.5), (3.0, 1.5)),
            // Lengths in the layer's space: 3 across a 2x axis is 6 device
            // pixels, 1.5 across a 0.5x axis is 0.75.
            (
                "unequal scale",
                about_center(Matrix4::scaling(2.0, 0.5, 1.0)),
                chain(3.0, 1.5),
                (6.0, 0.75),
            ),
            // An equal-axis blur under a turn and a 1.5x scale is a blur of
            // 3 device pixels on both axes.
            (
                "turned",
                about_center(Matrix4::rotation_z(0.5) * Matrix4::scaling(1.5, 1.5, 1.0)),
                chain(2.0, 2.0),
                (3.0, 3.0),
            ),
        ];
        let seeded = matrix_step(&seed(), &values);
        assert!(
            seeded.iter().any(|texel| texel[3] == 0) && seeded.iter().any(|texel| texel[3] == 255),
            "the matrix's alpha lobe clamps at both ends"
        );
        for (case, matrix, filter, sigma) in cases {
            let Some(actual) = render(matrix, &filter) else {
                return;
            };
            let expected = expected(&values, sigma);
            let mismatch = actual
                .iter()
                .zip(&expected)
                .enumerate()
                .find(|(_, (a, b))| a.iter().zip(*b).any(|(&a, &b)| a.abs_diff(b) > 3));
            assert!(
                mismatch.is_none(),
                "{case}: the backdrop chain differs from its oracle at {mismatch:?}"
            );
            assert!(
                actual
                    .iter()
                    .all(|texel| texel[..3].iter().all(|&c| c <= texel[3])),
                "{case}: a channel exceeds its alpha"
            );
        }
    }
}
