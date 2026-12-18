//! ADR-0471 §2: a colour glyph at rest whose device-size image the glyph atlas
//! cannot place draws its field image, as the same glyph in motion does, and
//! the frame's report counts it under `color_glyphs_unplaced`; one whose
//! field image the atlas cannot place either is drawn nowhere and counted
//! nowhere.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset};
use flui_layer::{SceneBuilder, TransformLayer};
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, FontCollection, ShapedParagraph};

const SIZE: (u32, u32) = (160, 160);

/// A `COLRv1` glyph at 32 logical pixels.
fn colour_glyph() -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_gradient_font())
        .expect("a generated COLR font registers");
    crate::tests::support::shaped_paragraph(
        &fonts,
        TextSpan::styled(
            "A",
            TextStyle::new()
                .with_font_size(32.0)
                .with_font_family("ColrTest"),
        ),
    )
}

/// The glyph at `(2, 2)` under `layer`, a 4x scale: 128 device pixels.
fn scene(paragraph: &Arc<ShapedParagraph>, layer: TransformLayer) -> flui_layer::Scene {
    let mut canvas = Canvas::new();
    canvas.draw_paragraph(paragraph, Offset::new(2.0, 2.0), Color::BLACK);
    let mut builder = SceneBuilder::new();
    builder.push_transform(layer);
    builder.add_picture(canvas.finish());
    builder.pop();
    builder.build()
}

/// Whether any pixel of an RGBA readback is not the white clear.
fn inks(pixels: &[u8]) -> bool {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[0] < 200 || pixel[2] < 200)
}

/// A 128 px colour glyph at rest whose 128 px image cannot be placed draws
/// the field image a zoom placed, pixel for pixel as the moving frame drew
/// it, and its frame reports one unplaced colour glyph; the zoom's frame,
/// whose glyph is a field image by its motion, reports none.
#[test]
fn an_unplaced_colour_glyph_draws_its_field_image() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let paragraph = colour_glyph();
    let scale = Matrix4::scaling(4.0, 4.0, 1.0);
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");

    capture
        .render_scene(&scene(&paragraph, TransformLayer::moving(scale)))
        .expect("the moving frame renders");
    assert_eq!(
        capture.counters().color_glyphs_unplaced,
        0,
        "a moving glyph draws its field image by its motion"
    );
    let moving = capture.read_rgba().expect("the moving frame reads back");
    assert!(inks(&moving), "precondition: the field image inks");

    capture.hold_glyph_atlas_full(true);
    capture.mark_full_repaint();
    capture
        .render_scene(&scene(&paragraph, TransformLayer::at_rest(scale)))
        .expect("the frame at rest renders");
    assert_eq!(
        capture.counters().color_glyphs_unplaced,
        1,
        "the glyph the atlas could not place is reported"
    );
    let unplaced = capture.read_rgba().expect("the frame at rest reads back");
    assert!(
        moving == unplaced,
        "the unplaced glyph draws the field image the moving frame drew"
    );

    capture.hold_glyph_atlas_full(false);
    capture.mark_full_repaint();
    capture
        .render_scene(&scene(&paragraph, TransformLayer::at_rest(scale)))
        .expect("the next frame at rest renders");
    assert_eq!(
        capture.counters().color_glyphs_unplaced,
        0,
        "placed at its device size, nothing is reported"
    );
    let placed = capture.read_rgba().expect("the placed frame reads back");
    assert!(
        placed != unplaced,
        "placed, the glyph draws its 128 px image, not the field image"
    );
}

/// A colour glyph at rest whose device-size image and field image the atlas
/// can place neither of is drawn nowhere, and its frame reports no glyph as
/// drawn from its field image; once the atlas has room it draws.
#[test]
fn a_colour_glyph_neither_image_of_which_is_placed_is_not_counted() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let paragraph = colour_glyph();
    let scale = Matrix4::scaling(4.0, 4.0, 1.0);
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");

    capture.hold_glyph_atlas_full(true);
    capture
        .render_scene(&scene(&paragraph, TransformLayer::at_rest(scale)))
        .expect("the frame at rest renders");
    assert_eq!(
        capture.counters().color_glyphs_unplaced,
        0,
        "a glyph drawn from neither image is not counted as drawn from its field image"
    );
    let unplaced = capture.read_rgba().expect("the frame at rest reads back");
    assert!(!inks(&unplaced), "the glyph is drawn nowhere");

    capture.hold_glyph_atlas_full(false);
    capture.mark_full_repaint();
    capture
        .render_scene(&scene(&paragraph, TransformLayer::at_rest(scale)))
        .expect("the next frame at rest renders");
    let placed = capture.read_rgba().expect("the placed frame reads back");
    assert!(inks(&placed), "precondition: with room, the glyph inks");
}
