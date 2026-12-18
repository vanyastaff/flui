//! An image's range where it is sampled (ADR-0477 §2): an HDR image on a window
//! with no headroom keeps its hue, a gain map is weighted by the window's
//! headroom, and the gain is applied to the straight colour, so opacity scales
//! the rendition. Each draw lands in an `Rgba16Float` target read back as
//! extended sRGB encoding, and the expected values are computed here from the
//! image's own pixels and its metadata.

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::paint::{
    BlendMode, GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImagePixels,
    ImageRange, ImageShader, Paint, Shader, TileMode,
};
use flui_painting::styling::{Color, linear_to_srgb, srgb_to_linear};
use flui_painting::testing::{GainMapForm, gain_mapped_jpeg};

use crate::painter::FramePainter;

const SIZE: u32 = 16;

/// What `draw` paints into a `SIZE`-square `Rgba16Float` target cleared to
/// black, with the frame's images sampled for `headroom`, read back as
/// extended sRGB encoding, row by row.
fn drawn_at(headroom: f32, draw: impl FnOnce(&mut FramePainter)) -> Option<Vec<[f32; 4]>> {
    let (device, queue) = crate::tests::support::try_test_device_and_queue("Image range readback")?;
    let format = wgpu::TextureFormat::Rgba16Float;
    let (target, view) = crate::tests::support::create_target(
        &device,
        "Image range target",
        SIZE,
        SIZE,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (SIZE, SIZE),
    );
    painter.sample_images_for(headroom);
    draw(&mut painter);
    let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view_with_load(&view, wgpu::LoadOp::Clear(wgpu::Color::BLACK), &mut encoder)
        .expect("the image draws");
    queue.submit(encoder.finish());
    let bytes = crate::tests::support::readback_texels(&device, &queue, &target, SIZE, SIZE, 8);
    Some(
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
            .collect(),
    )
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
/// a map sample `sample`, as linear light.
fn rendition(base: [u8; 3], sample: f32, metadata: &GainMapMetadata, weight: f32) -> [f32; 3] {
    std::array::from_fn(|channel| {
        let linear = srgb_to_linear(f32::from(base[channel]) / 255.0);
        let shaped = sample.powf(1.0 / metadata.gamma[channel]);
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
        let decoded_base: [u8; 3] = std::array::from_fn(|channel| {
            image.data()[((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize + channel]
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
            let expected = rendition(decoded_base, sample, &kept_metadata, weight);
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
