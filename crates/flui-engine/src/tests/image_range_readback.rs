//! An image's range where it is sampled (ADR-0477 §2): an HDR image on a window
//! with no headroom keeps its hue, a gain map is weighted by the window's
//! headroom on every path an image is sampled through, channel by channel, and
//! the gain is applied to the straight colour, so opacity scales the rendition. Each draw lands in an `Rgba16Float` target read back as
//! extended sRGB encoding, and the expected values are computed here from the
//! image's own pixels and its metadata.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_painting::paint::{
    BlendMode, Clip, FilterQuality, GainMap, GainMapChannels, GainMapMetadata, GainMapPixels,
    Image, ImagePixels, ImageRange, ImageRepeat, ImageShader, Paint, Shader, TileMode,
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
    view: wgpu::TextureView,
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
        let (texture, view) = crate::tests::support::create_target(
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
            view,
            painter,
        }
    }

    /// What `draw` paints over black in a frame whose images are sampled for
    /// `headroom`, read back as extended sRGB encoding, row by row.
    fn frame(&mut self, headroom: f32, draw: impl FnOnce(&mut FramePainter)) -> Vec<[f32; 4]> {
        self.painter.begin_frame().expect("the frame begins");
        self.painter.sample_images_for(headroom);
        draw(&mut self.painter);
        let mut encoder = crate::frame::encoder::FrameEncoder::new(&self.device, None);
        self.painter
            .render_to_view_with_load(
                &self.view,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &mut encoder,
            )
            .expect("the image draws");
        self.painter
            .submit_encoder(encoder)
            .expect("the frame submits");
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
                    crate::headless::f16_to_f32(u16::from_le_bytes([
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
        .flat_map(|value| f32_to_f16(value).to_le_bytes())
        .collect();
    Image::try_from_pixels(
        SIZE,
        SIZE,
        texel.repeat((SIZE * SIZE) as usize),
        ImagePixels::Rgba16Float,
    )
    .expect("finite half floats")
}

/// `value`, finite and below 65 504, as a half float truncated toward zero: within
/// one step of 1/1024 of its magnitude, under the tolerances the tests read with.
fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    let mantissa = ((bits >> 13) & 0x3FF) as u16;
    if exponent <= 0 {
        sign
    } else {
        sign | ((exponent as u16) << 10) | mantissa
    }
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
/// translucent layer and an advanced blend. Headrooms below, between and above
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
            ("a screen blend over black", &|painter| {
                painter.draw_image(&image, whole(), BlendMode::Screen);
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
/// gain-mapped image and an image shader over it.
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
    let shader = Paint::fill(Color::WHITE).with_shader(Shader::image(ImageShader::from_image(
        image.clone(),
        TileMode::Clamp,
        TileMode::Clamp,
    )));
    let expected = expected_at(base, &metadata, 4.0);
    let as_image = target.frame(4.0, |painter| {
        painter.draw_image(&image, whole(), BlendMode::SrcOver);
    });
    assert_centre("an image", &as_image, expected);
    let through_shader = target.frame(4.0, |painter| painter.draw_rect(whole(), &shader));
    assert_centre("an image shader", &through_shader, expected);
}
