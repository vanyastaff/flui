//! Pixels of `RenderImage`'s colour, colour blend mode, inversion, opacity and
//! filter quality.
//!
//! A row mounts a 16 by 16 image over a blue backdrop, samples it, then sets
//! the property it is about on the mounted image and samples the next frame:
//! the first sample is the image with the property unset, so a property the
//! frame ignores, or a change the render object does not repaint, leaves the
//! second sample at the first. The left half of the image is opaque and the
//! right half fully transparent, drawn one texel to a pixel, so each sample
//! reads one texel's colour and nothing interpolated.
//!
//! It lives in the facade for the reason `composited_layer_update_readback`
//! does: it needs both the render pipeline and `flui_engine::HeadlessRenderer`.

use flui_engine::HeadlessRenderer;
use flui_foundation::RenderId;
use flui_foundation::geometry::Size;
use flui_objects::{RenderDecoratedBox, RenderImage};
use flui_painting::paint::{BlendMode, FilterQuality, Image};
use flui_painting::styling::{BoxDecoration, Color};
use flui_painting::{Alignment, BoxFit, ImagePlacement};
use flui_rendering::layout;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    pipeline::PipelineOwner,
    testing::{SceneHost, box_node, tree},
};

/// The surface's side, in device pixels; one logical pixel is one device pixel.
const SIDE: u32 = 16;
/// The opaque texels' colour.
const OPAQUE: [u8; 4] = [200, 100, 40, 255];
/// The backdrop's colour, which shows wherever the image paints nothing.
const BACKDROP: [u8; 4] = [0, 0, 255, 255];
/// A pixel of the opaque half.
const LEFT: usize = 4;
/// A pixel of the transparent half.
const RIGHT: usize = 12;
/// How far a channel may stray from its expected value: the blend of an
/// 8-bit colour through floating point rounds either way.
const TOLERANCE: u8 = 2;

/// The RGBA pixels at `LEFT` and `RIGHT` of the middle row, in that order.
type Samples = [[u8; 4]; 2];

/// The image: 16 by 16, its left 8 columns `OPAQUE`, its right 8 columns
/// transparent black.
fn half_transparent() -> Image {
    let mut bytes = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for _row in 0..SIDE {
        for column in 0..SIDE {
            bytes.extend_from_slice(if column < SIDE / 2 {
                &OPAQUE
            } else {
                &[0, 0, 0, 0]
            });
        }
    }
    Image::from_rgba8(SIDE, SIDE, bytes)
}

/// A mounted image over the backdrop, its renderer and its scene.
struct Mounted {
    owner: PipelineOwner,
    scene: SceneHost,
    image: RenderId,
    renderer: HeadlessRenderer,
    /// The kinds of the layers of the last frame sampled, in the tree's order.
    layer_kinds: Vec<&'static str>,
}

impl Mounted {
    /// Mounts `image`, stretched over the surface, over the backdrop.
    fn new(image: Image) -> Self {
        // No skip without an adapter: a readback that passes without one
        // proves nothing.
        let renderer =
            pollster::block_on(HeadlessRenderer::try_new()).expect("a GPU adapter for readback");
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let backdrop = Color::rgba(BACKDROP[0], BACKDROP[1], BACKDROP[2], BACKDROP[3]);
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(layout::Mounted::new(RenderDecoratedBox::new(
                BoxDecoration::with_color(backdrop),
            )))
            .child(
                box_node(RenderImage::from_image(
                    image,
                    ImagePlacement::fitted(BoxFit::Fill, Alignment::CENTER),
                ))
                .label("image"),
            ),
        );
        owner.set_root_id(Some(root));
        let side = f64::from(SIDE);
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(side, side))));
        let image = registry.get("image").expect("the image is labelled");
        Self {
            owner,
            scene: SceneHost::new(),
            image,
            renderer,
            layer_kinds: Vec::new(),
        }
    }

    /// Runs a frame and reads the pixels at `columns` of the middle row.
    fn sample_at<const N: usize>(&mut self, columns: [usize; N]) -> [[u8; 4]; N] {
        let layers = self
            .scene
            .run_frame(&mut self.owner)
            .expect("an image frame")
            .expect("the frame paints");
        let pixels = self
            .renderer
            .render_layer_tree(&layers, (SIDE, SIDE))
            .expect("the image readback");
        self.layer_kinds = layers
            .iter()
            .map(|(_, node)| node.layer().kind_name())
            .collect();
        let row = (SIDE / 2) as usize * SIDE as usize;
        columns.map(|x| {
            let at = (row + x) * 4;
            <[u8; 4]>::try_from(&pixels[at..at + 4]).expect("an RGBA pixel")
        })
    }

    /// Edits the mounted image, applying the impact the edit returns. Every
    /// row's edit changes a paint property from the value held, so it marks
    /// paint and nothing else.
    fn edit(&mut self, edit: impl FnOnce(&mut RenderImage) -> RenderUpdateImpact) {
        let impact = self
            .owner
            .update_render_object::<RenderImage>(self.image, edit);
        assert_eq!(
            impact,
            Some(RenderUpdateImpact::PAINT),
            "the labelled RenderImage marks paint only"
        );
    }
}

/// Whether `actual` is `expected` within `TOLERANCE` on every channel.
fn near(actual: [u8; 4], expected: [u8; 4]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= TOLERANCE)
}

#[track_caller]
fn assert_pixels(actual: Samples, expected: Samples, case: &str) {
    assert!(
        near(actual[0], expected[0]) && near(actual[1], expected[1]),
        "{case}: the opaque and the transparent half read {actual:?}, expected {expected:?}"
    );
}

/// The image with no property set: its own colour, and the backdrop through
/// its transparent half.
const UNSET: Samples = [OPAQUE, BACKDROP];

/// Mounts the image, holds that it paints `UNSET`, applies `edit` and returns
/// the next frame's samples.
fn after(edit: impl FnOnce(&mut RenderImage) -> RenderUpdateImpact) -> Samples {
    let mut mounted = Mounted::new(half_transparent());
    assert_pixels(mounted.sample_at([LEFT, RIGHT]), UNSET, "before the edit");
    mounted.edit(edit);
    mounted.sample_at([LEFT, RIGHT])
}

const GREEN: Color = Color::rgb(0, 255, 0);

/// A colour is blended into each pixel by its blend mode: source-in by
/// default (the colour where the image is), `Modulate` (the image's channels
/// times the colour's), `Src` (the colour everywhere, the transparent half
/// filled). Each differs from the untinted image on its opaque half.
fn an_image_is_tinted_by_its_colour_and_blend_mode() {
    let rows: [(&str, Option<BlendMode>, Samples); 3] = [
        ("the default mode", None, [[0, 255, 0, 255], BACKDROP]),
        (
            "Modulate",
            Some(BlendMode::Modulate),
            [[0, OPAQUE[1], 0, 255], BACKDROP],
        ),
        ("Src", Some(BlendMode::Src), [[0, 255, 0, 255]; 2]),
    ];
    for (case, mode, expected) in rows {
        let tinted = after(|image| {
            image.set_color(Some(GREEN))
                | mode.map_or(RenderUpdateImpact::NONE, |mode| {
                    image.set_color_blend_mode(mode)
                })
        });
        assert_pixels(tinted, expected, case);
    }
}

/// An opacity fades each pixel over what is behind it, and it applies after
/// the colour: a `Src` tint at one half is the colour at half over the
/// backdrop on both halves, where a fade before the tint would leave the
/// colour opaque.
fn an_image_is_faded_by_its_opacity() {
    let half = |over: [u8; 4], under: [u8; 4]| {
        [0, 1, 2].map(|channel| {
            u8::try_from((u16::from(over[channel]) + u16::from(under[channel])).div_ceil(2))
                .expect("the mean of two bytes is a byte")
        })
    };
    let faded = half(OPAQUE, BACKDROP);
    assert_pixels(
        after(|image| image.set_opacity(0.5)),
        [[faded[0], faded[1], faded[2], 255], BACKDROP],
        "the image at one half",
    );
    let tint = half([0, 255, 0, 255], BACKDROP);
    let tint = [tint[0], tint[1], tint[2], 255];
    assert_pixels(
        after(|image| {
            image.set_color(Some(GREEN))
                | image.set_color_blend_mode(BlendMode::Src)
                | image.set_opacity(0.5)
        }),
        [tint; 2],
        "a Src tint at one half",
    );
}

/// At zero opacity the backdrop shows everywhere, a tint that would fill the
/// transparent half included; a NaN opacity is zero.
fn an_image_of_zero_opacity_paints_nothing() {
    assert_pixels(
        after(|image| image.set_opacity(0.0)),
        [BACKDROP; 2],
        "the image",
    );
    assert_pixels(
        after(|image| {
            image.set_color(Some(GREEN))
                | image.set_color_blend_mode(BlendMode::Src)
                | image.set_opacity(0.0)
        }),
        [BACKDROP; 2],
        "a Src tint",
    );
    assert_pixels(
        after(|image| image.set_opacity(f64::NAN)),
        [BACKDROP; 2],
        "a NaN opacity, which is zero",
    );
}

/// The default blend mode keeps the transparent half transparent, where the
/// paint's own default, source-over, fills it with the colour.
fn a_tinted_image_keeps_its_transparent_pixels_transparent() {
    assert_pixels(
        after(|image| image.set_color(Some(GREEN))),
        [[0, 255, 0, 255], BACKDROP],
        "the default mode",
    );
    assert_pixels(
        after(|image| {
            image.set_color(Some(GREEN)) | image.set_color_blend_mode(BlendMode::SrcOver)
        }),
        [[0, 255, 0, 255]; 2],
        "SrcOver",
    );
}

/// A fully transparent colour in the default mode hides the image: source-in
/// takes the colour's alpha, which is zero.
fn a_fully_transparent_tint_with_src_in_hides_the_image() {
    assert_pixels(
        after(|image| image.set_color(Some(Color::TRANSPARENT))),
        [BACKDROP; 2],
        "a transparent colour",
    );
}

/// The inversion applies after the tint, as Flutter 3.50.4's Impeller wraps a
/// paint's colour filter in its inversion. On the opaque half a green tint
/// then the inversion reads the complement of the tinted pixel, where an
/// inversion before the tint reads the tint of the complement: in source-in
/// mode magenta against green, in `Modulate` (255, 155, 255) against
/// (0, 155, 0). The transparent half stays transparent, and the inversion
/// alone reads the complement of the image. The two compose in the draw's
/// own filter (ADR-0447 §9): the frame holds the layers of the untinted
/// image and no more.
fn an_inverted_tinted_image_inverts_after_the_tint() {
    let complement = |pixel: [u8; 4]| [255 - pixel[0], 255 - pixel[1], 255 - pixel[2], pixel[3]];
    let rows: [(&str, Option<BlendMode>, [u8; 4]); 3] = [
        ("the inversion alone", None, complement(OPAQUE)),
        (
            "the default mode",
            Some(BlendMode::SrcIn),
            [255, 0, 255, 255],
        ),
        (
            "Modulate",
            Some(BlendMode::Modulate),
            complement([0, OPAQUE[1], 0, 255]),
        ),
    ];
    for (case, mode, expected) in rows {
        let mut mounted = Mounted::new(half_transparent());
        assert_pixels(mounted.sample_at([LEFT, RIGHT]), UNSET, "before the edit");
        let untinted = mounted.layer_kinds.clone();
        mounted.edit(|image| {
            mode.map_or(RenderUpdateImpact::NONE, |mode| {
                image.set_color(Some(GREEN)) | image.set_color_blend_mode(mode)
            }) | image.set_invert_colors(true)
        });
        assert_pixels(mounted.sample_at([LEFT, RIGHT]), [expected, BACKDROP], case);
        assert_eq!(
            mounted.layer_kinds, untinted,
            "{case}: no layer beside the image's draw"
        );
    }
}

/// The texel left of the seam of `two_texels`.
const WEST: [u8; 4] = [255, 0, 0, 255];
/// The texel right of the seam of `two_texels`.
const EAST: [u8; 4] = [0, 0, 255, 255];

/// Two texels side by side, `WEST` and `EAST`, one texel high.
fn two_texels() -> Image {
    Image::from_rgba8(2, 1, [WEST, EAST].concat())
}

/// An image of two texels stretched over the surface shows each texel eight
/// pixels wide. Sampled nearest (`FilterQuality::None`), the pixels either
/// side of the seam read the two texels unmixed; at the default `Low`, and
/// at `Medium` and `High`, the pixel left of the seam, whose centre lies 0.44
/// of a texel east of the west texel's centre, mixes in the east texel, so its red and
/// blue are both far from either texel's.
fn an_upscaled_image_is_sampled_by_its_filter_quality() {
    const SEAM: [usize; 2] = [7, 8];
    let mixed = |pixel: [u8; 4]| pixel[0] < 215 && pixel[2] > 40;
    let mut mounted = Mounted::new(two_texels());
    let low = mounted.sample_at(SEAM);
    assert!(
        mixed(low[0]),
        "Low mixes the texels left of the seam: {low:?}"
    );
    mounted.edit(|image| image.set_filter_quality(FilterQuality::None));
    assert_pixels(
        mounted.sample_at(SEAM),
        [WEST, EAST],
        "None reads the texels unmixed",
    );
    for quality in [FilterQuality::Medium, FilterQuality::High] {
        mounted.edit(|image| image.set_filter_quality(quality));
        let seam = mounted.sample_at(SEAM);
        assert!(
            mixed(seam[0]),
            "{quality:?} mixes the texels left of the seam: {seam:?}"
        );
    }
}

/// GPU readbacks of an image's colour, colour blend mode, inversion, opacity
/// and filter quality. The
/// rows run in turn on the available GPU adapter.
#[test]
#[ignore = "needs a GPU adapter; CI's `test` job runs it with `--run-ignored all`"]
fn image_paint_readbacks() {
    crate::run_rows(
        "image_paint_readbacks",
        &[
            (
                "an_image_is_tinted_by_its_colour_and_blend_mode",
                an_image_is_tinted_by_its_colour_and_blend_mode,
            ),
            (
                "an_image_is_faded_by_its_opacity",
                an_image_is_faded_by_its_opacity,
            ),
            (
                "an_image_of_zero_opacity_paints_nothing",
                an_image_of_zero_opacity_paints_nothing,
            ),
            (
                "a_tinted_image_keeps_its_transparent_pixels_transparent",
                a_tinted_image_keeps_its_transparent_pixels_transparent,
            ),
            (
                "a_fully_transparent_tint_with_src_in_hides_the_image",
                a_fully_transparent_tint_with_src_in_hides_the_image,
            ),
            (
                "an_inverted_tinted_image_inverts_after_the_tint",
                an_inverted_tinted_image_inverts_after_the_tint,
            ),
            (
                "an_upscaled_image_is_sampled_by_its_filter_quality",
                an_upscaled_image_is_sampled_by_its_filter_quality,
            ),
        ],
    );
}
