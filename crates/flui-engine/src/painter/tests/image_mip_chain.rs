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
/// stripe, never the mean of two. An image of this side takes a texture of its own.
const SOURCE: u32 = 384;
const TARGET: u32 = 128;
/// `384` halves eight times down to one texel.
const CHAIN_LEVELS: u32 = 9;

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
    let mut encoder = crate::device::encoder::FrameEncoder::new(device, None);
    painter
        .render_to_view_with_load(&view, wgpu::LoadOp::Clear(clear), &mut encoder)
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
                cache.textures_contains_test(&TextureKey::drawn(&image, true)),
                chained,
                "{quality:?} draw {draw}: a chained texture exists only for Medium and High"
            );
            assert_eq!(
                cache.textures_contains_test(&TextureKey::from_image(&image)),
                !chained,
                "{quality:?} draw {draw}: a one-level texture exists only for Low and None"
            );
            let levels = cache
                .get(&TextureKey::drawn(&image, chained))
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
/// read at `Low` does (bilinear at `Medium`, the Mitchell cubic at `High`), so a half-covered
/// pixel stays white; the sampler's interpolation of straight texels would darken it to about
/// `191`.
#[test]
fn a_magnified_image_keeps_premultiplied_taps_at_every_quality() {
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

/// A two-level RGBA8 `KTX2` image: level zero the opaque black and white stripes, level one
/// red, so a read of level one shows as red.
fn two_level_ktx2() -> Image {
    use flui_painting::paint::{Ktx2Format, Ktx2Image};

    let level_zero = stripes([255, 255, 255, 255], [0, 0, 0, 255]);
    let half = SOURCE / 2;
    let level_one: Vec<u8> = [255, 0, 0, 255].repeat((half * half) as usize);
    let encoded = Ktx2Image::encode(
        Ktx2Format::Rgba8Unorm,
        SOURCE,
        SOURCE,
        &[
            level_zero
                .content()
                .pixel_bytes()
                .expect("the stripes are pixels"),
            &level_one[..],
        ],
    )
    .expect("a two-level RGBA8 KTX2 encodes");
    Image::from_ktx2_bytes(&encoded).expect("the KTX2 image parses")
}

/// The first pixel of `pixels` (in the target's first 127 columns, clear of the clamped last
/// one) that `expected` refuses.
fn first_refused(pixels: &[u8], expected: impl Fn([u8; 4]) -> bool) -> Option<(usize, [u8; 4])> {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(index, _)| (*index as u32) % TARGET < TARGET - 1)
        .map(|(index, pixel)| (index, *pixel))
        .find(|(_, pixel)| !expected(*pixel))
}

/// A `KTX2` image that carries its own levels reads them at `Medium` and `High` only: at `Low`
/// it is filtered bilinearly from level zero, as a decoded image is, and at `None` it reads its
/// nearest level-zero texel. Minified threefold, level zero shows as whole stripes and level one
/// as red; magnified eightfold, a bilinear read blends a black and a white stripe where a nearest
/// read keeps them whole.
#[test]
fn a_ktx2_images_own_levels_are_read_only_above_low() {
    let image = two_level_ktx2();
    let (device, queue) = test_device_and_queue();
    let draw = |src, quality| {
        frame(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::BLACK,
            &image,
            src,
            quality,
        )
    };
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(SOURCE), f64::from(SOURCE));
    let stripe = |pixel: [u8; 4]| pixel == [255, 255, 255, 255] || pixel == [0, 0, 0, 255];
    let red = |pixel: [u8; 4]| pixel == [255, 0, 0, 255];
    for quality in [
        FilterQuality::None,
        FilterQuality::Low,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let above_low = matches!(quality, FilterQuality::Medium | FilterQuality::High);
        let (expected, what): (&dyn Fn([u8; 4]) -> bool, _) = if above_low {
            (&red, "level one's red")
        } else {
            (&stripe, "a level-zero stripe")
        };
        if let Some((index, pixel)) = first_refused(&draw(whole, quality), expected) {
            panic!("{quality:?} minified: pixel {index} is {pixel:?}, not {what}");
        }
    }

    let eight_texels = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
    if let Some((index, pixel)) = first_refused(&draw(eight_texels, FilterQuality::None), stripe) {
        panic!("None magnified: pixel {index} is {pixel:?}, not a whole stripe");
    }
    let blended = |pixel: [u8; 4]| !stripe(pixel);
    let low = draw(eight_texels, FilterQuality::Low);
    assert!(
        first_refused(&low, |pixel| !blended(pixel)).is_some(),
        "Low magnified: no pixel blends a black and a white stripe"
    );
}

/// An image shader reads a `KTX2` image's own levels at `Medium` and `High` only, as an image
/// draw does: a rect filled with the image minified threefold shows level zero's stripes at
/// `None` and `Low` and level one's red above them.
#[test]
fn a_ktx2_image_shaders_levels_are_read_only_above_low() {
    use flui_painting::paint::{ImageShader, Shader, TileMode};

    let image = two_level_ktx2();
    let (device, queue) = test_device_and_queue();
    let third = 1.0 / 3.0;
    for quality in [
        FilterQuality::None,
        FilterQuality::Low,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let (target, view) = crate::tests::support::create_target(
            &device,
            "image shader levels",
            TARGET,
            TARGET,
            READBACK_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
        let mut painter = painter(&device, &queue);
        painter.begin_frame().expect("shader frame begins");
        let shader = ImageShader::from_image(image.clone(), TileMode::Clamp, TileMode::Clamp)
            .with_transform([[third, 0.0, 0.0], [0.0, third, 0.0], [0.0, 0.0, 1.0]])
            .with_filter_quality(quality);
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(TARGET), f64::from(TARGET)),
            &Paint::fill(Color::WHITE).with_shader(Shader::Image(shader)),
        );
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view(&view, &mut encoder)
            .expect("shader frame renders");
        painter
            .submit_encoder(encoder)
            .expect("shader frame submits");
        painter.finish_frame();
        let pixels =
            crate::tests::support::readback_bytes(&device, &queue, &target, TARGET, TARGET);
        let above_low = matches!(quality, FilterQuality::Medium | FilterQuality::High);
        let expected = |pixel: [u8; 4]| {
            if above_low {
                pixel == [255, 0, 0, 255]
            } else {
                pixel == [255, 255, 255, 255] || pixel == [0, 0, 0, 255]
            }
        };
        if let Some((index, pixel)) = first_refused(&pixels, expected) {
            panic!("{quality:?}: shader pixel {index} is {pixel:?}");
        }
    }
}
