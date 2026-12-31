//! An image's range where it is sampled (ADR-0477 §2): an HDR image on a window
//! with no headroom keeps its hue, a gain map is weighted by the window's
//! headroom on every path an image is sampled through, channel by channel, and
//! the gain is applied to the straight colour, so opacity scales the rendition.
//! Each draw lands in an `Rgba16Float` target read back as extended sRGB encoding,
//! and the expected values are computed here from the image's own pixels and its
//! metadata.

use std::sync::Arc;

use flui_foundation::{
    geometry::{Offset, RRect, Rect},
    half_float,
};
use flui_painting::paint::{
    BlendMode, Clip, FilterQuality, FragmentProgram, GainMap, GainMapChannels, GainMapMetadata,
    GainMapPixels, Image, ImagePixels, ImageRange, ImageRepeat, ImageShader, ImageSlot, Paint,
    Shader, TileMode,
};
use flui_painting::styling::{Color, linear_to_srgb, srgb_to_linear};
use flui_painting::testing::{GainMapForm, gain_mapped_jpeg};

use crate::painter::FramePainter;

const SIZE: u32 = 16;

/// A `SIZE`-square `Rgba16Float` target and one painter that draws into it,
/// frame after frame.
struct Target {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    texture: wgpu::Texture,
    painter: FramePainter,
}

impl Target {
    /// A target on the test device, `None` where the host has no GPU.
    fn new() -> Option<Self> {
        crate::tests::support::try_test_device_and_queue("Image range readback").map(Self::on)
    }

    /// A target on `device`.
    fn on((device, queue): (Arc<wgpu::Device>, Arc<wgpu::Queue>)) -> Self {
        let format = wgpu::TextureFormat::Rgba16Float;
        let (texture, _view) = crate::tests::support::create_target(
            &device,
            "Image range target",
            SIZE,
            SIZE,
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            format,
            (SIZE, SIZE),
        );
        Self {
            device,
            queue,
            texture,
            painter,
        }
    }

    /// What `draw` paints over black in a frame whose images are sampled for
    /// `headroom`, read back as extended sRGB encoding, row by row.
    fn frame(&mut self, headroom: f32, draw: impl FnOnce(&mut FramePainter)) -> Vec<[f32; 4]> {
        self.painter.begin_frame().expect("the frame begins");
        self.painter.sample_images_for(headroom);
        draw(&mut self.painter);
        let mut encoder = crate::device::encoder::FrameEncoder::new(&self.device, None);
        self.painter
            .render_to_texture_with_load(
                &self.texture,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &mut encoder,
            )
            .expect("the image draws");
        self.painter
            .submit_encoder(encoder)
            .expect("the frame submits");
        self.painter.commit_frame();
        self.painter.finish_frame();
        let bytes = crate::tests::support::readback_texels(
            &self.device,
            &self.queue,
            &self.texture,
            SIZE,
            SIZE,
            8,
        );
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|texel| {
                std::array::from_fn(|channel| {
                    flui_foundation::half_float::decode(u16::from_le_bytes([
                        texel[channel * 2],
                        texel[channel * 2 + 1],
                    ]))
                })
            })
            .collect()
    }
}

/// What `draw` paints in one frame of a fresh [`Target`], sampled for `headroom`.
fn drawn_at(headroom: f32, draw: impl FnOnce(&mut FramePainter)) -> Option<Vec<[f32; 4]>> {
    Some(Target::new()?.frame(headroom, draw))
}

fn whole() -> Rect<f64> {
    Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE))
}

/// The texel at the target's centre.
fn centre(pixels: &[[f32; 4]]) -> [f32; 4] {
    pixels[(SIZE / 2 * SIZE + SIZE / 2) as usize]
}

/// `linear` (straight, linear light) as extended sRGB encoding in half floats.
fn hdr_image(linear: [f32; 3]) -> Image {
    let texel: Vec<u8> = linear
        .map(linear_to_srgb)
        .into_iter()
        .chain([1.0])
        .flat_map(|value| half_float::encode(value).to_le_bytes())
        .collect();
    Image::try_from_pixels(
        SIZE,
        SIZE,
        texel.repeat((SIZE * SIZE) as usize),
        ImagePixels::Rgba16Float,
    )
    .expect("finite half floats")
}

/// The hue, in degrees, of a linear colour.
fn hue([r, g, b]: [f32; 3]) -> f32 {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let degrees = if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    degrees.rem_euclid(360.0)
}

fn linear_rgb(texel: [f32; 4]) -> [f32; 3] {
    [texel[0], texel[1], texel[2]].map(srgb_to_linear)
}

/// An HDR texel twice as bright as SDR white leaves a window with no headroom
/// with no channel above `1.0` and its hue within 1° of the source's, drawn as
/// an image and through an image shader; on a window with headroom it is drawn
/// as it is, for the blit to map. The same texels as an SDR image are drawn as
/// they are at any headroom: the range, not the format, decides.
#[test]
fn an_hdr_image_keeps_its_hue_on_an_sdr_window() {
    let source = [2.0, 1.0, 0.5];
    let hdr = hdr_image(source)
        .try_with_range(ImageRange::Hdr)
        .expect("an HDR image has no map");
    let shader = Paint::fill(Color::WHITE).with_shader(Shader::image(ImageShader::from_image(
        hdr.clone(),
        TileMode::Clamp,
        TileMode::Clamp,
    )));
    for (what, drawn) in [
        (
            "an image",
            drawn_at(1.0, |painter| {
                painter.draw_image(&hdr, whole(), BlendMode::SrcOver);
            }),
        ),
        (
            "an image shader",
            drawn_at(1.0, |painter| painter.draw_rect(whole(), &shader)),
        ),
    ] {
        let Some(drawn) = drawn else {
            return;
        };
        let linear = linear_rgb(centre(&drawn));
        assert!(
            linear.iter().all(|&channel| channel <= 1.0 + 2e-3),
            "{what}: no channel above SDR white: {linear:?}"
        );
        assert!(
            (linear[0] - 1.0).abs() < 2e-3,
            "{what}: the brightest channel reaches white: {linear:?}"
        );
        assert!(
            (hue(linear) - hue(source)).abs() < 1.0,
            "{what}: hue {} against {}",
            hue(linear),
            hue(source)
        );
    }

    let Some(with_headroom) = drawn_at(4.0, |painter| {
        painter.draw_image(&hdr, whole(), BlendMode::SrcOver);
    }) else {
        return;
    };
    let linear = linear_rgb(centre(&with_headroom));
    assert!(
        (linear[0] - 2.0).abs() < 1e-2 && (linear[2] - 0.5).abs() < 5e-3,
        "with headroom the texel is drawn as it is: {linear:?}"
    );
    let sdr = hdr_image(source);
    let Some(as_sdr) = drawn_at(1.0, |painter| {
        painter.draw_image(&sdr, whole(), BlendMode::SrcOver);
    }) else {
        return;
    };
    let linear = linear_rgb(centre(&as_sdr));
    assert!(
        (linear[0] - 2.0).abs() < 1e-2,
        "an SDR image is drawn as it is: {linear:?}"
    );
}

/// A `width`x`height` HDR image whose texel in each column is the encoded grey of `columns`,
/// opaque but for a transparent bottom row where it is `walked`: one translucent texel leaves
/// the image to the shader's own weights (ADR-0501 §1).
fn hdr_columns(columns: &[[f32; 3]], height: u32, walked: bool) -> Image {
    let row = |alpha: f32| {
        columns
            .iter()
            .flat_map(move |&[red, green, blue]| [red, green, blue, alpha])
            .flat_map(|value| half_float::encode(value).to_le_bytes())
            .collect::<Vec<u8>>()
    };
    let last = if walked { 0.0 } else { 1.0 };
    let mut texels = row(1.0).repeat(height as usize - 1);
    texels.extend(row(last));
    Image::try_from_pixels(
        columns.len() as u32,
        height,
        texels,
        ImagePixels::Rgba16Float,
    )
    .expect("finite half floats")
    .try_with_range(ImageRange::Hdr)
    .expect("an HDR image has no map")
}

/// The cubic of `FilterQuality::High` hands a highlight to the image's range as bright as its
/// texels are, so an SDR window scales it with its hue and a window with headroom shows it;
/// beside a dark texel its overshoot stops at the brightest texel and at black.
///
/// Red-check: clamp to `unit_span()` or answer an unclamped `sum` from either `read_cubic`, or from
/// `bicubicImage` of `include/tiled_read.wgsl`.
/// ```diff
/// src/shaders/texture_sampled.wgsl
/// -    return clamp_to_span(sum, span);
/// +    return clamp_to_span(sum, unit_span());
/// ```
/// ```diff
/// src/shaders/texture_sampled.wgsl
/// -    return clamp_to_span(sum, span);
/// +    return sum;
/// ```
/// ```diff
/// src/shaders/texture_walked.wgsl
/// -    return clamp_to_span(sum, span);
/// +    return clamp_to_span(sum, unit_span());
/// ```
/// ```diff
/// src/shaders/texture_walked.wgsl
/// -    return clamp_to_span(sum, span);
/// +    return sum;
/// ```
/// ```diff
/// src/shaders/include/tiled_read.wgsl
/// -    return clamp_to_span(sum, span);
/// +    return clamp_to_span(sum, unit_span());
/// ```
/// ```diff
/// src/shaders/include/tiled_read.wgsl
/// -    return clamp_to_span(sum, span);
/// +    return sum;
/// ```
#[test]
fn the_cubic_keeps_a_highlight() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let source = [2.0, 1.0, 0.5];
    let bright = source.map(linear_to_srgb);
    let mut magnified = |image: &Image, headroom: f32, tiled: bool| {
        // The transparent row lies outside every kernel of the rows compared.
        let src = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
        let paint = quality(FilterQuality::High);
        target.frame(headroom, |painter| {
            if tiled {
                let shader =
                    ImageShader::from_image(image.clone(), TileMode::Clamp, TileMode::Clamp)
                        .with_filter_quality(FilterQuality::High)
                        .with_transform([[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 1.0]]);
                let paint = paint.clone().with_shader(Shader::image(shader));
                painter.draw_rect(whole(), &paint);
            } else {
                painter.draw_image_region(
                    image,
                    src,
                    whole(),
                    None,
                    ImageRepeat::NoRepeat,
                    None,
                    Some(&paint),
                );
            }
        })
    };
    for (walked, tiled) in [(false, false), (true, false), (false, true), (true, true)] {
        let flat = hdr_columns(&[bright; 8], 16, walked);
        let on_sdr = linear_rgb(centre(&magnified(&flat, 1.0, tiled)));
        assert!(
            (on_sdr[0] - 1.0).abs() < 5e-3 && (hue(on_sdr) - hue(source)).abs() < 1.0,
            "walked {walked}, tiled {tiled}: hue {} against {} in {on_sdr:?}",
            hue(on_sdr),
            hue(source)
        );
        let on_hdr = linear_rgb(centre(&magnified(&flat, 4.0, tiled)));
        assert!(
            on_hdr
                .iter()
                .zip(source)
                .all(|(drawn, expected)| (drawn - expected).abs() < 1e-2),
            "walked {walked}, tiled {tiled}: {on_hdr:?} against {source:?}"
        );

        let dark = [0.0; 3];
        let step = hdr_columns(
            &[dark, dark, dark, dark, bright, bright, bright, bright],
            16,
            walked,
        );
        let row = magnified(&step, 4.0, tiled)[(8 * SIZE) as usize..][..SIZE as usize].to_vec();
        let red = row.iter().map(|texel| texel[0]);
        let least = red.clone().fold(f32::INFINITY, f32::min);
        let largest = red.fold(f32::NEG_INFINITY, f32::max);
        assert!(
            least.abs() < 1e-3 && (largest - bright[0]).abs() < 2e-3,
            "walked {walked}, tiled {tiled}: {least}..={largest} against 0..={}",
            bright[0]
        );
    }
}

/// The cubic of a transform filter and of a fragment program's image keeps a colour past SDR
/// white and one outside sRGB as they are, and its overshoot beside a dark texel stops at the
/// furthest colour it weighed or at the ends of `0..=1`, as the cubic of an image draw does.
///
/// Red-check: clamp to `unit_span()` in `effects/resample.wgsl` or in `bicubicImage` of
/// `include/tiled_read.wgsl`.
/// ```diff
/// src/shaders/effects/resample.wgsl
/// -        return clamp_to_span(acc, span);
/// +        return clamp_to_span(acc, unit_span());
/// ```
/// ```diff
/// src/shaders/include/tiled_read.wgsl
/// -    return clamp_to_span(sum, span);
/// +    return clamp_to_span(sum, unit_span());
/// ```
#[test]
fn the_cubic_of_a_filter_and_of_a_program_keeps_an_extended_colour() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let texels = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
    let half = crate::record::command_ir::ImageFilterPass::Resample {
        map: glam::DAffine2::from_scale(glam::DVec2::splat(0.5)),
        filter: crate::record::resample::ResampleFilter::Cubic(
            flui_painting::paint::CubicResampler::MITCHELL,
        ),
    };
    let program = FragmentProgram::try_new(
        "shows_its_image",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return flui_image(0u, uv);
        }",
        0,
    )
    .expect("the program is valid");

    let dark = [0.0; 3];
    let bright = [1.5, 1.0, -0.25];
    let columns = [dark, dark, dark, dark, bright, bright, bright, bright];
    let image = Image::try_from_pixels(
        8,
        8,
        (0..8)
            .flat_map(|_| columns)
            .flat_map(|[red, green, blue]| [red, green, blue, 1.0])
            .flat_map(|value| half_float::encode(value).to_le_bytes())
            .collect::<Vec<u8>>(),
        ImagePixels::Rgba16Float,
    )
    .expect("finite half floats");
    let filtered = target.frame(4.0, |painter| {
        painter.save_layer_with_image_filter(crate::record::command_ir::ImageFilterSpec::Chain(
            vec![half].into(),
        ));
        painter.draw_image(&image, texels, BlendMode::SrcOver);
        painter.restore_layer();
    });
    let shader = program
        .shader()
        .try_image(
            ImageSlot::SLOT_0,
            ImageShader::from_image(image, TileMode::Clamp, TileMode::Clamp)
                .with_filter_quality(FilterQuality::High),
        )
        .expect("slot 0");
    let programmed = target.frame(4.0, |painter| {
        let paint = Paint::fill(Color::WHITE).with_shader(Shader::fragment(shader));
        painter.draw_rect(whole(), &paint);
    });

    for (route, drawn) in [("a filter", filtered), ("a program", programmed)] {
        let row = &drawn[(8 * SIZE) as usize..][..SIZE as usize];
        let last = row[13];
        for (channel, expected) in bright.into_iter().enumerate() {
            assert!(
                (last[channel] - expected).abs() < 2e-3,
                "{route}: {last:?} against {bright:?}"
            );
            let (least, most) = (expected.min(0.0), expected.max(1.0));
            for (x, texel) in row.iter().enumerate() {
                assert!(
                    (least - 2e-3..=most + 2e-3).contains(&texel[channel]),
                    "{route}, column {x}: {texel:?} past {bright:?}"
                );
            }
        }
    }
}

/// The cubic's alpha stays within `0..=1` on a float target, which clamps no output: white
/// that fades out over grey is nowhere brighter than white or darker than the grey.
///
/// Red-check: leave `sum.a` unclamped in `clamp_to_span` of `cubic.wgsl`.
/// ```diff
/// src/shaders/cubic.wgsl
/// -    let alpha = clamp(sum.a, 0.0, 1.0);
/// +    let alpha = sum.a;
/// ```
#[test]
fn the_cubic_clamps_its_alpha_on_a_float_target() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let row: Vec<u8> = [0, 0, 0, 0, 255, 255, 255, 255]
        .into_iter()
        .flat_map(|alpha| [255, 255, 255, alpha])
        .collect();
    let bytes = row.repeat(8);
    let grey = Paint::fill(Color::rgb(128, 128, 128));
    for (route, image) in [
        ("sampled", Image::from_rgba8(8, 8, bytes.clone())),
        (
            "walked",
            crate::tests::support::half_float_image(8, 8, &bytes),
        ),
    ] {
        let drawn = target.frame(4.0, |painter| {
            painter.draw_rect(whole(), &grey);
            painter.draw_image_region(
                &image,
                Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
                whole(),
                None,
                ImageRepeat::NoRepeat,
                None,
                Some(&quality(FilterQuality::High)),
            );
        });
        for (pixel, texel) in drawn.iter().enumerate() {
            assert!(
                (128.0 / 255.0 - 1e-3..=1.0 + 1e-3).contains(&texel[0]),
                "{route}, pixel {pixel}: {texel:?}"
            );
        }
    }
}

/// An HDR colour is scaled for a window with no headroom after it is interpolated, as the
/// presentation blit scales it for a window with one: halfway from black to a texel of 3.0 the
/// colour is 1.5, and so white (ADR-0501 §4).
///
/// Red-check: pass each texel through `image_rendition` before it is weighed, and the pixel is
/// half of white.
/// ```diff
/// src/shaders/texture_walked.wgsl
/// -    return vec4<f32>(straight.rgb * straight.a, straight.a);
/// +    let premul = vec4<f32>(straight.rgb * straight.a, straight.a);
/// +    return image_shown(image_range(), premul, vec4<f32>(0.0), 0.0, 1.0);
/// ```
#[test]
fn an_hdr_colour_is_scaled_after_it_is_interpolated() {
    let Some(mut target) = Target::new() else {
        return;
    };
    for walked in [false, true] {
        // Eight pixels a texel: the last pixel of the first one is 7/16 of the way to the next.
        let edge = hdr_columns(&[[0.0; 3], [3.0; 3]], 4, walked);
        let src = Rect::from_xywh(0.0, 0.0, 2.0, 2.0);
        for (headroom, expected) in [
            (1.0, [1.0, 1.0]),
            (4.0, [3.0 * 7.0 / 16.0, 3.0 * 9.0 / 16.0]),
        ] {
            let drawn = target.frame(headroom, |painter| {
                painter.draw_image_region(
                    &edge,
                    src,
                    whole(),
                    None,
                    ImageRepeat::NoRepeat,
                    None,
                    Some(&quality(FilterQuality::Low)),
                );
            });
            let row = &drawn[(2 * SIZE) as usize..];
            for (pixel, expected) in [(7, expected[0]), (8, expected[1])] {
                assert!(
                    (row[pixel][0] - expected).abs() < 1e-2,
                    "walked {walked}, headroom {headroom}, pixel {pixel}: {} against {expected}",
                    row[pixel][0]
                );
            }
        }
    }
}

/// The rendition of `base` (encoded) at weight `weight` through `metadata`, for
/// a map whose samples are `samples`, a channel each, as linear light.
fn rendition(
    base: [u8; 3],
    samples: [f32; 3],
    metadata: &GainMapMetadata,
    weight: f32,
) -> [f32; 3] {
    rendition_of_linear(
        base.map(|code| srgb_to_linear(f32::from(code) / 255.0)),
        samples,
        metadata,
        weight,
    )
}

/// [`rendition`] of a base given as linear light.
fn rendition_of_linear(
    linear: [f32; 3],
    samples: [f32; 3],
    metadata: &GainMapMetadata,
    weight: f32,
) -> [f32; 3] {
    std::array::from_fn(|channel| {
        let linear = linear[channel];
        let shaped = samples[channel].powf(1.0 / metadata.gamma[channel]);
        let log_gain = metadata.gain_min[channel]
            + (metadata.gain_max[channel] - metadata.gain_min[channel]) * shaped;
        (linear + metadata.offset_base[channel]) * (weight * log_gain).exp2()
            - metadata.offset_alternate[channel]
    })
}

/// An Ultra HDR JPEG and an ISO 21496-1 JPEG with a one-channel map, decoded,
/// are drawn at headroom 1, 2 and 4, their alternate's: at 1 the base within
/// 1/255, at 2 and 4 the rendition at `W = 1/2` and `1` within 1% of the
/// metadata's formula over the decoded base and map. The map is read through
/// the image shader alike.
#[test]
fn a_gain_map_is_weighted_by_the_headroom() {
    let base = Image::solid_color(SIZE, SIZE, Color::rgba(100, 150, 200, 255));
    let map = GainMapPixels::try_new(SIZE / 2, SIZE / 2, GainMapChannels::One, vec![180; 64])
        .expect("a whole map");
    let metadata = GainMapMetadata::new(0.0, 2.0)
        .gain_min([0.0; 3])
        .gain_max([2.0; 3])
        .gamma([1.5; 3])
        .offsets([1.0 / 64.0; 3], [1.0 / 64.0; 3]);
    for form in [GainMapForm::UltraHdr, GainMapForm::Iso21496] {
        let image = Image::decode(&gain_mapped_jpeg(&base, &map, &metadata, form))
            .expect("a gain-mapped JPEG decodes");
        let ImageRange::GainMapped(kept) = image.range() else {
            panic!(
                "{form:?}: the decode keeps the map, not {:?}",
                image.range()
            );
        };
        let pixels = image
            .content()
            .pixel_bytes()
            .expect("a decoded JPEG holds pixels");
        let decoded_base: [u8; 3] = std::array::from_fn(|channel| {
            pixels[((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize + channel]
        });
        let sample =
            f32::from(kept.pixels().data()[(SIZE / 4 * SIZE / 2 + SIZE / 4) as usize]) / 255.0;
        let kept_metadata = *kept.metadata();
        let shader = Paint::fill(Color::WHITE).with_shader(Shader::image(ImageShader::from_image(
            image.clone(),
            TileMode::Clamp,
            TileMode::Clamp,
        )));

        for (headroom, weight) in [(1.0, 0.0), (2.0, 0.5), (4.0, 1.0)] {
            let expected = rendition(decoded_base, [sample; 3], &kept_metadata, weight);
            for (what, drawn) in [
                (
                    "an image",
                    drawn_at(headroom, |painter| {
                        painter.draw_image(&image, whole(), BlendMode::SrcOver);
                    }),
                ),
                (
                    "an image shader",
                    drawn_at(headroom, |painter| painter.draw_rect(whole(), &shader)),
                ),
            ] {
                let Some(drawn) = drawn else {
                    return;
                };
                let texel = centre(&drawn);
                if weight == 0.0 {
                    for channel in 0..3 {
                        let code = texel[channel] * 255.0;
                        assert!(
                            (code - f32::from(decoded_base[channel])).abs() <= 1.0,
                            "{form:?}, {what}, h = 1: the base, {texel:?} against {decoded_base:?}"
                        );
                    }
                    continue;
                }
                let linear = linear_rgb(texel);
                for channel in 0..3 {
                    assert!(
                        (linear[channel] - expected[channel]).abs() <= 0.01 * expected[channel],
                        "{form:?}, {what}, h = {headroom}: {linear:?} against {expected:?}"
                    );
                }
            }
        }
    }
}

/// A gain-mapped image whose texels are half transparent, over black, draws at
/// headroom 4 as half the opaque image within 1%: the gain is applied to the
/// straight colour before its alpha, where applying it to the premultiplied
/// colour would scale the offsets by the alpha.
#[test]
fn a_translucent_gain_mapped_image_blends_scene_referred() {
    let gain_mapped = |alpha: u8| {
        let map = GainMapPixels::try_new(SIZE, SIZE, GainMapChannels::One, vec![255; 256])
            .expect("a whole map");
        let metadata = GainMapMetadata::new(0.0, 2.0)
            .gain_max([2.0; 3])
            .offsets([0.25; 3], [0.0; 3]);
        Image::solid_color(SIZE, SIZE, Color::rgba(90, 120, 160, alpha))
            .try_with_range(ImageRange::GainMapped(
                GainMap::try_new(map, metadata).expect("metadata in range"),
            ))
            .expect("the map fits its base")
    };
    let draw = |image: Image| {
        drawn_at(4.0, move |painter| {
            painter.draw_image(&image, whole(), BlendMode::SrcOver);
        })
    };
    let (Some(opaque), Some(translucent)) = (draw(gain_mapped(255)), draw(gain_mapped(128))) else {
        return;
    };
    let (opaque, translucent) = (centre(&opaque), centre(&translucent));
    let alpha = 128.0 / 255.0;
    for channel in 0..3 {
        let expected = opaque[channel] * alpha;
        assert!(
            (translucent[channel] - expected).abs() <= 0.01 * expected,
            "{translucent:?} against {alpha} of {opaque:?}"
        );
    }
    assert!(opaque[0] > 1.0, "the rendition leaves SDR: {opaque:?}");
}

/// The base colour of the per-channel images below.
/// A named way to draw a frame's image.
type DrawPath<'a> = (&'a str, &'a dyn Fn(&mut FramePainter));

const BASE: [u8; 3] = [100, 150, 200];

/// The map sample of each channel of the per-channel images below.
const SAMPLES: [u8; 3] = [64, 160, 240];

/// Metadata whose every field differs by channel, with offsets that differ
/// between base and alternate, between headrooms `base` and `alternate`.
fn per_channel_metadata(base: f32, alternate: f32) -> GainMapMetadata {
    GainMapMetadata::new(base, alternate)
        .gain_min([-0.5, 0.0, 0.25])
        .gain_max([1.0, 2.0, 1.5])
        .gamma([1.0, 1.5, 2.0])
        .offsets([1.0 / 64.0, 0.05, 0.1], [0.02, 0.0, 1.0 / 32.0])
}

/// A `side`-square image of `BASE` whose half-size map holds `SAMPLES`, a
/// channel each.
fn per_channel_image(side: u32, metadata: GainMapMetadata) -> Image {
    let half = side / 2;
    let texel = [SAMPLES[0], SAMPLES[1], SAMPLES[2], 255];
    let map = GainMapPixels::try_new(
        half,
        half,
        GainMapChannels::Three,
        texel.repeat((half * half) as usize),
    )
    .expect("a sample a pixel");
    Image::solid_color(side, side, Color::rgba(BASE[0], BASE[1], BASE[2], 255))
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(map, metadata).expect("metadata in range"),
        ))
        .expect("the map fits its base")
}

/// ISO 21496-1's weight of `metadata` at `headroom`.
fn weight_at(metadata: &GainMapMetadata, headroom: f32) -> f32 {
    ((headroom.log2() - metadata.headroom_base)
        / (metadata.headroom_alternate - metadata.headroom_base))
        .clamp(0.0, 1.0)
}

/// What a texel of a gain-mapped image of linear `base` reads as at
/// `headroom`: the base where the weight is zero, else the rendition.
fn expected_at(base: [f32; 3], metadata: &GainMapMetadata, headroom: f32) -> [f32; 3] {
    let weight = weight_at(metadata, headroom);
    if weight == 0.0 {
        return base;
    }
    rendition_of_linear(
        base,
        SAMPLES.map(|sample| f32::from(sample) / 255.0),
        metadata,
        weight,
    )
}

/// Whether the centre of `drawn` reads `expected` (linear) within 1%.
fn assert_centre(what: &str, drawn: &[[f32; 4]], expected: [f32; 3]) {
    let linear = linear_rgb(centre(drawn));
    for channel in 0..3 {
        assert!(
            (linear[channel] - expected[channel]).abs() <= 0.01 * expected[channel].abs() + 1e-3,
            "{what}: {linear:?} against {expected:?}"
        );
    }
}

/// A paint of `quality`.
fn quality(quality: FilterQuality) -> Paint {
    let mut paint = Paint::fill(Color::WHITE);
    paint.filter_quality = quality;
    paint
}

/// A gain map whose gains, gamma and offsets differ by channel, read from a
/// colour map, is applied channel by channel on every path an image is
/// sampled through: bilinear, nearest, minified through the taps and through
/// the hardware sampler, an image shader under rotation, a rounded clip, a
/// translucent layer and a blend that reads what is under it. Headrooms below, between and above
/// the two of the metadata cover the clamp of the weight at both ends, with
/// the headrooms in either order.
#[test]
fn a_per_channel_gain_map_reads_alike_on_every_sampling_path() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let base = BASE.map(|code| srgb_to_linear(f32::from(code) / 255.0));
    let whole_region = |side: u32| Rect::from_xywh(0.0, 0.0, f64::from(side), f64::from(side));
    for metadata in [
        per_channel_metadata(0.5, 2.0),
        per_channel_metadata(2.0, 0.5),
    ] {
        let image = per_channel_image(SIZE, metadata);
        let large = per_channel_image(4 * SIZE, metadata);
        let shader = Paint::fill(Color::WHITE).with_shader(Shader::image(ImageShader::from_image(
            image.clone(),
            TileMode::Repeat,
            TileMode::Repeat,
        )));
        let layer_alpha = 128;
        let paths: [DrawPath<'_>; 8] = [
            ("bilinear", &|painter| {
                painter.draw_image(&image, whole(), BlendMode::SrcOver);
            }),
            ("nearest", &|painter| {
                painter.draw_image_region(
                    &image,
                    whole_region(SIZE),
                    whole(),
                    None,
                    ImageRepeat::NoRepeat,
                    None,
                    Some(&quality(FilterQuality::None)),
                );
            }),
            ("minified through the taps", &|painter| {
                painter.draw_image(&large, whole(), BlendMode::SrcOver);
            }),
            ("minified through the sampler", &|painter| {
                painter.draw_image_region(
                    &large,
                    whole_region(4 * SIZE),
                    whole(),
                    None,
                    ImageRepeat::NoRepeat,
                    None,
                    Some(&quality(FilterQuality::High)),
                );
            }),
            ("a rotated image shader", &|painter| {
                let half = f64::from(SIZE) / 2.0;
                painter.save();
                painter.translate(Offset::new(half, half));
                painter.rotate(0.5);
                painter.translate(Offset::new(-half, -half));
                let side = f64::from(SIZE);
                painter.draw_rect(
                    Rect::from_xywh(-side, -side, 3.0 * side, 3.0 * side),
                    &shader,
                );
                painter.restore();
            }),
            ("a rounded clip", &|painter| {
                painter.save();
                painter.clip_rrect(
                    RRect::from_rect_circular(Rect::from_xywh(2.5, 2.5, 11.0, 11.0), 3.0),
                    Clip::AntiAlias,
                );
                painter.draw_image(&image, whole(), BlendMode::SrcOver);
                painter.restore();
            }),
            ("a translucent layer", &|painter| {
                painter.save_layer(None, &Paint::fill(Color::WHITE).with_alpha(layer_alpha));
                painter.draw_image(&image, whole(), BlendMode::SrcOver);
                painter.restore_layer();
            }),
            ("a lighten blend over black", &|painter| {
                painter.draw_image(&image, whole(), BlendMode::Lighten);
            }),
        ];
        for headroom in [1.0, 2.0, 16.0] {
            let expected = expected_at(base, &metadata, headroom);
            for (what, draw) in &paths {
                let drawn = target.frame(headroom, draw);
                let expected = if *what == "a translucent layer" {
                    // The layer blends its encoded texels over black at its alpha.
                    let alpha = f32::from(layer_alpha) / 255.0;
                    expected.map(|linear| srgb_to_linear(linear_to_srgb(linear) * alpha))
                } else if *what == "a lighten blend over black" {
                    // What reads the page mixes colours of the unit range (`blend_math.wgsl`).
                    expected.map(|linear| linear.min(1.0))
                } else {
                    expected
                };
                assert_centre(
                    &format!("{what}, {metadata:?}, h = {headroom}"),
                    &drawn,
                    expected,
                );
            }
        }
    }
}

/// A gain map over an HDR base (`Rgba16Float`, above SDR white) applies its gain
/// to the base's own linear light: a base past `1.0` is not clamped first.
#[test]
fn a_gain_map_over_an_hdr_base_gains_its_linear_light() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let base = [1.5, 0.6, 0.3];
    let metadata = per_channel_metadata(0.5, 2.0);
    let texel = [SAMPLES[0], SAMPLES[1], SAMPLES[2], 255];
    let half = SIZE / 2;
    let map = GainMapPixels::try_new(
        half,
        half,
        GainMapChannels::Three,
        texel.repeat((half * half) as usize),
    )
    .expect("a sample a pixel");
    let image = hdr_image(base)
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(map, metadata).expect("metadata in range"),
        ))
        .expect("the map fits its base");
    for headroom in [1.0, 2.0, 4.0] {
        let drawn = target.frame(headroom, |painter| {
            painter.draw_image(&image, whole(), BlendMode::SrcOver);
        });
        assert_centre(
            &format!("h = {headroom}"),
            &drawn,
            expected_at(base, &metadata, headroom),
        );
    }
}

/// One painter samples each frame for that frame's headroom, unclipped and in a
/// layer alike: a bind group made for one headroom is not served to the next.
#[test]
fn one_painter_samples_each_frame_for_its_own_headroom() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let base = BASE.map(|code| srgb_to_linear(f32::from(code) / 255.0));
    let metadata = per_channel_metadata(0.0, 2.0);
    let image = per_channel_image(SIZE, metadata);
    for headroom in [2.0, 4.0, 1.0, 2.0, 4.0] {
        let expected = expected_at(base, &metadata, headroom);
        let unclipped = target.frame(headroom, |painter| {
            painter.draw_image(&image, whole(), BlendMode::SrcOver);
        });
        assert_centre(&format!("unclipped, h = {headroom}"), &unclipped, expected);
        let layered = target.frame(headroom, |painter| {
            painter.save_layer(None, &Paint::fill(Color::WHITE).with_alpha(254));
            painter.draw_image(&image, whole(), BlendMode::SrcOver);
            painter.restore_layer();
        });
        let alpha = 254.0 / 255.0;
        assert_centre(
            &format!("in a layer, h = {headroom}"),
            &layered,
            expected.map(|linear| srgb_to_linear(linear_to_srgb(linear) * alpha)),
        );
    }
}

/// A device that binds two uniform buffers a shader stage, the floor the
/// range's texture and the headroom's flat varying are shaped for, draws a
/// gain-mapped image, itself and as the image of a shader.
#[test]
fn a_ranged_image_draws_on_a_device_with_two_fragment_uniforms() {
    let limits = wgpu::Limits {
        max_uniform_buffers_per_shader_stage: 2,
        ..wgpu::Limits::default()
    };
    let Some(device) =
        crate::tests::support::try_test_device_with_limits("Two fragment uniforms", limits)
    else {
        return;
    };
    let mut target = Target::on(device);
    let base = BASE.map(|code| srgb_to_linear(f32::from(code) / 255.0));
    let metadata = per_channel_metadata(0.0, 2.0);
    let image = per_channel_image(SIZE, metadata);
    let expected = expected_at(base, &metadata, 4.0);
    let as_image = target.frame(4.0, |painter| {
        painter.draw_image(&image, whole(), BlendMode::SrcOver);
    });
    assert_centre("an image", &as_image, expected);
    let shader = Paint::fill(Color::WHITE).with_shader(Shader::image(ImageShader::from_image(
        image.clone(),
        TileMode::Clamp,
        TileMode::Clamp,
    )));
    let as_shader = target.frame(4.0, |painter| painter.draw_rect(whole(), &shader));
    assert_centre("an image shader", &as_shader, expected);
}

/// 3D PBR mesh materials (`base_color_texture`) and `CardScene3d` projective
/// cards (opaque and WBOIT translucent) read an `Image`'s range through
/// `image_sample` at the frame's headroom, while `normal_texture` and
/// `metallic_roughness_texture` stay linear data textures, and a still
/// `Scene3d` kept in `SceneImageCache` misses when headroom changes.
///
/// Red-check: drop `image_sample` from `scene3d/pbr.wgsl` or `scene3d/projective_card.wgsl`, or
/// omit the headroom from `SceneImageKey::of`, and the matching assertion fails.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let raw_tex = image_sample(premul_base, in.uv, mat_sampler, scene_u.headroom.x);
/// +    let raw_tex = premul_base;
/// ```
/// ```diff
/// src/shaders/scene3d/projective_card.wgsl
/// -    return image_sample(premul, uv, card_sampler, params.z) * params.x;
/// +    return premul * params.x;
/// ```
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        let effective = if samples_headroom { headroom } else { 1.0 };
/// +        let effective = 1.0_f32;
/// ```
#[test]
fn scene3d_materials_and_projective_cards_weight_gain_maps_and_scale_hdr() {
    use flui_foundation::geometry::Matrix4;
    use flui_painting::{
        SpatialPlacement,
        scene3d::{
            Camera3d, Card3d, CardScene3d, DirectionalLight3d, EnvironmentLight3d, Mesh3d,
            MeshInstance3d, PbrMaterial, Scene3d,
        },
    };

    let Some(mut target) = Target::new() else {
        return;
    };
    let rect = whole();
    let side_f = f64::from(SIZE);

    // 1. Projective `CardScene3d` (opaque and translucent WBOIT): Ultra HDR JPEG,
    //    per-channel 3-channel gain map, and scene-referred `ImageRange::Hdr`.
    let base_sdr = Image::solid_color(SIZE, SIZE, Color::rgba(100, 150, 200, 255));
    let map_1ch = GainMapPixels::try_new(SIZE / 2, SIZE / 2, GainMapChannels::One, vec![180; 64])
        .expect("a whole map");
    let ultra_meta = GainMapMetadata::new(0.0, 2.0)
        .gain_min([0.0; 3])
        .gain_max([2.0; 3])
        .gamma([1.5; 3])
        .offsets([1.0 / 64.0; 3], [1.0 / 64.0; 3]);
    let ultra_jpeg = Image::decode(&gain_mapped_jpeg(
        &base_sdr,
        &map_1ch,
        &ultra_meta,
        GainMapForm::UltraHdr,
    ))
    .expect("Ultra HDR JPEG decodes");
    let ImageRange::GainMapped(kept_ultra) = ultra_jpeg.range() else {
        panic!("Ultra HDR JPEG keeps its map");
    };
    let ultra_pixels = ultra_jpeg
        .content()
        .pixel_bytes()
        .expect("decoded JPEG pixels");
    let ultra_base: [u8; 3] =
        std::array::from_fn(|ch| ultra_pixels[((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize + ch]);
    let ultra_sample =
        f32::from(kept_ultra.pixels().data()[(SIZE / 4 * SIZE / 2 + SIZE / 4) as usize]) / 255.0;
    let ultra_kept_meta = *kept_ultra.metadata();

    let draw_card = |target: &mut Target, headroom: f32, image: &Image, opacity: f32| {
        let card =
            Card3d::from_image(image.clone(), side_f, side_f, Matrix4::IDENTITY).opacity(opacity);
        let group = CardScene3d::new().with_wboit(opacity < 1.0).with_card(card);
        let placement = SpatialPlacement::CardScene3d(Arc::new(group));
        target.frame(headroom, |painter| {
            crate::painter::scene3d::record_spatial_draw(painter, rect, &placement, |_, _| {});
        })
    };

    for (headroom, weight) in [(1.0_f32, 0.0_f32), (2.0, 0.5), (4.0, 1.0)] {
        let expected = rendition(ultra_base, [ultra_sample; 3], &ultra_kept_meta, weight);
        let opaque = draw_card(&mut target, headroom, &ultra_jpeg, 1.0);
        if weight == 0.0 {
            let texel = centre(&opaque);
            for ch in 0..3 {
                assert!(
                    (texel[ch] * 255.0 - f32::from(ultra_base[ch])).abs() <= 1.0,
                    "CardScene3d Ultra HDR h = 1: {texel:?} vs {ultra_base:?}"
                );
            }
        } else {
            assert_centre(
                &format!("CardScene3d Ultra HDR, h = {headroom}"),
                &opaque,
                expected,
            );
        }

        let half = draw_card(&mut target, headroom, &ultra_jpeg, 0.5);
        let (opaque_px, half_px) = (centre(&opaque), centre(&half));
        for ch in 0..3 {
            let want = opaque_px[ch] * 0.5;
            assert!(
                (half_px[ch] - want).abs() <= 0.02 * want.abs() + 2e-3,
                "CardScene3d WBOIT 50% opacity at h = {headroom}: {half_px:?} vs half of {opaque_px:?}"
            );
        }
    }
    assert!(
        centre(&draw_card(&mut target, 4.0, &ultra_jpeg, 1.0))[2] > 1.0,
        "CardScene3d Ultra HDR leaves SDR at h = 4"
    );

    let per_ch_meta = per_channel_metadata(0.0, 2.0);
    let per_ch_img = per_channel_image(SIZE, per_ch_meta);
    let base_lin = BASE.map(|c| srgb_to_linear(f32::from(c) / 255.0));
    for headroom in [1.0, 2.0, 4.0] {
        let drawn = draw_card(&mut target, headroom, &per_ch_img, 1.0);
        assert_centre(
            &format!("CardScene3d per-channel gain map, h = {headroom}"),
            &drawn,
            expected_at(base_lin, &per_ch_meta, headroom),
        );
    }

    let hdr_source = [2.0_f32, 1.0, 0.5];
    let hdr_img = hdr_image(hdr_source)
        .try_with_range(ImageRange::Hdr)
        .expect("HDR range");
    let card_sdr = linear_rgb(centre(&draw_card(&mut target, 1.0, &hdr_img, 1.0)));
    assert!(
        (card_sdr[0] - 1.0).abs() < 5e-3 && (hue(card_sdr) - hue(hdr_source)).abs() < 1.0,
        "CardScene3d Hdr at h = 1 preserves hue and caps at 1.0: {card_sdr:?}"
    );
    let card_hdr = linear_rgb(centre(&draw_card(&mut target, 4.0, &hdr_img, 1.0)));
    assert!(
        (card_hdr[0] - 2.0).abs() < 2e-2 && (card_hdr[2] - 0.5).abs() < 1e-2,
        "CardScene3d Hdr at h = 4 preserves scene-referred values: {card_hdr:?}"
    );

    // Wide-gamut BT.2020 red in extended sRGB (`[1.261, -0.388, -0.165]`):
    // translucent WBOIT `CardScene3d` preserves negative G and B channels.
    let bt2020_red_srgb = [1.261_f32, -0.388, -0.165];
    let bt2020_red_texel: Vec<u8> = bt2020_red_srgb
        .into_iter()
        .chain([1.0])
        .flat_map(|v| half_float::encode(v).to_le_bytes())
        .collect();
    let bt2020_red_img = Image::try_from_pixels(
        SIZE,
        SIZE,
        bt2020_red_texel.repeat((SIZE * SIZE) as usize),
        ImagePixels::Rgba16Float,
    )
    .expect("finite wide-gamut half floats")
    .try_with_range(ImageRange::Hdr)
    .expect("HDR range");
    let card_wide_wboit = centre(&draw_card(&mut target, 4.0, &bt2020_red_img, 0.5));
    assert!(
        card_wide_wboit[1] < -0.15 && card_wide_wboit[2] < -0.05,
        "CardScene3d WBOIT preserves negative wide-gamut channels: {card_wide_wboit:?}"
    );
    for ch in 0..3 {
        let want = bt2020_red_srgb[ch] * 0.5;
        assert!(
            (card_wide_wboit[ch] - want).abs() <= 0.02 * want.abs() + 2e-3,
            "CardScene3d WBOIT BT.2020 red ch {ch}: {card_wide_wboit:?} vs half of {bt2020_red_srgb:?}"
        );
    }

    // 2. 3D PBR mesh material (`Scene3d`): dielectric quad facing +Z under an
    //    angled directional light so diffuse radiance is strictly proportional
    //    to `base_linear` once the black-albedo specular lobe is subtracted.
    let camera =
        Camera3d::orthographic([0.0, 0.0, 2.0], [0.0, 0.0, 0.0], 0.5).with_clip_planes(0.1, 10.0);
    let build_mesh_scene = |material: PbrMaterial| {
        Scene3d::new(camera)
            .with_msaa_samples(1)
            .with_environment(EnvironmentLight3d::new([0.0; 3], [0.0; 3], 0.0))
            .with_lights(vec![DirectionalLight3d::new(
                [0.0, -0.6, -1.0],
                [1.0, 1.0, 1.0],
                4.5,
            )])
            .with_instance(MeshInstance3d::new(
                Mesh3d::quad(2.0, 2.0),
                material,
                Matrix4::IDENTITY,
            ))
    };
    let draw_mesh = |target: &mut Target, headroom: f32, scene: &Arc<Scene3d>| {
        let placement = SpatialPlacement::Scene3d(Arc::clone(scene));
        target.frame(headroom, |painter| {
            crate::painter::scene3d::record_spatial_draw(painter, rect, &placement, |_, _| {});
        })
    };

    let black_scene = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::BLACK, 0.6).metallic(0.0),
    ));
    let white_scene = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::WHITE, 0.6).metallic(0.0),
    ));
    let specular = linear_rgb(centre(&draw_mesh(&mut target, 4.0, &black_scene)));
    let white_total = linear_rgb(centre(&draw_mesh(&mut target, 4.0, &white_scene)));
    let diffuse_scale: [f32; 3] = std::array::from_fn(|ch| white_total[ch] - specular[ch]);
    assert!(
        diffuse_scale.iter().all(|&d| d > 0.8),
        "directional light produces strong diffuse scale: {diffuse_scale:?}"
    );

    let ultra_mesh_scene = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::WHITE, 0.6)
            .metallic(0.0)
            .base_color_image(ultra_jpeg.clone()),
    ));
    for (headroom, weight) in [(1.0_f32, 0.0_f32), (2.0, 0.5), (4.0, 1.0)] {
        let want_albedo = if weight == 0.0 {
            ultra_base.map(|c| srgb_to_linear(f32::from(c) / 255.0))
        } else {
            rendition(ultra_base, [ultra_sample; 3], &ultra_kept_meta, weight)
        };
        let drawn = linear_rgb(centre(&draw_mesh(&mut target, headroom, &ultra_mesh_scene)));
        for ch in 0..3 {
            let got_diffuse = drawn[ch] - specular[ch];
            let want_diffuse = diffuse_scale[ch] * want_albedo[ch];
            assert!(
                (got_diffuse - want_diffuse).abs() <= 0.02 * want_diffuse.abs() + 2e-3,
                "Scene3d Ultra HDR h = {headroom} ch {ch}: diffuse {got_diffuse} vs {want_diffuse} (total {drawn:?})"
            );
        }
    }
    let mesh_at_four = linear_rgb(centre(&draw_mesh(&mut target, 4.0, &ultra_mesh_scene)));
    assert!(
        mesh_at_four[2] > 1.5,
        "Scene3d Ultra HDR radiance exceeds 1.0 on Rgba16Float at h = 4: {mesh_at_four:?}"
    );

    // Translucent `Scene3d` PBR mesh (`pbr.wgsl::fs_wboit` + `wboit_resolve.wgsl`):
    // 50% opacity Ultra HDR scales with headroom and matches half the opaque encoded colour.
    let translucent_ultra_mesh = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::rgba(255, 255, 255, 128), 0.6)
            .metallic(0.0)
            .base_color_image(ultra_jpeg.clone()),
    ));
    let alpha_half = 128.0_f32 / 255.0;
    for headroom in [1.0_f32, 4.0] {
        let opaque_px = centre(&draw_mesh(&mut target, headroom, &ultra_mesh_scene));
        let trans_px = centre(&draw_mesh(&mut target, headroom, &translucent_ultra_mesh));
        for ch in 0..3 {
            let want = opaque_px[ch] * alpha_half;
            assert!(
                (trans_px[ch] - want).abs() <= 0.02 * want.abs() + 2e-3,
                "Scene3d WBOIT Ultra HDR h = {headroom} ch {ch}: {trans_px:?} vs {alpha_half} * {opaque_px:?}"
            );
        }
    }

    // Wide-gamut BT.2020 red `ImageRange::Hdr` on opaque and WBOIT translucent
    // `Scene3d` PBR meshes: negative G and B channels survive unclipped on `Rgba16Float`.
    let wide_opaque_mesh = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::WHITE, 1.0)
            .metallic(0.0)
            .base_color_image(bt2020_red_img.clone()),
    ));
    let wide_opaque_px = centre(&draw_mesh(&mut target, 4.0, &wide_opaque_mesh));
    assert!(
        wide_opaque_px[0] > 1.0 && wide_opaque_px[1] < -0.1 && wide_opaque_px[2] < -0.01,
        "Scene3d opaque PBR preserves negative wide-gamut channels on Rgba16Float: {wide_opaque_px:?}"
    );
    let wide_wboit_mesh = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::rgba(255, 255, 255, 128), 1.0)
            .metallic(0.0)
            .base_color_image(bt2020_red_img),
    ));
    let wide_wboit_px = centre(&draw_mesh(&mut target, 4.0, &wide_wboit_mesh));
    assert!(
        wide_wboit_px[1] < -0.05 && wide_wboit_px[2] < -0.005,
        "Scene3d WBOIT PBR preserves negative wide-gamut channels on Rgba16Float: {wide_wboit_px:?}"
    );
    for ch in 0..3 {
        let want = wide_opaque_px[ch] * alpha_half;
        assert!(
            (wide_wboit_px[ch] - want).abs() <= 0.02 * want.abs() + 2e-3,
            "Scene3d WBOIT BT.2020 red ch {ch}: {wide_wboit_px:?} vs {alpha_half} * {wide_opaque_px:?}"
        );
    }

    // Admit `ultra_mesh_scene` into `SceneImageCache` at h = 1 (two consecutive
    // renders, then a third that hits the kept image), and verify switching to
    // an unseen headroom (h = 3) misses the h = 1 entry and renders the h = 3
    // gain-mapped radiance.
    let before_passes = target
        .painter
        .replay_resources()
        .scene3d()
        .passes_prepared();
    let _f1 = draw_mesh(&mut target, 1.0, &ultra_mesh_scene);
    let _f2 = draw_mesh(&mut target, 1.0, &ultra_mesh_scene);
    let after_admit = target
        .painter
        .replay_resources()
        .scene3d()
        .passes_prepared();
    let kept_at_one = linear_rgb(centre(&draw_mesh(&mut target, 1.0, &ultra_mesh_scene)));
    let after_hit = target
        .painter
        .replay_resources()
        .scene3d()
        .passes_prepared();
    assert!(
        after_admit > before_passes,
        "first two renders run 3D passes"
    );
    assert_eq!(
        after_hit, after_admit,
        "third render at h = 1 hits kept image"
    );
    let rerendered_at_three = linear_rgb(centre(&draw_mesh(&mut target, 3.0, &ultra_mesh_scene)));
    assert!(
        target
            .painter
            .replay_resources()
            .scene3d()
            .passes_prepared()
            > after_hit,
        "changing headroom misses the h = 1 kept image and renders again"
    );
    assert!(
        rerendered_at_three[2] > kept_at_one[2] * 2.0,
        "h = 3 render shows gained highlights, not stale h = 1 image: {rerendered_at_three:?} vs {kept_at_one:?}"
    );

    // `ImageRange::Hdr` on a 3D mesh: hue-preserved scale at h = 1, full linear at h = 4.
    let hdr_mesh_scene = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::WHITE, 0.6)
            .metallic(0.0)
            .base_color_image(hdr_img),
    ));
    let mesh_hdr_1 = linear_rgb(centre(&draw_mesh(&mut target, 1.0, &hdr_mesh_scene)));
    let mesh_hdr_4 = linear_rgb(centre(&draw_mesh(&mut target, 4.0, &hdr_mesh_scene)));
    let diff_1: [f32; 3] =
        std::array::from_fn(|ch| (mesh_hdr_1[ch] - specular[ch]) / diffuse_scale[ch]);
    let diff_4: [f32; 3] =
        std::array::from_fn(|ch| (mesh_hdr_4[ch] - specular[ch]) / diffuse_scale[ch]);
    assert!(
        (diff_1[0] - 1.0).abs() < 2e-2 && (hue(diff_1) - hue(hdr_source)).abs() < 1.5,
        "Scene3d Hdr at h = 1 scales albedo peak to 1.0 and preserves hue: {diff_1:?}"
    );
    assert!(
        (diff_4[0] - 2.0).abs() < 3e-2 && (diff_4[2] - 0.5).abs() < 2e-2,
        "Scene3d Hdr at h = 4 preserves scene-referred albedo: {diff_4:?}"
    );

    // 3. Normal and metallic-roughness maps remain linear data textures even if
    //    their `Image` carries a gain map.
    let huge_gain = GainMap::try_new(
        GainMapPixels::try_new(
            SIZE,
            SIZE,
            GainMapChannels::One,
            vec![255; (SIZE * SIZE) as usize],
        )
        .expect("map"),
        GainMapMetadata::new(0.0, 2.0).gain_max([4.0; 3]),
    )
    .expect("metadata");
    let flat_normal_sdr = Image::solid_color(SIZE, SIZE, Color::rgba(128, 128, 255, 255));
    let flat_normal_gained = flat_normal_sdr
        .clone()
        .try_with_range(ImageRange::GainMapped(huge_gain.clone()))
        .expect("ranged normal");
    let mr_sdr = Image::solid_color(SIZE, SIZE, Color::rgba(0, 153, 0, 255));
    let mr_gained = mr_sdr
        .clone()
        .try_with_range(ImageRange::GainMapped(huge_gain))
        .expect("ranged mr");
    let data_control = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::WHITE, 1.0)
            .normal_map(flat_normal_sdr)
            .metallic_roughness_map(mr_sdr),
    ));
    let data_gained = Arc::new(build_mesh_scene(
        PbrMaterial::from_color(Color::WHITE, 1.0)
            .normal_map(flat_normal_gained)
            .metallic_roughness_map(mr_gained),
    ));
    let control_px = linear_rgb(centre(&draw_mesh(&mut target, 4.0, &data_control)));
    let gained_px = linear_rgb(centre(&draw_mesh(&mut target, 4.0, &data_gained)));
    for ch in 0..3 {
        assert!(
            (control_px[ch] - gained_px[ch]).abs() < 5e-3,
            "normal and metallic-roughness data textures ignore ImageRange at h = 4: {gained_px:?} vs {control_px:?}"
        );
    }
}

/// Measures GPU fragment pass time at 1920x1080 (`Rgba16Float`, `headroom = 4.0`,
/// `W = 1.0`) for a plain SDR image against a one-channel and a three-channel
/// gain-mapped Ultra HDR image, through `GpuTimestamps` (`GpuFrameTime` on the
/// 2D image pass and `GpuPassTime` on `CardScene3d`'s opaque pass).
#[test]
fn gain_mapped_vs_plain_image_sampling_gpu_time_at_1080p() {
    use flui_foundation::{FrameEpoch, geometry::Matrix4};
    use flui_painting::{
        SpatialPlacement,
        scene3d::{Card3d, CardScene3d},
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let adapter_info = renderer.context().adapter_info();
    let is_cpu = adapter_info.device_type == wgpu::DeviceType::Cpu;
    let (w, h, warmup, samples_count) = if is_cpu {
        (128_u32, 128_u32, 1_usize, 3_usize)
    } else {
        (1920_u32, 1080_u32, 8_usize, 25_usize)
    };
    let domain = Arc::clone(renderer.context().domain());
    let device = domain.device();
    let queue = domain.queue();
    if device.limits().max_texture_dimension_2d < w {
        return;
    }
    let Some(mut ring) = crate::device::timestamps::GpuTimestamps::try_new(device, queue) else {
        eprintln!(
            "skipping GPU timestamp measurement: {} ({:?}) lacks TIMESTAMP_QUERY",
            adapter_info.name, adapter_info.backend
        );
        return;
    };

    let mut base_bytes = vec![0_u8; (w * h * 4) as usize];
    for (idx, px) in base_bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = (idx as u32) % w;
        let y = (idx as u32) / w;
        *px = [
            ((x * 13 + y * 7) & 0xFF) as u8,
            ((x * 5 + y * 11) & 0xFF) as u8,
            ((x * 17 + y * 3) & 0xFF) as u8,
            255,
        ];
    }
    let plain = Image::try_from_pixels(w, h, base_bytes, ImagePixels::Rgba8).expect("SDR image");

    let (mw, mh) = (w / 2, h / 2);
    let metadata = per_channel_metadata(0.0, 2.0);
    let mut map_1ch_bytes = vec![0_u8; (mw * mh) as usize];
    for (i, b) in map_1ch_bytes.iter_mut().enumerate() {
        *b = ((i * 29 + 17) & 0xFF) as u8;
    }
    let gain_1ch = plain
        .clone()
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(
                GainMapPixels::try_new(mw, mh, GainMapChannels::One, map_1ch_bytes)
                    .expect("1ch map"),
                metadata,
            )
            .expect("valid metadata"),
        ))
        .expect("1ch gain-mapped image");

    let mut map_3ch_bytes = vec![0_u8; (mw * mh * 4) as usize];
    for (i, px) in map_3ch_bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *px = [
            ((i * 19 + 3) & 0xFF) as u8,
            ((i * 31 + 11) & 0xFF) as u8,
            ((i * 43 + 23) & 0xFF) as u8,
            255,
        ];
    }
    let gain_3ch = plain
        .clone()
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(
                GainMapPixels::try_new(mw, mh, GainMapChannels::Three, map_3ch_bytes)
                    .expect("3ch map"),
                metadata,
            )
            .expect("valid metadata"),
        ))
        .expect("3ch gain-mapped image");

    let format = wgpu::TextureFormat::Rgba16Float;
    let (_target_tex, target_view) = crate::tests::support::create_target(
        device,
        "Image Range Timing Target",
        w,
        h,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let mut painter = FramePainter::with_domain(Arc::clone(&domain), format, (w, h));
    let dst = Rect::from_xywh(0.0, 0.0, f64::from(w), f64::from(h));
    let mut epoch = FrameEpoch::ZERO;

    let nearest_paint = quality(FilterQuality::None);
    let mut run_2d = |image: &Image, one_tap: bool| -> std::time::Duration {
        epoch = epoch.next();
        painter.begin_frame().expect("begin frame");
        painter.sample_images_for(4.0);
        if one_tap {
            painter.draw_image_region(
                image,
                dst,
                dst,
                None,
                ImageRepeat::NoRepeat,
                None,
                Some(&nearest_paint),
            );
        } else {
            painter.draw_image(image, dst, BlendMode::SrcOver);
        }
        let mut encoder = crate::device::encoder::FrameEncoder::new(device, None);
        let timed = ring
            .begin(&mut encoder, epoch)
            .expect("timestamp ring entry available after synchronous poll");
        painter
            .render_to_view_with_load(
                &target_view,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &mut encoder,
            )
            .expect("encode draw");
        ring.end(&mut encoder, timed);
        let sub = painter.submit_encoder(encoder).expect("submit draw");
        ring.submitted(timed);
        painter.finish_frame();
        device
            .poll(wgpu::PollType::Wait {
                submission_index: sub,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .expect("poll draw");
        ring.collect();
        let frame_time = ring.take().expect("GPU frame timestamp collected");
        assert_eq!(frame_time.epoch, epoch);
        frame_time.gpu
    };

    for _ in 0..warmup {
        let _ = run_2d(&plain, true);
        let _ = run_2d(&gain_1ch, true);
        let _ = run_2d(&gain_3ch, true);
        let _ = run_2d(&plain, false);
        let _ = run_2d(&gain_1ch, false);
        let _ = run_2d(&gain_3ch, false);
    }

    let mut plain_2d_1tap = Vec::with_capacity(samples_count);
    let mut gain1_2d_1tap = Vec::with_capacity(samples_count);
    let mut gain3_2d_1tap = Vec::with_capacity(samples_count);
    let mut plain_2d = Vec::with_capacity(samples_count);
    let mut gain1_2d = Vec::with_capacity(samples_count);
    let mut gain3_2d = Vec::with_capacity(samples_count);
    for _ in 0..samples_count {
        plain_2d_1tap.push(run_2d(&plain, true));
        gain1_2d_1tap.push(run_2d(&gain_1ch, true));
        gain3_2d_1tap.push(run_2d(&gain_3ch, true));
        plain_2d.push(run_2d(&plain, false));
        gain1_2d.push(run_2d(&gain_1ch, false));
        gain3_2d.push(run_2d(&gain_3ch, false));
    }

    // Also measure `CardScene3d` projective card pass time directly via `GpuPassTime`.
    ring.arm_pass_scopes(true);
    let card_placement = |img: &Image| {
        let card = Card3d::from_image(img.clone(), f64::from(w), f64::from(h), Matrix4::IDENTITY);
        SpatialPlacement::CardScene3d(Arc::new(CardScene3d::new().with_card(card)))
    };
    let plain_card = card_placement(&plain);
    let gain3_card = card_placement(&gain_3ch);
    let mut run_card_pass = |placement: &SpatialPlacement| -> std::time::Duration {
        epoch = epoch.next();
        painter.begin_frame().expect("begin card frame");
        painter.sample_images_for(4.0);
        crate::painter::scene3d::record_spatial_draw(&mut painter, dst, placement, |_, _| {});
        let mut encoder = crate::device::encoder::FrameEncoder::new(device, None);
        let timed = ring.begin(&mut encoder, epoch).expect("ring entry");
        painter
            .render_to_view_with_load(
                &target_view,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &mut encoder,
            )
            .expect("encode card draw");
        ring.end(&mut encoder, timed);
        let sub = painter.submit_encoder(encoder).expect("submit card draw");
        ring.submitted(timed);
        painter.finish_frame();
        device
            .poll(wgpu::PollType::Wait {
                submission_index: sub,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .expect("poll card draw");
        ring.collect();
        let _ = ring.take();
        let passes = ring.take_pass_times().expect("the pass is read").passes;
        passes
            .into_iter()
            .find(|p| p.label == "CardScene3d Opaque Depth Pass")
            .expect("CardScene3d Opaque Depth Pass timed")
            .spent()
    };

    for _ in 0..warmup {
        let _ = run_card_pass(&plain_card);
        let _ = run_card_pass(&gain3_card);
    }
    let mut plain_card_times = Vec::with_capacity(samples_count);
    let mut gain3_card_times = Vec::with_capacity(samples_count);
    for _ in 0..samples_count {
        plain_card_times.push(run_card_pass(&plain_card));
        gain3_card_times.push(run_card_pass(&gain3_card));
    }

    let median_us = |samples: &mut [std::time::Duration]| -> f64 {
        samples.sort_unstable();
        for s in samples.iter() {
            assert!(
                *s > std::time::Duration::ZERO && *s < std::time::Duration::from_secs(5),
                "non-zero bounded GPU duration: {s:?}"
            );
        }
        samples[samples.len() / 2].as_nanos() as f64 / 1_000.0
    };

    let plain_1tap_us = median_us(&mut plain_2d_1tap);
    let gain1_1tap_us = median_us(&mut gain1_2d_1tap);
    let gain3_1tap_us = median_us(&mut gain3_2d_1tap);
    let plain_2d_us = median_us(&mut plain_2d);
    let gain1_2d_us = median_us(&mut gain1_2d);
    let gain3_2d_us = median_us(&mut gain3_2d);
    let plain_card_us = median_us(&mut plain_card_times);
    let gain3_card_us = median_us(&mut gain3_card_times);

    eprintln!(
        "{w}x{h} Rgba16Float h=4.0 GPU sampling medians on {} ({:?}) over {samples_count} frames (after {warmup} warmup): \
         2D 1-tap plain SDR = {plain_1tap_us:.2} us, 1ch gain-map = {gain1_1tap_us:.2} us ({:+.2} us), 3ch gain-map = {gain3_1tap_us:.2} us ({:+.2} us); \
         2D 4-tap bilinear plain SDR = {plain_2d_us:.2} us, 1ch gain-map = {gain1_2d_us:.2} us ({:+.2} us), 3ch gain-map = {gain3_2d_us:.2} us ({:+.2} us); \
         CardScene3d pass plain SDR = {plain_card_us:.2} us, 3ch gain-map = {gain3_card_us:.2} us ({:+.2} us)",
        adapter_info.name,
        adapter_info.backend,
        gain1_1tap_us - plain_1tap_us,
        gain3_1tap_us - plain_1tap_us,
        gain1_2d_us - plain_2d_us,
        gain3_2d_us - plain_2d_us,
        gain3_card_us - plain_card_us,
    );
}

/// Minifying a gain-mapped image at `FilterQuality::Medium` or `High` builds and
/// samples the gain map's own mip pyramid (`R8Unorm` for one channel and
/// `Rgba8Unorm` for three), averaging high-frequency gain blocks instead of
/// aliasing mip zero.
#[test]
fn minified_gain_mapped_image_downsamples_its_gain_map() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let side = 128_u32;
    let base_code = 128_u8;
    let base_linear = srgb_to_linear(f32::from(base_code) / 255.0);
    let metadata = GainMapMetadata::new(0.0, 2.0)
        .gain_min([0.0; 3])
        .gain_max([2.0; 3]);
    let full_src = Rect::from_xywh(0.0, 0.0, f64::from(side), f64::from(side));

    for channels in [GainMapChannels::One, GainMapChannels::Three] {
        // 4x4 gain blocks shifted by 2 texels: at 8x minification (`128 -> 16`),
        // pixel `(1, 1)`'s centre `(12.0, 12.0)` lands at the middle of a `255`
        // block on mip 0 (`2^2 = 4x` gain), while mip 3 averages equal counts of
        // `0` and `255` blocks (`0.5` -> `2^1 = 2x` gain).
        let mut map_bytes = Vec::with_capacity((side * side) as usize * channels.bytes_per_pixel());
        for y in 0..side {
            for x in 0..side {
                let v = if (((x + 2) / 4) + ((y + 2) / 4)).is_multiple_of(2) {
                    255_u8
                } else {
                    0_u8
                };
                match channels {
                    GainMapChannels::One => map_bytes.push(v),
                    GainMapChannels::Three => map_bytes.extend_from_slice(&[v, v, v, 255]),
                    _ => unreachable!(),
                }
            }
        }
        let map = GainMapPixels::try_new(side, side, channels, map_bytes).expect("valid gain map");
        let image = Image::solid_color(side, side, Color::rgb(base_code, base_code, base_code))
            .try_with_range(ImageRange::GainMapped(
                GainMap::try_new(map, metadata).expect("metadata in range"),
            ))
            .expect("the map fits its base");

        let sample_at = |target: &mut Target, filter_quality: FilterQuality| -> f32 {
            let drawn = target.frame(4.0, |painter| {
                painter.draw_image_region(
                    &image,
                    full_src,
                    whole(),
                    None,
                    ImageRepeat::NoRepeat,
                    None,
                    Some(&quality(filter_quality)),
                );
            });
            linear_rgb(drawn[(SIZE + 1) as usize])[0]
        };

        let low = sample_at(&mut target, FilterQuality::Low);
        let medium = sample_at(&mut target, FilterQuality::Medium);
        let high = sample_at(&mut target, FilterQuality::High);
        let unmipmapped_peak = base_linear * 4.0;
        let mipmapped_mean = base_linear * 2.0;

        assert!(
            (low - unmipmapped_peak).abs() <= 0.08 * unmipmapped_peak,
            "{channels:?}: Low aliases mip 0 of the gain map ({low} vs {unmipmapped_peak})"
        );
        for (name, got) in [("Medium", medium), ("High", high)] {
            assert!(
                (got - mipmapped_mean).abs() <= 0.08 * mipmapped_mean,
                "{channels:?} {name}: minified gain map reads mip 3 average ({got} vs {mipmapped_mean})"
            );
        }
    }
}

/// A draw applies an image's gain to the colour it has interpolated, divided by its alpha,
/// with the map interpolated at the same place and averaged over the same points
/// (ADR-0501 §4).
///
/// Red-check: leave the alpha in the colour `ranged` hands to `image_rendition`, or read the map
/// at the pixel's own point alone, in `texture_image.wgsl`; or read it at one point, or in its
/// first level, or at a full share past a decal, in `rangedImage` of `image_shader.wgsl`.
/// ```diff
/// src/shaders/texture_image.wgsl
/// -    let shown = image_shown(range, color, map, weight, in.headroom);
/// +    let shown = vec4<f32>(image_rendition(range, color.rgb, map, weight, in.headroom), color.a);
/// ```
/// ```diff
/// src/shaders/texture_image.wgsl
/// -                read_at(in, points.first + f32(point) * points.step),
/// +                read_at(in, in.uv),
/// ```
/// ```diff
/// src/shaders/image_shader.wgsl
/// -            let at = read.first + f32(point) * read.step;
/// +            let at = read.first;
/// ```
/// ```diff
/// src/shaders/image_shader.wgsl
/// -        let lod = image_gain_map_lod(size);
/// +        let lod = 0.0;
/// ```
/// ```diff
/// src/shaders/image_shader.wgsl
/// -            let share = pointShare(at, read) + 1e-4;
/// +            let share = 1.0;
/// ```
#[test]
fn a_gain_applies_to_the_interpolated_sample() {
    let Some(mut target) = Target::new() else {
        return;
    };
    let metadata = GainMapMetadata::new(0.0, 2.0)
        .gain_min([0.0; 3])
        .gain_max([2.0; 3]);
    // Columns of `(code, alpha)` under columns of map samples.
    let image = |height: u32, texels: &[[u8; 2]], samples: &[u8]| {
        let rows = |row: Vec<u8>| row.repeat(height as usize);
        let width = texels.len() as u32;
        let base = texels
            .iter()
            .flat_map(|&[code, alpha]| [code, code, code, alpha]);
        let map =
            GainMapPixels::try_new(width, height, GainMapChannels::One, rows(samples.to_vec()))
                .expect("a sample a pixel");
        Image::from_rgba8(width, height, rows(base.collect()))
            .try_with_range(ImageRange::GainMapped(
                GainMap::try_new(map, metadata).expect("metadata in range"),
            ))
            .expect("the map fits its base")
    };
    let mut draw = |image: &Image, filter: FilterQuality, tiled: bool| {
        let paint = quality(filter);
        let [width, height] = [image.width(), image.height()].map(f64::from);
        target.frame(4.0, |painter| {
            if tiled {
                let side = f64::from(SIZE);
                let shader =
                    ImageShader::from_image(image.clone(), TileMode::Repeat, TileMode::Clamp)
                        .with_filter_quality(filter)
                        .with_transform([
                            [side / width, 0.0, 0.0],
                            [0.0, side / height, 0.0],
                            [0.0, 0.0, 1.0],
                        ]);
                painter.draw_rect(whole(), &paint.clone().with_shader(Shader::image(shader)));
            } else {
                painter.draw_image_region(
                    image,
                    Rect::from_xywh(0.0, 0.0, width, height),
                    whole(),
                    None,
                    ImageRepeat::NoRepeat,
                    None,
                    Some(&paint),
                );
            }
        })
    };
    // The encoded premultiplied grey of a straight `code` of `0.0..=1.0` under `sample`.
    let shown = |code: f32, alpha: f32, sample: f32| {
        let linear = [srgb_to_linear(code); 3];
        let [grey, ..] = rendition_of_linear(linear, [sample; 3], &metadata, 1.0);
        linear_to_srgb(grey) * alpha
    };

    // Four pixels a texel: the eighth is three eighths of the way from the second texel to the
    // third.
    let (dark, light) = ([60, 255], [200, 100]);
    let step = image(4, &[dark, dark, light, light], &[0, 0, 255, 255]);
    let mix = |from: f32, to: f32| from + (to - from) * 0.375;
    let [[from, from_alpha], [to, to_alpha]] =
        [dark, light].map(|texel| texel.map(|code| f32::from(code) / 255.0));
    let alpha = mix(from_alpha, to_alpha);
    let expected = shown(
        mix(from * from_alpha, to * to_alpha) / alpha,
        alpha,
        mix(0.0, 1.0),
    );
    for (filter, tiled) in [
        (FilterQuality::Low, false),
        (FilterQuality::Medium, false),
        (FilterQuality::Low, true),
        (FilterQuality::Medium, true),
    ] {
        let drawn = draw(&step, filter, tiled)[(SIZE + 7) as usize][0];
        assert!(
            (drawn - expected).abs() <= 0.01,
            "{filter:?}, tiled {tiled}, between two texels: {drawn} against {expected}"
        );
    }

    // Four texels a pixel along a row and one down a column: four points, whose mean of the map
    // is half, where the pixel's own point lies between two texels of no gain. Four along both:
    // one point of the second level, which holds that mean.
    for (what, height) in [
        ("over four points", SIZE),
        ("in the second level", 4 * SIZE),
    ] {
        let stripes = image(
            height,
            &[[90, 255]; 4 * SIZE as usize],
            &[255, 0, 0, 255].repeat(SIZE as usize),
        );
        let expected = shown(90.0 / 255.0, 1.0, 0.5);
        for tiled in [false, true] {
            let drawn = draw(&stripes, FilterQuality::Medium, tiled)[(SIZE + 7) as usize][0];
            assert!(
                (drawn - expected).abs() <= 0.01,
                "{what}, tiled {tiled}: {drawn} against {expected}"
            );
        }
    }

    // The same four points about the edge of a decal, two of them past it, which give neither
    // colour nor gain: the mean of the map is that of the first two texels.
    let edge = image(SIZE, &[[90, 255]; 16], &[255, 0].repeat(8));
    let shader = ImageShader::from_image(edge, TileMode::Decal, TileMode::Decal)
        .with_transform([[0.25, 0.0, 8.5], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
        .with_filter_quality(FilterQuality::Medium);
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::image(shader));
    let drawn = target.frame(4.0, |painter| painter.draw_rect(whole(), &paint));
    let drawn = drawn[(SIZE + 8) as usize][0];
    let expected = shown(90.0 / 255.0, 0.5, 0.5);
    assert!(
        (drawn - expected).abs() <= 0.01,
        "about a decal's edge: {drawn} against {expected}"
    );

    // The cubic reaches further past a decal than a bilinear read, so the map has a value
    // there too: 0.55 of a texel past the edge, ten pixels a texel.
    let edge = image(8, &[[90, 255]; 8], &[255; 8]);
    let shader = ImageShader::from_image(edge, TileMode::Decal, TileMode::Decal)
        .with_transform([[10.0, 0.0, 8.0], [0.0, 10.0, -20.0], [0.0, 0.0, 1.0]])
        .with_filter_quality(FilterQuality::High);
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::image(shader));
    let drawn = target.frame(4.0, |painter| painter.draw_rect(whole(), &paint));
    let drawn = drawn[(SIZE + 2) as usize][0];
    // The Mitchell kernel 1.05 texels from its centre.
    let expected = shown(90.0 / 255.0, 0.0326, 1.0);
    assert!(
        (drawn - expected).abs() <= 0.002,
        "past a decal's edge: {drawn} against {expected}"
    );

    // Four points 1.866 texels apart from -2.466 on, a tenth of each in level zero and the rest in
    // level one, where the second lies a fifth inside.
    let edge = image(
        SIZE,
        &[[90, 255]; 64],
        &[[255; 2].as_slice(), &[0; 62]].concat(),
    );
    let scale = 1.0 / (4.0 * 1.866);
    let shader = ImageShader::from_image(edge, TileMode::Decal, TileMode::Decal)
        .with_transform([
            [scale, 0.0, 8.5 - 0.333 * scale],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ])
        .with_filter_quality(FilterQuality::Medium);
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::image(shader));
    let drawn = target.frame(4.0, |painter| painter.draw_rect(whole(), &paint));
    let drawn = drawn[(SIZE + 8) as usize][0];
    let shares = 0.18 + 1.0 + 1.0;
    let expected = shown(90.0 / 255.0, shares / 4.0, (0.18 + 0.88) / shares);
    assert!(
        (drawn - expected).abs() <= 0.003,
        "between two levels at a decal's edge: {drawn} against {expected}"
    );

    // A level of 15 texels has three quarters of a texel more than the third it keeps: the map is
    // read where the colour is, as an image draw reads it. The image fills whole pixels, since a
    // draw fits its edges to them and a shader does not.
    let scale = 4.0 / 15.0;
    let odd = image(
        15,
        &[[90, 255]; 15],
        &[[255; 5].as_slice(), &[0; 10]].concat(),
    );
    let paint = quality(FilterQuality::Medium);
    let shader = ImageShader::from_image(odd.clone(), TileMode::Clamp, TileMode::Clamp)
        .with_transform([[scale, 0.0, 4.0], [0.0, scale, 4.0], [0.0, 0.0, 1.0]])
        .with_filter_quality(FilterQuality::Medium);
    let tiled = paint.clone().with_shader(Shader::image(shader));
    let dst = Rect::from_xywh(4.0, 4.0, 4.0, 4.0);
    let [by_shader, by_draw] = [true, false].map(|by_shader| {
        let drawn = target.frame(4.0, |painter| {
            if by_shader {
                painter.draw_rect(dst, &tiled);
            } else {
                let src = Rect::from_xywh(0.0, 0.0, 15.0, 15.0);
                let repeat = ImageRepeat::NoRepeat;
                painter.draw_image_region(&odd, src, dst, None, repeat, None, Some(&paint));
            }
        });
        drawn[(5 * SIZE + 4) as usize][0]
    });
    assert!(
        (by_shader - by_draw).abs() <= 0.001,
        "a side of 15: {by_shader} by a shader, {by_draw} by a draw"
    );
}
