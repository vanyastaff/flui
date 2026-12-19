//! A glyph's atlas key holds what its bitmap depends on: a text colour
//! reaches the key only of a colour glyph a form of which reads the
//! foreground, made opaque, and a text shadow keys no colour at all
//! (`FontRegistry::color_glyph_foreground`). A colour animation of any other
//! glyph rasterizes it once.

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect};
use flui_layer::SceneBuilder;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{
    BlurSigma, Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter,
};

const SIZE: (u32, u32) = (160, 96);

/// The frames of an animation, one colour each.
const FRAMES: u8 = 8;

/// `text` in `family` (the host's default face for `None`) at 32 px, over
/// `fonts`, which also holds the generated colour fonts.
fn paragraph(fonts: &FontCollection, family: Option<&str>, text: &str) -> Arc<ShapedParagraph> {
    let style = TextStyle::new().with_font_size(32.0);
    let style = match family {
        Some(family) => style.with_font_family(family),
        None => style,
    };
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(text, style))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(fonts), 0.0, f64::INFINITY)
        .expect("the fixture has valid text geometry");
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("public paint records the paragraph")
}

/// A collection holding the generated `COLR` fonts beside the host's.
fn fonts() -> FontCollection {
    let fonts = FontCollection::new();
    for font in [
        flui_painting::testing::colrv1_gradient_font(),
        flui_painting::testing::colrv1_foreground_font(),
    ] {
        fonts
            .register_font(font)
            .expect("a generated COLR font registers");
    }
    fonts
}

/// How a frame draws the paragraph.
#[derive(Clone, Copy, Debug)]
enum Ink {
    /// As text, in the frame's colour.
    Text,
    /// As a sharp text shadow, in the frame's colour.
    Shadow,
}

/// One colour per frame: the red, green and blue all change.
fn hues(frame: u8) -> Color {
    Color::rgb(frame * 30, 255 - frame * 30, 40 + frame * 20)
}

/// One colour per frame that differs only in alpha: a fade.
fn fade(frame: u8) -> Color {
    Color::rgba(0, 0, 255, 255 - frame * 20)
}

/// How many glyphs a capture rasterizes drawing `paragraph` for [`FRAMES`]
/// frames, frame `n` in `colour(n)`, under a rotation of `rotation` radians
/// (0 rests on the grid, any other angle takes the distance-field route).
fn rasterized_over_frames(
    renderer: &crate::headless::HeadlessRenderer,
    paragraph: &Arc<ShapedParagraph>,
    ink: Ink,
    rotation: f64,
    colour: fn(u8) -> Color,
) -> u64 {
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");
    for frame in 0..FRAMES {
        let mut canvas = Canvas::new();
        canvas.translate(24.0, 24.0);
        canvas.rotate(rotation);
        match ink {
            Ink::Text => canvas.draw_paragraph(paragraph, Offset::ZERO, colour(frame)),
            Ink::Shadow => canvas.draw_paragraph_shadow(
                paragraph,
                Offset::ZERO,
                colour(frame),
                BlurSigma::ZERO,
            ),
        }
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        capture
            .render_unmanaged(&builder.build())
            .expect("a frame of the animation renders");
    }
    capture.glyph_churn().misses
}

/// A paragraph whose colour animates rasterizes each glyph once, unless the
/// glyph is a `COLR` glyph whose paint reads the foreground: that glyph is
/// rasterized once per colour, and once for a fade, whose colours differ
/// only in alpha. A text shadow keys no colour, so a shadow whose colour
/// animates rasterizes its colour glyph once. Each row holds on the grid at
/// rest and on the distance-field route.
#[test]
fn a_colour_animation_rasterizes_again_only_a_glyph_whose_paint_reads_the_foreground() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let fonts = fonts();
    let plain = paragraph(&fonts, None, "I");
    let palette_only = paragraph(&fonts, Some("ColrTest"), "A");
    let foreground = paragraph(&fonts, Some("ColrForeground"), "A");
    // (row, paragraph, ink, colours, rasterized glyphs)
    let rows = [
        (
            "a face without COLR",
            &plain,
            Ink::Text,
            hues as fn(u8) -> Color,
            1,
        ),
        (
            "a COLR glyph painting palette colours only",
            &palette_only,
            Ink::Text,
            hues,
            1,
        ),
        (
            "a COLR glyph painting the foreground",
            &foreground,
            Ink::Text,
            hues,
            u64::from(FRAMES),
        ),
        (
            "a COLR glyph painting the foreground, in a fade",
            &foreground,
            Ink::Text,
            fade,
            1,
        ),
        (
            "the shadow of a COLR glyph painting the foreground",
            &foreground,
            Ink::Shadow,
            hues,
            1,
        ),
    ];
    let mut failed = Vec::new();
    for (row, paragraph, ink, colour, want) in rows {
        assert!(
            paragraph.runs().all(|run| run.glyphs().len() == 1),
            "{row}: precondition: the paragraph is one glyph"
        );
        for (route, rotation) in [("grid", 0.0), ("field", 0.3)] {
            let got = rasterized_over_frames(&renderer, paragraph, ink, rotation, colour);
            if got != want {
                failed.push(format!(
                    "{row}, {route}: {got} glyphs rasterized over {FRAMES} frames, want {want}"
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The pixels of `ink` drawing `paragraph` in `colour`, rotated by
/// `rotation` radians, beside a rectangle in `colour` right of column 110.
fn drawn_beside_a_rectangle(
    renderer: &crate::headless::HeadlessRenderer,
    paragraph: &Arc<ShapedParagraph>,
    ink: Ink,
    colour: Color,
    rotation: f64,
) -> Vec<u8> {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_ltrb(110.0, 10.0, 150.0, 50.0),
        &Paint::fill(colour),
    );
    canvas.translate(24.0, 24.0);
    canvas.rotate(rotation);
    match ink {
        Ink::Text => canvas.draw_paragraph(paragraph, Offset::ZERO, colour),
        Ink::Shadow => {
            canvas.draw_paragraph_shadow(paragraph, Offset::ZERO, colour, BlurSigma::ZERO);
        }
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), SIZE)
        .expect("the frame renders")
}

/// The pixel at `(x, y)`, without alpha.
fn rgb(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let index = ((y * SIZE.0 + x) * 4) as usize;
    [pixels[index], pixels[index + 1], pixels[index + 2]]
}

/// How much red the pixels left of the rectangle lost to the white clear,
/// summed, in units of 1/255: a blue ink's weight, its coverage times its
/// alpha.
fn ink_weight(pixels: &[u8]) -> u64 {
    (0..SIZE.1)
        .flat_map(|y| (0..100).map(move |x| (x, y)))
        .map(|(x, y)| u64::from(255 - rgb(pixels, x, y)[0]))
        .sum()
}

/// The sharp shadow of a `COLR` glyph that paints the foreground is the
/// glyph's coverage in the shadow's colour: blue ink, with the weight of
/// the glyph drawn as opaque blue text times the shadow's alpha, which a
/// rectangle in the shadow's colour measures, on the grid at rest and on
/// the distance-field route. A shadow that weighed its alpha twice, inked
/// its whole quad or drew the glyph's own colours would miss it.
#[test]
fn a_colour_glyphs_shadow_is_its_coverage_in_the_shadows_colour() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let fonts = fonts();
    let foreground = paragraph(&fonts, Some("ColrForeground"), "A");
    let mut failed = Vec::new();
    for (route, rotation) in [("grid", 0.0), ("field", 0.3)] {
        let text = drawn_beside_a_rectangle(
            &renderer,
            &foreground,
            Ink::Text,
            Color::rgb(0, 0, 255),
            rotation,
        );
        let shadow = drawn_beside_a_rectangle(
            &renderer,
            &foreground,
            Ink::Shadow,
            Color::rgba(0, 0, 255, 128),
            rotation,
        );
        let text_weight = ink_weight(&text);
        assert!(
            text_weight >= 400 * 255,
            "{route}: precondition: the glyph inks at least 400 pixels' worth"
        );
        // The shadow's alpha as the rectangle shows it, in 1/255.
        let alpha = u64::from(255 - rgb(&shadow, 130, 30)[0]);
        let (got, want) = (ink_weight(&shadow) * 255, text_weight * alpha);
        if got.abs_diff(want) > want / 12 {
            failed.push(format!(
                "{route}: the shadow weighs {got}, the glyph's coverage at the shadow's alpha {want}"
            ));
        }
        let off_hue = (0..SIZE.1)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .map(|(x, y)| rgb(&shadow, x, y))
            .filter(|[red, green, blue]| *blue < 245 || red.abs_diff(*green) > 8)
            .count();
        if off_hue > 0 {
            failed.push(format!(
                "{route}: {off_hue} shadow pixels are not blue over white"
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
