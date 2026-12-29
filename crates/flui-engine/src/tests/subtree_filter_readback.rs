//! A filter over a subtree among the layers a node puts around it: which values open no group,
//! what the clip outside it cuts and lets it fill, and what an alpha and an offset above it do
//! (ADR-0447 §1, §2).

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_layer::{
    ClipRectLayer, ColorFilterLayer, ImageFilterLayer, Layer, LayerTree, OffsetLayer, OpacityLayer,
    PictureLayer,
};
use flui_painting::paint::{
    BlendMode, Clip, ColorAdjustment, ColorFilter, ColorMatrix, FilterAmount, FilterLength,
    ImageFilter, ImageSampling, ImageTransform, Paint, TileMode,
};
use flui_painting::{Canvas, styling::Color};

use super::support::renderer_or_skip;
use crate::headless::HeadlessRenderer;

const SIDE: u32 = 64;

/// Two boxes that overlap, so that a group around them shows.
fn boxes(at: (f64, f64)) -> Layer {
    let mut canvas = Canvas::new();
    for (shift, color) in [(0.0, Color::RED), (6.0, Color::BLUE)] {
        canvas.draw_rect(
            Rect::from_xywh(at.0 + shift, at.1 + shift, 14.0, 14.0),
            &Paint::fill(color).with_anti_alias(false),
        );
    }
    PictureLayer::new(canvas.finish()).into()
}

/// The boxes at `at` under `layers`, outermost first: the frame and its render passes.
fn drawn(renderer: &HeadlessRenderer, layers: &[Layer], at: (f64, f64)) -> (Vec<u8>, u64) {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let mut parent = tree.root();
    for layer in layers {
        parent = tree.push_child(parent, layer.clone());
    }
    tree.push_child(parent, boxes(at));
    let shown = renderer
        .render_layer_tree(&tree, (SIDE, SIDE))
        .expect("the frame draws");
    (shown, renderer.last_counters().gpu.render_passes)
}

fn pixel(shown: &[u8], (x, y): (u32, u32)) -> [u8; 4] {
    let at = ((y * SIDE + x) * 4) as usize;
    [shown[at], shown[at + 1], shown[at + 2], shown[at + 3]]
}

const PAGE: [u8; 4] = [255; 4];

fn image(filter: ImageFilter) -> Layer {
    ImageFilterLayer::new(filter).into()
}

fn recolored(filter: ColorFilter) -> Layer {
    ColorFilterLayer::new(filter).into()
}

fn blur(sigma: f64) -> ImageFilter {
    ImageFilter::blur(FilterLength::new(sigma))
}

/// The identity with `value` in its cell at `at`.
fn matrix(at: usize, value: f32) -> ColorMatrix {
    let mut cells = *ColorMatrix::identity().values();
    cells[at] = value;
    ColorMatrix::new(cells)
}

/// A filter that changes no pixel costs no pass and draws its content as it is, and one a step
/// from it opens its group. So does an opaque composite.
#[test]
fn an_identity_filter_opens_no_group() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let moved = |dx| ImageFilter::Transform {
        transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, dx, 0.0).expect("a translation"),
        sampling: ImageSampling::Linear,
    };
    let brighter =
        |by| ImageFilter::ColorAdjust(ColorAdjustment::Brightness(FilterAmount::new(by)));
    let rows = [
        (
            "a colour matrix",
            recolored(ColorFilter::Matrix(matrix(0, 1.0))),
            recolored(ColorFilter::Matrix(matrix(0, 0.5))),
        ),
        (
            "a transparent colour",
            recolored(ColorFilter::mode(Color::TRANSPARENT, BlendMode::SrcOver)),
            recolored(ColorFilter::mode(
                Color::rgba(0, 0, 0, 1),
                BlendMode::SrcOver,
            )),
        ),
        (
            "the destination alone",
            recolored(ColorFilter::mode(Color::GREEN, BlendMode::Dst)),
            recolored(ColorFilter::mode(Color::GREEN, BlendMode::SrcAtop)),
        ),
        (
            "a blur",
            image(blur(0.0)),
            image(ImageFilter::blur_directional(
                FilterLength::ZERO,
                FilterLength::new(1.0),
            )),
        ),
        (
            // A blur of any other mode draws its edges past them at a sigma of zero too.
            "a blur of decal edges",
            image(blur(0.0)),
            image(ImageFilter::blur_with_tile_mode(
                FilterLength::ZERO,
                FilterLength::ZERO,
                TileMode::Clamp,
            )),
        ),
        (
            "a dilation",
            image(ImageFilter::dilate(FilterLength::ZERO)),
            image(ImageFilter::dilate(FilterLength::new(1.0))),
        ),
        (
            "an erosion",
            image(ImageFilter::erode(FilterLength::ZERO)),
            image(ImageFilter::erode(FilterLength::new(1.0))),
        ),
        (
            "an image's colour matrix",
            image(ImageFilter::Matrix(matrix(0, 1.0))),
            image(ImageFilter::Matrix(matrix(0, 0.5))),
        ),
        ("an adjustment", image(brighter(0.0)), image(brighter(0.5))),
        ("a map", image(moved(0.0)), image(moved(1.0))),
        (
            "a chain",
            image(ImageFilter::Compose(vec![blur(0.0), moved(0.0)])),
            image(ImageFilter::Compose(vec![blur(0.0), moved(1.0)])),
        ),
        (
            "a composite",
            OpacityLayer::new(1.0).into(),
            OpacityLayer::new(0.5).into(),
        ),
    ];
    let at = (20.0, 20.0);
    let (plain, passes) = drawn(&renderer, &[], at);
    for (case, identity, beside) in rows {
        let (shown, taken) = drawn(&renderer, &[identity], at);
        assert_eq!(taken, passes, "{case} that changes nothing opens no group");
        assert!(
            shown == plain,
            "{case} that changes nothing draws its content"
        );
        let (_, taken) = drawn(&renderer, &[beside], at);
        assert!(taken > passes, "{case} that changes a pixel opens a group");
    }
}

/// A node's clip is outside its filter: it cuts the halo of a blur, where a clip inside would leave
/// it, and the content it cuts is blurred up to its edge.
#[test]
fn a_clip_outside_a_blur_cuts_the_halo() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    // The boxes cover 20 to 40; the clip leaves four pixels of halo on the left.
    let clip = ClipRectLayer::new(Rect::from_ltrb(16.0, 0.0, 30.0, 64.0), Clip::HardEdge);
    let (shown, _) = drawn(&renderer, &[clip.into(), image(blur(4.0))], (20.0, 20.0));
    for outside in [(14, 27), (15, 27), (30, 27), (31, 27)] {
        assert_eq!(
            pixel(&shown, outside),
            PAGE,
            "{outside:?} is outside the clip"
        );
    }
    let [red, green, ..] = pixel(&shown, (17, 27));
    assert!(
        red > 200 && (120..250).contains(&green),
        "the halo inside the clip: {red}, {green}"
    );
    let (unclipped, _) = drawn(&renderer, &[image(blur(4.0))], (20.0, 20.0));
    for inside in [(17, 27), (29, 27)] {
        assert_eq!(
            pixel(&shown, inside),
            pixel(&unclipped, inside),
            "the clip cuts the blurred picture and not what the blur reads, at {inside:?}"
        );
    }
}

/// A filter that colours transparent black fills the clip outside it, past the box it is over, and
/// not a pixel more. One that keeps it leaves the page there.
#[test]
fn a_mode_filter_fills_its_clip_and_no_more() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    // Adds an opaque alpha to every pixel.
    let filling = matrix(19, 1.0);
    let clip = Layer::from(ClipRectLayer::new(
        Rect::from_ltrb(8.0, 8.0, 48.0, 48.0),
        Clip::HardEdge,
    ));
    for (case, filter, corner) in [
        (
            "a mode that writes its colour",
            recolored(ColorFilter::mode(Color::GREEN, BlendMode::Src)),
            [0, 255, 0, 255],
        ),
        (
            "a mode that keeps to its content",
            recolored(ColorFilter::mode(Color::GREEN, BlendMode::SrcAtop)),
            PAGE,
        ),
        (
            "a colour matrix",
            recolored(ColorFilter::Matrix(filling)),
            [0, 0, 0, 255],
        ),
        (
            "an image's colour matrix",
            image(ImageFilter::Matrix(filling)),
            [0, 0, 0, 255],
        ),
        (
            "an adjustment",
            image(ImageFilter::ColorAdjust(ColorAdjustment::Matrix(filling))),
            [0, 0, 0, 255],
        ),
        (
            "a chain",
            image(ImageFilter::Compose(vec![
                blur(2.0),
                ImageFilter::Matrix(filling),
            ])),
            [0, 0, 0, 255],
        ),
        ("a blur", image(blur(2.0)), PAGE),
    ] {
        let (shown, _) = drawn(&renderer, &[clip.clone(), filter], (20.0, 20.0));
        for inside in [(8, 8), (47, 8), (8, 47), (47, 47)] {
            assert_eq!(
                pixel(&shown, inside),
                corner,
                "{case}: {inside:?} in the clip"
            );
        }
        for outside in [(7, 8), (8, 7), (48, 47), (47, 48)] {
            assert_eq!(
                pixel(&shown, outside),
                PAGE,
                "{case}: {outside:?} is outside"
            );
        }
    }
}

/// An alpha over an image filter is a group of its own around the filter's: the passes of the two add
/// up, save that the one that fills the outer target also draws the inner picture, and the filtered
/// picture fades as one.
#[test]
fn an_image_filter_under_an_alpha_is_two_groups() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let faded = Layer::from(OpacityLayer::new(0.5));
    let tinted = image(ImageFilter::Matrix(matrix(0, 0.5)));
    let at = (20.0, 20.0);
    let passes = |layers: &[Layer]| drawn(&renderer, layers, at).1;
    let none = passes(&[]);
    let (shown, both) = drawn(&renderer, &[faded.clone(), tinted.clone()], at);
    assert_eq!(
        both - none,
        (passes(&[faded]) - none) + (passes(std::slice::from_ref(&tinted)) - none) - 1
    );
    let (opaque, _) = drawn(&renderer, &[tinted], at);
    // On each box alone and where they overlap.
    for inside in [(22, 22), (30, 30), (38, 38)] {
        let (half, whole) = (pixel(&shown, inside), pixel(&opaque, inside));
        for channel in 0..3 {
            let expected = u8::midpoint(whole[channel], 255);
            assert!(
                half[channel].abs_diff(expected) <= 1,
                "{inside:?}: {half:?} is half of {whole:?} over the page"
            );
        }
    }
}

/// An offset above a filter moves what it draws and nothing else, a map it holds included.
#[test]
fn a_filtered_subtree_at_an_offset_paints_at_that_offset() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let magnify = ImageFilter::try_magnify(Point::new(12.0, 12.0), 1.5).expect("a scale");
    for (case, filter) in [
        ("a blur", blur(2.0)),
        ("a dilation", ImageFilter::dilate(FilterLength::new(2.0))),
        ("a map", magnify.clone()),
        (
            "a blur of a map",
            ImageFilter::Compose(vec![magnify, blur(1.0)]),
        ),
    ] {
        let filter = image(filter);
        let (still, _) = drawn(&renderer, std::slice::from_ref(&filter), (8.0, 8.0));
        let offset = OffsetLayer::new(Offset::new(16.0, 10.0));
        let (moved, _) = drawn(&renderer, &[offset.into(), filter], (8.0, 8.0));
        for y in 0..SIDE {
            for x in 0..SIDE {
                let expected = match (x.checked_sub(16), y.checked_sub(10)) {
                    (Some(x), Some(y)) => pixel(&still, (x, y)),
                    _ => PAGE,
                };
                assert_eq!(pixel(&moved, (x, y)), expected, "{case} at ({x}, {y})");
            }
        }
    }
}
