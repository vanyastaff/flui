//! Tests for the `Image` widget's synchronous path: the size it lays out at,
//! and what its builders hand the image it draws, on its first frame and on a
//! rebuild.
//!
//! Every test below uses `Image::from_image`, whose provider has no cache key
//! and resolves inline in `build`.
//! `tests/image_background.rs` covers the decodes on the background lanes, and
//! `tests/image_async.rs` the keyed images that load through the runtime's cache.

use crate::common::{lay_out, loose, size};
use flui_painting::paint::Image as PixelImage;
use flui_widgets::Image;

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

fn image_from_decoded_lays_out_at_intrinsic_size() {
    // A 4×6-pixel image under unconstrained (loose 1000×1000) layout should
    // occupy exactly its intrinsic size: 4×6 logical pixels. Asserts that the
    // provider resolved successfully (a 0×0 result means the provider failed).
    let laid = lay_out(Image::from_image(solid_image(4, 6)), loose(1000.0));
    assert_eq!(laid.size(laid.root()), size(4.0, 6.0));
}

/// The placement builders reach the painted scene through the mounted
/// `RenderImage`, on create and on update; the last of a slice and a fitted
/// builder wins.
fn image_placement_builders_reach_the_painted_scene() {
    use crate::common::tight;
    use flui_foundation::geometry::Rect;
    use flui_painting::DrawOp;
    use flui_painting::paint::ImageRepeat;
    use flui_painting::{Alignment, BoxFit};

    let regions = |laid: &crate::common::LaidOut| {
        laid.draw_ops()
            .into_iter()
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
    let mut laid = lay_out(
        Image::from_image(solid_image(4, 4))
            .repeat(ImageRepeat::Repeat)
            .center_slice(center),
        tight(20.0, 10.0),
    );
    assert_eq!(regions(&laid).len(), 9, "a slice paints its nine regions");

    laid.pump_widget(
        Image::from_image(solid_image(4, 4))
            .center_slice(center)
            .fit(BoxFit::Contain)
            .alignment(Alignment::TOP_LEFT)
            .repeat(ImageRepeat::RepeatX),
    );
    assert_eq!(
        regions(&laid),
        [(Rect::from_ltrb(0.0, 0.0, 20.0, 10.0), ImageRepeat::RepeatX)],
        "a later fitted builder replaces the slice and repeats across"
    );
}

// ---------------------------------------------------------------------------
// Post-mount provider swap / reconfiguration
//
// Every OTHER sync test in this file only exercises the FIRST frame. These
// two mount, then drive a SECOND frame that changes the resolved image,
// proving the update path (not just the create path) wires correctly.
// ---------------------------------------------------------------------------

fn image_widget_sync_provider_swap_replaces_the_displayed_image_not_the_stale_one() {
    // `RawImage::update_render_object` always pushes the freshly resolved
    // image (`render.set_image(self.image.clone())`) on every rebuild --
    // this proves that wiring survives an actual provider swap on an
    // already-mounted `Image`, not just at initial creation.
    let mut laid = lay_out(Image::from_image(solid_image(4, 4)), loose(1000.0));
    assert_eq!(laid.size(laid.root()), size(4.0, 4.0));

    laid.pump_widget(Image::from_image(solid_image(9, 6)));
    assert_eq!(
        laid.size(laid.current_root()),
        size(9.0, 6.0),
        "swapping to a differently-sized decoded image on an already-mounted \
         Image must update the render object's displayed content, not keep \
         painting/laying-out the stale first image",
    );
    assert!(
        laid.image_has_image(laid.current_root()),
        "the render object must carry the NEW image, not have cleared to \
         the empty placeholder",
    );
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
    use flui_testing::scenario::Tester;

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
    use flui_testing::scenario::Tester;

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

/// The `Image` widget: an eagerly decoded image lays out at its intrinsic size, and a
/// synchronous provider swap replaces the displayed image rather than keeping the stale one.
#[test]
fn image_widget_decoded_size_and_provider_swap() {
    image_from_decoded_lays_out_at_intrinsic_size();
    image_widget_sync_provider_swap_replaces_the_displayed_image_not_the_stale_one();
    image_placement_builders_reach_the_painted_scene();
}

/// `Image::filter_quality` defaults to `FilterQuality::Low` and propagates
/// `FilterQuality::Medium` and `FilterQuality::High` to the recorded `DisplayList`,
/// repainting when changed on a rebuild without changing layout.
#[test]
fn changing_an_images_filter_quality_repaints_and_records_it() {
    use flui_painting::DrawOp;
    use flui_painting::paint::FilterQuality;
    use flui_testing::scenario::Tester;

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
