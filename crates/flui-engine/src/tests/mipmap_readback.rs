//! GPU readback tests for automatic trilinear mipmap generation under minification.

use flui_foundation::geometry::Rect;
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{FilterQuality, Image, ImageShader, Paint, Shader, TileMode},
    styling::Color,
};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn gpu_mipmap_pyramid_filters_minified_checkerboard_unlike_mip_zero() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 64x64 image of 4x4 black/white checker blocks shifted by 2 texels
    // (`(((x + 2) / 4) + ((y + 2) / 4)) % 2 == 0`):
    // - The 8x8 destination at `(4, 4)` lies on the device grid (ADR-0425 §4), so interior
    //   pixel `(5, 5)`'s fragment centre `(5.5, 5.5)` samples source coordinate
    //   `(5.5 - 4.0) × 8 = 12.0`, the centre of the `[10..14) x [10..14)` white block. Bilinear
    //   filtering on mip 0 samples 4 white texels and yields pure `[255, 255, 255, 255]`.
    // - At 8x minification (`64x64 -> 8x8`, mip level 3), each `8x8` source footprint holds
    //   4 texels of each parity along each axis and averages to `[128, 128, 128, 255]`.
    let mut checker_4x4 = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let v = if (((x + 2) / 4) + ((y + 2) / 4)).is_multiple_of(2) {
                255u8
            } else {
                0u8
            };
            checker_4x4.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let checker = Image::from_rgba8(64, 64, checker_4x4);

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 48.0, 16.0),
        &Paint::fill(Color::BLACK),
    );
    // 1. Control at `FilterQuality::Low`: mip 0 bilinear at the white block's centre reads pure white.
    canvas.draw_image_region(
        checker.clone(),
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
        None,
    );
    // 2. The same image's `draw_image_region` at `FilterQuality::High` reads ~128 grey.
    canvas.draw_image_region(
        checker.clone(),
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Rect::from_xywh(20.0, 4.0, 8.0, 8.0),
        Some(&Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::High)),
    );
    // 3. Mipmapped `Shader::Image` with `FilterQuality::High` at the identical alignment.
    let img_shader = ImageShader::from_image(checker, TileMode::Repeat, TileMode::Repeat)
        .with_filter_quality(FilterQuality::High)
        .with_transform([[0.125, 0.0, 36.25], [0.0, 0.125, 4.25], [0.0, 0.0, 1.0]]);
    canvas.draw_rect(
        Rect::from_xywh(36.25, 4.25, 8.0, 8.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::image(img_shader)),
    );
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (48, 16))
        .expect("render unmipmapped vs mipmapped checkerboards");

    let mip0_px = pixel_at(&bytes, 48, 5, 5);
    assert!(
        mip0_px[0] >= 250 && mip0_px[1] >= 250 && mip0_px[2] >= 250,
        "without mipmaps, 8x minified sample inside 4x4 white block aliases to white, got {mip0_px:?}"
    );

    for &(x, y) in &[(21u32, 5u32), (23, 7), (37, 5), (39, 7)] {
        let px = pixel_at(&bytes, 48, x, y);
        assert!(
            px[0].abs_diff(128) <= 8
                && px[1].abs_diff(128) <= 8
                && px[2].abs_diff(128) <= 8
                && px[3] == 255,
            "with mipmaps, 8x minified sample at ({x}, {y}) averages to ~128 grey on mip 3, got {px:?}"
        );
    }
}

#[test]
fn gpu_mipmap_pyramid_premultiplies_alpha_and_eliminates_dark_halos_at_transparent_edges() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 64x64 checkerboard of opaque pure white `[255, 255, 255, 255]` and transparent black `[0, 0, 0, 0]`.
    // Every 2x2 / 8x8 mip cell has 50% opaque white + 50% transparent coverage (`straight = [255, 255, 255, 128]`).
    // Drawn over a pure white `[255, 255, 255, 255]` backdrop, `1.0 * 0.5 + 1.0 * (1.0 - 0.5) == 1.0` (`[255, 255, 255, 255]`),
    // never a dark `[191, 191, 191, 255]` grey halo from straight-alpha box downsampling.
    let mut white_transparent = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64u32 {
        for x in 0..64u32 {
            if ((x + y) % 2) == 0 {
                white_transparent.extend_from_slice(&[255, 255, 255, 255]);
            } else {
                white_transparent.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    let mipmapped = Image::from_rgba8(64, 64, white_transparent);
    let chain = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::High);

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    // Left half: pure white backdrop; right half: pure black backdrop.
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::WHITE),
    );
    canvas.draw_rect(
        Rect::from_xywh(16.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::BLACK),
    );
    canvas.draw_image_region(
        mipmapped.clone(),
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
        Some(&chain),
    );
    // Also draw through `Shader::Image` (`FilterQuality::High`) over white at `(4..12, 4..12)` shifted to `(36..44, 4..12)`,
    // and draw a 50%-translucent red `[255, 0, 0, 128]` mipmapped image over black at `(52..60, 4..12)`.
    canvas.draw_rect(
        Rect::from_xywh(32.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::WHITE),
    );
    let img_shader = ImageShader::from_image(mipmapped.clone(), TileMode::Repeat, TileMode::Repeat)
        .with_filter_quality(FilterQuality::High)
        .with_transform([[0.125, 0.0, 36.0], [0.0, 0.125, 4.0], [0.0, 0.0, 1.0]]);
    canvas.draw_rect(
        Rect::from_xywh(36.0, 4.0, 8.0, 8.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::image(img_shader)),
    );
    canvas.draw_rect(
        Rect::from_xywh(48.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::BLACK),
    );
    let translucent_red = Image::from_rgba8(16, 16, [255u8, 0, 0, 128].repeat(16 * 16));
    canvas.draw_image_region(
        translucent_red,
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        Rect::from_xywh(49.0, 4.0, 6.0, 8.0),
        Some(&chain),
    );
    let opaque_green = Image::from_rgba8(16, 16, [0u8, 255, 0, 255].repeat(16 * 16));
    canvas.draw_image_region(
        opaque_green,
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        Rect::from_xywh(57.0, 4.0, 6.0, 8.0),
        Some(
            &Paint::fill(Color::rgba(255, 255, 255, 128)).with_filter_quality(FilterQuality::High),
        ),
    );
    canvas.draw_image_region(
        mipmapped,
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Rect::from_xywh(20.0, 4.0, 8.0, 8.0),
        Some(&chain),
    );
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (64, 16))
        .expect("render premultiplied mipmap over white and black");

    let over_white = pixel_at(&bytes, 64, 8, 8);
    assert!(
        over_white[0] >= 252
            && over_white[1] >= 252
            && over_white[2] >= 252
            && over_white[3] == 255,
        "50%-coverage white mipmap over white backdrop must stay pure white without dark straight-alpha halo, got {over_white:?}"
    );
    let shader_over_white = pixel_at(&bytes, 64, 40, 8);
    assert!(
        shader_over_white[0] >= 252
            && shader_over_white[1] >= 252
            && shader_over_white[2] >= 252
            && shader_over_white[3] == 255,
        "50%-coverage white mipmap via ImageShader over white backdrop must stay pure white without dark straight-alpha halo, got {shader_over_white:?}"
    );
    let red_over_black = pixel_at(&bytes, 64, 52, 8);
    assert!(
        red_over_black[0].abs_diff(128) <= 4 && red_over_black[1] == 0 && red_over_black[2] == 0,
        "50%-translucent red mipmapped image over black must composite to ~128 red (not unpremultiplied 255), got {red_over_black:?}"
    );
    let tinted_green_over_black = pixel_at(&bytes, 64, 60, 8);
    assert!(
        tinted_green_over_black[1].abs_diff(128) <= 4
            && tinted_green_over_black[0] == 0
            && tinted_green_over_black[2] == 0,
        "opaque green mipmapped image with 50%-alpha Paint tint over black must premultiply tint to ~128 green, got {tinted_green_over_black:?}"
    );
    let over_black = pixel_at(&bytes, 64, 24, 8);
    assert!(
        over_black[0].abs_diff(128) <= 6
            && over_black[1].abs_diff(128) <= 6
            && over_black[2].abs_diff(128) <= 6
            && over_black[3] == 255,
        "50%-coverage white mipmap over black backdrop must composite to ~128 grey, got {over_black:?}"
    );
}

#[test]
fn minified_white_cutout_adjacent_to_transparent_eliminates_dark_halos() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 32x32 cutout whose left half (`x < 16`) is opaque white `[255, 255, 255, 255]` and right
    // half (`x >= 16`) is transparent `[0, 0, 0, 0]`, so mip levels `0..=4` keep opaque white
    // texels directly adjacent to `pm.a == 0` straight-zero texels `[0, 0, 0, 0]`. Hardware
    // straight-alpha interpolation across that boundary yields `(0.5, 0.5)` -> premultiplied
    // `0.25`, leaving a `~191` grey fringe over a pure white `[255, 255, 255, 255]` backdrop.
    let mut cutout_rgba = Vec::with_capacity(32 * 32 * 4);
    for _y in 0..32_u32 {
        for x in 0..32_u32 {
            if x < 16 {
                cutout_rgba.extend_from_slice(&[255, 255, 255, 255]);
            } else {
                cutout_rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    let cutout = Image::from_rgba8(32, 32, cutout_rgba);

    for quality in [
        FilterQuality::Low,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
        let mut builder = SceneBuilder::new();
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 32.0),
            &Paint::fill(Color::WHITE),
        );
        // 2x minification shifted so fragment centres straddle the cutout edge, plus 11x11
        // fractional-LOD trilinear minification (`lod ~ 1.54` between mip 1 and mip 2).
        canvas.draw_image_region(
            cutout.clone(),
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            Rect::from_xywh(2.0, 4.0, 15.0, 16.0),
            Some(&paint),
        );
        canvas.draw_image_region(
            cutout.clone(),
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            Rect::from_xywh(20.0, 4.0, 11.0, 11.0),
            Some(&paint),
        );
        // Same cutout minified through `Shader::Image` at fractional LOD.
        let shader = ImageShader::from_image(cutout.clone(), TileMode::Clamp, TileMode::Clamp)
            .with_filter_quality(quality)
            .with_transform([
                [11.0 / 32.0, 0.0, 36.0],
                [0.0, 11.0 / 32.0, 4.0],
                [0.0, 0.0, 1.0],
            ]);
        canvas.draw_rect(
            Rect::from_xywh(36.0, 4.0, 11.0, 11.0),
            &Paint::fill(Color::WHITE).with_shader(Shader::image(shader)),
        );
        builder.add_picture(canvas.finish());

        let bytes = renderer
            .render_scene(&builder.build(), (64, 32))
            .expect("render white-over-transparent cutout over white backdrop");
        for (idx, px) in bytes.as_chunks::<4>().0.iter().enumerate() {
            assert!(
                px[0] >= 254 && px[1] >= 254 && px[2] >= 254 && px[3] == 255,
                "{quality:?}: pixel {idx} darkened to {px:?} at white-to-transparent cutout edge"
            );
        }
    }
}

/// Each texel of a generated level is the mean of the texels it covers in the one before, along
/// even sides, odd ones and a side of one texel, whatever the other side is. Texels past the
/// image weigh nothing, and one that covers nothing else repeats the image's last.
/// A level of a cut-out is the mean of its texels that are there.
///
/// Red-check: in `mipmap_downsample.wgsl` take the shares of an even side at
/// every size.
/// ```diff
/// src/shaders/effects/mipmap_downsample.wgsl
/// -    if (!is_even) {
/// +    if (false) {
/// ```
///
/// Red-check: leave the clamp by the image's end out of `reach`.
/// ```diff
/// src/shaders/effects/mipmap_downsample.wgsl
/// -    if (repeats > 0.0) {
/// +    if (false) {
/// ```
///
/// Red-check: clamp no `at` to the last texel held there.
/// ```diff
/// src/shaders/effects/mipmap_downsample.wgsl
/// -    let held = min(at, i32(ceil(next_end)) - 1);
/// +    let held = at;
/// ```
#[test]
fn a_generated_level_is_the_area_mean_of_the_one_before() {
    use std::num::NonZeroU8;

    use crate::{
        device::{encoder::FrameEncoder, pipeline_device::PipelineSource},
        resources::mipmap::{GpuMipmapGenerator, PendingMipmaps},
        tests::support::{readback_bytes, test_device_and_queue},
    };

    let (device, queue) = test_device_and_queue("Area Mean Levels");
    let generator = GpuMipmapGenerator::new(&device, PipelineSource::default());
    let cases = [
        // A texture of the image's own sides.
        ([1, 5], [1, 5]),
        ([3, 4], [3, 4]),
        ([5, 2], [5, 2]),
        ([7, 9], [7, 9]),
        ([33, 6], [33, 6]),
        // One in whole cells, by its size and the image's.
        ([16, 16], [1, 15]),
        ([32, 16], [17, 11]),
        ([48, 80], [35, 69]),
    ];
    // An image of eight bits is cut premultiplied.
    let ways = [(false, None), (true, None), (false, NonZeroU8::new(128))];
    for ((size @ [width, height], image), straight, cutoff) in cases
        .into_iter()
        .flat_map(|case| ways.map(|(straight, cutoff)| (case, straight, cutoff)))
    {
        let texel = |x: u32, y: u32| {
            let (x, y) = (x.min(image[0] - 1), y.min(image[1] - 1));
            ((x * 89 + y * 151 + x * y * 37) % 256) as u8
        };
        let texels: Vec<u8> = (0..width * height)
            .flat_map(|at| {
                let (x, y) = (at % width, at / width);
                let alpha = if straight || cutoff.is_some() {
                    texel(y, x).max(1)
                } else {
                    255
                };
                let red = if straight {
                    texel(x, y)
                } else {
                    texel(x, y).min(alpha)
                };
                [red, 0, 0, alpha]
            })
            .collect();
        let make = |[width, height]: [u32; 2], mip_level_count| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let levels = width.max(height).ilog2() + 1;
        let texture = make(size, levels);
        queue.write_texture(
            texture.as_image_copy(),
            &texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            texture.size(),
        );
        let mut encoder = FrameEncoder::new(&device, None);
        generator.encode(
            &device,
            &mut encoder,
            &PendingMipmaps {
                texture: texture.clone(),
                image,
                levels,
                straight,
                cutoff,
            },
        );
        queue.submit(encoder.finish());

        let sides = |level: u32| size.map(|side| (side >> level).max(1));
        let mut before = texels;
        for level in 1..levels {
            let ([from_width, from_height], [across, down]) = (sides(level - 1), sides(level));
            let copied = make([across, down], 1);
            let mut copy =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            #[expect(
                clippy::disallowed_methods,
                reason = "the test makes the levels itself, outside a frame whose copies are counted"
            )]
            copy.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    mip_level: level,
                    ..texture.as_image_copy()
                },
                copied.as_image_copy(),
                copied.size(),
            );
            queue.submit([copy.finish()]);
            let read = readback_bytes(&device, &queue, &copied, across, down);

            // The part of texel `from` that texel `at` of this level covers and the image holds,
            // along an axis whose image is `image` of `whole` texels at level zero.
            let shares = |at: u32, next: u32, side: u32, axis: usize| -> Vec<f64> {
                let step = f64::from(side) / f64::from(next);
                let end = f64::from(image[axis]) * f64::from(side) / f64::from(size[axis]);
                // A texel past the image repeats the last one that holds a part of it.
                let at = f64::from(at).min((end / step - 1e-9).floor());
                let (first, last) = (at * step, (at + 1.0) * step);
                let parts: Vec<f64> = (0..side)
                    .map(|from| {
                        let from = f64::from(from);
                        let covered = (last.min(from + 1.0) - first.max(from)).max(0.0);
                        covered * (end - from).clamp(0.0, 1.0)
                    })
                    .collect();
                let sum: f64 = parts.iter().sum();
                parts.iter().map(|part| part / sum).collect()
            };
            for at in 0..across * down {
                let (column, row) = (at % across, at / across);
                let along = shares(column, across, from_width, 0);
                let down = shares(row, down, from_height, 1);
                // Sums of the red multiplied by its alpha, and of the alpha.
                let (red, alpha) = before.as_chunks::<4>().0.iter().enumerate().fold(
                    (0.0, 0.0),
                    |(red, alpha), (from, texel)| {
                        let share =
                            along[from % from_width as usize] * down[from / from_width as usize];
                        let [r, a] = [texel[0], texel[3]].map(f64::from);
                        let (r, a) = match cutoff.filter(|_| level == 1) {
                            Some(cutoff) if texel[3] < cutoff.get() => (0.0, 0.0),
                            Some(_) => (r / a * 255.0, 255.0),
                            None if straight => (r * a / 255.0, a),
                            None => (r, a),
                        };
                        (red + share * r, alpha + share * a)
                    },
                );
                let red = if straight { red / alpha * 255.0 } else { red };
                let shown = &read[at as usize * 4..][..4];
                for (shown, mean) in [(shown[0], red), (shown[3], alpha)] {
                    assert!(
                        (f64::from(shown) - mean).abs() <= 1.0,
                        "{image:?} in {size:?}, straight {straight}, cutoff {cutoff:?}, level {level}, texel \
                         {column}, {row}: {shown}, not {mean:.2}"
                    );
                }
            }
            before = read;
        }
    }
}
