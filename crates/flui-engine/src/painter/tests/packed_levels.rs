//! Small images drawn at `FilterQuality::Medium` and `High` share an atlas page that has their
//! mip levels (ADR-0501 §7).

use super::{clip_frames::Stage, *};
use crate::{
    resources::{memory::MemoryLedger, texture_cache::TextureKey},
    tests::support::noop_device_and_queue,
};
use flui_painting::{
    paint::{FilterQuality, Image, ImageRepeat, Paint},
    styling::Color,
};

const SIZE: (u32, u32) = (160, 120);

fn draw(
    painter: &mut FramePainter,
    image: &Image,
    src: Rect<f64>,
    dst: Rect<f64>,
    at: FilterQuality,
) {
    painter.draw_image_region(
        image,
        src,
        dst,
        None,
        ImageRepeat::NoRepeat,
        None,
        Some(&Paint::fill(Color::WHITE).with_filter_quality(at)),
    );
}

fn whole(image: &Image) -> Rect<f64> {
    Rect::from_xywh(
        0.0,
        0.0,
        f64::from(image.width()),
        f64::from(image.height()),
    )
}

/// An image of `side` texels a side, whose texel at a place is `texel` of it.
fn image(side: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> Image {
    let texels: Vec<u8> = (0..side * side)
        .flat_map(|at| texel(at % side, at / side))
        .collect();
    Image::from_rgba8(side, side, texels)
}

/// A translucent picture with no two neighbours alike.
fn picture(x: u32, y: u32) -> [u8; 4] {
    let mixed = (x * 0x9E37 + y * 0x79B9) ^ ((x * y) << 3);
    [
        (mixed & 0xFF) as u8,
        (x * 4) as u8,
        (y * 4) as u8,
        (mixed >> 8) as u8 | 0x40,
    ]
}

/// Twelve different images take one call and one texture at every quality.
///
/// Red-check: send an image whose key has a chain to `upload_standalone`, and `Medium` and
/// `High` take twelve calls.
#[test]
fn different_small_images_share_a_call_at_every_quality() {
    let mut stage = Stage::new(SIZE);
    let images: Vec<Image> = (0..12)
        .map(|index| image(33 + index, |x, y| picture(x + index, y)))
        .collect();
    for quality in [
        FilterQuality::Low,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let work = stage
            .frame(|painter| {
                for (at, image) in images.iter().enumerate() {
                    let (column, row) = ((at % 4) as f64, (at / 4) as f64);
                    let dst = Rect::from_xywh(column * 40.0, row * 40.0, 15.0, 15.0);
                    draw(painter, image, whole(image), dst, quality);
                }
            })
            .expect("the frame renders")
            .work;
        assert_eq!(work.draws, 1, "{quality:?}");
    }
}

/// A picture on a page of levels looks as the same picture in the middle of an image with a
/// texture and a generated chain of its own, at every size down to a sixteenth and larger than
/// itself, within a code of each rounding.
#[test]
fn an_image_of_an_atlas_page_reads_the_levels_a_chain_of_its_own_has() {
    const SIDE: u32 = 64;
    /// Where the picture lies in the larger image: a multiple of 16, as on a page.
    const AT: u32 = 128;
    let packed = image(SIDE, picture);
    let large = image(320, |x, y| {
        if (AT..AT + SIDE).contains(&x) && (AT..AT + SIDE).contains(&y) {
            picture(x - AT, y - AT)
        } else {
            [255, 0, 255, 255]
        }
    });
    let side = f64::from(SIDE);
    let crop = Rect::from_xywh(f64::from(AT), f64::from(AT), side, side);
    let mut stage = Stage::new(SIZE);
    for quality in [FilterQuality::Medium, FilterQuality::High] {
        for (width, height) in [
            (4.0, 4.0),
            (7.0, 9.0),
            (16.0, 16.0),
            (23.0, 11.0),
            (40.0, 60.0),
            (64.0, 64.0),
            (101.0, 110.0),
        ] {
            let mut shown = |image: &Image, src: Rect<f64>| {
                stage
                    .frame(|painter| {
                        let dst = Rect::from_xywh(3.0, 5.0, width, height);
                        draw(painter, image, src, dst, quality);
                    })
                    .expect("the frame renders")
                    .pixels
            };
            let (page, own) = (shown(&packed, whole(&packed)), shown(&large, crop));
            assert!(page.iter().any(|channel| *channel != page[0]), "it shows");
            let apart = page
                .iter()
                .zip(&own)
                .map(|(page, own)| page.abs_diff(*own))
                .max();
            assert!(
                apart <= Some(2),
                "{quality:?} at {width} by {height}: {apart:?} codes apart"
            );
        }
    }
}

/// A third of an image of 33 texels whose last column alone is white: the last pixel covers
/// three columns, one of them white. The two levels it is read of hold the whole of that
/// column, a quarter of level one's read and three eighths of level two's.
///
/// Red-check: end the window at the image's own last texel (`texels_held` answers `size`), and
/// both levels leave the odd column out: the last pixel is black.
#[test]
fn an_odd_last_column_keeps_its_share_at_every_level() {
    let edged = image(33, |x, _| {
        let grey = if x == 32 { 255 } else { 0 };
        [grey, grey, grey, 255]
    });
    let mut stage = Stage::new(SIZE);
    let pixels = stage
        .frame(|painter| {
            let dst = Rect::from_xywh(0.0, 0.0, 11.0, 11.0);
            draw(painter, &edged, whole(&edged), dst, FilterQuality::Medium);
        })
        .expect("the frame renders")
        .pixels;
    let red = |x: usize| pixels[(5 * SIZE.0 as usize + x) * 4];
    let share = f64::from(3.0_f32.log2().fract());
    let expected = 255.0 * (0.25 * (1.0 - share) + 0.375 * share);
    assert!(
        (f64::from(red(10)) - expected).abs() <= 2.0,
        "the last pixel is {}, not {expected}",
        red(10)
    );
    assert_eq!(red(8), 0, "no other pixel has a part of it");
}

/// The pages of one level and of five are counted, charged and freed apart: images that fill
/// every page of levels leave the plain ones free, an image past them takes a texture with a
/// chain of its own, and the first page of levels is the small one.
#[test]
fn pages_of_levels_fill_and_go_by_themselves() {
    let five_levels = |side: u64| (0..5).map(|level| (side >> level).pow(2) * 4).sum::<u64>();
    let (device, queue) = noop_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, SIZE);
    let cache = painter.resources.texture_cache_mut();
    let mut ledger = MemoryLedger::default();
    let images: Vec<Image> = (0..16 + 3 * 64 + 1)
        .map(|_| Image::from_rgba8(256, 256, vec![255; 256 * 256 * 4]))
        .collect();
    let mut packed_at = Vec::new();
    for image in &images {
        let cached = cache
            .load_admitted(TextureKey::drawn(image, true), &mut ledger)
            .expect("the image uploads");
        packed_at.push(cached.is_atlas_entry().then_some(cached.mip_count));
        if packed_at.len() == 16 {
            assert_eq!(cache.memory_bytes(), five_levels(1024), "the first page");
        }
    }
    let (last, packed) = packed_at.split_last().expect("images were loaded");
    assert!(packed.iter().all(|levels| *levels == Some(5)), "{packed:?}");
    assert_eq!(*last, None, "past every page");
    let pages = five_levels(1024) + 3 * five_levels(2048);
    let own_chain = 256 * 256 * 4 * 4 / 3;
    assert_eq!(cache.memory_bytes(), pages + own_chain);

    let plain = cache
        .load_admitted(TextureKey::drawn(&images[0], false), &mut ledger)
        .expect("the image uploads");
    assert!(
        plain.is_atlas_entry() && !plain.has_levels,
        "a plain page is left"
    );
    assert!(cache.evict_entry(&TextureKey::drawn(&images[0], false)));
    for image in &images {
        assert!(cache.evict_entry(&TextureKey::drawn(image, true)));
    }
    assert_eq!(
        cache.memory_bytes(),
        0,
        "each page goes with its last image"
    );
}

/// The mean of `image`'s texels over each pixel of a square of `side` pixels that shows the
/// whole of it, each texel weighed by the part of it the pixel covers: the red channel.
fn area_means(texel: impl Fn(u32, u32) -> [u8; 4], of: u32, side: u32) -> Vec<f64> {
    let step = f64::from(of) / f64::from(side);
    let part = |pixel: u32, texel: u32| {
        let (start, end) = (f64::from(pixel) * step, f64::from(pixel + 1) * step);
        ((f64::from(texel) + 1.0).min(end) - f64::from(texel).max(start)).max(0.0) / step
    };
    (0..side * side)
        .map(|at| {
            (0..of * of)
                .map(|from| {
                    let (x, y) = (from % of, from / of);
                    part(at % side, x) * part(at / side, y) * f64::from(texel(x, y)[0])
                })
                .sum()
        })
        .collect()
}

/// An image of an odd side comes at least as near to the mean of the texels under each pixel
/// from a page of levels as from a chain of its own, whose levels stretch the odd texel over
/// the whole side. Half floats take the chain.
#[test]
fn an_odd_image_is_shown_no_worse_than_through_a_chain_of_its_own() {
    let opaque = |x: u32, y: u32| {
        let [red, ..] = picture(x, y);
        [red, red, red, 255]
    };
    let mut stage = Stage::new(SIZE);
    for of in [33, 47, 101] {
        let packed = image(of, opaque);
        let bytes: Vec<u8> = (0..of * of)
            .flat_map(|at| opaque(at % of, at / of))
            .collect();
        let chained = crate::tests::support::half_float_image(of, of, &bytes);
        for side in [of / 2, of / 3, of / 5] {
            let truth = area_means(opaque, of, side);
            let [page, own] = [&packed, &chained].map(|image| {
                let pixels = stage
                    .frame(|painter| {
                        let dst = Rect::from_xywh(0.0, 0.0, f64::from(side), f64::from(side));
                        draw(painter, image, whole(image), dst, FilterQuality::Medium);
                    })
                    .expect("the frame renders")
                    .pixels;
                let squares: f64 = (0..side * side)
                    .map(|at| {
                        let pixel = ((at / side) * SIZE.0 + at % side) as usize * 4;
                        (f64::from(pixels[pixel]) - truth[at as usize]).powi(2)
                    })
                    .sum();
                (squares / f64::from(side * side)).sqrt()
            });
            assert!(
                page <= own,
                "{of} at {side}: {page:.2} codes off, {own:.2} its own"
            );
        }
    }
}
