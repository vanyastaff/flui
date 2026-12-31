//! An image through a colour filter is a draw of the page's own pass, and one whose filter comes
//! to a product with one colour is a draw like any other image's (ADR-0501 §4).

use super::{clip_frames::Stage, *};
use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::{
        BlendMode, ColorFilter, ColorMatrix, GainMap, GainMapChannels, GainMapMetadata,
        GainMapPixels, Image, ImagePixels, ImageRange, ImageRepeat, Paint,
    },
    styling::Color,
};

const SIZE: (u32, u32) = (128, 64);
const SIDE: u32 = 16;

/// A picture of every alpha, its colours following their own gradients.
fn picture() -> Image {
    let texels = (0..SIDE * SIDE).flat_map(|at| {
        let (x, y) = (at % SIDE, at / SIDE);
        [x * 17, y * 17, 255 - x * 17, (x + y * SIDE) % 256].map(|channel| channel as u8)
    });
    Image::from_rgba8(SIDE, SIDE, texels.collect())
}

fn draw(painter: &mut FramePainter, image: &Image, left: u32, filter: ColorFilter, paint: &Paint) {
    let side = f64::from(SIDE);
    painter.draw_image_region(
        image,
        Rect::from_xywh(0.0, 0.0, side, side),
        Rect::from_xywh(f64::from(left), 8.0, side, side),
        None,
        ImageRepeat::NoRepeat,
        Some(filter),
        Some(paint),
    );
}

/// `filter` as one no draw folds into its own colour: followed by a matrix that changes nothing.
fn through_a_uniform(color: Color, blend_mode: BlendMode) -> ColorFilter {
    ColorFilter::ModeThenMatrix {
        color,
        blend_mode,
        matrix: ColorMatrix::identity(),
    }
}

fn page(painter: &mut FramePainter) {
    let whole = Rect::from_ltrb(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
    painter.draw_rect(whole, &Paint::fill(Color::rgb(90, 130, 170)));
}

/// The furthest two channels of the same place in `one` and `other` lie apart.
fn furthest(one: &[u8], other: &[u8]) -> u8 {
    let apart = std::iter::zip(one, other).map(|(one, other)| one.abs_diff(*other));
    apart.max().unwrap_or(0)
}

/// Every mode of a filter, of an opaque, a translucent and a clear colour, under a translucent
/// tinted paint, shows what the blend's own arithmetic does, whether the draw carries it or a
/// uniform does.
///
/// Red-check: give `SrcAtop` its product for a translucent colour, or `DstOut` the alpha and not
/// what is left of it.
///
/// ```diff
/// src/record/image_source.rs
/// -BlendMode::SrcAtop if alpha == 1.0 => (true, source),
/// +BlendMode::SrcAtop => (true, source),
/// ```
///
/// ```diff
/// src/record/image_source.rs
/// -BlendMode::DstOut => (false, [1.0 - alpha; 4]),
/// +BlendMode::DstOut => (false, [alpha; 4]),
/// ```
#[test]
fn a_filter_a_draw_carries_shows_what_the_uniforms_arithmetic_does() {
    let image = picture();
    let paint = Paint::fill(Color::rgba(230, 200, 255, 190));
    let mut stage = Stage::new(SIZE);
    for alpha in [255, 140, 0] {
        let color = Color::rgba(200, 40, 90, alpha);
        for &blend_mode in flui_painting::testing::EVERY_BLEND_MODE {
            let mut shown = |filter: ColorFilter| {
                let frame = stage.frame(|painter| {
                    page(painter);
                    draw(painter, &image, 8, filter, &paint);
                });
                frame.expect("the frame renders").pixels
            };
            let carried = shown(ColorFilter::Mode { color, blend_mode });
            let bound = shown(through_a_uniform(color, blend_mode));
            let apart = furthest(&carried, &bound);
            assert!(apart <= 1, "{blend_mode:?} of alpha {alpha}: {apart}");
        }
    }
}

/// A sprite's own colour, over which its image is the source, does what a filter of that colour
/// does by the mode that names the two the other way round.
///
/// Red-check: fold a sprite's mode as a filter's, its operands not swapped.
///
/// ```diff
/// src/record/image_source.rs
/// -operands_swapped(mode).and_then(|mode| {
/// +Some(mode).and_then(|mode| {
/// ```
#[test]
fn a_sprites_colour_is_blended_beneath_its_image() {
    let image = picture();
    let side = f64::from(SIDE);
    let source = [Rect::from_xywh(0.0, 0.0, side, side)];
    let place = [Matrix4::translation(8.0, 8.0, 0.0)];
    let mut stage = Stage::new(SIZE);
    for alpha in [255, 140] {
        let color = Color::rgba(200, 40, 90, alpha);
        for (mode, swapped) in [
            (BlendMode::SrcIn, BlendMode::DstIn),
            (BlendMode::DstIn, BlendMode::SrcIn),
            (BlendMode::SrcOut, BlendMode::DstOut),
            (BlendMode::DstOut, BlendMode::SrcOut),
            (BlendMode::SrcAtop, BlendMode::DstAtop),
            (BlendMode::DstAtop, BlendMode::SrcAtop),
            (BlendMode::SrcOver, BlendMode::DstOver),
            (BlendMode::Modulate, BlendMode::Modulate),
        ] {
            let sprite = stage.frame(|painter| {
                page(painter);
                painter.draw_atlas_painted(&image, &source, &place, Some(&[color]), mode, None);
            });
            let filtered = stage.frame(|painter| {
                page(painter);
                let paint = Paint::fill(Color::WHITE);
                draw(
                    painter,
                    &image,
                    8,
                    through_a_uniform(color, swapped),
                    &paint,
                );
            });
            let [sprite, filtered] =
                [sprite, filtered].map(|frame| frame.expect("the frame renders").pixels);
            let apart = furthest(&sprite, &filtered);
            assert!(apart <= 1, "{mode:?} of alpha {alpha}: {apart}");
        }
    }
}

/// A row of icons, each tinted by a colour of its own, is one draw; a row through one matrix is
/// too, and one through a matrix an icon a draw for each; all in the page's one pass.
///
/// Red-check: leave `SrcIn` out of `Product::of_destination`, or `next.filter == first.filter`
/// out of a batch of images.
///
/// ```diff
/// src/record/image_source.rs
/// -BlendMode::SrcIn => (true, source),
/// ```
///
/// ```diff
/// src/replay/flush.rs
/// -&& next.filter == first.filter
/// ```
#[test]
fn a_row_of_filtered_icons_is_drawn_in_the_pages_pass() {
    let image = picture();
    let paint = Paint::fill(Color::WHITE);
    let mut stage = Stage::new(SIZE);
    let mut row = |filter: &dyn Fn(u32) -> ColorFilter| {
        let frame = stage.frame(|painter| {
            page(painter);
            for icon in 0..6 {
                draw(painter, &image, 4 + icon * 20, filter(icon), &paint);
            }
        });
        let work = frame.expect("the frame renders").work;
        (work.render_passes, work.draws)
    };
    let tint = |icon: u32| Color::rgb(icon as u8 * 40, 90, 200);
    let tinted = |icon| ColorFilter::Mode {
        color: tint(icon),
        blend_mode: BlendMode::SrcIn,
    };
    assert_eq!(row(&tinted), (1, 2), "the page and the tinted row");
    let one_filter = |_| through_a_uniform(tint(3), BlendMode::SrcIn);
    assert_eq!(
        row(&one_filter),
        (1, 2),
        "the page and the row of one filter"
    );
    let six_filters = |icon| through_a_uniform(tint(icon), BlendMode::SrcIn);
    assert_eq!(row(&six_filters), (1, 7), "the page and six filters");
}

/// A picture whose samples pass 1.0 and lie below 0.0, and a colour outside the target's gamut,
/// are held to 0.0 to 1.0 by a filter as they are by the uniform's arithmetic.
///
/// Red-check: fold a filter over such a picture (`LoadedImage::past_one`), or one of such a colour.
///
/// ```diff
/// src/record/batches/images.rs
/// -past_one: cached.range.is_some() || crate::shaders::is_extended_range(texture.format()),
/// +past_one: false,
/// ```
///
/// ```diff
/// src/record/image_source.rs
/// -if !color.iter().all(|channel| (0.0..=1.0).contains(channel)) {
/// -return None;
/// -}
/// ```
#[test]
fn a_filter_holds_what_lies_past_the_range_of_the_target() {
    // 1.5, -0.25, 0.5 and 1.0 in half floats.
    let texel = [0x3E00_u16, 0xB400, 0x3800, 0x3C00].map(u16::to_le_bytes);
    let texels = texel.as_flattened().repeat((SIDE * SIDE) as usize);
    let wide = Image::try_from_pixels(SIDE, SIDE, texels, ImagePixels::Rgba16Float)
        .expect("a picture of half floats");
    let map = GainMapPixels::try_new(
        SIDE,
        SIDE,
        GainMapChannels::One,
        vec![200; (SIDE * SIDE) as usize],
    );
    let map = GainMap::try_new(map.expect("a map"), GainMapMetadata::new(0.0, 2.0));
    let gained = Image::solid_color(SIDE, SIDE, Color::rgb(100, 220, 240))
        .try_with_range(ImageRange::GainMapped(map.expect("metadata")))
        .expect("the map fits its base");
    let white = Image::from_rgba8(SIDE, SIDE, vec![255; (SIDE * SIDE * 4) as usize]);
    let paint = Paint::fill(Color::rgb(128, 128, 128));
    let mut stage = Stage::new(SIZE);
    // Opaque, so that the matrix, which holds the colour without its alpha, holds the same.
    let light = Color::rgb(230, 230, 230);
    let past_red = Color::display_p3(1.0, 0.0, 0.0, 1.0);
    assert!(past_red.is_extended());
    for (what, image, color) in [
        ("a picture", &wide, light),
        ("a gained picture", &gained, light),
        ("a colour", &white, past_red),
    ] {
        for &blend_mode in flui_painting::testing::EVERY_BLEND_MODE {
            let mut shown = |filter: ColorFilter| {
                let frame = stage.frame(|painter| {
                    painter.sample_images_for(4.0);
                    draw(painter, image, 8, filter, &paint);
                });
                frame.expect("the frame renders").pixels
            };
            let carried = shown(ColorFilter::Mode { color, blend_mode });
            let bound = shown(through_a_uniform(color, blend_mode));
            let apart = furthest(&carried, &bound);
            assert!(apart <= 1, "{what} past the range, {blend_mode:?}: {apart}");
        }
    }
}
