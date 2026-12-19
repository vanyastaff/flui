//! ADR-0476 §3 and §4: an `SVG ` glyph the subset reads draws in colour
//! through the painter and the colour atlas, its `currentColor` in the run's
//! colour; one the subset refuses draws its outline, and the frame's report
//! counts the refusal once under `svg_glyphs_drawn_as_fallback`, not again
//! on the frames that draw the glyph from its kept refusal.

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
    svg_glyph_paragraph(
        r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><filter id="f"/><rect x="50" y="-800" width="800" height="800" fill="#f00"/></g></svg>"##,
    )
}

/// `A` at 32 logical pixels in a face whose `SVG ` table holds `text`.
fn svg_glyph_paragraph(text: &str) -> Arc<ShapedParagraph> {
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

fn scene(paragraph: &Arc<ShapedParagraph>, color: Color) -> flui_layer::Scene {
    let mut canvas = Canvas::new();
    canvas.draw_paragraph(paragraph, Offset::new(4.0, 4.0), color);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The pixels of an RGBA readback that are red, those that are blue, and
/// those that are dark.
fn red_blue_and_dark(pixels: &[u8]) -> (usize, usize, usize) {
    let texels = pixels.as_chunks::<4>().0;
    let count = |test: fn(&[u8; 4]) -> bool| texels.iter().filter(|pixel| test(pixel)).count();
    (
        count(|pixel| pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60),
        count(|pixel| pixel[0] < 60 && pixel[1] < 60 && pixel[2] > 200),
        count(|pixel| pixel[0] < 60 && pixel[1] < 60 && pixel[2] < 60),
    )
}

/// A glyph whose left half is red and right half `currentColor`, drawn in a
/// blue run, reads back red on its left and blue on its right, about 300
/// pixels of each at 32 px, and the frame reports no refusal: the face names
/// it a colour glyph, the atlas holds its image, and its key carries the
/// run's colour.
#[test]
fn an_svg_glyph_draws_in_colour_and_its_current_color_in_the_runs() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let paragraph = svg_glyph_paragraph(
        r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><rect x="50" y="-800" width="400" height="800" fill="#f00"/><rect x="450" y="-800" width="400" height="800" fill="currentColor"/></g></svg>"##,
    );
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");
    capture
        .render_scene(&scene(&paragraph, Color::rgba(0, 0, 255, 255)))
        .expect("the frame renders");
    assert_eq!(capture.counters().svg_glyphs_drawn_as_fallback, 0);
    let (red, blue, _) = red_blue_and_dark(&capture.read_rgba().expect("the frame reads back"));
    assert!(
        red > 200 && blue > 200,
        "the glyph reads back {red} red and {blue} blue pixels"
    );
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
        .render_scene(&scene(&paragraph, Color::BLACK))
        .expect("the first frame renders");
    assert_eq!(
        capture.counters().svg_glyphs_drawn_as_fallback,
        1,
        "the refused glyph is reported"
    );
    let (red, _, dark) = red_blue_and_dark(&capture.read_rgba().expect("the frame reads back"));
    assert_eq!(red, 0, "the refused glyph draws no SVG paint");
    assert!(
        dark > 100,
        "the refused glyph draws its outline: {dark} dark pixels"
    );

    capture.mark_full_repaint();
    capture
        .render_scene(&scene(&paragraph, Color::BLACK))
        .expect("the second frame renders");
    assert_eq!(
        capture.counters().svg_glyphs_drawn_as_fallback,
        0,
        "a kept refusal is not reported again"
    );
}
