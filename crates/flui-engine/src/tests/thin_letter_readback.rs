//! A letter of thin strokes drawn large lies where its outline does, whatever fills it (ADR-0620).

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point};
use flui_layer::SceneBuilder;
use flui_painting::paint::{Paint, Path, Shader};
use flui_painting::styling::{Color, ColorRamp, Gradient, GradientColorSpace, LinearGradient};
use flui_painting::testing::stroke_font;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, GlyphFill, TextContext, TextPainter};

use crate::headless::HeadlessRenderer;
use crate::resources::glyph_coverage::CoverageTable;

const SIZE: (u32, u32) = (360, 480);

/// The size of the letter: 8.3 pixels a texel of a field of the canonical size.
const EM: f64 = 400.0;

/// How far the coverage of an edge may lie from the path's: a field may stray by 0.05 of a canonical texel,
/// here 0.4 of a pixel.
const EDGE: u8 = 100;

/// How far a colour may be off: each side dithers by up to one step and rounds.
const STEPS: u8 = 3;

fn drawn(renderer: &HeadlessRenderer, turn: f64, paint: impl FnOnce(&mut Canvas)) -> Vec<[u8; 4]> {
    let mut canvas = Canvas::new();
    canvas.translate(20.0, 20.0);
    canvas.rotate(turn);
    paint(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), SIZE)
        .expect("the frame renders");
    pixels.as_chunks::<4>().0.to_vec()
}

/// The letter in `style`, the height of its baseline and the shader over the text, if it has one.
fn letter(across: i16, style: TextStyle) -> (TextPainter, f64, Option<Shader>) {
    let fonts = FontCollection::new();
    fonts
        .register_font(stroke_font(across))
        .expect("a generated font registers");
    let style = style.with_font_size(EM).with_font_family("Stroke");
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled("A", style))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&fonts), 0.0, f64::INFINITY)
        .expect("a valid fixture lays out");
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    let list = canvas.finish();
    let (baseline, shader) = list
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph, fill, ..
            } => {
                let shader = match fill {
                    GlyphFill::Gradient(gradient) => Some(gradient.shader().clone()),
                    GlyphFill::Color(_) => None,
                };
                let baseline = paragraph
                    .runs()
                    .next()
                    .expect("the text has a run")
                    .baseline();
                Some((f64::from(baseline), shader))
            }
            _ => None,
        })
        .expect("the text is painted");
    (painter, baseline, shader)
}

/// Strokes of 0.95 and 0.4 of a texel of the canonical field: one takes a field twice as fine, one four times.
///
/// Red-check: a finer field is read as if it were a canonical one
/// ```diff
/// src/shaders/include/glyph_page.wgsl
/// -    return select(1.0, 2.0, (page & GLYPH_TWICE) != 0u) * select(1.0, 4.0, (page & GLYPH_FOUR_TIMES) != 0u);
/// +    return 1.0;
/// ```
#[test]
fn a_thin_letter_drawn_large_lies_where_its_outline_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Mixed in sRGB, no colour between the two has green in it.
    let red_to_blue = ColorRamp::from([(0.0, Color::rgb(200, 0, 0)), (1.0, Color::rgb(0, 0, 200))]);
    let ramp = LinearGradient::horizontal(red_to_blue.in_color_space(GradientColorSpace::Srgb));
    let fills = [
        ("black", TextStyle::new().with_color(Color::BLACK)),
        (
            "a gradient",
            TextStyle::new().with_gradient(Gradient::from(ramp)),
        ),
    ];
    let table = CoverageTable::skia_default();
    let thinned = table.row(0);
    for across in [26, 11] {
        for (fill, style) in &fills {
            let (painter, baseline, shader) = letter(across, style.clone());
            let mut paint = Paint::fill(Color::BLACK);
            if let Some(shader) = shader {
                paint = paint.with_shader(shader);
            }
            let at = |x: i16, y: f64| {
                Point::new(
                    f64::from(x) * EM / 1000.0,
                    y.mul_add(-EM / 1000.0, baseline),
                )
            };
            let mut path = Path::new();
            path.move_to(at(50, 0.0));
            path.line_to(at(650, 700.0));
            path.line_to(at(650 + across, 700.0));
            path.line_to(at(50 + across, 0.0));
            path.close();
            for turn in [0.0, 0.1] {
                let text = drawn(&renderer, turn, |canvas| {
                    painter.paint(canvas, Offset::ZERO);
                });
                let outline = drawn(&renderer, turn, |canvas| canvas.draw_path(&path, &paint));
                let (mut inked, mut whole) = (0, 0);
                let (mut astray, mut of_colour) = ((0, 0), (0, 0));
                for (index, (text, outline)) in text.iter().zip(&outline).enumerate() {
                    // No fill has green in it, so the green of a pixel is the paper left bare.
                    let covered = usize::from(255 - outline[1]);
                    inked += usize::from(covered > 0);
                    astray = astray.max(((255 - text[1]).abs_diff(thinned[covered]), index));
                    if text[1] <= STEPS && covered >= usize::from(255 - STEPS) {
                        whole += 1;
                        let off = text[0]
                            .abs_diff(outline[0])
                            .max(text[2].abs_diff(outline[2]));
                        of_colour = of_colour.max((off, index));
                    }
                }
                let drawn = format!("{across} units in {fill}, turned by {turn}");
                let place = |at: usize| (at % SIZE.0 as usize, at / SIZE.0 as usize);
                assert!(
                    inked > 1000 && whole > 500,
                    "{drawn}: {inked} inked, {whole} whole"
                );
                let (off, at) = astray;
                assert!(
                    off <= EDGE,
                    "{drawn}: the edge is {off} off at {:?}",
                    place(at)
                );
                let (off, at) = of_colour;
                assert!(
                    off <= STEPS,
                    "{drawn}: the colour is {off} off at {:?}",
                    place(at)
                );
            }
        }
    }
}
