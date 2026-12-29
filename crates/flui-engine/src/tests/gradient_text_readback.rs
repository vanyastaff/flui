//! A text filled with a gradient shows, at each place of its box, what the gradient drawn over
//! that box shows there (ADR-0509 §5).

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{GpuWork, TextDirection};
use flui_layer::SceneBuilder;
use flui_painting::paint::{BlendMode, Paint, TileMode};
use flui_painting::styling::{
    Color, ColorRamp, Gradient, LinearGradient, RadialGradient, SweepGradient,
};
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

fn spectrum() -> [Color; 3] {
    [Color::RED, Color::GREEN, Color::BLUE]
}

/// At each pixel a glyph covers whole, the text shows what its gradient drawn as a box shows
/// there: each kind, in both routes a glyph is drawn by.
fn each_place_shows_the_gradient_under_it(renderer: &HeadlessRenderer) {
    let across = |tile_mode| {
        let (from, to) = (
            flui_painting::Alignment::TOP_LEFT,
            flui_painting::Alignment::CENTER,
        );
        let ramp = [(0.0, Color::RED), (0.3, Color::GREEN), (1.0, Color::BLUE)];
        Gradient::from(LinearGradient::new(from, to, ramp).tile_mode(tile_mode))
    };
    let kinds: [(&str, Gradient); 6] = [
        ("linear", LinearGradient::horizontal(spectrum()).into()),
        ("down and across, mirrored", across(TileMode::Mirror)),
        ("down and across, repeated", across(TileMode::Repeat)),
        ("down and across, once", across(TileMode::Decal)),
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
    // The brighter a colour, the more ink a thin edge gets (ADR-0471 §1), and green is the
    // brightest these gradients have: where green shows none, no place of a gradient does.
    let green = heavy(48.0).with_color(Color::GREEN);
    let green = laid_out(&fonts, TextSpan::styled(text, green));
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
            let brightest = drawn(renderer, place, 1.0, |canvas| {
                green.paint(canvas, Offset::ZERO);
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
                } else if brightest[at_pixel] == [255; 4] {
                    assert_eq!(shown, [255; 4], "{kind}, {at}: no ink where green has none");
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
        let gradient =
            LinearGradient::horizontal([Color::RED, Color::RED, Color::BLUE]).tile_mode(tile_mode);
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

/// A group's opacity fades the text as a whole, by the alpha of its letters where they stand
/// apart: in no pass of its own.
fn a_gradient_text_fades_with_its_group(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    let apart = heavy(48.0).with_letter_spacing(12.0);
    let filled = apart
        .clone()
        .with_gradient(LinearGradient::horizontal(spectrum()));
    let painter = laid_out(&fonts, TextSpan::styled("HMEW", filled));
    let black = laid_out(&fonts, TextSpan::styled("HMEW", apart));
    let place: Place = |canvas| canvas.translate(12.0, 10.0);
    let [ink, full, half] =
        [(&black, 1.0), (&painter, 1.0), (&painter, 0.5)].map(|(painter, opacity)| {
            let shown = drawn(renderer, place, opacity, |canvas| {
                painter.paint(canvas, Offset::ZERO);
            });
            (shown, renderer.last_counters().gpu.render_passes)
        });
    assert_eq!(half.1, full.1, "the letters are faded, not a layer of them");
    let mut whole = 0;
    for ((ink, full), half) in ink.0.iter().zip(full.0).zip(half.0) {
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
    let filled = heavy(48.0).with_gradient(LinearGradient::horizontal([Color::GREEN, clear]));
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

/// A colour glyph whose paint reads the colour of the text reads the gradient's most opaque
/// one, over the whole of it.
fn a_glyph_that_reads_the_texts_colour_reads_one(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_foreground_font())
        .expect("the generated COLR font registers");
    let style = || {
        TextStyle::new()
            .with_font_size(48.0)
            .with_font_family("ColrForeground")
    };
    let gradient = LinearGradient::horizontal([Color::rgba(255, 0, 0, 128), Color::BLUE]);
    let filled = laid_out(
        &fonts,
        TextSpan::styled("A", style().with_gradient(gradient)),
    );
    let blue = laid_out(
        &fonts,
        TextSpan::styled("A", style().with_color(Color::BLUE)),
    );
    let places: [(&str, Place); 2] = [
        ("at rest", |canvas| canvas.translate(12.0, 10.0)),
        ("turned", |canvas| {
            canvas.translate(40.0, 12.0);
            canvas.rotate(0.35);
        }),
    ];
    for (at, place) in places {
        let [filled, blue] = [&filled, &blue].map(|painter| {
            drawn(renderer, place, 1.0, |canvas| {
                painter.paint(canvas, Offset::ZERO);
            })
        });
        let ink = blue.iter().filter(|pixel| **pixel == [0, 0, 255, 255]);
        assert!(ink.count() > 500, "{at}: the glyph is drawn");
        assert!(filled == blue, "{at}: the glyph is in one colour");
    }
}

/// Texts in gradients on either side of a draw that the frame is cut at, each in a segment of
/// its own whose stops stand after those of the one before, show what they show alone.
fn texts_in_two_segments_read_the_stops_of_their_own(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    let text = |ramp: ColorRamp| {
        let style = heavy(48.0).with_gradient(LinearGradient::horizontal(ramp));
        laid_out(&fonts, TextSpan::styled("HMEW", style))
    };
    let above = text(ColorRamp::from([Color::RED, Color::GREEN]));
    let below = text(ColorRamp::from([Color::BLUE, Color::WHITE, Color::BLACK]));
    let place: Place = |canvas| canvas.translate(12.0, 10.0);
    let show = |texts: &[(&TextPainter, f64)], cut: bool| {
        drawn(renderer, place, 1.0, |canvas| {
            for (at, (painter, down)) in texts.iter().enumerate() {
                if at > 0 && cut {
                    // A blend that reads what is under it ends the segment.
                    let paint = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Difference);
                    canvas.draw_rect(Rect::from_xywh(200.0, 60.0, 20.0, 20.0), &paint);
                }
                painter.paint(canvas, Offset::new(0.0, *down));
            }
        })
    };
    let both = show(&[(&above, 0.0), (&below, 100.0)], true);
    let passes = renderer.last_counters().gpu.render_passes;
    let [first, second] = [
        show(&[(&above, 0.0)], false),
        show(&[(&below, 100.0)], false),
    ];
    assert!(
        passes > renderer.last_counters().gpu.render_passes,
        "the frame is cut between the texts"
    );
    let mut inked = [0, 0];
    for (at, shown) in both.iter().enumerate() {
        let (across, down) = (at % SIZE.0 as usize, at / SIZE.0 as usize);
        if across >= 200 {
            continue;
        }
        let text = usize::from(down > 90);
        let alone = [&first, &second][text][at];
        inked[text] += usize::from(alone != [255; 4]);
        assert!(
            near(*shown, alone),
            "{shown:?} at {across}, {down}: {alone:?} alone"
        );
    }
    assert!(inked.iter().all(|inked| *inked > 1500), "{inked:?}");
}

/// Prices in gradients among the labels of a list are one draw beside theirs, however many the rows
/// (ADR-0509 §5), and none where a map places both; the pixels are the colour's where the gradient is of one.
fn prices_in_gradients_cost_a_list_one_draw(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    let label = laid_out(&fonts, TextSpan::styled("Item", heavy(20.0)));
    let price = |fill: TextStyle| laid_out(&fonts, TextSpan::styled("12.50", fill));
    let placings: [(Color, Place, u64); 3] = [
        (Color::RED, |canvas| canvas.translate(4.0, 4.0), 1),
        // In a colour a channel of which is past one, which a letter holds as half floats.
        (
            Color::display_p3(1.0, 0.0, 0.0, 1.0),
            |canvas| canvas.translate(4.0, 4.0),
            1,
        ),
        // Stretched, the labels are placed glyphs, as the prices in gradients are.
        (Color::RED, |canvas| canvas.scale(1.0, 0.95), 0),
    ];
    for (color, place, more) in placings {
        let plain = price(heavy(20.0).with_color(color));
        let one = price(heavy(20.0).with_gradient(LinearGradient::horizontal([color; 2])));
        let list = |price: &TextPainter| {
            let mut shown = Vec::new();
            // Twice: the first frame of a text makes the textures and groups it is drawn with.
            for _ in 0..2 {
                shown = drawn(renderer, place, 1.0, |canvas| {
                    for row in 0..6 {
                        let top = f64::from(row) * 38.0;
                        let card = Rect::from_xywh(0.0, top, 340.0, 34.0);
                        canvas.draw_rect(card, &Paint::fill(Color::rgb(230, 240, 250)));
                        label.paint(canvas, Offset::new(8.0, top + 4.0));
                        price.paint(canvas, Offset::new(240.0, top + 4.0));
                    }
                });
            }
            (shown, renderer.last_counters().gpu)
        };
        let (in_colours, plain) = list(&plain);
        let (in_gradients, filled) = list(&one);
        assert_eq!(filled.draws, plain.draws + more, "{filled:?}, {plain:?}");
        assert_eq!(filled.render_passes, plain.render_passes, "{filled:?}");
        let red = in_colours
            .iter()
            .filter(|[red, green, _, _]| *red > 200 && *green < 60);
        assert!(red.count() > 600, "the prices show");
        for (at, (colour, gradient)) in in_colours.iter().zip(&in_gradients).enumerate() {
            assert!(
                near(*colour, *gradient),
                "{gradient:?} at {at}, {colour:?} in a colour"
            );
        }
    }
}

/// A text of three gradients takes the render passes and the draws a plain one does.
fn a_gradient_text_adds_no_pass_and_no_draw(renderer: &HeadlessRenderer) {
    let fonts = FontCollection::new();
    let word = |word: &str, colors: [Color; 2]| {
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
                word(name, [first, Color::BLACK])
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
    let rows: [Row; 8] = [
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
        (
            "a_glyph_that_reads_the_texts_colour_reads_one",
            a_glyph_that_reads_the_texts_colour_reads_one,
        ),
        (
            "texts_in_two_segments_read_the_stops_of_their_own",
            texts_in_two_segments_read_the_stops_of_their_own,
        ),
        (
            "prices_in_gradients_cost_a_list_one_draw",
            prices_in_gradients_cost_a_list_one_draw,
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
