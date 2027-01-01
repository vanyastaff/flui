//! Tests for the `Image` widget's synchronous path: the size it lays out at,
//! and what its builders hand the image it draws, on its first frame and on a
//! rebuild.
//!
//! Every test below uses `Image::from_image`, whose provider has no cache key
//! and resolves inline in `build`.
//! `tests/image_background.rs` covers the decodes on the background lanes, and
//! `tests/image_async.rs` the keyed images that load through the runtime's cache.

use crate::common::{drawn_image_sizes, in_window};
use flui_foundation::geometry::{Rect, Size};
use flui_painting::paint::Image as PixelImage;
use flui_testing::scenario::Tester;
use flui_widgets::{Center, Image};

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

/// Solid-color RGBA8 image of given pixel dimensions. Each pixel is opaque
/// white. PixelImage::from_rgba8 panics if the byte count is wrong, so a
/// compile-time-unsatisfied length would be caught immediately.
fn solid_image(width: u32, height: u32) -> PixelImage {
    PixelImage::from_rgba8(
        width,
        height,
        vec![255u8; width as usize * height as usize * 4],
    )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn a_decoded_image_is_laid_out_at_its_own_size() {
    let mut t = Tester::mount(Center::new().child(Image::from_image(solid_image(4, 6))));
    assert_eq!(drawn_image_sizes(&mut t), [Size::new(4.0, 6.0)]);
    t.finish();
}

/// The placement builders reach the painted scene through the mounted
/// `RenderImage`, on create and on update; the last of a slice and a fitted
/// builder wins.
#[test]
fn image_placement_builders_reach_the_painted_scene() {
    use flui_painting::DrawOp;
    use flui_painting::paint::ImageRepeat;
    use flui_painting::{Alignment, BoxFit};

    let regions = |t: &mut Tester| {
        t.frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::ImageRegion { region, .. } => {
                    let region = command.payload(*region);
                    Some((region.dst, region.repeat))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let center = Rect::from_ltrb(1.0, 1.0, 3.0, 3.0);
    let mut t = in_window(
        Image::from_image(solid_image(4, 4))
            .repeat(ImageRepeat::Repeat)
            .center_slice(center),
        20,
        10,
    );
    assert_eq!(regions(&mut t).len(), 9, "a slice paints its nine regions");

    t.replace_root(
        Image::from_image(solid_image(4, 4))
            .center_slice(center)
            .fit(BoxFit::Contain)
            .alignment(Alignment::TOP_LEFT)
            .repeat(ImageRepeat::RepeatX),
    );
    assert_eq!(
        regions(&mut t),
        [(Rect::from_ltrb(0.0, 0.0, 20.0, 10.0), ImageRepeat::RepeatX)],
        "a later fitted builder replaces the slice and repeats across"
    );
    t.finish();
}

/// A provider swapped on a mounted `Image` replaces what it shows: the update path pushes the
/// image as the create path does.
#[test]
fn a_swapped_provider_replaces_the_image_shown() {
    let shown = |width, height| Center::new().child(Image::from_image(solid_image(width, height)));
    let mut t = Tester::mount(shown(4, 4));
    assert_eq!(drawn_image_sizes(&mut t), [Size::new(4.0, 4.0)]);
    t.replace_root(shown(9, 6));
    assert_eq!(drawn_image_sizes(&mut t), [Size::new(9.0, 6.0)]);
    t.finish();
}

/// The colour, blend mode and opacity builders reach the drawn image on mount,
/// and a rebuild that changes only one of them repaints it: the image's pixels
/// stay the same handle across rebuilds, so nothing else marks the image dirty
/// and a missed repaint would leave the previous frame's draw in the scene.
#[test]
fn changing_an_images_colour_blend_mode_or_opacity_repaints_it() {
    use flui_painting::DrawOp;
    use flui_painting::paint::{BlendMode, ColorFilter};
    use flui_painting::styling::Color;

    let pixels = solid_image(4, 4);
    let image = || Image::from_image(pixels.clone());
    let drawn = |t: &mut Tester| {
        t.frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::ImageRegion { region, paint, .. } => Some((
                    command.payload(*region).filter,
                    paint.as_deref().map(|paint| paint.color),
                )),
                _ => None,
            })
            .collect::<Vec<(Option<ColorFilter>, Option<Color>)>>()
    };
    let tint = |blend_mode| {
        Some(ColorFilter::Mode {
            color: Color::GREEN,
            blend_mode,
        })
    };
    let half = Some(Color::WHITE.with_opacity(0.5));

    let all = || {
        image()
            .color(Color::GREEN)
            .color_blend_mode(BlendMode::Modulate)
            .opacity(0.5)
    };
    let mut t = Tester::mount(all());
    assert_eq!(
        drawn(&mut t),
        [(tint(BlendMode::Modulate), half)],
        "mounted with every property"
    );
    let rows = [
        (
            "the opacity unset",
            image()
                .color(Color::GREEN)
                .color_blend_mode(BlendMode::Modulate),
            (tint(BlendMode::Modulate), None),
        ),
        (
            "the blend mode unset",
            image().color(Color::GREEN),
            (tint(BlendMode::SrcIn), None),
        ),
        ("the colour unset", image(), (None, None)),
        ("an opacity", image().opacity(0.5), (None, half)),
        (
            "a colour",
            image().color(Color::GREEN).opacity(0.5),
            (tint(BlendMode::SrcIn), half),
        ),
        ("a blend mode", all(), (tint(BlendMode::Modulate), half)),
    ];
    for (case, view, expected) in rows {
        t.replace_root(view);
        assert_eq!(drawn(&mut t), [expected], "{case}");
    }
    t.finish();
}

/// `Image::invert_colors` reaches the drawn image on mount, composed after the
/// tint into one filter, and a rebuild that changes only the inversion repaints
/// it, in both directions.
#[test]
fn changing_an_images_inversion_repaints_it() {
    use flui_painting::DrawOp;
    use flui_painting::paint::{BlendMode, ColorFilter, ColorMatrix};
    use flui_painting::styling::Color;

    let pixels = solid_image(4, 4);
    let image = || Image::from_image(pixels.clone());
    let drawn = |t: &mut Tester| {
        t.frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::ImageRegion { region, .. } => Some(command.payload(*region).filter),
                _ => None,
            })
            .collect::<Vec<Option<ColorFilter>>>()
    };
    let invert = ColorMatrix::invert();
    let tinted_then_inverted = Some(ColorFilter::mode_then_matrix(
        Color::GREEN,
        BlendMode::SrcIn,
        invert,
    ));

    let mut t = Tester::mount(image().color(Color::GREEN).invert_colors(true));
    assert_eq!(
        drawn(&mut t),
        [tinted_then_inverted],
        "mounted tinted and inverted"
    );
    let rows = [
        (
            "the inversion unset",
            image().color(Color::GREEN),
            Some(ColorFilter::mode(Color::GREEN, BlendMode::SrcIn)),
        ),
        (
            "the inversion set again",
            image().color(Color::GREEN).invert_colors(true),
            tinted_then_inverted,
        ),
        (
            "the colour unset",
            image().invert_colors(true),
            Some(ColorFilter::matrix(invert)),
        ),
        ("neither", image().invert_colors(false), None),
    ];
    for (case, view, expected) in rows {
        t.replace_root(view);
        assert_eq!(drawn(&mut t), [expected], "{case}");
    }
    t.finish();
}

/// `Image::filter_quality` defaults to `FilterQuality::Low` and propagates
/// `FilterQuality::Medium` and `FilterQuality::High` to the recorded `DisplayList`,
/// repainting when changed on a rebuild without changing layout.
#[test]
fn changing_an_images_filter_quality_repaints_and_records_it() {
    use flui_painting::DrawOp;
    use flui_painting::paint::FilterQuality;

    let pixels = solid_image(4, 4);
    let image = || Image::from_image(pixels.clone());
    let drawn_qualities = |t: &mut Tester| {
        t.frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::ImageRegion { paint, .. } => {
                    Some(paint.as_deref().map(|paint| paint.filter_quality))
                }
                _ => None,
            })
            .collect::<Vec<Option<FilterQuality>>>()
    };

    let mut t = Tester::mount(image());
    assert_eq!(drawn_qualities(&mut t), [None], "default Low omits Paint");

    t.replace_root(image().filter_quality(FilterQuality::Medium));
    assert_eq!(
        drawn_qualities(&mut t),
        [Some(FilterQuality::Medium)],
        "Medium reaches the DisplayList"
    );

    t.replace_root(image().filter_quality(FilterQuality::High));
    assert_eq!(
        drawn_qualities(&mut t),
        [Some(FilterQuality::High)],
        "High reaches the DisplayList"
    );

    t.replace_root(image().filter_quality(FilterQuality::Low));
    assert_eq!(
        drawn_qualities(&mut t),
        [None],
        "returning to Low clears the override"
    );
    t.finish();
}
