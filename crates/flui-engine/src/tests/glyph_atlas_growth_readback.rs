//! A glyph page that grows keeps every glyph placed on it: the glyphs drawn
//! before the grow, earlier in the same frame, draw after it as they would
//! on a page that never grew, on the 1-byte mask page and on the 4-byte
//! colour page.

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_layer::SceneBuilder;
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter};

const SIZE: (u32, u32) = (1024, 1280);

/// The rows the glyph drawn before the grow occupies; the glyphs that make
/// the page grow are drawn below them.
const TARGET_ROWS: u32 = 72;

/// `span` laid out over `fonts` and wrapped at 1000 pixels.
fn paragraph(fonts: &FontCollection, span: TextSpan) -> Arc<ShapedParagraph> {
    let mut painter = TextPainter::new()
        .with_text(span)
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(fonts), 0.0, 1000.0)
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

/// The pixels of a frame drawing `target` at the top and then each of
/// `fillers` below it, on a capture of its own, and the capture's churn.
fn frame(
    renderer: &crate::headless::HeadlessRenderer,
    target: &Arc<ShapedParagraph>,
    fillers: &[Arc<ShapedParagraph>],
) -> (Vec<u8>, crate::resources::glyph_atlas::GlyphChurn) {
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");
    let mut canvas = Canvas::new();
    canvas.draw_paragraph(target, Offset::new(8.0, 4.0), Color::BLACK);
    let mut top = f64::from(TARGET_ROWS) + 8.0;
    for filler in fillers {
        canvas.draw_paragraph(filler, Offset::new(8.0, top), Color::BLACK);
        top += filler.size().height + 4.0;
    }
    assert!(
        top <= f64::from(SIZE.1),
        "precondition: every filler glyph is on the target, where it is placed"
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    capture
        .render_unmanaged(&builder.build())
        .expect("the frame renders");
    let pixels = capture.read_rgba().expect("the frame reads back");
    (pixels, capture.glyph_churn())
}

/// The largest channel difference between the target rows of two frames.
fn target_difference(grown: &[u8], reference: &[u8]) -> u8 {
    let rows = (SIZE.0 * TARGET_ROWS * 4) as usize;
    grown[..rows]
        .iter()
        .zip(&reference[..rows])
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .expect("the target rows hold pixels")
}

/// Glyphs placed on a page before it grows, then drawn, read back as the
/// same glyphs drawn on a page that never grew: the grown page holds their
/// texels at the slots their instances name. The mask row grows the 512
/// texel mask page with grid glyphs of 60 to 63 px; the colour row grows the
/// 256 texel colour page with a `COLR` glyph keyed in 64 foreground colours.
#[test]
fn glyphs_placed_before_a_page_grows_draw_after_it() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_foreground_font())
        .expect("the generated COLR font registers");
    let mut failed = Vec::new();

    // Mask page: every letter and digit, spaced so the line wraps, at four
    // sizes, each a key of its own.
    let alphabet = ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .flat_map(|letter| [letter, ' '])
        .collect::<String>();
    let mask_target = paragraph(
        &fonts,
        TextSpan::styled("Grow", TextStyle::new().with_font_size(48.0)),
    );
    let mask_fillers = [60.0, 61.0, 62.0, 63.0].map(|size| {
        paragraph(
            &fonts,
            TextSpan::styled(alphabet.as_str(), TextStyle::new().with_font_size(size)),
        )
    });

    // Colour page: the foreground glyph in a colour per span, each a key of
    // its own.
    let colour_style = || {
        TextStyle::new()
            .with_font_size(40.0)
            .with_font_family("ColrForeground")
    };
    let colour_target = paragraph(
        &fonts,
        TextSpan::styled("A", colour_style().with_color(Color::rgb(200, 0, 0))),
    );
    let colour_fillers = [paragraph(
        &fonts,
        TextSpan::with_children(
            (0..64_u8)
                .map(|index| {
                    TextSpan::styled(
                        "A ",
                        TextStyle::new().with_color(Color::rgb(index * 4, 255 - index * 4, 90)),
                    )
                })
                .collect(),
        )
        .with_style(colour_style()),
    )];

    for (row, target, fillers, grows) in [
        (
            "mask page",
            &mask_target,
            &mask_fillers[..],
            (|churn: crate::resources::glyph_atlas::GlyphChurn| churn.mask_grows)
                as fn(crate::resources::glyph_atlas::GlyphChurn) -> u64,
        ),
        (
            "colour page",
            &colour_target,
            &colour_fillers[..],
            |churn| churn.color_grows,
        ),
    ] {
        let (reference, before) = frame(&renderer, target, &[]);
        let (grown, after) = frame(&renderer, target, fillers);
        assert_eq!(
            grows(before),
            0,
            "{row}: precondition: the target alone grows no page"
        );
        assert!(
            grows(after) > 0,
            "{row}: precondition: the fillers grow the page ({after:?})"
        );
        assert!(
            reference[..(SIZE.0 * TARGET_ROWS * 4) as usize]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0] < 128 || pixel[1] < 128),
            "{row}: precondition: the target inks its rows"
        );
        let difference = target_difference(&grown, &reference);
        if difference > 2 {
            failed.push(format!(
                "{row}: the target differs by {difference} from a page that never grew"
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
