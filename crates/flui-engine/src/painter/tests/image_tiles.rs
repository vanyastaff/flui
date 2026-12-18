//! An image larger than the texture side drawn in tiles, each with an apron of its
//! neighbours' texels (ADR-0457 §3): every route that draws a decoded image reads back as
//! the same image drawn as one texture.
use super::image_sampling::{Placement, Texels, draw_placed, painter, render};
use super::*;
use crate::resources::texture_cache::TextureKey;
use flui_foundation::geometry::{Matrix4, RRect};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, ClipOp, FilterQuality, Image, ImageRepeat, Paint},
    styling::Color,
};

/// A texture side of 22 leaves tiles of 18 texels with their two-texel apron.
const TILED_SIDE: u32 = 22;

/// The target the image is laid on, where the blend mode leaves the image visible on it.
const WHITE: [u8; 4] = [255; 4];

/// A 36x36 image, a 2x2 grid of equal tiles, with every texel distinct, a transparent
/// column across the seam between tiles and a checker in blue.
fn tiled_source() -> Texels {
    Texels::new(36, 36, |x, y| {
        let alpha = if x == 17 || x == 18 { 0 } else { 255 };
        [
            (x * 7) as u8,
            (y * 7) as u8,
            if (x + y) % 2 == 0 { 255 } else { 0 },
            alpha,
        ]
    })
}

/// A 40x30 image: three columns of 18, 18 and 4 texels and two rows of 18 and 12, so the
/// last tile of each axis is narrower than the others and the grid is not square.
fn uneven_source() -> Texels {
    Texels::new(40, 30, |x, y| {
        [
            (x * 6) as u8,
            (y * 8) as u8,
            ((x * 37 + y * 11) % 256) as u8,
            255,
        ]
    })
}

/// Rotated by 0.3 radians and magnified 1.6 times along x, 2.2 times along y. The offset
/// keeps the image's edges off the target's sample points: at `[40, 4]` the right edge passes
/// through a sample of pixel `(86, 47)`, which the whole quad and the tile's part then cover
/// or leave by their last bit.
fn tiled_placement() -> Placement {
    Placement::new([40.3, 4.6], 0.3, [1.6, 2.2])
}

/// Rotated by 0.3 radians and magnified 1.2 times along x, 1.3 times along y: room in the
/// target for a destination larger than the image.
fn wide_placement() -> Placement {
    Placement::new([30.3, 2.6], 0.3, [1.2, 1.3])
}

/// A pixel the tiled draw reads apart from the whole one.
#[derive(Debug)]
#[expect(
    dead_code,
    reason = "the fields are read through `Debug` in the failure message"
)]
struct Seam {
    index: usize,
    tiled: [u8; 4],
    whole: [u8; 4],
}

/// Draws `texels` through `draw` over `clear` once with the texture side lowered to
/// [`TILED_SIDE`], so the image is tiled into the `grid` of `(columns, rows, side)`, and once
/// as one texture, at `Low` (bilinear) and at `High` (the cubic): no pixel differs by more
/// than two codes. The rasterizer snaps each part's corners to its subpixel grid apart from
/// the whole quad's, which moves the texel read by up to about `1/256` of a pixel: two codes
/// beside a transparent column. On an outer edge of the drawing the same snap moves a
/// multisample in or out of the quad, a quarter of the pixel's coverage, so a pixel that a
/// solid image drawn the same way covers only in part, tiled or whole, is left out.
fn assert_tiles_read_as_whole(
    case: &str,
    texels: &Texels,
    grid: (u32, u32, u32),
    clear: [u8; 4],
    draw: impl Fn(&mut Canvas, Image, &Paint),
) {
    let (device, queue) = test_device_and_queue();
    let clear_color = wgpu::Color {
        r: f64::from(clear[0]) / 255.0,
        g: f64::from(clear[1]) / 255.0,
        b: f64::from(clear[2]) / 255.0,
        a: f64::from(clear[3]) / 255.0,
    };
    let solid = [255 - clear[0], 255 - clear[1], 255 - clear[2], 255];
    let draw_both = |texels: &Texels, paint: &Paint| {
        let mut tiled_painter = painter(&device, &queue);
        tiled_painter.texture_cache_mut().set_max_side(TILED_SIDE);
        let image = texels.image();
        let tiled = render(&mut tiled_painter, &device, &queue, clear_color, |canvas| {
            draw(canvas, image.clone(), paint);
        });
        let layout = tiled_painter
            .texture_cache_mut()
            .get(&TextureKey::with_options(&image, false))
            .expect("the tiled image is cached")
            .tiles
            .as_ref()
            .expect("the image is drawn in tiles")
            .layout();
        assert_eq!(
            (layout.columns, layout.rows, layout.side),
            grid,
            "{case}: the grid"
        );
        let whole = render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            clear_color,
            |canvas| draw(canvas, texels.image(), paint),
        );
        (tiled, whole)
    };
    for quality in [FilterQuality::Low, FilterQuality::High] {
        let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
        let (tiled, whole) = draw_both(texels, &paint);
        let (tiled_cover, whole_cover) = draw_both(&texels.filled(solid), &paint);
        let near = |a: &[u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
        let fully = |pixel: &[u8; 4]| near(pixel, clear) || near(pixel, solid);
        let interior = tiled_cover
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(whole_cover.pixels.as_chunks::<4>().0)
            .map(|(tiled, whole)| fully(tiled) && fully(whole))
            .collect::<Vec<bool>>();
        let seams = tiled
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(whole.pixels.as_chunks::<4>().0)
            .enumerate()
            .filter(|(index, _)| interior[*index])
            .filter(|(_, (a, b))| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
            .map(|(index, (tiled, whole))| Seam {
                index,
                tiled: *tiled,
                whole: *whole,
            })
            .collect::<Vec<Seam>>();
        assert!(
            seams.is_empty(),
            "{case}, {quality:?}: {} pixels differ from the image drawn whole: {:?}",
            seams.len(),
            &seams[..seams.len().min(8)]
        );
        let drawn = whole
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| !near(pixel, clear))
            .count();
        let edge = interior.iter().filter(|inside| !**inside).count();
        assert!(
            edge < drawn / 4,
            "{case}, {quality:?}: {edge} edge pixels left out of {drawn} drawn"
        );
        assert!(
            drawn > 2000,
            "{case}, {quality:?}: the image covers the target: {drawn}"
        );
    }
}

/// An image past the texture side is drawn in tiles and reads back as the same image drawn
/// as one texture, along the two seams and everywhere else, under a rotation and a scale
/// that differs per axis.
///
/// Red-check: set `TILE_APRON` to `0`, or fill the apron by repeating each tile's own edge
/// texel in `TileGrid::upload`, and pixels along the seams differ.
#[test]
fn oversized_image_tiles_without_seams() {
    let placement = tiled_placement();
    assert_tiles_read_as_whole(
        "draw_image",
        &tiled_source(),
        (2, 2, 18),
        WHITE,
        |canvas, image, paint| {
            draw_placed(canvas, image, &placement, paint.filter_quality, None);
        },
    );
}

/// A source rectangle that starts inside a tile and ends inside the narrow last one, of an
/// image whose grid is three columns by two rows: each part maps to its own share of the
/// destination and its own tile.
///
/// Red-check: drop `- src.left()` from the fractions `LoadedImage::append` cuts at, or read
/// `TileLayout::index` as `column * rows + row`, and the parts land on the wrong texels.
#[test]
fn a_region_of_a_tiled_image_reads_as_the_region_of_the_whole() {
    let placement = tiled_placement();
    assert_tiles_read_as_whole(
        "draw_image_region",
        &uneven_source(),
        (3, 2, 18),
        WHITE,
        |canvas, image, paint| {
            canvas.save();
            canvas.transform(placement.matrix);
            canvas.draw_image_region(
                image,
                Rect::from_ltrb(5.0, 3.0, 38.0, 27.0),
                Rect::from_xywh(0.0, 0.0, 33.0, 24.0),
                Some(paint),
            );
            canvas.restore();
        },
    );
}

/// The other routes that draw a decoded image cut each of their quads at the tiles: a
/// repeat, a nine-slice and a sprite of an atlas.
#[test]
fn every_image_route_draws_a_tiled_image_as_the_whole() {
    let placement = wide_placement();
    assert_tiles_read_as_whole(
        "draw_image_repeat",
        &uneven_source(),
        (3, 2, 18),
        WHITE,
        |canvas, image, paint| {
            canvas.save();
            canvas.transform(placement.matrix);
            canvas.draw_image_repeat(
                image,
                Rect::from_xywh(0.0, 0.0, 70.0, 50.0),
                ImageRepeat::Repeat,
                Some(paint),
            );
            canvas.restore();
        },
    );
    assert_tiles_read_as_whole(
        "draw_image_nine_slice",
        &uneven_source(),
        (3, 2, 18),
        WHITE,
        |canvas, image, paint| {
            canvas.save();
            canvas.transform(placement.matrix);
            canvas.draw_image_nine_slice(
                image,
                Rect::from_ltrb(10.0, 8.0, 30.0, 22.0),
                Rect::from_xywh(0.0, 0.0, 70.0, 50.0),
                Some(paint),
            );
            canvas.restore();
        },
    );
    assert_tiles_read_as_whole(
        "draw_atlas",
        &uneven_source(),
        (3, 2, 18),
        WHITE,
        |canvas, image, paint| {
            canvas.save();
            canvas.transform(placement.matrix);
            canvas.draw_atlas(
                image,
                vec![Rect::from_ltrb(4.0, 4.0, 38.0, 26.0)],
                vec![Matrix4::translation(3.0, 5.0, 0.0) * Matrix4::scaling(1.5, 1.4, 1.0)],
                None,
                BlendMode::SrcOver,
                Some(paint),
            );
            canvas.restore();
        },
    );
}

/// Under an antialiased clip, a blend mode whose partial coverage must not fold into the
/// source alpha draws each image quad in isolation and composites it through the portable
/// compositor (`flush_coverage_run`): each tile there binds its own texture.
///
/// Red-check: bind `cached.view` in place of `tile_view(key.tile())` in
/// `flush_coverage_run` and every tile reads the first tile's texels.
#[test]
fn a_tiled_image_under_an_isolated_coverage_blend_draws_each_tile() {
    let placement = tiled_placement();
    for mode in [BlendMode::Src, BlendMode::Plus] {
        assert_tiles_read_as_whole(
            &format!("{mode:?} under a rounded clip"),
            &tiled_source(),
            (2, 2, 18),
            // Plus over white stays white: the image is laid on black.
            [0, 0, 0, 255],
            |canvas, image, paint| {
                canvas.save();
                canvas.transform(placement.matrix);
                canvas.clip_rrect_with(
                    RRect::from_rect_xy(Rect::from_ltrb(1.5, 1.5, 34.5, 34.5), 6.0, 4.0),
                    ClipOp::Intersect,
                    Clip::AntiAlias,
                );
                canvas.draw_image(
                    image,
                    Rect::from_xywh(0.0, 0.0, 36.0, 36.0),
                    Some(&paint.clone().with_blend_mode(mode)),
                );
                canvas.restore();
            },
        );
    }
}

/// The tiles of an image are one entry of the cache: charged together, as many bytes as
/// the four tiles with their aprons hold, and evicted together through the key of any one.
#[test]
fn oversized_image_tiles_are_charged_and_evicted_as_one_entry() {
    let (device, queue) = test_device_and_queue();
    let texels = tiled_source();
    let image = texels.image();
    let mut painter = painter(&device, &queue);
    painter.texture_cache_mut().set_max_side(TILED_SIDE);
    let _frame = render(
        &mut painter,
        &device,
        &queue,
        wgpu::Color::WHITE,
        |canvas| {
            draw_placed(
                canvas,
                image.clone(),
                &tiled_placement(),
                FilterQuality::Low,
                None,
            );
        },
    );
    let key = TextureKey::with_options(&image, false);
    let cache = painter.texture_cache_mut();
    assert_eq!(cache.entries(), 1, "four tiles, one entry");
    let tile_bytes = (18 + 4) * (18 + 4) * 4;
    assert_eq!(
        cache
            .get(&key)
            .expect("the tiled image is cached")
            .size_bytes,
        4 * tile_bytes
    );
    assert!(
        cache.get(&key.with_tile(3)).is_some(),
        "a tile's key reaches its image's entry"
    );
    assert!(cache.evict_entry(&key.with_tile(3)));
    assert_eq!(cache.entries(), 0, "evicting one tile evicts the image");
    assert!(cache.get(&key).is_none());
}

/// A `KTX2` image past the texture side is not tiled, its blocks having no apron, and is
/// refused as too large: the cache holds nothing for it and stores no decode refusal.
#[test]
fn a_ktx2_image_past_the_texture_side_is_refused_not_tiled() {
    use flui_painting::paint::{Ktx2Format, Ktx2Image};

    let (device, queue) = test_device_and_queue();
    let texels = uneven_source();
    let encoded = Ktx2Image::encode(
        Ktx2Format::Rgba8Unorm,
        40,
        30,
        &[texels
            .image()
            .content()
            .pixel_bytes()
            .expect("decoded pixels")],
    )
    .expect("a one-level RGBA8 KTX2 encodes");
    let image = Image::from_ktx2_bytes(&encoded).expect("the KTX2 image parses");
    let mut painter = painter(&device, &queue);
    painter.texture_cache_mut().set_max_side(TILED_SIDE);
    let cache = painter.texture_cache_mut();
    assert!(!cache.needs_tiles(&image), "a KTX2 image is never tiled");
    let refusal = cache.load_image(&image).map(|_| ());
    assert!(
        matches!(
            refusal,
            Err(crate::resources::texture_cache::TextureLoadError::Invalid(
                _
            ))
        ),
        "{refusal:?}"
    );
    assert_eq!(cache.entries(), 0);
    assert_eq!(cache.refusals_kept(), 0, "too large is no decode refusal");
}

/// An image with a range is not tiled: its map is read at the whole image's coordinates,
/// which a tile's do not give. Past the texture side it is refused as too large, and the
/// cache holds nothing for it.
#[test]
fn a_ranged_image_past_the_texture_side_is_refused_not_tiled() {
    let (device, queue) = test_device_and_queue();
    let image = uneven_source()
        .image()
        .try_with_range(flui_painting::paint::ImageRange::Hdr)
        .expect("a decoded image takes an HDR range");
    let mut painter = painter(&device, &queue);
    painter.texture_cache_mut().set_max_side(TILED_SIDE);
    let cache = painter.texture_cache_mut();
    assert!(!cache.needs_tiles(&image), "a ranged image is never tiled");
    let refusal = cache.load_image(&image).map(|_| ());
    assert!(
        matches!(
            refusal,
            Err(crate::resources::texture_cache::TextureLoadError::Invalid(
                _
            ))
        ),
        "{refusal:?}"
    );
    assert_eq!(cache.entries(), 0);
}
