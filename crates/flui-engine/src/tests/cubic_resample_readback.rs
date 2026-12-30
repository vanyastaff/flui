//! GPU readback and `FilterOp` bounds tests for `CubicResampler` and `ImageSampling::Cubic`.

use flui_foundation::{
    geometry::{Point, Rect},
    half_float,
};
use flui_layer::{BackdropFilterLayer, Layer, LayerTree, PictureLayer, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{
        BlendMode, CubicResampler, FilterLength, Image, ImageFilter, ImageSampling, ImageTransform,
        Paint, TileMode,
    },
    styling::Color,
};

use crate::painter::FramePainter;

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

fn mitchell_1d(x: f32, b: f32, c: f32) -> f32 {
    let ax = x.abs();
    let ax2 = ax * ax;
    let ax3 = ax2 * ax;
    if ax < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * ax3 + (-18.0 + 12.0 * b + 6.0 * c) * ax2 + (6.0 - 2.0 * b))
            / 6.0
    } else if ax < 2.0 {
        ((-b - 6.0 * c) * ax3
            + (6.0 * b + 30.0 * c) * ax2
            + (-12.0 * b - 48.0 * c) * ax
            + (8.0 * b + 24.0 * c))
            / 6.0
    } else {
        0.0
    }
}

fn cpu_bicubic_sample_zero_border(
    src_premul_rgba: &[u8],
    w: i32,
    h: i32,
    src_x: f32,
    src_y: f32,
    resampler: CubicResampler,
) -> [u8; 4] {
    let coord_x = src_x - 0.5;
    let coord_y = src_y - 0.5;
    let base_x = coord_x.floor() as i32;
    let base_y = coord_y.floor() as i32;
    let fx = coord_x - coord_x.floor();
    let fy = coord_y - coord_y.floor();
    let b = resampler.b();
    let c = resampler.c();
    let wx = [
        mitchell_1d(1.0 + fx, b, c),
        mitchell_1d(fx, b, c),
        mitchell_1d(1.0 - fx, b, c),
        mitchell_1d(2.0 - fx, b, c),
    ];
    let wy = [
        mitchell_1d(1.0 + fy, b, c),
        mitchell_1d(fy, b, c),
        mitchell_1d(1.0 - fy, b, c),
        mitchell_1d(2.0 - fy, b, c),
    ];

    let mut acc = [0.0_f32; 4];
    for row in 0..4_i32 {
        let ty = base_y + row - 1;
        if ty < 0 || ty >= h {
            continue;
        }
        for col in 0..4_i32 {
            let tx = base_x + col - 1;
            if tx < 0 || tx >= w {
                continue;
            }
            let idx = ((ty as usize) * (w as usize) + (tx as usize)) * 4;
            let weight = wx[col as usize] * wy[row as usize];
            for ch in 0..4 {
                acc[ch] += f32::from(src_premul_rgba[idx + ch]) / 255.0 * weight;
            }
        }
    }
    let alpha = acc[3].clamp(0.0, 1.0);
    [
        acc[0].clamp(0.0, alpha),
        acc[1].clamp(0.0, alpha),
        acc[2].clamp(0.0, alpha),
        alpha,
    ]
    .map(|v| (v * 255.0).round() as u8)
}

#[test]
fn cubic_resamplers_match_2d_four_channel_oracle_and_feather_backdrop_edges() {
    assert!(CubicResampler::try_new(f32::NAN, 0.5).is_err());
    assert!(CubicResampler::try_new(0.0, f32::INFINITY).is_err());
    assert_eq!(ImageSampling::MITCHELL.reach(), 2.0);
    assert_eq!(ImageSampling::CATMULL_ROM.reach(), 2.0);
    assert_eq!(ImageSampling::B_SPLINE.reach(), 2.0);

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // Asymmetric 2D 8x8 pattern varying along BOTH x and y across R, G, and B so
    // transposing axes, reversing tap order, or dropping a channel fails immediately.
    let (src_w, src_h) = (8_u32, 8_u32);
    let mut src_data = Vec::with_capacity((src_w * src_h * 4) as usize);
    for y in 0..src_h {
        for x in 0..src_w {
            let r = if x == 4 && y == 3 {
                230_u8
            } else if x == 4 {
                180_u8
            } else {
                40_u8
            };
            let g = if y == 5 { 210_u8 } else { 50_u8 };
            let b = ((x * 23 + y * 17 + 35) % 190 + 30) as u8;
            src_data.extend_from_slice(&[r, g, b, 255]);
        }
    }
    let src_img = Image::from_rgba8(src_w, src_h, src_data.clone());

    // Render onto a transparent surface (`render_layer_tree` clears transparent;
    // `render_scene` clears white, so use `BlendMode::Src` background clear or check over white
    // where interior `alpha == 255` makes premultiplied RGBA identical to `render_scene`).
    let render_with_sampling = |sampling: ImageSampling| -> Vec<u8> {
        let mut builder = SceneBuilder::new();
        builder.push_image_filter(ImageFilter::Transform {
            transform: ImageTransform::try_scale_about(Point::ORIGIN, 4.0, 4.0)
                .expect("valid 4x scale"),
            sampling,
        });
        let mut canvas = Canvas::new();
        canvas.draw_image(
            src_img.clone(),
            Rect::from_xywh(0.0, 0.0, f64::from(src_w), f64::from(src_h)),
            None,
        );
        builder.add_picture(canvas.finish());
        builder.pop();
        renderer
            .render_scene(&builder.build(), (32, 32))
            .expect("render resampled scene")
    };

    let catmull_bytes = render_with_sampling(ImageSampling::CATMULL_ROM);
    let mitchell_bytes = render_with_sampling(ImageSampling::MITCHELL);
    let bspline_bytes = render_with_sampling(ImageSampling::B_SPLINE);
    let linear_bytes = render_with_sampling(ImageSampling::Linear);

    for out_y in 8..24_u32 {
        for out_x in 8..24_u32 {
            let src_x = (out_x as f32 + 0.5) * 0.25;
            let src_y = (out_y as f32 + 0.5) * 0.25;
            for (label, got_buf, resampler) in [
                ("Catmull-Rom", &catmull_bytes, CubicResampler::CATMULL_ROM),
                ("Mitchell", &mitchell_bytes, CubicResampler::MITCHELL),
                ("B-spline", &bspline_bytes, CubicResampler::B_SPLINE),
            ] {
                let expected = cpu_bicubic_sample_zero_border(
                    &src_data,
                    src_w as i32,
                    src_h as i32,
                    src_x,
                    src_y,
                    resampler,
                );
                let got = pixel_at(got_buf, 32, out_x, out_y);
                for ch in 0..4 {
                    assert!(
                        got[ch].abs_diff(expected[ch]) <= 2,
                        "{label} channel {ch} mismatch at ({out_x},{out_y}): got={got:?}, expected={expected:?}"
                    );
                }
            }
        }
    }

    // Ordering at the 2D impulse `(x=4, y=3)` -> `(18, 14)`: Catmull-Rom > Mitchell > B-spline.
    let peak_catmull = pixel_at(&catmull_bytes, 32, 18, 14)[0];
    let peak_mitchell = pixel_at(&mitchell_bytes, 32, 18, 14)[0];
    let peak_bspline = pixel_at(&bspline_bytes, 32, 18, 14)[0];
    assert!(
        peak_catmull > peak_mitchell + 8 && peak_mitchell > peak_bspline + 8,
        "expected Catmull-Rom ({peak_catmull}) > Mitchell ({peak_mitchell}) > B-spline ({peak_bspline})"
    );

    // Catmull-Rom negative lobe undershoots baseline while B-spline never undershoots.
    let min_catmull_g = (8..24_u32)
        .map(|y| pixel_at(&catmull_bytes, 32, 10, y)[1])
        .min()
        .unwrap();
    let min_bspline_g = (8..24_u32)
        .map(|y| pixel_at(&bspline_bytes, 32, 10, y)[1])
        .min()
        .unwrap();
    let min_linear_g = (8..24_u32)
        .map(|y| pixel_at(&linear_bytes, 32, 10, y)[1])
        .min()
        .unwrap();
    assert!(
        min_catmull_g < 47 && min_bspline_g >= 49 && min_linear_g >= 49,
        "vertical Catmull-Rom negative lobe ({min_catmull_g}) must undershoot B-spline ({min_bspline_g}) and linear ({min_linear_g})"
    );

    // Direct `Rgba16Float` readback over transparent clear (no 8-bit target saturation,
    // no opaque backdrop) pins both `clamp(acc.a, 0.0, 1.0)` and `clamp(acc.rgb, 0.0, alpha)`.
    {
        let domain = std::sync::Arc::clone(renderer.context().domain());
        let device = std::sync::Arc::clone(domain.device());
        let queue = std::sync::Arc::clone(domain.queue());
        let mut resources = crate::resources::GpuResources::new(domain);
        let filter_samplers = crate::filters::pass::FilterSamplers::new(&device);
        let pipeline = crate::filters::resample::ResamplePipeline::new(
            crate::device::pipeline_device::PipelineSource::default().ahead(&device),
            wgpu::TextureFormat::Rgba16Float,
            &filter_samplers,
        );
        let src_tex =
            resources
                .layer_texture_pool_mut()
                .acquire(8, 8, wgpu::TextureFormat::Rgba16Float);
        let mut src_f16 = vec![0_u16; 8 * 8 * 4];
        for y in 0..8_usize {
            for x in 0..8_usize {
                let rgba = if y < 4 {
                    // Top band: transparent left (`x <= 1`), opaque white right (`x >= 2`).
                    // At `src_x = 2.75`, unclamped Catmull-Rom produces `alpha = 1.0703125 > 1.0`.
                    if x <= 1 {
                        [0.0, 0.0, 0.0, 0.0]
                    } else {
                        [1.0, 1.0, 1.0, 1.0]
                    }
                } else {
                    // Bottom band: premultiplied half-alpha green (`x <= 1`) next to 0.6-alpha red (`x >= 2`).
                    // At `src_x = 2.75`, unclamped Catmull-Rom produces `raw_alpha = 0.60703125`,
                    // `raw_red = 0.6421875 > raw_alpha`, and `raw_green = -0.03515625 < 0.0`.
                    if x <= 1 {
                        [0.0, 0.5, 0.0, 0.5]
                    } else {
                        [0.6, 0.0, 0.0, 0.6]
                    }
                };
                let base = (y * 8 + x) * 4;
                for ch in 0..4 {
                    src_f16[base + ch] = half_float::encode(rgba[ch]);
                }
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: src_tex.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&src_f16),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8 * 8),
                rows_per_image: Some(8),
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        // Map output pixel `(0, 0)` (center `(0.5, 0.5)`) -> `(2.75, 1.5)` (top band)
        // and output pixel `(0, 1)` (center `(0.5, 1.5)`) -> `(2.75, 5.5)` (bottom band).
        let map = glam::DAffine2::from_cols_array(&[1.0, 0.0, 0.0, 4.0, 2.25, -0.5]);
        let mut encoder =
            crate::device::encoder::FrameEncoder::new(&device, Some("f16 cubic clamp test"));
        let out_tex =
            resources
                .layer_texture_pool_mut()
                .acquire(2, 2, wgpu::TextureFormat::Rgba16Float);
        crate::filters::resample::apply_resample(
            &crate::filters::resample::ResamplePlan {
                map: glam::DMat3::from(map),
                filter: crate::filters::resample::ResampleFilter::Cubic(
                    CubicResampler::CATMULL_ROM,
                ),
                decal: Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
                source_size: (8, 8),
                size: (2, 2),
            },
            src_tex.view(),
            &crate::graph::PassTarget::pooled(&out_tex),
            &pipeline,
            resources.uniform_pool_mut(),
            &device,
            &mut encoder,
        );
        queue.submit(encoder.finish());
        let raw_out =
            crate::tests::support::readback_texels(&device, &queue, out_tex.texture(), 2, 2, 8);
        let read_f16_px = |px: usize, py: usize| -> [f32; 4] {
            let off = (py * 2 + px) * 8;
            std::array::from_fn(|c| {
                let lo = raw_out[off + c * 2];
                let hi = raw_out[off + c * 2 + 1];
                half_float::decode(u16::from_le_bytes([lo, hi]))
            })
        };
        let top_ring = read_f16_px(0, 0);
        assert!(
            (top_ring[3] - 1.0).abs() <= 2e-3,
            "FP16 Catmull-Rom alpha overshoot (unclamped ~1.0703) must clamp to 1.0: {top_ring:?}"
        );
        let bot_ring = read_f16_px(0, 1);
        assert!(
            (bot_ring[3] - 0.6070).abs() <= 4e-3
                && (bot_ring[0] - bot_ring[3]).abs() <= 4e-3
                && bot_ring[0] <= bot_ring[3] + 1e-4
                && bot_ring[1].abs() <= 1e-3,
            "premultiplied Catmull-Rom clamp must cap RGB<=alpha (~0.607, unclamped R~0.642) and G>=0 (unclamped ~-0.035): {bot_ring:?}"
        );
    }

    // `BackdropFilterLayer` cubic resampling preserves both interior peaks and the outer
    // `[1.0, 2.0)`-texel support band past the attachment edge (`pad_reach = 2`).
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::WHITE),
    );
    let mut tree = LayerTree::new(Layer::from(PictureLayer::new(bg.finish())));
    tree.push_child(
        tree.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::Transform {
                transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 5.9, 0.0)
                    .expect("valid shift"),
                sampling: ImageSampling::B_SPLINE,
            },
            BlendMode::Src,
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        )),
    );
    let bd_edge_bytes = renderer
        .render_layer_tree(&tree, (32, 32))
        .expect("render backdrop edge feather");
    // At output pixel `x = 5` (center `5.5`), `source_root.x = 5.5 - 5.9 = -0.4` and at
    // `x = 4` (center `4.5`), `source_root.x = 4.5 - 5.9 = -1.4` (`1.9 < 2.0` from texel 0
    // center `0.5`, inside the outer `[1..2]` cubic support ring!).
    // With `scale(1) + translate(5.2)`, at `x = 4` (`4.5 - 5.2 = -0.7`) and let's check `translate(5.6)`:
    // at `x = 4` (`4.5 - 5.6 = -1.1`), distance to texel 0 (`0.5`) is `1.6 < 2.0`, weight `(0.4)^3 / 6 = 0.0107` (~3/255).
    // Even clearer: `scale(8.0)` + `translate(16.0)` magnifies the `[-2.0, -1.0)` band across 8 output pixels!
    let mut tree_zoom = LayerTree::new(Layer::from(PictureLayer::new({
        let mut c = Canvas::new();
        c.draw_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            &Paint::fill(Color::WHITE),
        );
        c.finish()
    })));
    tree_zoom.push_child(
        tree_zoom.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::Transform {
                transform: ImageTransform::try_new(8.0, 0.0, 0.0, 8.0, 16.0, 0.0)
                    .expect("valid zoom+shift"),
                sampling: ImageSampling::B_SPLINE,
            },
            BlendMode::Src,
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        )),
    );
    let bd_zoom_bytes = renderer
        .render_layer_tree(&tree_zoom, (32, 32))
        .expect("render zoomed backdrop edge");
    // Output `x = 7` has center `7.5`, mapping to `(7.5 - 16.0) / 8.0 = -1.0625` (strictly in `[-2.0, -1.0)`!):
    // distance to texel `0` (`0.5`) is `1.5625`, B-spline weight is `(2 - 1.5625)^3 / 6 = 0.01395` -> alpha ≈ 4!
    let outer_ring_px = pixel_at(&bd_zoom_bytes, 32, 7, 16);
    assert!(
        (2..=10).contains(&outer_ring_px[3]),
        "backdrop cubic outer [1..2] texel ring must match zero-border B-spline tail (~4/255, rejecting 0 and 255): {outer_ring_px:?} (unzoomed={:?})",
        pixel_at(&bd_edge_bytes, 32, 5, 16)
    );
}

#[test]
fn distant_resample_translation_allocates_compact_stage_frames() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Source sits far beyond `max_texture_dimension_2d` (`-2 * max_dim`), translated
    // into `[0, 64]`: per-epoch stage frames keep both offscreens ~64x64 instead of
    // allocating a >2*max_dim union texture and failing with `RecordError::Limit`.
    let shift = f64::from(renderer.max_texture_dimension()) * 2.0;
    let mut builder = SceneBuilder::new();
    builder.push_image_filter(ImageFilter::Compose(vec![
        ImageFilter::Transform {
            transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, shift * 0.5, 0.0)
                .expect("half shift"),
            sampling: ImageSampling::CATMULL_ROM,
        },
        ImageFilter::Transform {
            transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, shift * 0.5, 0.0)
                .expect("half shift"),
            sampling: ImageSampling::CATMULL_ROM,
        },
    ]));
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(-shift + 8.0, 8.0, 48.0, 48.0),
        &Paint::fill(Color::rgb(220, 20, 60)),
    );
    builder.add_picture(canvas.finish());
    builder.pop();

    let bytes = renderer
        .render_scene(&builder.build(), (64, 64))
        .expect("distant resample translation must not fail frame recording");
    assert_eq!(pixel_at(&bytes, 64, 32, 32), [220, 20, 60, 255]);
    assert_eq!(pixel_at(&bytes, 64, 2, 2), [255, 255, 255, 255]);
}

#[test]
fn periodic_blur_without_transform_keeps_viewport_bounded_offscreen() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let domain = std::sync::Arc::clone(renderer.context().domain());
    // Viewport is `64x64`, while a `Repeat` blur wraps a banner wider than
    // `max_texture_dimension`: without a `Transform` pass, `FilterOp`'s offscreen remains
    // bounded by `required` (`<= 96` px wide) rather than growing to the full content width
    // (which would exceed `max_texture_dimension` and fail recording).
    let huge_w = f64::from(renderer.max_texture_dimension()) * 2.0;
    let mut builder = SceneBuilder::new();
    builder.push_image_filter(ImageFilter::Blur {
        sigma_x: FilterLength::new(4.0),
        sigma_y: FilterLength::new(4.0),
        tile_mode: TileMode::Repeat,
    });
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(-0.5 * huge_w, 0.0, huge_w, 64.0),
        &Paint::fill(Color::rgb(200, 40, 40)),
    );
    builder.add_picture(canvas.finish());
    builder.pop();
    let scene = builder.build();

    let mut painter = FramePainter::with_domain(domain, wgpu::TextureFormat::Rgba8Unorm, (64, 64));
    painter.begin_frame().expect("begin frame");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::recorder::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("periodic blur over wide banner must stay within viewport-bounded offscreen");
    }
    painter.finish_frame();
}

/// A layer that is moved and then blurred with its edges carried on (`TileMode::Clamp`) keeps its
/// colour past them, moved by whole pixels or by half of one: the blur's input is filled up to the
/// far edge of the moved layer, the pixel whose centre lies on that edge included.
///
/// Red-check: let `inside` of `resample.wgsl` leave the far edge out, and the row fades to half.
/// ```diff
/// src/shaders/effects/resample.wgsl
/// -    let inside = front && all(source >= u.decal.xy) && all(source <= u.decal.zw);
/// +    let inside = front && all(source >= u.decal.xy) && all(source < u.decal.zw);
/// ```
#[test]
fn a_clamped_blur_after_a_move_carries_on_the_edge_of_the_layer() {
    use flui_painting::paint::{FilterLength, TileMode};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let moves = [
        (ImageSampling::Nearest, 0.5),
        (ImageSampling::Linear, 0.0),
        (ImageSampling::Linear, 0.5),
    ];
    for (sampling, by) in moves {
        let mut builder = SceneBuilder::new();
        builder.push_image_filter(ImageFilter::Compose(vec![
            ImageFilter::Transform {
                transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, by, by)
                    .expect("a move by half a pixel"),
                sampling,
            },
            ImageFilter::Blur {
                sigma_x: FilterLength::new(1.0),
                sigma_y: FilterLength::new(1.0),
                tile_mode: TileMode::Clamp,
            },
        ]));
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
            &Paint::fill(Color::BLACK),
        );
        builder.add_picture(canvas.finish());
        builder.pop();
        let pixels = renderer
            .render_scene(&builder.build(), (24, 24))
            .expect("the blurred layer renders");
        let row: Vec<u8> = (0..24).map(|x| pixel_at(&pixels, 24, x, 8)[0]).collect();
        assert_eq!(row, [0; 24], "{sampling:?} moved by {by}");
    }
}

/// A layer moved by half a pixel and read without a filter draws as many columns and rows as it
/// has, within the target and where the target cuts it: the pixel whose centre lies on its far
/// edge shows what stands past it.
#[test]
fn an_unfiltered_move_by_half_a_pixel_draws_each_column_of_the_layer_once() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (left, size) in [(4.0, 8.0), (0.0, 8.0), (0.0, 24.0), (16.0, 8.0)] {
        for by in [0.5, -0.5] {
            let mut builder = SceneBuilder::new();
            builder.push_image_filter(ImageFilter::Transform {
                transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, by, by)
                    .expect("a move by half a pixel"),
                sampling: ImageSampling::Nearest,
            });
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(left, left, size, size),
                &Paint::fill(Color::BLACK),
            );
            builder.add_picture(canvas.finish());
            builder.pop();
            let pixels = renderer
                .render_scene(&builder.build(), (24, 24))
                .expect("the moved layer renders");
            let at = (left + size / 2.0) as u32;
            let shift = u32::from(by < 0.0);
            let drawn = (left as u32).saturating_sub(shift)..(left + size) as u32 - shift;
            for x in 0..24 {
                let ink = if drawn.contains(&x) { 0 } else { 255 };
                assert_eq!(
                    [
                        pixel_at(&pixels, 24, x, at)[0],
                        pixel_at(&pixels, 24, at, x)[0]
                    ],
                    [ink; 2],
                    "{size} wide at {left}, moved by {by}: column and row {x}"
                );
            }
        }
    }
}
