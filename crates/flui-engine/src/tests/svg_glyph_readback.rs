//! ADR-0476 §4: an `SVG ` glyph the subset refuses draws its outline, and
//! the frame's report counts the refusal once under
//! `svg_glyphs_drawn_as_fallback`, not again on the frames that draw the
//! glyph from its kept refusal.

use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_layer::SceneBuilder;
use flui_painting::styling::Color;
use flui_painting::testing::{SvgDocument, svg_glyph_font};
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, FontCollection, ShapedParagraph};

const SIZE: (u32, u32) = (64, 64);

/// `A` at 32 logical pixels in a face whose `SVG ` table paints it red
/// beside a filter, which refuses it.
fn refused_svg_glyph() -> Arc<ShapedParagraph> {
    let text = r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><filter id="f"/><rect x="50" y="-800" width="800" height="800" fill="#f00"/></g></svg>"##;
    let fonts = FontCollection::new();
    fonts
        .register_font(svg_glyph_font(&[SvgDocument::plain(1..=1, text)], &[]))
        .expect("a generated SVG font registers");
    crate::tests::support::shaped_paragraph(
        &fonts,
        TextSpan::styled(
            "A",
            TextStyle::new()
                .with_font_size(32.0)
                .with_font_family("SvgTest"),
        ),
    )
}

fn scene(paragraph: &Arc<ShapedParagraph>) -> flui_layer::Scene {
    let mut canvas = Canvas::new();
    canvas.draw_paragraph(paragraph, Offset::new(4.0, 4.0), Color::BLACK);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The pixels of an RGBA readback that are red, and those that are dark.
fn red_and_dark(pixels: &[u8]) -> (usize, usize) {
    let texels = pixels.as_chunks::<4>().0;
    let red = texels
        .iter()
        .filter(|pixel| pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60)
        .count();
    let dark = texels
        .iter()
        .filter(|pixel| pixel[0] < 60 && pixel[1] < 60 && pixel[2] < 60)
        .count();
    (red, dark)
}

/// The refused glyph draws its outline in the text's black, not its SVG
/// red, and the first frame reports one refusal; a second frame drawing it
/// reports none.
#[test]
fn a_refused_svg_glyph_draws_its_outline_and_is_reported_once() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let paragraph = refused_svg_glyph();
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");

    capture
        .render_scene(&scene(&paragraph))
        .expect("the first frame renders");
    assert_eq!(
        capture.counters().svg_glyphs_drawn_as_fallback,
        1,
        "the refused glyph is reported"
    );
    let (red, dark) = red_and_dark(&capture.read_rgba().expect("the frame reads back"));
    assert_eq!(red, 0, "the refused glyph draws no SVG paint");
    assert!(
        dark > 100,
        "the refused glyph draws its outline: {dark} dark pixels"
    );

    capture.mark_full_repaint();
    capture
        .render_scene(&scene(&paragraph))
        .expect("the second frame renders");
    assert_eq!(
        capture.counters().svg_glyphs_drawn_as_fallback,
        0,
        "a kept refusal is not reported again"
    );
}
