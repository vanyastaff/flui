//! A decoded image drawn at `FilterQuality::Medium` or `High` samples a mip chain the texture
//! cache generates once; at `Low` and `None` it samples its one level and no chain exists.
use super::*;
use crate::resources::texture_cache::TextureKey;
use flui_painting::{
    paint::{FilterQuality, Image, ImageRepeat, Paint},
    styling::Color,
};

/// Three times the target: a bilinear or nearest read of level zero at the centre of target
/// pixel `x` lands on the centre of texel `3x + 1`, so every read of one level is a whole
/// stripe, never the mean of two.
const SOURCE: u32 = 192;
const TARGET: u32 = 64;
/// `192` halves seven times down to one texel.
const CHAIN_LEVELS: u32 = 8;

/// One-pixel vertical stripes: even columns `even`, odd columns `odd`.
fn stripes(even: [u8; 4], odd: [u8; 4]) -> Image {
    let mut pixels = Vec::with_capacity((SOURCE * SOURCE * 4) as usize);
    for _ in 0..SOURCE {
        for x in 0..SOURCE {
            pixels.extend_from_slice(if x % 2 == 0 { &even } else { &odd });
        }
    }
    Image::from_rgba8(SOURCE, SOURCE, pixels)
}

fn frame(
    painter: &mut FramePainter,
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    clear: wgpu::Color,
    image: &Image,
    src: Rect<f64>,
    quality: FilterQuality,
) -> Vec<u8> {
    let (target, view) = crate::tests::support::create_target(
        device,
        "image mip chain",
        TARGET,
        TARGET,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(device, queue, &view, clear);
    painter.begin_frame().expect("image frame begins");
    painter.draw_image_region(
        image,
        src,
        Rect::from_xywh(0.0, 0.0, f64::from(TARGET), f64::from(TARGET)),
        None,
        ImageRepeat::NoRepeat,
        None,
        Some(&Paint::fill(Color::WHITE).with_filter_quality(quality)),
    );
    let mut encoder = crate::frame::encoder::FrameEncoder::new(device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("image frame renders");
    painter
        .submit_encoder(encoder)
        .expect("image frame submits");
    painter.finish_frame();
    crate::tests::support::readback_bytes(device, queue, &target, TARGET, TARGET)
}

fn painter(device: &Arc<wgpu::Device>, queue: &Arc<wgpu::Queue>) -> FramePainter {
    FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        READBACK_FORMAT,
        (TARGET, TARGET),
    )
}

/// Black and white stripes drawn at a third of their size, twice. Through the chain every
/// pixel is the stripes' mean: level one already averages a black and a white texel, and
/// each further level averages equal texels, so the only error is the rounding of `127.5` to
/// a byte when a level is stored and again when the target is written: `127` or `128`.
/// Through one level every pixel is a whole stripe, `0` or `255`, and both show.
#[test]
fn a_decoded_image_drawn_at_medium_or_high_samples_a_mip_chain_built_once() {
    let (device, queue) = test_device_and_queue();
    let full = Rect::from_xywh(0.0, 0.0, f64::from(SOURCE), f64::from(SOURCE));
    for quality in [
        FilterQuality::None,
        FilterQuality::Low,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let chained = matches!(quality, FilterQuality::Medium | FilterQuality::High);
        let image = stripes([0, 0, 0, 255], [255, 255, 255, 255]);
        let mut painter = painter(&device, &queue);
        for draw in 0..2 {
            let pixels = frame(
                &mut painter,
                &device,
                &queue,
                wgpu::Color::RED,
                &image,
                full,
                quality,
            );
            let mut levels_seen = [false; 2];
            for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(
                    pixel[3], 255,
                    "{quality:?} draw {draw}: pixel {index} is opaque"
                );
                assert!(
                    pixel[0] == pixel[1] && pixel[1] == pixel[2],
                    "{quality:?} draw {draw}: pixel {index} is grey, got {pixel:?}"
                );
                if chained {
                    assert!(
                        (127..=128).contains(&pixel[0]),
                        "{quality:?} draw {draw}: pixel {index} is the stripes' mean, got {pixel:?}"
                    );
                } else {
                    assert!(
                        pixel[0] == 0 || pixel[0] == 255,
                        "{quality:?} draw {draw}: pixel {index} is a whole stripe, got {pixel:?}"
                    );
                    levels_seen[usize::from(pixel[0] == 255)] = true;
                }
            }
            if !chained {
                assert_eq!(
                    levels_seen,
                    [true, true],
                    "{quality:?} draw {draw}: one level aliases into both stripes"
                );
            }
            let cache = painter.resources.texture_cache_mut();
            assert_eq!(
                cache.mip_chains_encoded(),
                usize::from(chained),
                "{quality:?} draw {draw}: the chain is generated on the first draw only"
            );
            assert_eq!(
                cache.textures_contains_test(&TextureKey::with_options(&image, true)),
                chained,
                "{quality:?} draw {draw}: a chained texture exists only for Medium and High"
            );
            assert_eq!(
                cache.textures_contains_test(&TextureKey::from_image(&image)),
                !chained,
                "{quality:?} draw {draw}: a one-level texture exists only for Low and None"
            );
            let levels = cache
                .get(&TextureKey::with_options(&image, chained))
                .map(|texture| texture.mip_count);
            assert_eq!(
                levels,
                Some(if chained { CHAIN_LEVELS } else { 1 }),
                "{quality:?} draw {draw}: the texture's levels"
            );
        }
    }
}

/// White stripes beside transparent ones, a sixteenth of them drawn four times larger over
/// white. A magnified read of a chained texture takes level zero's premultiplied taps, as a
/// read at `Low` does, so a half-covered pixel stays white; the sampler's interpolation of
/// straight texels would darken it to about `191`.
#[test]
fn a_magnified_image_reads_the_same_at_every_bilinear_quality() {
    let (device, queue) = test_device_and_queue();
    let image = stripes([255, 255, 255, 255], [0, 0, 0, 0]);
    let crop = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
    let low = frame(
        &mut painter(&device, &queue),
        &device,
        &queue,
        wgpu::Color::WHITE,
        &image,
        crop,
        FilterQuality::Low,
    );
    assert!(
        low.as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 255, 255, 255]),
        "white stripes over white stay white at Low"
    );
    for quality in [FilterQuality::Medium, FilterQuality::High] {
        let mut chained = painter(&device, &queue);
        let pixels = frame(
            &mut chained,
            &device,
            &queue,
            wgpu::Color::WHITE,
            &image,
            crop,
            quality,
        );
        assert_eq!(
            chained.resources.texture_cache().mip_chains_encoded(),
            1,
            "{quality:?} draws from the chained texture"
        );
        if let Some((index, pixel)) = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .find(|(_, pixel)| **pixel != [255, 255, 255, 255])
        {
            panic!("{quality:?}: magnified pixel {index} darkened to {pixel:?}");
        }
    }
}

/// A `KTX2` image that carries its own levels reads them at `Medium` and `High` only: at `Low`
/// it is filtered bilinearly from level zero, as a decoded image is, and at `None` it reads its
/// nearest level-zero texel. Level zero is the black and white stripes and level one is red, so
/// a read of level one shows as red and a read of level zero as a whole stripe.
#[test]
fn a_ktx2_images_own_levels_are_read_only_above_low() {
    use flui_painting::paint::{Ktx2Format, Ktx2Image};

    let level_zero = stripes([255, 255, 255, 255], [0, 0, 0, 255]);
    let half = SOURCE / 2;
    let level_one: Vec<u8> = [255, 0, 0, 255].repeat((half * half) as usize);
    let encoded = Ktx2Image::encode(
        Ktx2Format::Rgba8Unorm,
        SOURCE,
        SOURCE,
        &[level_zero.data().to_vec(), level_one],
    )
    .expect("a two-level RGBA8 KTX2 encodes");
    let image = Image::from_ktx2_bytes(&encoded).expect("the KTX2 image parses");
    let (device, queue) = test_device_and_queue();
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(SOURCE), f64::from(SOURCE));
    for quality in [FilterQuality::None, FilterQuality::Low] {
        let pixels = frame(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::BLACK,
            &image,
            whole,
            quality,
        );
        if let Some((index, pixel)) = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .find(|(_, pixel)| **pixel != [255, 255, 255, 255] && **pixel != [0, 0, 0, 255])
        {
            panic!("{quality:?}: pixel {index} is {pixel:?}, not a level-zero stripe");
        }
    }
    for quality in [FilterQuality::Medium, FilterQuality::High] {
        let pixels = frame(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::BLACK,
            &image,
            whole,
            quality,
        );
        if let Some((index, pixel)) = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .find(|(_, pixel)| **pixel != [255, 0, 0, 255])
        {
            panic!("{quality:?}: pixel {index} is {pixel:?}, not level one's red");
        }
    }
}
