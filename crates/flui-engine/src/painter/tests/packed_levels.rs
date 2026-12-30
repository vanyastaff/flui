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
/// ```diff
/// src/resources/texture_cache.rs
/// -if (wants_mipmaps && !key.premultiplied)
/// +if wants_mipmaps
/// ```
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
/// ```diff
/// src/resources/texture_cache.rs
/// -(true, _) if self.has_levels => size.map(whole_cells),
/// +(true, _) if self.has_levels => size,
/// ```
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

/// Images of 256 texels a side, one more than the pages of levels hold: 16 on the first, 64 on
/// each of the three after it.
fn more_than_the_pages_hold() -> Vec<Image> {
    (0..=16 + 3 * 64)
        .map(|_| Image::from_rgba8(256, 256, vec![255; 256 * 256 * 4]))
        .collect()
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
    let images = more_than_the_pages_hold();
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

/// An image of an odd side shown smaller is near the mean of the texels under each pixel, from a
/// page and from a texture of its own, which half floats take: the levels of either lie on whole
/// texels of level zero, and two of them are interpolated. What each level holds is pinned by
/// `a_generated_level_is_the_area_mean_of_the_one_before`.
///
/// Without the share of the last texel of an odd side in `mipmap_downsample.wgsl`, and with
/// `TextureKey::is_padded` answering `false`, an image comes out 30 codes off.
#[test]
fn an_odd_image_shows_the_mean_of_its_texels() {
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
                own <= 20.0 && page <= 20.0,
                "{of} at {side}: {page:.2} codes off from a page, {own:.2} from its own"
            );
        }
    }
}

/// A crop that ends with the image keeps the columns it begins with: past its end lie repeats,
/// which stand for no texel of it, so a level that has too little of the crop is not read.
///
/// Red-check: count the repeats in `TexelWindow::stands_for`, and the first columns are gone.
/// ```diff
/// src/record/texel_read.rs
/// -let span = f64::from(source.own_end[axis] - source.first[axis]) * scale;
/// -let end = if source.own_end[axis] < source.end[axis] {
/// +let span = f64::from(source.end[axis] - source.first[axis]) * scale;
/// +let end = if false {
/// ```
#[test]
fn a_crop_at_the_edge_of_an_odd_image_keeps_its_first_columns() {
    let mut stage = Stage::new(SIZE);
    // The side, the first texel of the crop, and the texels of it after which all are white.
    for (side, start, dark) in [(33, 31, 1), (40, 33, 3), (47, 43, 2)] {
        for along_y in [false, true] {
            let edged = image(side, |x, y| {
                let at = if along_y { y } else { x };
                let grey = if at < start + dark { 0 } else { 255 };
                [grey, grey, grey, 255]
            });
            let (whole, cut) = (f64::from(side), f64::from(side - start));
            let from = f64::from(start);
            // One pixel along the crop, and the whole side at the same scale across it.
            let across = (whole / cut).round();
            let (src, dst) = if along_y {
                (
                    Rect::from_xywh(0.0, from, whole, cut),
                    Rect::from_xywh(0.0, 0.0, across, 1.0),
                )
            } else {
                (
                    Rect::from_xywh(from, 0.0, cut, whole),
                    Rect::from_xywh(0.0, 0.0, 1.0, across),
                )
            };
            let pixels = stage
                .frame(|painter| draw(painter, &edged, src, dst, FilterQuality::Medium))
                .expect("the frame renders")
                .pixels;
            let middle = across as usize / 2;
            let at = if along_y {
                middle
            } else {
                middle * SIZE.0 as usize
            };
            let expected = 255.0 * (1.0 - f64::from(dark) / cut);
            let shown = f64::from(pixels[at * 4]);
            assert!(
                (shown - expected).abs() <= 50.0,
                "{side} from {start}, along y {along_y}: {shown}, not {expected}"
            );
        }
    }
}

/// Pages of levels that are full free their own stale images: the plain pages, which have room,
/// keep theirs.
///
/// Red-check: free the entries of both kinds in `TextureCache::repack_atlas`.
/// ```diff
/// src/resources/texture_cache.rs
/// -let is_stale = |t: &CachedTexture| t.is_atlas_entry() && full[kind(t)] && t.last_used < now;
/// +let is_stale = |t: &CachedTexture| t.is_atlas_entry() && t.last_used < now;
/// ```
#[test]
fn a_full_kind_of_page_frees_no_image_of_the_other() {
    let (device, queue) = noop_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, SIZE);
    let icon = Image::from_rgba8(8, 8, vec![255; 8 * 8 * 4]);
    let images = more_than_the_pages_hold();
    let cache = painter.resources.texture_cache_mut();
    for image in &images {
        cache
            .load_image_with_options(image, true)
            .expect("the image uploads");
    }
    cache.load_image(&icon).expect("the icon uploads");
    painter.begin_draw();
    let cache = painter.resources.texture_cache_mut();
    assert!(cache.repack_atlas(), "stale images of the full pages go");
    assert!(!cache.textures_contains_test(&TextureKey::drawn(&images[0], true)));
    assert!(cache.textures_contains_test(&TextureKey::drawn(&icon, false)));
    assert!(!cache.repack_atlas(), "no page is full any more");
}

/// A kind of page whose images are all of the current draw stays full while the other is
/// repacked, so its own images go once they are stale.
///
/// Red-check: clear the mark of both kinds in `TextureCache::repack_atlas`.
/// ```diff
/// src/resources/texture_cache.rs
/// -*full &= !freed;
/// +*full = false;
/// ```
#[test]
fn a_kind_of_page_stays_full_while_the_other_is_repacked() {
    let (device, queue) = noop_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, SIZE);
    let icon = Image::from_rgba8(8, 8, vec![255; 8 * 8 * 4]);
    let levels = Image::from_rgba8(8, 8, vec![255; 8 * 8 * 4]);
    let cache = painter.resources.texture_cache_mut();
    cache
        .load_image_with_options(&levels, true)
        .expect("the image uploads");
    painter.begin_draw();
    let cache = painter.resources.texture_cache_mut();
    cache.load_image(&icon).expect("the icon uploads");
    cache.mark_atlas_full();
    assert!(cache.repack_atlas());
    assert!(!cache.textures_contains_test(&TextureKey::drawn(&levels, true)));
    assert!(cache.textures_contains_test(&TextureKey::drawn(&icon, false)));

    painter.begin_draw();
    let cache = painter.resources.texture_cache_mut();
    assert!(cache.repack_atlas(), "the plain pages are still full");
    assert!(!cache.textures_contains_test(&TextureKey::drawn(&icon, false)));
}

/// A sprite of a sheet shows its last column and its last row at a half, a quarter and an eighth of
/// its size, and nothing of the sprites beside it, whatever the sheet's sides: the sheet lies in
/// whole cells, so each level of the sprite is whole texels.
///
/// Red-check: answer `false` in `TextureKey::is_padded`, and the last column is gone.
/// ```diff
/// src/resources/texture_cache.rs
///  fn is_padded(image: &Image) -> bool {
/// +if true {
/// +return false;
/// +}
/// ```
#[test]
fn a_sprite_of_a_sheet_of_any_side_keeps_its_borders() {
    const SPRITE: std::ops::Range<u32> = 32..48;
    let mut stage = Stage::new(SIZE);
    for side in [257, 511, 1000] {
        let texel = |x: u32, y: u32| {
            if !SPRITE.contains(&x) || !SPRITE.contains(&y) {
                [255, 0, 0, 255]
            } else if x + 1 == SPRITE.end || y + 1 == SPRITE.end {
                [0, 255, 0, 255]
            } else {
                [0, 0, 0, 255]
            }
        };
        let bytes: Vec<u8> = (0..side * side)
            .flat_map(|at| texel(at % side, at / side))
            .collect();
        for sheet in [
            image(side, texel),
            crate::tests::support::half_float_image(side, side, &bytes),
        ] {
            for shown in [8_u32, 4, 2] {
                let pixels = stage
                    .frame(|painter| {
                        let src = Rect::from_xywh(32.0, 32.0, 16.0, 16.0);
                        let dst = Rect::from_xywh(0.0, 0.0, f64::from(shown), f64::from(shown));
                        draw(painter, &sheet, src, dst, FilterQuality::Medium);
                    })
                    .expect("the frame renders")
                    .pixels;
                let at = |x: u32, y: u32| {
                    let at = (y * SIZE.0 + x) as usize * 4;
                    [pixels[at], pixels[at + 1]]
                };
                // The border is one texel of the `16 / shown` a pixel covers.
                let border = 255.0 * f64::from(shown) / 16.0;
                for along in 0..shown - 1 {
                    for (x, y) in [(shown - 1, along), (along, shown - 1)] {
                        let [red, green] = at(x, y);
                        assert!(
                            red == 0 && (f64::from(green) - border).abs() <= 2.0,
                            "{side} at {shown}, pixel {x}, {y}: red {red}, green {green}"
                        );
                    }
                    assert_eq!(at(along, 0), [0, 0], "{side} at {shown}, inside");
                }
            }
        }
    }
}

/// A white line along the last column and the last row of an image keeps its light when the image
/// is shown smaller, from a page and from a texture of its own: the columns past it, which fill
/// its cells, repeat it and add none. The last texel of a level may be a part of one that the
/// sampler takes for a whole one, so at some scales the line is dimmer, as the last case is.
///
/// Red-check: give `PendingMipmaps` the texture's sides for the image's in `upload_standalone`, or
/// answer `None` in `PackedLevels::edge_shares`, and the line is up to eight times as bright.
/// ```diff
/// src/resources/texture_cache.rs
///  texture: texture.clone(),
/// -image: [width, height],
/// +image: [held_width, held_height],
/// ```
/// ```diff
/// src/resources/atlas/page_levels.rs
///  fn edge_shares(&self, axis: usize) -> Option<[u32; 2]> {
/// +if true {
/// +return None;
/// +}
/// ```
#[test]
fn a_line_along_the_edge_of_an_image_keeps_its_light() {
    let mut stage = Stage::new(SIZE);
    for (side, shown, least) in [
        (1080, 48, 0.5),
        (1025, 32, 0.5),
        (1033, 64, 0.5),
        (1030, 100, 0.5),
        (249, 16, 0.5),
        (47, 6, 0.5),
        (1161, 116, 0.2),
    ] {
        let lined = image(side, |x, y| {
            let grey = if x.max(y) + 1 == side { 255 } else { 0 };
            [grey, grey, grey, 255]
        });
        let pixels = stage
            .frame(|painter| {
                let dst = Rect::from_xywh(0.0, 0.0, f64::from(shown), f64::from(shown));
                draw(painter, &lined, whole(&lined), dst, FilterQuality::Medium);
            })
            .expect("the frame renders")
            .pixels;
        let texels = f64::from(side) / f64::from(shown);
        let middle = shown / 2;
        for (x, y) in [(shown - 1, middle), (middle, shown - 1)] {
            let light = f64::from(pixels[((y * SIZE.0 + x) * 4) as usize]);
            let line = 255.0 / texels;
            assert!(
                light >= line * least && light <= line * 1.5,
                "{side} at {shown}, pixel {x}, {y}: {light}, a line of one texel is {line:.1}"
            );
        }
    }
}

/// The last column and row of an image that lies in whole cells run to its edge when it is drawn
/// larger: what is read past them repeats them, whether the upload wrote the image in one piece
/// or premultiplied it by bands.
///
/// Red-check: leave the column or the row out of `write_with_repeats`, or the repeats out of the
/// bands, and the edge fades to nothing.
/// ```diff
/// src/resources/texture_cache/rows.rs
/// -if past[0] > 0 {
/// +if false {
/// ```
/// ```diff
/// src/resources/texture_cache/rows.rs
/// -if past[1] > 0
/// +if false && past[1] > 0
/// ```
/// ```diff
/// src/resources/texture_cache.rs
/// -let repeats = [0, (held_width - width) as usize];
/// +let repeats = [0, 0];
/// ```
#[test]
fn an_enlarged_image_keeps_its_colour_to_the_edge() {
    let mut stage = Stage::new(SIZE);
    for alpha in [255, 128] {
        let image = image(300, |_, _| [200, 200, 200, alpha]);
        let pixels = stage
            .frame(|painter| {
                let src = Rect::from_xywh(290.0, 290.0, 10.0, 10.0);
                let dst = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
                draw(painter, &image, src, dst, FilterQuality::Medium);
            })
            .expect("the frame renders")
            .pixels;
        let at = |x: u32, y: u32| pixels[((y * SIZE.0 + x) * 4) as usize];
        assert!(at(50, 50) > 0);
        for (x, y) in [(99, 50), (50, 99), (99, 99)] {
            assert_eq!(at(x, y), at(50, 50), "alpha {alpha}, pixel {x}, {y}");
        }
    }
}
