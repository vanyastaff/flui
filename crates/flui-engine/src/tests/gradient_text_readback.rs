//! A text filled with a gradient shows, at each place of its box, what the gradient drawn over
//! that box shows there (ADR-0509 §5).

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{GpuWork, TextDirection};
use flui_layer::SceneBuilder;
use flui_painting::paint::{Paint, TileMode};
use flui_painting::styling::{Color, Gradient, LinearGradient, RadialGradient, SweepGradient};
use flui_painting::typography::{FontWeight, TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, GlyphFill, TextContext, TextPainter};

use crate::headless::HeadlessRenderer;

const SIZE: (u32, u32) = (360, 240);

/// How far a channel may be off: each side dithers by up to one step and rounds.
const DITHER: u8 = 3;

fn heavy(size: f64) -> TextStyle {
    TextStyle::new()
        .with_font_size(size)
        .with_font_weight(FontWeight::W900)
}

fn laid_out(fonts: &FontCollection, text: TextSpan) -> TextPainter {
    let mut painter = TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(fonts), 0.0, 400.0)
        .expect("a valid fixture lays out");
    painter
}

type Place = fn(&mut Canvas);

/// What `paint` draws under `place`, over white, in a group of `opacity`.
fn drawn(
    renderer: &HeadlessRenderer,
    place: Place,
    opacity: f64,
    paint: impl FnOnce(&mut Canvas),
) -> Vec<[u8; 4]> {
    let mut canvas = Canvas::new();
    place(&mut canvas);
    paint(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.push_opacity(opacity);
    builder.add_picture(canvas.finish());
    builder.pop();
    let pixels = renderer
        .render_scene(&builder.build(), SIZE)
        .expect("the frame renders");
    pixels.as_chunks::<4>().0.to_vec()
}

fn near(one: [u8; 4], other: [u8; 4]) -> bool {
    one.iter()
        .zip(other)
        .all(|(one, other)| one.abs_diff(other) <= DITHER)
}

/// The gradient `painter` records and the box it lies over, each run's own too.
fn placed(painter: &TextPainter) -> Vec<(flui_painting::paint::Shader, Rect<f64>)> {
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    let list = canvas.finish();
    let mut placed = Vec::new();
    for command in &list {
        let DrawOp::Paragraph {
            paragraph, fill, ..
        } = &command.op
        else {
            continue;
        };
        let runs = paragraph.runs().filter_map(|run| run.fill());
        for fill in std::iter::once(fill).chain(runs) {
            if let GlyphFill::Gradient(gradient) = fill {
                placed.push((gradient.shader().clone(), gradient.bounds()));
            }
        }
    }
    placed
}

fn spectrum() -> Vec<Color> {
    vec![Color::RED, Color::GREEN, Color::BLUE]
}

/// At each pixel a glyph covers whole, the text shows what its gradient drawn as a box shows
/// there: each kind, in both routes a glyph is drawn by.
fn each_place_shows_the_gradient_under_it(renderer: &HeadlessRenderer) {
    let kinds: [(&str, Gradient); 4] = [
        ("linear", LinearGradient::horizontal(spectrum()).into()),
        (
            "linear, down and across, repeated",
            LinearGradient {
                end: flui_painting::Alignment::CENTER,
                tile_mode: TileMode::Mirror,
                ..LinearGradient::new(
                    flui_painting::Alignment::TOP_LEFT,
                    flui_painting::Alignment::CENTER,
                    spectrum(),
                    Some(vec![0.0, 0.3, 1.0]),
                    TileMode::Mirror,
                )
            }
            .into(),
        ),
        ("radial", RadialGradient::centered(1.5, spectrum()).into()),
        ("sweep", SweepGradient::centered(spectrum()).into()),
    ];
    let places: [(&str, Place); 4] = [
        ("at rest", |canvas| canvas.translate(12.0, 10.0)),
        ("at rest, twice as large", |canvas| {
            canvas.translate(12.0, 10.0);
            canvas.scale(2.0, 2.0);
        }),
        ("turned", |canvas| {
            canvas.translate(20.0, 12.0);
            canvas.rotate(0.35);
        }),
        ("turned and stretched", |canvas| {
            canvas.translate(20.0, 12.0);
            canvas.rotate(0.2);
            canvas.scale(1.7, 1.2);
        }),
    ];
    let fonts = FontCollection::new();
    let text = "HMEW\nIHTM";
    let black = laid_out(&fonts, TextSpan::styled(text, heavy(48.0)));
    for (kind, gradient) in kinds {
        let filled = heavy(48.0).with_gradient(gradient);
        let painter = laid_out(&fonts, TextSpan::styled(text, filled));
        let [(shader, bounds)] = &placed(&painter)[..] else {
            panic!("{kind}: one gradient over the whole text");
        };
        for (at, place) in places {
            let ink = drawn(renderer, place, 1.0, |canvas| {
                black.paint(canvas, Offset::ZERO);
            });
            let shown = drawn(renderer, place, 1.0, |canvas| {
                painter.paint(canvas, Offset::ZERO);
            });
            let expected = drawn(renderer, place, 1.0, |canvas| {
                let paint = Paint::fill(Color::BLACK).with_shader(shader.clone());
                canvas.draw_rect(*bounds, &paint);
            });
            let mut whole = 0;
            for (at_pixel, ink) in ink.iter().enumerate() {
                let [shown, expected] = [shown[at_pixel], expected[at_pixel]];
                if *ink == [0, 0, 0, 255] {
                    whole += 1;
                    assert!(
                        near(shown, expected),
                        "{kind}, {at}: {shown:?} at {:?}, the gradient is {expected:?}",
                        (at_pixel % SIZE.0 as usize, at_pixel / SIZE.0 as usize)
                    );
                } else if *ink == [255, 255, 255, 255] {
                    assert_eq!(shown, [255; 4], "{kind}, {at}: no ink where black has none");
                }
            }
            assert!(
                whole > 1500,
                "{kind}, {at}: {whole} pixels are covered whole"
            );
        }
    }
}

/// Ink that leaves the box shows the nearest place in it, whatever the gradient's tile mode.
fn ink_past_the_box_takes_its_nearest_colour(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    // Set closer than it is wide, the letter reaches past the box of the text.
    let close = heavy(96.0).with_letter_spacing(-40.0);
    let black = laid_out(&fonts, TextSpan::styled("H", close.clone()));
    let places: [(&str, Place); 2] = [
        ("at rest", |canvas| canvas.translate(20.0, 10.0)),
        ("turned", |canvas| {
            canvas.translate(20.0, 10.0);
            canvas.rotate(0.02);
        }),
    ];
    for tile_mode in [
        TileMode::Clamp,
        TileMode::Repeat,
        TileMode::Mirror,
        TileMode::Decal,
    ] {
        let gradient = LinearGradient {
            tile_mode,
            ..LinearGradient::horizontal(vec![Color::RED, Color::RED, Color::BLUE])
        };
        let painter = laid_out(
            &fonts,
            TextSpan::styled("H", close.clone().with_gradient(gradient)),
        );
        let (_, bounds) = &placed(&painter)[0];
        for (at, place) in places {
            let ink = drawn(renderer, place, 1.0, |canvas| {
                black.paint(canvas, Offset::ZERO);
            });
            let shown = drawn(renderer, place, 1.0, |canvas| {
                painter.paint(canvas, Offset::ZERO);
            });
            // Past the box by more than the turn moves its side over the letter's height.
            let past = (20.0 + bounds.right() + 4.0) as usize;
            let mut whole = 0;
            for (at_pixel, ink) in ink.iter().enumerate() {
                if at_pixel % SIZE.0 as usize > past && *ink == [0, 0, 0, 255] {
                    whole += 1;
                    let shown = shown[at_pixel];
                    assert!(
                        near(shown, [0, 0, 255, 255]),
                        "{tile_mode:?}, {at}: {shown:?} past the box, whose end is blue"
                    );
                }
            }
            assert!(
                whole > 200,
                "{tile_mode:?}, {at}: {whole} pixels past the box"
            );
        }
    }
}

/// A group's opacity fades the text as a whole.
fn a_gradient_text_fades_with_its_group(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    let filled = heavy(48.0).with_gradient(LinearGradient::horizontal(spectrum()));
    let painter = laid_out(&fonts, TextSpan::styled("HMEW", filled));
    let black = laid_out(&fonts, TextSpan::styled("HMEW", heavy(48.0)));
    let place: Place = |canvas| canvas.translate(12.0, 10.0);
    let [ink, full, half] =
        [(&black, 1.0), (&painter, 1.0), (&painter, 0.5)].map(|(painter, opacity)| {
            drawn(renderer, place, opacity, |canvas| {
                painter.paint(canvas, Offset::ZERO);
            })
        });
    let mut whole = 0;
    for ((ink, full), half) in ink.iter().zip(full).zip(half) {
        if *ink == [0, 0, 0, 255] {
            whole += 1;
            let faded = full.map(|channel| 255 - (255 - channel) / 2);
            assert!(near(half, faded), "{half:?} at half of {full:?}");
        }
    }
    assert!(whole > 1500, "{whole} pixels are covered whole");
}

/// A colour glyph keeps its colours and its own opacity in a text filled with a gradient, and
/// the letters beside it take the gradient.
fn a_colour_glyph_keeps_its_colours(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_gradient_font())
        .expect("the generated COLR font registers");
    let text = |style: TextStyle| {
        let glyph = TextSpan::styled("A", TextStyle::new().with_font_family("ColrTest"));
        laid_out(&fonts, TextSpan::styled("H", style).with_child(glyph))
    };
    let clear = Color::rgba(0, 255, 0, 0);
    let filled = heavy(48.0).with_gradient(LinearGradient::horizontal(vec![Color::GREEN, clear]));
    let place: Place = |canvas| canvas.translate(12.0, 10.0);
    let [black, filled] = [text(heavy(48.0)), text(filled)].map(|painter| {
        drawn(renderer, place, 1.0, |canvas| {
            painter.paint(canvas, Offset::ZERO);
        })
    });
    let coloured = |pixel: &[u8; 4]| {
        let [red, green, blue, _] = pixel.map(i32::from);
        (red - green)
            .abs()
            .max((red - blue).abs())
            .max((green - blue).abs())
            > 60
    };
    let glyph: Vec<usize> = (0..black.len())
        .filter(|at| coloured(&black[*at]))
        .collect();
    assert!(glyph.len() > 500, "{} pixels of the glyph", glyph.len());
    for at in glyph {
        assert_eq!(filled[at], black[at], "the glyph keeps its colours");
    }
    let letter = black
        .iter()
        .zip(&filled)
        .filter(|(black, _)| **black == [0, 0, 0, 255])
        .map(|(_, filled)| *filled)
        .collect::<Vec<[u8; 4]>>();
    assert!(letter.len() > 200, "{} pixels of the letter", letter.len());
    assert!(
        letter.iter().all(|[red, green, _, _]| red < green),
        "the letter is in the gradient"
    );
}

/// A text of three gradients takes the render passes and the draws a plain one does.
fn a_gradient_text_adds_no_pass_and_no_draw(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    let word = |word: &str, colors: Vec<Color>| {
        let style = TextStyle::new().with_gradient(LinearGradient::horizontal(colors));
        TextSpan::styled(word.to_owned(), style)
    };
    let words = |filled: bool| {
        let mut text = TextSpan::styled("one ", heavy(24.0));
        for (name, first) in [
            ("two ", Color::RED),
            ("three ", Color::GREEN),
            ("four", Color::BLUE),
        ] {
            text = text.with_child(if filled {
                word(name, vec![first, Color::BLACK])
            } else {
                TextSpan::styled(name.to_owned(), TextStyle::new().with_color(first))
            });
        }
        laid_out(&fonts, text)
    };
    let work = |painter: &TextPainter| -> GpuWork {
        let place: Place = |canvas| canvas.translate(12.0, 10.0);
        // Twice: the first frame of a text makes the textures and groups it is drawn with.
        for _ in 0..2 {
            drawn(renderer, place, 1.0, |canvas| {
                painter.paint(canvas, Offset::ZERO);
            });
        }
        renderer.last_counters().gpu
    };
    let (plain, filled) = (work(&words(false)), work(&words(true)));
    assert_eq!(filled.render_passes, plain.render_passes, "{filled:?}");
    assert_eq!(
        filled.texture_creations, plain.texture_creations,
        "{filled:?}"
    );
    assert_eq!(
        filled.draws, plain.draws,
        "the text is one draw as it was: {filled:?}"
    );
}

#[test]
fn gradient_text_reads_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Row = (&'static str, fn(&HeadlessRenderer));
    let rows: [Row; 5] = [
        (
            "each_place_shows_the_gradient_under_it",
            each_place_shows_the_gradient_under_it,
        ),
        (
            "ink_past_the_box_takes_its_nearest_colour",
            ink_past_the_box_takes_its_nearest_colour,
        ),
        (
            "a_gradient_text_fades_with_its_group",
            a_gradient_text_fades_with_its_group,
        ),
        (
            "a_colour_glyph_keeps_its_colours",
            a_colour_glyph_keeps_its_colours,
        ),
        (
            "a_gradient_text_adds_no_pass_and_no_draw",
            a_gradient_text_adds_no_pass_and_no_draw,
        ),
    ];
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, row)| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| row(&renderer))).is_err()
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(
        failed.is_empty(),
        "gradient_text_reads_back: failing rows: {failed:?}"
    );
}
