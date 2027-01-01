//! A text filled with a gradient: the box it is laid over, what it costs to change, and what
//! stands for one that cannot be drawn (ADR-0509).

use std::ops::Range;
use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Lerp as _, Offset, Rect};
use flui_painting::paint::Shader;
use flui_painting::styling::{
    Color, ColorRamp, Gradient, LinearGradient, RadialGradient, SweepGradient,
};
use flui_painting::testing::{record, text_context_shapings};
use flui_painting::typography::{
    TextAlign, TextDecoration, TextDecorationLines, TextDecorationSkipInk, TextDecorationStyle,
    TextFill, TextIndent, TextOverflow, TextSpan, TextStyle,
};
use flui_painting::{
    DisplayList, DrawOp, FontCollection, GlyphFill, Invalidation, LongTextPainter, PlacedGradient,
    ShapedParagraph, TextContext, TextMeasurement, TextPainter, TextSizing,
};

use crate::text_rewrap::keeping_nothing;

const SIZE: f64 = 20.0;

fn style() -> TextStyle {
    TextStyle::new().with_font_size(SIZE)
}

fn red_to_blue() -> LinearGradient {
    LinearGradient::horizontal([Color::RED, Color::BLUE])
}

fn green_to_white() -> LinearGradient {
    LinearGradient::horizontal([Color::GREEN, Color::WHITE])
}

fn painter(text: TextSpan) -> TextPainter {
    TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr)
}

fn laid_out(mut painter: TextPainter, context: &mut TextContext, width: f64) -> TextPainter {
    painter
        .layout(context, width, width)
        .expect("a valid fixture lays out");
    painter
}

/// The paragraph `painter` records, where, and what with.
fn painted(painter: &TextPainter) -> (Arc<ShapedParagraph>, GlyphFill) {
    let list = record(|canvas| painter.paint(canvas, Offset::ZERO));
    list.iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph, fill, ..
            } => Some((Arc::clone(paragraph), fill.clone())),
            _ => None,
        })
        .expect("a laid-out painter records its paragraph")
}

/// Each run `painter` paints: its glyphs' places and what they are painted with.
fn describe(painter: &TextPainter) -> Vec<String> {
    let (paragraph, _) = painted(painter);
    let runs = paragraph
        .runs()
        .map(|run| format!("{:?} in {:?}", run.glyphs(), run.fill()));
    runs.collect::<Vec<String>>()
}

/// What each run is painted with, and the gradient of the whole first where there is one.
fn gradients(painter: &TextPainter) -> Vec<Arc<PlacedGradient>> {
    let (paragraph, fill) = painted(painter);
    let mut gradients: Vec<Arc<PlacedGradient>> = Vec::new();
    for fill in std::iter::once(&fill).chain(paragraph.runs().filter_map(|run| run.fill())) {
        if let GlyphFill::Gradient(placed) = fill
            && !gradients.contains(placed)
        {
            gradients.push(Arc::clone(placed));
        }
    }
    gradients
}

/// The box around `bytes` of the text, from its selection boxes and line metrics: as tall as
/// the lines the bytes stand on, without the white space a line ends with.
fn around(painter: &TextPainter, bytes: Range<usize>) -> Rect<f64> {
    let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut top, mut bottom) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut down = 0.0;
    for line in painter.line_metrics() {
        let start = line.start_index.max(bytes.start);
        let end = line.end_excluding_whitespace.min(bytes.end);
        if start < end {
            for of_text in painter.boxes_for_selection(start, end) {
                left = left.min(of_text.rect.left());
                right = right.max(of_text.rect.right());
            }
            top = top.min(down);
            bottom = bottom.max(down + line.height);
        }
        down += line.height;
    }
    Rect::from_ltrb(left, top, right, bottom)
}

fn close(one: Rect<f64>, other: Rect<f64>) -> bool {
    [
        one.left() - other.left(),
        one.top() - other.top(),
        one.right() - other.right(),
        one.bottom() - other.bottom(),
    ]
    .iter()
    .all(|apart| apart.abs() < 1e-2)
}

/// A gradient lies over the text of the span that sets it, and of the spans under it: over the
/// lines as they stand, whatever stands between them, and over nothing where there is no ink.
#[test]
pub(crate) fn a_gradient_is_laid_over_the_text_it_was_set_for() {
    type Boxes = fn(&TextPainter) -> Vec<Rect<f64>>;
    const LONG: &str = "Aurora borealis over the northern sea tonight";
    let filled = || style().with_gradient(red_to_blue());
    let long = || painter(TextSpan::styled(LONG, filled()));
    let whole: Boxes = |painter| {
        let end = painter.text().map_or(0, |text| text.to_plain_text().len());
        vec![around(painter, 0..end)]
    };
    let rows: Vec<(&str, TextPainter, f64, Boxes)> = vec![
        ("one line", long(), 2000.0, whole),
        ("lines that wrap", long(), 150.0, whole),
        (
            "centred",
            long().with_text_align(TextAlign::Center),
            2000.0,
            whole,
        ),
        (
            "centred lines",
            long().with_text_align(TextAlign::Center),
            150.0,
            whole,
        ),
        (
            "at the far edge",
            long().with_text_align(TextAlign::End),
            150.0,
            whole,
        ),
        (
            "right to left",
            long().with_text_direction(TextDirection::Rtl),
            150.0,
            whole,
        ),
        (
            "justified",
            long().with_text_align(TextAlign::Justify),
            150.0,
            whole,
        ),
        (
            "justified, right to left",
            long()
                .with_text_align(TextAlign::Justify)
                .with_text_direction(TextDirection::Rtl),
            150.0,
            whole,
        ),
        (
            "a first line that stands in",
            painter(TextSpan::styled("Aurora", filled())).with_indent(TextIndent::FirstLine(2.0)),
            2000.0,
            whole,
        ),
        (
            "lines that stand in, right to left",
            long()
                .with_indent(TextIndent::EachParagraph(2.0))
                .with_text_direction(TextDirection::Rtl),
            150.0,
            whole,
        ),
        ("a word wider than its box", long(), 30.0, whole),
        (
            "white space at the end",
            painter(TextSpan::styled("Aurora   ", filled())),
            2000.0,
            whole,
        ),
        (
            "white space before a hard break",
            painter(TextSpan::styled("Aurora      \nborealis", filled())),
            2000.0,
            whole,
        ),
        (
            "white space at the end, centred",
            painter(TextSpan::styled("sea\nAurora   ", filled()))
                .with_text_align(TextAlign::Center),
            2000.0,
            whole,
        ),
        (
            "white space at the end, right to left",
            painter(TextSpan::styled("Aurora   ", filled()))
                .with_text_direction(TextDirection::Rtl),
            2000.0,
            whole,
        ),
        (
            "white space alone",
            painter(TextSpan::styled("   ", filled())),
            2000.0,
            |_| Vec::new(),
        ),
        (
            "lines past the last kept",
            long().with_max_lines(Some(2)),
            150.0,
            |painter| {
                assert_eq!(painter.line_metrics().len(), 2);
                vec![around(painter, 0..usize::MAX)]
            },
        ),
        (
            "an ellipsis",
            long()
                .with_overflow(TextOverflow::Ellipsis)
                .with_max_lines(Some(1)),
            150.0,
            |painter| {
                let line = &painter.line_metrics()[0];
                assert!(painter.hidden_text().next().is_some(), "the line is cut");
                vec![Rect::from_ltrb(
                    line.left,
                    0.0,
                    line.left + line.width,
                    line.height,
                )]
            },
        ),
        (
            "a coloured word in the middle",
            painter(
                TextSpan::styled("one ", filled())
                    .with_child(TextSpan::styled(
                        "two",
                        TextStyle::new().with_color(Color::GREEN),
                    ))
                    .with_child(TextSpan::new(" three")),
            ),
            2000.0,
            whole,
        ),
        (
            "a word's own, a coloured letter in it",
            painter(
                TextSpan::styled("one ", style())
                    .with_child(
                        TextSpan::styled("tw", TextStyle::new().with_gradient(red_to_blue()))
                            .with_child(TextSpan::styled(
                                "o",
                                TextStyle::new().with_color(Color::GREEN),
                            )),
                    )
                    .with_child(TextSpan::new(" three")),
            ),
            2000.0,
            |painter| vec![around(painter, 4..7)],
        ),
        (
            "a span over two lines",
            painter(
                TextSpan::styled("Aurora ", style())
                    .with_child(TextSpan::styled(
                        "borealis over the northern",
                        TextStyle::new().with_gradient(red_to_blue()),
                    ))
                    .with_child(TextSpan::new(" sea")),
            ),
            150.0,
            |painter| {
                assert!(painter.line_metrics().len() > 2);
                vec![around(painter, 7..33)]
            },
        ),
        (
            "blank lines, which are lines of the text",
            painter(TextSpan::styled("\nAurora\n", filled())),
            2000.0,
            |painter| {
                let text = around(painter, 0..usize::MAX);
                assert_eq!(painter.line_metrics().len(), 3);
                vec![Rect::from_ltrb(
                    text.left(),
                    0.0,
                    text.right(),
                    painter.height(),
                )]
            },
        ),
        (
            "blank lines a span begins and ends with, which show none of it",
            painter(
                TextSpan::styled("sea", style()).with_child(TextSpan::styled(
                    "\n\nAurora\n\n",
                    TextStyle::new().with_gradient(red_to_blue()),
                )),
            ),
            2000.0,
            |painter| {
                assert_eq!(painter.line_metrics().len(), 5);
                vec![around(painter, 3..13)]
            },
        ),
        (
            "a span whose line break is the white space it begins with",
            painter(
                TextSpan::styled("Aurora", style()).with_child(TextSpan::styled(
                    " borealis",
                    TextStyle::new().with_gradient(red_to_blue()),
                )),
            ),
            100.0,
            |painter| {
                assert_eq!(painter.line_metrics().len(), 2);
                vec![around(painter, 7..15)]
            },
        ),
        (
            "two words and their parent, each with the same gradient",
            painter(
                TextSpan::styled("", filled())
                    .with_child(TextSpan::styled(
                        "one",
                        TextStyle::new().with_gradient(red_to_blue()),
                    ))
                    .with_child(TextSpan::new(" and "))
                    .with_child(TextSpan::styled(
                        "two",
                        TextStyle::new().with_gradient(red_to_blue()),
                    )),
            ),
            2000.0,
            |painter| {
                vec![
                    around(painter, 0..11),
                    around(painter, 0..3),
                    around(painter, 8..11),
                ]
            },
        ),
        (
            "a span that begins with a word in a gradient of its own",
            painter(
                TextSpan::styled("", style()).with_child(
                    TextSpan::styled("", TextStyle::new().with_gradient(red_to_blue()))
                        .with_child(TextSpan::styled(
                            "one",
                            TextStyle::new().with_gradient(green_to_white()),
                        ))
                        .with_child(TextSpan::new(" two")),
                ),
            ),
            2000.0,
            |painter| vec![around(painter, 0..3), around(painter, 0..7)],
        ),
    ];
    let mut context = TextContext::new(&FontCollection::new());
    for (name, painter, width, boxes) in rows {
        let painter = laid_out(painter, &mut context, width);
        let expected = boxes(&painter);
        let gradients = gradients(&painter);
        assert_eq!(gradients.len(), expected.len(), "{name}: {gradients:?}");
        for (placed, expected) in gradients.iter().zip(expected) {
            let bounds = placed.bounds();
            assert!(close(bounds, expected), "{name}: {bounds:?}, {expected:?}");
            let Shader::LinearGradient { from, to, .. } = placed.shader() else {
                panic!("{name}: {:?}", placed.shader());
            };
            assert_eq!((from.dx, to.dx), (bounds.left(), bounds.right()), "{name}");
        }
    }
}

/// A new gradient is a repaint, of the root or of a span; one of the root draws the glyphs that
/// were drawn, moved or in place of a colour.
#[test]
pub(crate) fn a_new_gradient_shapes_and_lays_out_nothing() {
    let mut context = TextContext::new(&FontCollection::new());
    let text = |root: TextStyle, child: TextStyle| {
        TextSpan::styled("Aurora ", root).with_child(TextSpan::styled("borealis", child))
    };
    let plain = || text(style(), TextStyle::new());
    let mut painter = laid_out(painter(plain()), &mut context, 90.0);
    let (glyphs, _) = painted(&painter);
    let shaped = text_context_shapings(&context);

    let of_the_root =
        |gradient: LinearGradient| text(style().with_gradient(gradient), TextStyle::new());
    for (name, gradient) in [
        ("a gradient for the colour", red_to_blue()),
        ("another gradient", green_to_white()),
    ] {
        let set = painter.set_text(Some(of_the_root(gradient).into()));
        assert_eq!(set, Invalidation::Paint, "{name}");
        let (after, fill) = painted(&painter);
        assert!(Arc::ptr_eq(&glyphs, &after), "{name}: the same glyphs");
        assert_eq!(fill.color(), None, "{name}: in the gradient");
    }
    let of_a_span = text(style(), TextStyle::new().with_gradient(red_to_blue()));
    let set = painter.set_text(Some(of_a_span.into()));
    assert_eq!(set, Invalidation::Paint, "a span's gradient");
    let (after, fill) = painted(&painter);
    assert_eq!(fill, GlyphFill::Color(Color::BLACK));
    let fills = after.runs().map(|run| run.fill().is_some());
    assert_eq!(fills.collect::<Vec<bool>>(), [false, true]);
    assert_eq!(text_context_shapings(&context), shaped, "nothing is shaped");
    assert!(painter.has_layout());
}

/// Two trees with one shaping, a gradient over two words and the same gradient over each of
/// them, are painted each as itself, though the context keeps what it shaped of both.
#[test]
pub(crate) fn two_trees_over_one_shaping_keep_their_gradients() {
    let fonts = FontCollection::new();
    let filled = || TextStyle::new().with_gradient(red_to_blue());
    let words = |style: TextStyle| {
        [
            TextSpan::styled("one ", style.clone()),
            TextSpan::styled("two", style),
        ]
    };
    let over = |parent: TextStyle, own: TextStyle| {
        let [one, two] = words(own);
        let parent = TextSpan::styled("", parent).with_child(one).with_child(two);
        TextSpan::styled("", style()).with_child(parent)
    };
    let trees = [
        ("over both", over(filled(), TextStyle::new()), 1),
        ("over each", over(TextStyle::new(), filled()), 2),
        ("over none", over(TextStyle::new(), TextStyle::new()), 0),
    ];
    let mut context = TextContext::new(&fonts);
    for _ in 0..4 {
        for (name, tree, count) in &trees {
            let shown = laid_out(painter(tree.clone()), &mut context, 400.0);
            let alone = laid_out(painter(tree.clone()), &mut keeping_nothing(&fonts), 400.0);
            assert_eq!(gradients(&shown), gradients(&alone), "{name}");
            assert_eq!(gradients(&shown).len(), *count, "{name}");
            assert_eq!(describe(&shown), describe(&alone), "{name}");
        }
    }
    assert_eq!(text_context_shapings(&context), 2, "one text is shaped");
}

/// Each word is painted with its own fill, and the line under it too: colours that come back
/// near and far down the text, gradients among them, one that a span has of its parent from far
/// up it, and words of one colour beside one another, which are one run and one line.
#[test]
pub(crate) fn each_word_has_the_fill_of_its_own() {
    type Words = Vec<(String, Option<TextFill>)>;
    let shade = |step: u8| Color::rgb(step * 20, 0, 255 - step * 20);
    let shades = |steps: Range<u8>| steps.map(move |step| (format!("s{step} "), shade(step)));
    let gradient = |of: LinearGradient| Some(TextFill::from(Gradient::from(of)));
    let mut words: Words = vec![
        ("red ".into(), Some(Color::RED.into())),
        ("sunset ".into(), gradient(red_to_blue())),
        ("ruby ".into(), Some(Color::RED.into())),
        ("rose ".into(), Some(Color::RED.into())),
        ("plain ".into(), None),
        ("meadow ".into(), gradient(green_to_white())),
        ("meadow ".into(), gradient(green_to_white())),
    ];
    words.extend(shades(0..12).map(|(word, color)| (word, Some(color.into()))));
    words.push(("deep ".into(), Some(shade(11).into())));
    let mut under_white: Words = vec![("white ".into(), None)];
    under_white.extend(shades(0..9).map(|(word, color)| (word, Some(color.into()))));
    under_white.push(("again ".into(), None));
    under_white.push(("snow".into(), Some(Color::WHITE.into())));

    // What is painted one after another: a gradient, or a colour, by the colour it is flat.
    let mut expected: Vec<(bool, Color)> = Vec::new();
    let mut set = |mut parent: TextSpan, words: Words, inherited: Color| {
        for (word, fill) in words {
            let is_gradient = matches!(fill, Some(TextFill::Gradient(_)));
            let flat = fill.as_ref().map(TextFill::flat);
            let painted = (is_gradient, flat.unwrap_or(inherited));
            if is_gradient || expected.last() != Some(&painted) {
                expected.push(painted);
            }
            let style = TextStyle::new().with_fill(fill);
            parent = parent.with_child(TextSpan::styled(word, style));
        }
        parent
    };
    let underlined = style()
        .with_decoration(TextDecoration::UNDERLINE.with_skip_ink(TextDecorationSkipInk::None));
    let text = set(TextSpan::styled("", underlined), words, Color::BLACK);
    let white = TextSpan::styled("", TextStyle::new().with_color(Color::WHITE));
    let text = text.with_child(set(white, under_white, Color::WHITE));

    let mut context = TextContext::new(&FontCollection::new());
    let painter = laid_out(painter(text), &mut context, 4000.0);
    let (paragraph, whole) = painted(&painter);
    let runs = paragraph
        .runs()
        .map(|run| match run.fill().unwrap_or(&whole) {
            GlyphFill::Color(color) => (false, *color),
            GlyphFill::Gradient(placed) => (true, placed.flat()),
        });
    assert_eq!(runs.collect::<Vec<(bool, Color)>>(), expected, "the runs");

    let list = record(|canvas| painter.paint(canvas, Offset::ZERO));
    let lines = list.iter().filter_map(|command| match &command.op {
        DrawOp::Rect { paint, .. } => Some(match &paint.shader {
            None => (false, paint.color),
            Some(Shader::LinearGradient { ramp, .. }) => (true, ramp.stops()[0].color),
            Some(other) => panic!("{other:?}"),
        }),
        _ => None,
    });
    assert_eq!(lines.collect::<Vec<(bool, Color)>>(), expected, "the lines");
}

/// A fill that no text shows, since each span under it has its own, is none: a change of it
/// alone draws the glyphs there were.
#[test]
pub(crate) fn a_fill_no_text_shows_changes_nothing() {
    let mut context = TextContext::new(&FontCollection::new());
    let under = |unseen: TextStyle| {
        let seen = TextStyle::new().with_color(Color::BLUE);
        let parent = TextSpan::styled("", unseen).with_child(TextSpan::styled("borealis", seen));
        TextSpan::styled("Aurora ", style()).with_child(parent)
    };
    let mut painter = laid_out(painter(under(TextStyle::new())), &mut context, 400.0);
    let (glyphs, _) = painted(&painter);
    for (name, unseen) in [
        ("a colour", TextStyle::new().with_color(Color::RED)),
        ("another", TextStyle::new().with_color(Color::GREEN)),
        ("a gradient", TextStyle::new().with_gradient(red_to_blue())),
    ] {
        painter.set_text(Some(under(unseen).into()));
        let (after, _) = painted(&painter);
        assert!(Arc::ptr_eq(&glyphs, &after), "{name}");
    }
}

/// A decoration without a colour of its own is drawn in the gradient of its glyphs, over the
/// same box; one with a colour is drawn in that.
#[test]
pub(crate) fn a_decoration_takes_the_gradient_of_its_glyphs() {
    let mut context = TextContext::new(&FontCollection::new());
    let at = Offset::new(7.0, 11.0);
    let mut lines = |decoration: TextDecoration| {
        let filled = TextStyle::new()
            .with_gradient(red_to_blue())
            .with_decoration(decoration);
        let text =
            TextSpan::styled("Aurora ", style()).with_child(TextSpan::styled("borealis", filled));
        let painter = laid_out(painter(text), &mut context, 400.0);
        let gradient = gradients(&painter)[0].bounds();
        let list: DisplayList = record(|canvas| painter.paint(canvas, at));
        let paints = list.iter().filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. } | DrawOp::Path { paint, .. } => Some(paint.as_ref().clone()),
            _ => None,
        });
        (
            gradient,
            paints.collect::<Vec<flui_painting::paint::Paint>>(),
        )
    };
    for shape in [TextDecorationStyle::Solid, TextDecorationStyle::Wavy] {
        let (bounds, paints) =
            lines(TextDecoration::new(TextDecorationLines::UNDERLINE).with_style(shape));
        assert_eq!(paints.len(), 1, "{shape:?}: one line");
        let Some(Shader::LinearGradient { from, to, .. }) = &paints[0].shader else {
            panic!("{shape:?}: {:?}", paints[0]);
        };
        assert_eq!(
            (from.dx, to.dx),
            (bounds.left() + at.dx, bounds.right() + at.dx),
            "{shape:?}"
        );
    }
    let (_, paints) =
        lines(TextDecoration::new(TextDecorationLines::UNDERLINE).with_color(Color::GREEN));
    assert_eq!((paints[0].color, &paints[0].shader), (Color::GREEN, &None));

    // No line runs under the white space a text ends with, so none leaves the box sideways.
    let underlined = style()
        .with_gradient(red_to_blue())
        .with_decoration(TextDecoration::UNDERLINE);
    let text = TextSpan::styled("Aurora   ", underlined);
    let painter = laid_out(self::painter(text), &mut context, 400.0);
    let bounds = gradients(&painter)[0].bounds();
    let list: DisplayList = record(|canvas| painter.paint(canvas, Offset::ZERO));
    let line = list.iter().find_map(|command| match &command.op {
        DrawOp::Rect { rect, .. } => Some(*rect),
        _ => None,
    });
    let line = line.expect("the text is underlined");
    assert_eq!((line.left(), line.right()), (bounds.left(), bounds.right()));
}

/// A gradient that cannot be drawn over its text is drawn as its most opaque colour, the first
/// of equals.
#[test]
pub(crate) fn a_gradient_that_cannot_be_drawn_paints_its_flat_colour() {
    let clear = Color::rgba(255, 0, 0, 0);
    let two = [Color::RED, Color::BLUE];
    let sweep = |start, end| SweepGradient::centered(two).angles(start, end);
    let too_many = ColorRamp::try_even(vec![Color::GREEN; 4097]).expect("4097 colours");
    let mut endless = red_to_blue();
    endless.end = flui_painting::Alignment::new(f64::INFINITY, 0.0);
    let mut endless_clear = endless.clone();
    endless_clear.ramp = ColorRamp::from([clear, Color::BLUE, Color::RED]);
    let rows: Vec<(&str, Gradient, Color)> = vec![
        ("no finite geometry", endless.into(), Color::RED),
        (
            "more stops than a draw takes",
            LinearGradient::horizontal(too_many).into(),
            Color::GREEN,
        ),
        (
            "a sweep to no angle",
            sweep(0.0, f64::NAN).into(),
            Color::RED,
        ),
        (
            "a sweep of more turns than the renderer counts",
            sweep(0.0, 1e39).into(),
            Color::RED,
        ),
        (
            "a sweep the renderer rounds to none",
            sweep(1.0, 1.0 + 1e-15).into(),
            Color::RED,
        ),
        (
            "a circle whose radius is no number",
            RadialGradient::centered(f64::NAN, two).into(),
            Color::RED,
        ),
        ("a clear first stop", endless_clear.into(), Color::BLUE),
    ];
    let mut context = TextContext::new(&FontCollection::new());
    for (name, gradient, flat) in rows {
        let root = TextSpan::styled("Aurora", style().with_gradient(gradient.clone()));
        let (_, fill) = painted(&laid_out(painter(root), &mut context, 400.0));
        assert_eq!(fill, GlyphFill::Color(flat), "{name}: the root's");

        let own = TextStyle::new().with_gradient(gradient);
        let child = TextSpan::styled("Aurora ", style()).with_child(TextSpan::styled("b", own));
        let (paragraph, _) = painted(&laid_out(painter(child), &mut context, 400.0));
        let last = paragraph.runs().last().expect("a run");
        let fill = last
            .fill()
            .cloned()
            .unwrap_or(GlyphFill::Color(Color::BLACK));
        assert_eq!(fill, GlyphFill::Color(flat), "{name}: a span's");
    }
    // As many as a draw takes are drawn.
    let most = ColorRamp::try_even(vec![Color::GREEN; 4096]).expect("4096 colours");
    let root = TextSpan::styled(
        "Aurora",
        style().with_gradient(LinearGradient::horizontal(most)),
    );
    assert_eq!(
        gradients(&laid_out(painter(root), &mut context, 400.0)).len(),
        1
    );
}

/// Two fills blend as fills: a colour fades into a gradient over its stops, and two gradients
/// that do not blend change over at the half.
#[test]
pub(crate) fn fills_are_interpolated() {
    let (red, blue) = (Color::RED, Color::BLUE);
    let half = |from: Color, to: Color| from.lerp_to(&to, 0.5);
    let linear = |from: Color, to: Color| TextFill::from(LinearGradient::horizontal([from, to]));
    let radial = || TextFill::from(RadialGradient::centered(0.5, [red, blue]));
    let sweep = || TextFill::from(SweepGradient::centered([red, blue]));
    let green = TextFill::Color(Color::GREEN);
    let rows = [
        (
            "two colours",
            TextFill::Color(red),
            TextFill::Color(blue),
            0.5,
            half(red, blue).into(),
        ),
        (
            "two gradients",
            linear(red, blue),
            linear(blue, red),
            0.5,
            linear(half(red, blue), half(blue, red)),
        ),
        (
            "a colour into a gradient",
            green.clone(),
            linear(red, blue),
            0.5,
            linear(half(Color::GREEN, red), half(Color::GREEN, blue)),
        ),
        (
            "a gradient into a colour",
            linear(red, blue),
            green.clone(),
            0.5,
            linear(half(red, Color::GREEN), half(blue, Color::GREEN)),
        ),
        (
            "a gradient, at its start",
            linear(red, blue),
            green,
            0.0,
            linear(red, blue),
        ),
        (
            "other kinds before the half",
            radial(),
            sweep(),
            0.49,
            radial(),
        ),
        (
            "other kinds from the half on",
            radial(),
            sweep(),
            0.5,
            sweep(),
        ),
    ];
    for (name, from, to, t, expected) in rows {
        assert_eq!(from.lerp_to(&to, t), expected, "{name}");
    }
    // A gradient of a text's own, and no fill before it: it is there from the half on.
    let filled = TextStyle::new().with_gradient(red_to_blue());
    assert_eq!(TextStyle::new().lerp_to(&filled, 0.5).fill(), filled.fill());
    assert_eq!(
        Gradient::<flui_painting::Alignment>::from(red_to_blue()).ramp(),
        &ColorRamp::from([red, blue])
    );
}

/// A long text paints the blocks in view from the gradient of the whole of it, which an edit
/// that adds a line makes taller.
#[test]
pub(crate) fn a_long_text_is_one_box() {
    let lines: Vec<String> = (0..400)
        .map(|line| format!("line {line} of many"))
        .collect();
    let text = lines.join("\n");
    let filled = style().with_gradient(red_to_blue());
    let mut context = TextContext::new(&FontCollection::new());
    let mut lay_out = |painter: &mut LongTextPainter, width: f64| {
        let sizing = TextSizing::fixed();
        painter
            .layout(
                &mut TextMeasurement::new(&mut context, &sizing),
                width,
                width,
            )
            .expect("lays out");
    };
    // The box of the text the blocks in `shown` are filled over, in the text's coordinates.
    let box_shown = |painter: &LongTextPainter, shown: Range<f64>| {
        let list = record(|canvas| {
            painter.paint(canvas, Offset::ZERO, shown.clone(), &[]);
        });
        let boxes = list.iter().filter_map(|command| match &command.op {
            DrawOp::Paragraph {
                offset,
                fill: GlyphFill::Gradient(placed),
                ..
            } => Some(placed.bounds().translate_offset(*offset)),
            DrawOp::Paragraph { fill, .. } => panic!("a block in {fill:?}"),
            _ => None,
        });
        let boxes = boxes.collect::<Vec<Rect<f64>>>();
        assert!(!boxes.is_empty(), "{shown:?} shows a block");
        assert!(boxes.iter().all(|one| close(*one, boxes[0])), "{boxes:?}");
        (boxes.len(), boxes[0])
    };

    let mut painter = LongTextPainter::new(&text, filled.clone(), TextDirection::Ltr);
    lay_out(&mut painter, 300.0);
    let one = laid_out(
        self::painter(TextSpan::styled(&text, filled.clone())),
        &mut TextContext::new(&FontCollection::new()),
        300.0,
    );
    let whole = around(&one, 0..text.len());
    let (blocks, all) = box_shown(&painter, f64::NEG_INFINITY..f64::INFINITY);
    assert!(blocks > 1, "the text is of several blocks");
    assert!(close(all, whole), "{all:?}, {whole:?}");
    let (_, middle) = box_shown(&painter, 4000.0..4300.0);
    assert!(close(middle, whole), "{middle:?}, {whole:?}");

    let line = painter.size().height / 400.0;
    let longer = format!("{text}\nand one more");
    let _ = painter.set_text(&longer, &[]);
    lay_out(&mut painter, 300.0);
    let (_, taller) = box_shown(&painter, 0.0..300.0);
    let grown = Rect::from_ltrb(all.left(), all.top(), all.right(), all.bottom() + line);
    assert!(close(taller, grown), "{taller:?}, {grown:?}");

    // Lines cut elsewhere and lines moved in their box are boxed anew.
    let end = TextAlign::End;
    for (width, align) in [
        (90.0, TextAlign::Start),
        (300.0, end),
        (400.0, end),
        (90.0, end),
    ] {
        let _ = painter.set_text_align(align);
        lay_out(&mut painter, width);
        let text = TextSpan::styled(&longer, filled.clone());
        let one = laid_out(
            self::painter(text).with_text_align(align),
            &mut TextContext::new(&FontCollection::new()),
            width,
        );
        let whole = around(&one, 0..longer.len());
        let (_, shown) = box_shown(&painter, 1000.0..1300.0);
        assert!(
            close(shown, whole),
            "{align:?} in {width}: {shown:?}, {whole:?}"
        );
    }
}

/// Far down a text, where a block's glyphs are drawn from a place of its own, the gradient
/// still begins at the top of the text and ends at its bottom.
#[test]
pub(crate) fn a_long_text_is_filled_from_its_top_however_far_down() {
    let lines: Vec<String> = (0..400).map(|line| format!("line {line}")).collect();
    let filled = style()
        .with_font_size(400.0)
        .with_gradient(LinearGradient::vertical([Color::RED, Color::BLUE]));
    let mut painter = LongTextPainter::new(lines.join("\n"), filled, TextDirection::Ltr);
    let mut context = TextContext::new(&FontCollection::new());
    let sizing = TextSizing::fixed();
    painter
        .layout(
            &mut TextMeasurement::new(&mut context, &sizing),
            10_000.0,
            10_000.0,
        )
        .expect("lays out");
    let height = painter.size().height;
    assert!(height > 150_000.0, "{height}");
    let at = Offset::new(30.0, 40.0);
    for shown in [0.0..2_000.0, height - 2_000.0..height] {
        let list = record(|canvas| {
            painter.paint(canvas, at, shown.clone(), &[]);
        });
        let mut blocks = 0;
        for command in &list {
            let DrawOp::Paragraph { offset, fill, .. } = &command.op else {
                continue;
            };
            let GlyphFill::Gradient(placed) = fill else {
                panic!("a block in {fill:?}");
            };
            let Shader::LinearGradient { from, to, .. } = placed.shader() else {
                panic!("{:?}", placed.shader());
            };
            let bounds = placed.bounds();
            assert_eq!((from.dy, to.dy), (bounds.top(), bounds.bottom()));
            let (top, bottom) = (offset.dy + from.dy, offset.dy + to.dy);
            assert!(
                (top - at.dy).abs() < 0.1 && (bottom - at.dy - height).abs() < 0.1,
                "from {top} to {bottom} in {shown:?} of {height}"
            );
            assert_eq!(offset.dy == at.dy, shown.start == 0.0, "{offset:?}");
            blocks += 1;
        }
        assert!(blocks > 0, "{shown:?} shows a block");
    }
}

/// Text painted with a colour given at paint takes it where neither the root nor a span names a
/// fill, underline and all, over one layout; a span or a root that names one keeps it, though it
/// be the black a text without a fill is painted in (ADR-0423 §4).
///
/// Red-check: a span of the default black is taken for one without a fill.
/// ```diff
/// src/parley_text/glyph_fills.rs
/// -            None | Some(TextFill::Gradient(_)) => None,
/// +            None => Some(Color::BLACK),
/// +            Some(TextFill::Gradient(_)) => None,
/// ```
#[test]
pub(crate) fn a_colour_given_at_paint_fills_what_names_none() {
    let mut context = TextContext::new(&FontCollection::new());
    let underlined = style().with_decoration(TextDecoration::new(TextDecorationLines::UNDERLINE));
    let painted_in = |painter: &TextPainter, color: Color| {
        let list = record(|canvas| painter.paint_with_root_color(canvas, Offset::ZERO, color));
        let mut colors = Vec::new();
        for command in &list {
            match &command.op {
                DrawOp::Paragraph {
                    paragraph, fill, ..
                } => colors.extend(paragraph.runs().map(|run| {
                    let own = run.fill().and_then(GlyphFill::color);
                    own.or(fill.color()).expect("one colour")
                })),
                DrawOp::Rect { paint, .. } | DrawOp::Path { paint, .. } => colors.push(paint.color),
                _ => {}
            }
        }
        colors
    };

    let text = TextSpan::styled("Aurora ", underlined).with_child(TextSpan::styled(
        "borealis",
        TextStyle::new()
            .with_color(Color::BLACK)
            .with_decoration(TextDecoration::NONE),
    ));
    let painter_of_two = laid_out(painter(text), &mut context, 400.0);
    let shaped = text_context_shapings(&context);
    for color in [Color::RED, Color::BLUE] {
        let mut colors = painted_in(&painter_of_two, color);
        colors.dedup();
        assert_eq!(colors, [color, Color::BLACK], "{color:?}");
    }
    assert_eq!(text_context_shapings(&context), shaped, "nothing is shaped");

    let green = laid_out(
        painter(TextSpan::styled("Aurora", style().with_color(Color::GREEN))),
        &mut context,
        400.0,
    );
    assert_eq!(painted_in(&green, Color::RED), [Color::GREEN]);
}
