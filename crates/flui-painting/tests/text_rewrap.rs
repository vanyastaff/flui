//! A painter laid out again at another width takes the text it shaped there instead
//! of shaping it again, and lays out exactly what a fresh shaping at that width does.

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_painting::styling::{Color, Gradient, LinearGradient, Shadow};
use flui_painting::testing::{bound_shape_cache, text_context_rebreaks, text_context_shapings};
use flui_painting::typography::{
    DecorationThickness, FontStyle, FontWeight, InlineSpan, TextAlign, TextDecoration,
    TextDecorationLines, TextDecorationStyle, TextFill, TextIndent, TextOverflow, TextSpan,
    TextStyle, TextWrap,
};
use flui_painting::{
    Canvas, DamageExtent, DrawOp, FontCollection, Invalidation, MeasuringCanvas, ShapedParagraph,
    TextConstraints, TextContext, TextLayoutError, TextMeasurement, TextMeasurementError,
    TextPainter, TextSizing,
};
use proptest::collection::vec;
use proptest::prelude::{ProptestConfig, any, prop_assert, prop_assert_eq};
use proptest::sample::select;
use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};

pub(crate) const WIDE: f64 = 320.0;
pub(crate) const NARROW: f64 = 96.0;
pub(crate) const PROSE: &str =
    "A paragraph long enough to wrap onto several lines at a narrow width.";

pub(crate) fn fonts() -> FontCollection {
    FontCollection::new()
}

/// A context on `fonts` that keeps no paragraph, so that each text it lays out is shaped
/// for it: what is laid out from a kept or an earlier shaping is compared with that.
pub(crate) fn keeping_nothing(fonts: &FontCollection) -> TextContext {
    let mut ctx = TextContext::new(fonts);
    bound_shape_cache(&mut ctx, 0, 0, 0);
    ctx
}

pub(crate) fn painter(text: impl Into<InlineSpan>) -> TextPainter {
    TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr)
}

/// The paragraph `paint` records for `painter`.
pub(crate) fn painted(painter: &TextPainter) -> Arc<ShapedParagraph> {
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("a laid-out painter records a paragraph")
}

/// Everything a layout answers: what it paints, glyph by glyph, its size,
/// its lines, its selection boxes and its intrinsic widths.
pub(crate) fn everything(
    painter: &TextPainter,
    ctx: &mut TextContext,
    text_len: usize,
) -> Vec<String> {
    let paragraph = painted(painter);
    let mut out = vec![
        paragraph.text().to_owned(),
        format!("{:?}", paragraph.size()),
        paragraph.line_count().to_string(),
        format!("cut {}", painter.did_exceed_max_lines()),
        format!("hidden {:?}", painter.hidden_text().collect::<Vec<_>>()),
        format!("{:?}", paragraph.ink_bounds()),
        format!("{:?}", paragraph.describe_spans()),
        format!("{:?}", painter.size()),
        format!("{:?}", painter.line_metrics()),
        format!("{:?}", painter.line_layouts()),
        format!("{:?}", painter.boxes_for_selection(0, text_len)),
        format!(
            "{:?} {:?}",
            painter.min_intrinsic_width(ctx),
            painter.max_intrinsic_width(ctx)
        ),
    ];
    // A line whose letters Parley shaped again at its edges is a few runs, which draw as one does.
    let mut drawn: Vec<(String, Vec<_>)> = Vec::new();
    for run in paragraph.runs() {
        let like = format!(
            "{:?} {:?} {:?} {:?}",
            run.face().key(),
            run.font_size(),
            run.baseline(),
            run.fill(),
        );
        match drawn.last_mut() {
            Some((last, glyphs)) if *last == like => glyphs.extend_from_slice(run.glyphs()),
            _ => drawn.push((like, run.glyphs().to_vec())),
        }
    }
    let drawn = drawn.into_iter();
    out.extend(drawn.map(|(like, glyphs)| format!("{like} {glyphs:?}")));
    out
}

/// A painter laid out at a new width shapes nothing: it takes the text it shaped at
/// the old one there.
#[test]
pub(crate) fn a_new_width_takes_the_shaped_text_without_shaping() {
    let mut ctx = TextContext::new(&fonts());
    let mut painter = painter(TextSpan::new(PROSE));
    painter.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    let lines_wide = painter.line_metrics().len();
    let mut shaped = Vec::new();
    // Every width is new, so no layout is one the context keeps.
    for width in [NARROW, 140.0, 210.0, 77.0] {
        let before = text_context_shapings(&ctx);
        painter.layout(&mut ctx, 0.0, width).expect("lays out");
        shaped.push(text_context_shapings(&ctx) - before);
    }
    assert_eq!(shaped, [0; 4], "a width-only relayout shapes nothing");
    painter.layout(&mut ctx, 0.0, NARROW).expect("lays out");
    assert!(
        painter.line_metrics().len() > lines_wide,
        "the narrow layout wraps onto more lines than the wide one"
    );
}

/// What a text set since the last layout lays out is shaped: only the text
/// a layout shaped is taken to another width.
#[test]
pub(crate) fn new_text_at_a_new_width_is_shaped() {
    let mut ctx = TextContext::new(&fonts());
    let mut painter = painter(TextSpan::new(PROSE));
    painter.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    painter.set_text(Some(TextSpan::new("Other words, at another width.").into()));
    let before = text_context_shapings(&ctx);
    painter.layout(&mut ctx, 0.0, NARROW).expect("lays out");
    assert_eq!(text_context_shapings(&ctx) - before, 1);
    assert_eq!(painted(&painter).text(), "Other words, at another width.");
}

fn red() -> TextStyle {
    TextStyle::new().with_color(Color::rgb(200, 0, 0))
}

fn rich() -> TextSpan {
    TextSpan::new("Rich text ")
        .with_style(TextStyle::new().with_color(Color::rgb(0, 0, 200)))
        .with_child(
            TextSpan::new("with a bold run that wraps ").with_style(red().with_font_size(22.0)),
        )
        .with_child(TextSpan::new(
            "and a plain tail.\nThen a new line\r\nafter a CRLF.",
        ))
}

/// Each case: the painter's settings and the text it lays out.
pub(crate) fn cases() -> Vec<(&'static str, TextPainter, usize)> {
    let plain = || TextSpan::new(PROSE);
    let len = PROSE.len();
    let rich_len = rich().to_plain_text().len();
    vec![
        ("start", painter(plain()), len),
        (
            "center",
            painter(plain()).with_text_align(TextAlign::Center),
            len,
        ),
        (
            "right",
            painter(plain()).with_text_align(TextAlign::Right),
            len,
        ),
        (
            "justify",
            painter(plain()).with_text_align(TextAlign::Justify),
            len,
        ),
        (
            "rtl",
            painter(plain()).with_text_direction(TextDirection::Rtl),
            len,
        ),
        ("rich", painter(rich()), rich_len),
        (
            "rich justified",
            painter(rich()).with_text_align(TextAlign::Justify),
            rich_len,
        ),
        (
            "two lines kept",
            painter(plain()).with_max_lines(Some(2)),
            len,
        ),
        (
            "ellipsis",
            painter(plain())
                .with_max_lines(Some(2))
                .with_overflow(TextOverflow::Ellipsis),
            len,
        ),
    ]
}

/// A layout broken again at a new width lays out what a painter laid out
/// at that width alone does, in every setting a layout depends on, from
/// wide to narrow and back.
#[test]
pub(crate) fn a_layout_broken_again_lays_out_what_a_fresh_one_does() {
    for (name, mut moved, text_len) in cases() {
        // One collection for both, so a face is the same face in each.
        let fonts = fonts();
        let mut ctx = TextContext::new(&fonts);
        moved.layout(&mut ctx, 0.0, WIDE).expect("lays out");
        for width in [NARROW, 180.0, WIDE + 40.0, 61.0] {
            moved.layout(&mut ctx, 0.0, width).expect("lays out");
            let (_, mut fresh, _) = cases()
                .into_iter()
                .find(|(case, ..)| *case == name)
                .expect("the case is listed");
            let mut fresh_ctx = keeping_nothing(&fonts);
            fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
            let moved = everything(&moved, &mut ctx, text_len);
            let fresh = everything(&fresh, &mut fresh_ctx, text_len);
            let differs = moved.iter().zip(&fresh).position(|(a, b)| a != b);
            assert!(
                differs.is_none() && moved.len() == fresh.len(),
                "{name} at {width}: a layout broken again differs from a fresh one at {differs:?}:\n{:?}\n{:?}",
                differs.map(|at| &moved[at]),
                differs.map(|at| &fresh[at]),
            );
        }
    }
}

/// A letter set back over the two before it, so the text comes back to where its
/// first line could end already: two places to end a line at one advance, with a
/// wider one between them.
fn set_back() -> TextSpan {
    let sized = TextStyle::new().with_font_size(128.0);
    let mut letter = painter(TextSpan::new("n").with_style(sized.clone()));
    letter
        .layout(&mut TextContext::new(&fonts()), 0.0, WIDE)
        .expect("lays out");
    let back = -2.0 * letter.line_metrics()[0].width;
    TextSpan::new("n\u{200b}n")
        .with_style(sized.clone())
        .with_child(TextSpan::new("n").with_style(sized.with_letter_spacing(back)))
        .with_child(TextSpan::new("\u{200b}nnnn"))
}

/// Text whose line edges change when a line ends there: kerned capitals,
/// ligatures, words wider than the line, letters set closer together and closer
/// than they are wide, a hanging run of spaces, lines that end at hard breaks, and a
/// space a mark stands on; and text whose words a dictionary tells.
pub(crate) fn edge_cases() -> Vec<(&'static str, TextSpan)> {
    let sized = |size| TextStyle::new().with_font_size(size);
    vec![
        ("prose", TextSpan::new(PROSE)),
        (
            "kerned",
            TextSpan::new("AVATAR WAVE To Ty. VAVAVAVA Te, LT AVOW Yo. Wa").with_style(sized(24.0)),
        ),
        (
            "ligatures",
            TextSpan::new("office affine fluffy waffle efficient shuffling")
                .with_style(sized(20.0)),
        ),
        (
            "a word wider than the line",
            TextSpan::new("on Donaudampfschifffahrtsgesellschaftskapitänsmütze off"),
        ),
        (
            "close letters",
            TextSpan::new(PROSE).with_style(TextStyle::new().with_letter_spacing(-0.5)),
        ),
        ("a letter set back", set_back()),
        (
            "a letter wider than the line",
            TextSpan::new("m\u{ad}-m").with_style(sized(160.0)),
        ),
        (
            "tight letters",
            TextSpan::new("little letters will still fill a line. ".repeat(6))
                .with_style(TextStyle::new().with_letter_spacing(-4.0)),
        ),
        (
            "spaces and hard breaks",
            TextSpan::new("two  spaces   three    then\n\na short line\r\nand a long one again "),
        ),
        (
            "line boxes of their own",
            TextSpan::new("A paragraph of two ")
                .with_style(TextStyle::new().with_height(1.0))
                .with_child(
                    TextSpan::new("line heights, wrapped onto lines of either and both.")
                        .with_style(TextStyle::new().with_height(3.0)),
                ),
        ),
        (
            "a break of another size",
            TextSpan::new("A heading over a paragraph")
                .with_child(TextSpan::new("\n\n").with_style(sized(32.0)))
                .with_child(TextSpan::new(PROSE)),
        ),
        (
            "a break set as the text after another",
            TextSpan::new("\n")
                .with_style(TextStyle::new().with_letter_spacing(-0.5))
                .with_child(
                    TextSpan::new("A ").with_style(TextStyle::new().with_letter_spacing(0.0)),
                )
                .with_child(TextSpan::new(PROSE)),
        ),
        (
            "a mark after the last space",
            TextSpan::new("a mark on a space \u{301}").with_style(sized(24.0)),
        ),
        (
            "words of a dictionary",
            TextSpan::new("ภาษาไทย ราคา ตลาด อาหาร ชาวนา ภาพ มาก ขาย นาน ยา ภาษาไทย ราคา ตลาด"),
        ),
        (
            "ideographs",
            TextSpan::new("\u{4e00}\u{4e8c}\u{4e09}\u{3002}\u{56db}\u{4e94}\u{ff0c}".repeat(12)),
        ),
        (
            "ideographs among words",
            TextSpan::new(
                "FLUI \u{306f} Rust \u{306e}\u{6f22}\u{5b57}\u{3067}\u{3059}\u{3002}\n".repeat(2)
                    + PROSE,
            ),
        ),
        (
            "hyphens",
            TextSpan::new("a well-known state-of-the-art run-of-the-mill x-ray \u{200b}".repeat(6)),
        ),
        (
            "kerned past a place to break",
            TextSpan::new(
                "a T\u{200b}o T\u{200b}oT\u{200b}o V\u{200b}A AT\u{200b}oT\u{200b}oT\u{200b}o "
                    .repeat(9),
            ),
        ),
        (
            "breaks no line ends at",
            TextSpan::new("international\u{b}nationalize\u{b}\u{c}internationalization ".repeat(4)),
        ),
        ("rich", rich()),
    ]
}

/// The widths a drag from `NARROW` to `WIDE` and back lays a painter out at,
/// `step` apart.
pub(crate) fn dragged(step: f64) -> impl Iterator<Item = f64> {
    let steps = ((WIDE - NARROW) / step) as u32;
    let out = (0..=steps).map(move |at| NARROW + f64::from(at) * step);
    out.clone()
        .chain(out.rev().map(move |width| width - step / 2.0))
}

/// Dragged a pixel at a time, a paragraph's lines are added up from its words,
/// centred ones too: read at every width, they are placed at each, and Parley is not
/// asked where one ends. Text whose lines sums do not tell it breaks again at most
/// twice for each time a line ends elsewhere or measures another width, and once more
/// at every width to place them in the box. A letter set back by more than its width,
/// or wider than the line, may break it at every width, since the width of its line
/// does not tell where the line ends.
#[test]
pub(crate) fn a_dragged_paragraph_is_broken_only_where_sums_do_not_tell_its_lines() {
    let aligned = |align| edge_cases().into_iter().map(move |case| (align, case));
    for (align, (name, text)) in aligned(TextAlign::Start).chain(aligned(TextAlign::Center)) {
        let mut ctx = TextContext::new(&fonts());
        let mut painter = painter(text).with_text_align(align);
        // The first width that moves the lines is Parley's to break.
        for width in [NARROW, WIDE] {
            painter.layout(&mut ctx, 0.0, width).expect("lays out");
        }
        let ends = |painter: &TextPainter| {
            painter
                .line_metrics()
                .iter()
                .map(|line| (line.start_index, line.end_index, line.width.to_bits()))
                .collect::<Vec<_>>()
        };
        let (mut widths, mut moves, mut before) = (0, 0, ends(&painter));
        let start = text_context_rebreaks(&ctx);
        for width in dragged(1.0) {
            painter.layout(&mut ctx, width, width).expect("lays out");
            widths += 1;
            let now = ends(&painter);
            moves += u64::from(now != before);
            before = now;
        }
        let rebreaks = text_context_rebreaks(&ctx) - start;
        assert!(moves > 1, "{name}: the drag moves its lines");
        let placed = if align == TextAlign::Center {
            widths
        } else {
            0
        };
        let expected = match name {
            "prose"
            | "ligatures"
            | "close letters"
            | "spaces and hard breaks"
            | "ideographs"
            | "ideographs among words"
            | "hyphens"
            | "words of a dictionary"
            | "a break set as the text after another" => 0..=0,
            "tight letters" | "a letter set back" | "a letter wider than the line" => {
                1..=placed + widths
            }
            _ => 1..=placed + 2 * moves + 4,
        };
        assert!(
            expected.contains(&rebreaks),
            "{name}, {align:?}: {rebreaks} breakings for {moves} moves over {widths} widths"
        );
    }
}

/// A paragraph dragged through many widths lays out at each what a painter
/// laid out at that width alone does, wherever the lines were broken last.
#[test]
pub(crate) fn a_dragged_layout_lays_out_what_a_fresh_one_does() {
    let aligned = [
        (TextAlign::Start, TextDirection::Ltr),
        (TextAlign::Center, TextDirection::Ltr),
        (TextAlign::Justify, TextDirection::Ltr),
        (TextAlign::Start, TextDirection::Rtl),
    ];
    for (name, text) in edge_cases() {
        for (align, direction) in aligned {
            let set = || {
                painter(text.clone())
                    .with_text_align(align)
                    .with_text_direction(direction)
            };
            let text_len = text.to_plain_text().len();
            let fonts = fonts();
            let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
            let mut moved = set();
            for (at, width) in dragged(5.5).enumerate() {
                // A box as wide as the line, then one that shrinks to it.
                let min_width = if at % 3 == 0 { 0.0 } else { width };
                moved.layout(&mut ctx, min_width, width).expect("lays out");
                let mut fresh = set();
                fresh
                    .layout(&mut fresh_ctx, min_width, width)
                    .expect("lays out");
                assert_eq!(
                    everything(&moved, &mut ctx, text_len),
                    everything(&fresh, &mut fresh_ctx, text_len),
                    "{name}, {align:?} {direction:?}, at {width}"
                );
            }
        }
    }
}

/// A face that widens a letter after a space gives a word that starts with one
/// another width at the start of a line than inside it, so its lines are not the
/// sums of its words. They are what a fresh layout breaks at every width, whether the
/// paragraph wrapped when it was first moved or stood on one line.
#[test]
pub(crate) fn words_a_line_edge_reshapes_lay_out_what_a_fresh_one_does() {
    // "FLUI Probe Edge" (`tools/decoy-face/generate.py`): half an em a glyph, and an
    // `A` after a space a fifth more.
    const PROBE_EDGE: &[u8] = include_bytes!("../assets/fonts/probe-kern-past-space.ttf");
    let text = "Ao Bo Ao oB Ao AB Bo Ao";
    let style = TextStyle::new()
        .with_font_family("FLUI Probe Edge")
        .with_font_size(20.0);
    let fonts = fonts();
    fonts
        .register_font(PROBE_EDGE)
        .expect("the probe face loads");
    let set = || painter(TextSpan::styled(text, style.clone()));
    let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
    let mut inside = set();
    inside.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    let mut first = painter(TextSpan::styled("Ao", style.clone()));
    first.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    assert_eq!(
        (first.size().width, inside.size().width),
        (20.0, 23.0 * 10.0 + 4.0 * 4.0),
        "four of the five words that start with an `A` are wider"
    );
    for start in [WIDE, NARROW] {
        let mut moved = set();
        moved.layout(&mut ctx, 0.0, start).expect("lays out");
        for width in dragged(1.5) {
            moved.layout(&mut ctx, 0.0, width).expect("lays out");
            let mut fresh = set();
            fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
            assert_eq!(moved.size(), fresh.size(), "from {start} to {width}");
            assert_eq!(
                everything(&moved, &mut ctx, text.len()),
                everything(&fresh, &mut fresh_ctx, text.len()),
                "from {start} to {width}"
            );
        }
    }
}

/// Text whose lines all fit wraps, or is cut, where a fresh layout's does as its
/// box narrows, and is whole again where a fresh one is as it widens. The width of a line does not tell where: letters set closer
/// than they are wide reach past the end of the line they add up to, and an
/// ellipsis widens the line it ends.
#[test]
pub(crate) fn a_text_that_fits_moves_where_a_fresh_one_does() {
    let spaced = |text: &str, letters, words| {
        let style = TextStyle::new()
            .with_letter_spacing(letters)
            .with_word_spacing(words);
        painter(TextSpan::new(text).with_style(style))
    };
    let cases: [(&str, &dyn Fn() -> TextPainter); 4] = [
        ("a label", &|| spaced("We will", 0.0, 0.0)),
        ("tight letters", &|| spaced("We will", -4.0, 0.0)),
        ("tight words", &|| spaced("Hello i", 0.0, -20.0)),
        ("a cut line", &|| {
            painter(TextSpan::new("a long first line\nb"))
                .with_max_lines(Some(1))
                .with_overflow(TextOverflow::Ellipsis)
        }),
    ];
    for (name, set) in cases {
        for align in [TextAlign::Start, TextAlign::Center] {
            let set = || set().with_text_align(align);
            let text_len = set().text().expect("a text").to_plain_text().len();
            let fonts = fonts();
            let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
            let mut dragged = set();
            dragged.layout(&mut ctx, 0.0, WIDE).expect("lays out");
            let mut lines = Vec::new();
            let narrower = (0..300).map(|at| 160.0 - f64::from(at) * 0.5);
            for width in narrower.clone().chain(narrower.rev()) {
                let mut jumped = set();
                jumped.layout(&mut ctx, 0.0, WIDE).expect("lays out");
                let mut fresh = set();
                fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
                let fresh = everything(&fresh, &mut fresh_ctx, text_len);
                for moved in [&mut dragged, &mut jumped] {
                    moved.layout(&mut ctx, 0.0, width).expect("lays out");
                    assert_eq!(
                        everything(moved, &mut ctx, text_len),
                        fresh,
                        "{name}, {align:?}, at {width}"
                    );
                }
                lines.push((dragged.line_metrics().len(), dragged.size().width.to_bits()));
            }
            lines.dedup();
            assert!(lines.len() > 1, "{name}: a narrower width moves its lines");
        }
    }
}

/// Any text dragged through any widths lays out at each what a painter laid out
/// in that box alone does: words, zero-width and hanging spaces, every hard break,
/// combining marks, ideographs and right-to-left letters, in spans of one size or
/// several, spaced apart, close and back over each other, wrapped or not, whatever is
/// left out where the box is too small. One that nothing reads on
/// the way has the same size at each width, inks within what a measure of it says,
/// and is the same paragraph once it is read.
#[test]
pub(crate) fn any_text_dragged_lays_out_what_a_fresh_one_does() {
    let piece = select(vec![
        "n",
        "ill",
        "AV",
        "To.",
        "waffle",
        "a long word",
        "1,234.5",
        "(or)",
        " ",
        " ",
        "  ",
        "\t",
        "\u{a0}",
        "\u{3000}",
        "\u{200b}",
        "\u{ad}",
        "\n",
        "\r\n",
        "\u{b}",
        "\u{c}",
        "\u{2028}",
        "\u{2029}",
        "\r",
        "\u{85}",
        "-",
        "e\u{301}",
        " \u{301}",
        "\u{6f22}\u{5b57}",
        "\u{304b}\u{306a}\u{3002}",
        "\u{e01}\u{e25}\u{e49}\u{e27}\u{e22}",
        "\u{5e9}\u{5dc}",
        "\u{645}\u{631}\u{62d}\u{628}\u{627}",
    ]);
    let span = (
        vec(piece, 1..12),
        select(vec![10.0, 11.3, 15.4, 16.0, 32.0]),
        select(vec![0.0, -0.5, -3.0, -8.0, 2.0]),
        select(vec![0.0, 0.0, -10.0]),
    );
    let setting = (
        select(vec![
            TextAlign::Start,
            TextAlign::Center,
            TextAlign::End,
            TextAlign::Justify,
        ]),
        select(vec![TextDirection::Ltr, TextDirection::Rtl]),
        select(vec![None, None, Some(1), Some(2)]),
        select(vec![
            (TextOverflow::Visible, TextWrap::Wrap),
            (TextOverflow::Visible, TextWrap::Wrap),
            (TextOverflow::Visible, TextWrap::Balance),
            (TextOverflow::Ellipsis, TextWrap::Balance),
            (TextOverflow::Clip, TextWrap::NoWrap),
            (TextOverflow::Ellipsis, TextWrap::Wrap),
            (TextOverflow::Ellipsis, TextWrap::NoWrap),
            (TextOverflow::StartEllipsis, TextWrap::Wrap),
            (TextOverflow::StartEllipsis, TextWrap::NoWrap),
            (TextOverflow::MiddleEllipsis, TextWrap::Wrap),
            (TextOverflow::MiddleEllipsis, TextWrap::NoWrap),
        ]),
        select(vec![
            TextIndent::None,
            TextIndent::None,
            TextIndent::FirstLine(1.5),
            TextIndent::EachParagraph(0.7),
            TextIndent::Hanging(2.3),
        ]),
        // One size and the font's own spacing: lines that are added up.
        select(vec![None, None, Some(16.0), Some(15.4)]),
    );
    let drag = (
        // Wider or narrower by so much, or as wide as the text says it is.
        select(vec![
            Some(1.0),
            Some(-1.0),
            Some(0.25),
            Some(-0.25),
            Some(7.0),
            Some(-7.0),
            Some(60.0),
            Some(-60.0),
            None,
        ]),
        1..12_u32,
        any::<bool>(),
        // The height of the box, in tenths of a line of the least size.
        select(vec![
            None,
            None,
            Some(1),
            Some(8),
            Some(15),
            Some(20),
            Some(41),
        ]),
    );
    let start = (0.0..200.0_f64, any::<bool>());
    let case = (vec(span, 1..4), setting, start, vec(drag, 1..6));
    let config = ProptestConfig {
        cases: 200,
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    // The same cases in every run: a rare one is not another change's failure.
    let mut runner =
        TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let fonts = fonts();
    let measuring = std::cell::RefCell::new(MeasuringCanvas::new());
    let run = runner.run(&case, |(spans, setting, (start, kept), drags)| {
        let (align, direction, max_lines, (overflow, wrap), indent, plain) = setting;
        let text =
            spans
                .into_iter()
                .fold(TextSpan::new(""), |text, (pieces, size, letters, words)| {
                    let style = TextStyle::new().with_font_size(plain.unwrap_or(size));
                    let style = if plain.is_some() {
                        style
                    } else {
                        style.with_letter_spacing(letters).with_word_spacing(words)
                    };
                    text.with_child(TextSpan::new(pieces.concat()).with_style(style))
                });
        let set = || {
            painter(text.clone())
                .with_text_align(align)
                .with_text_direction(direction)
                .with_max_lines(max_lines)
                .with_overflow(overflow)
                .with_wrap(wrap)
                .with_indent(indent)
        };
        let text_len = text.to_plain_text().len();
        let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
        let (mut moved, mut unread, mut width, mut own) = (set(), set(), start, start);
        if kept {
            // The context keeps a paragraph it lays out twice, and lends it from then on.
            for _ in 0..2 {
                set().layout(&mut ctx, 0.0, start).expect("lays out");
            }
            for lent in [&mut moved, &mut unread] {
                lent.layout(&mut ctx, 0.0, start).expect("lays out");
            }
        }
        for (step, times, tight, height) in drags {
            for _ in 0..times {
                width = step.map_or(own, |step| f64::max(width + step, 0.0));
                let constraints = TextConstraints::of_width(if tight { width } else { 0.0 }, width)
                    .with_max_height(
                        height.map_or(f64::INFINITY, |tenths| f64::from(tenths) * 1.2),
                    );
                let lay_out = |text: &mut TextPainter, ctx: &mut TextContext| {
                    TextMeasurement::new(ctx, &TextSizing::fixed())
                        .layout(text, constraints)
                        .expect("lays out");
                };
                let mut fresh = set();
                lay_out(&mut fresh, &mut fresh_ctx);
                own = fresh.width();
                lay_out(&mut unread, &mut ctx);
                prop_assert_eq!(unread.size(), fresh.size(), "unread, at {}", width);
                lay_out(&mut moved, &mut ctx);
                prop_assert_eq!(
                    everything(&moved, &mut ctx, text_len),
                    everything(&fresh, &mut fresh_ctx, text_len),
                    "at {:?}",
                    constraints
                );
            }
            let measured = extent(&mut measuring.borrow_mut(), &unread);
            let drawn = painted(&unread).ink_bounds().expect("faces with bounds");
            prop_assert!(
                drawn == Rect::ZERO || measured.contains_rect(&drawn),
                "at {}: {:?} is measured and {:?} drawn",
                width,
                measured,
                drawn
            );
            prop_assert_eq!(
                everything(&unread, &mut ctx, text_len),
                everything(&moved, &mut ctx, text_len),
                "read at {}",
                width
            );
        }
        Ok(())
    });
    run.unwrap_or_else(|failure| panic!("{failure}"));
}

/// The box a measure of `painter` says it draws in.
pub(crate) fn extent(measuring: &mut MeasuringCanvas, painter: &TextPainter) -> Rect<f64> {
    painter.paint(measuring.canvas(), Offset::ZERO);
    measuring
        .take()
        .extent
        .and_then(DamageExtent::covering_rect)
        .unwrap_or(Rect::ZERO)
}

/// Where the lines of a text may end is read at the second width that moves them: Parley
/// breaks them at the first, so a text laid out twice and left there pays one breaking.
/// Paragraphs that share a shaping count its widths together.
#[test]
pub(crate) fn a_second_move_reads_where_the_lines_may_end() {
    let mut ctx = TextContext::new(&fonts());
    let mut texts = [(); 4].map(|()| painter(TextSpan::new(PROSE)));
    for text in &mut texts {
        text.layout(&mut ctx, 0.0, NARROW).expect("lays out");
    }
    let [first, _, kept, shared] = &mut texts;
    let mut asked = |text: &mut TextPainter, width| {
        let before = text_context_rebreaks(&ctx);
        text.layout(&mut ctx, 0.0, width).expect("lays out");
        text_context_rebreaks(&ctx) - before
    };
    assert_eq!(asked(first, WIDE), 1, "Parley breaks the first");
    assert_eq!(asked(first, 180.0), 0, "the second is added up");
    assert_eq!(
        asked(kept, 170.0),
        1,
        "a shaping the cache keeps, moved once"
    );
    assert_eq!(asked(shared, 160.0), 0, "and twice, by another paragraph");
}

/// A paragraph nothing reads is laid out at each new width without a place for its
/// lines: once a second move has read where they may end it allocates nothing, whether
/// its lines move or not, and what is measured of it lies within an em of what it
/// draws.
#[test]
pub(crate) fn a_paragraph_nobody_reads_is_laid_out_by_addition() {
    assert!(CountingAllocator::is_installed());
    let mut ctx = TextContext::new(&fonts());
    let mut measuring = MeasuringCanvas::new();
    for align in [TextAlign::Start, TextAlign::Center] {
        let mut unread = painter(TextSpan::new(PROSE)).with_text_align(align);
        unread.layout(&mut ctx, 0.0, WIDE).expect("lays out");
        for width in [NARROW, WIDE - 1.0] {
            unread.layout(&mut ctx, 0.0, width).expect("lays out");
            extent(&mut measuring, &unread);
        }
        let (rebreaks, shapings) = (text_context_rebreaks(&ctx), text_context_shapings(&ctx));
        let (spent, heights) = HeapCounts::during(|| {
            let mut heights = (0, 0.0);
            for width in dragged(1.0) {
                unread.layout(&mut ctx, 0.0, width).expect("lays out");
                extent(&mut measuring, &unread);
                let height = unread.height();
                heights = (heights.0 + u32::from(heights.1 != height), height);
            }
            heights.0
        });
        assert!(heights > 4, "{align:?}: the drag moves its lines");
        assert_eq!(spent.allocations, 0, "{align:?}");
        assert_eq!(
            (text_context_rebreaks(&ctx), text_context_shapings(&ctx)),
            (rebreaks, shapings),
            "{align:?}: Parley is not asked"
        );
        let measured = extent(&mut measuring, &unread);
        let drawn = painted(&unread).ink_bounds().expect("Roboto has bounds");
        assert!(measured.contains_rect(&drawn), "{measured:?}, {drawn:?}");
        let em = 16.0;
        assert!(
            drawn.expand(em).contains_rect(&measured),
            "{align:?}: {measured:?} is measured and {drawn:?} drawn"
        );
    }
}

/// A paragraph nothing read in a narrow box, back in one its text fits, has the lines it has
/// there: the layout it has is still the one of the wide box before it.
#[test]
pub(crate) fn a_paragraph_nobody_read_in_a_narrow_box_is_right_in_a_wide_one() {
    let fonts = fonts();
    let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
    for text in [PROSE, "Two lines\nthat a hard break ends"] {
        let set = || painter(TextSpan::new(text));
        let mut unread = set();
        // The first move is laid out, and the second is counted from what that one holds.
        for width in [60.0, 8_000.0, 60.0] {
            unread.layout(&mut ctx, 0.0, width).expect("lays out");
        }
        let narrow = unread.height();
        let mut fresh = set();
        for painted in [(&mut unread, &mut ctx), (&mut fresh, &mut fresh_ctx)] {
            painted.0.layout(painted.1, 0.0, 7_000.0).expect("lays out");
        }
        assert!(narrow > fresh.height(), "{text:?} wraps in the narrow box");
        assert_eq!(
            everything(&unread, &mut ctx, text.len()),
            everything(&fresh, &mut fresh_ctx, text.len()),
            "{text:?}"
        );
    }
}

/// A space that ends the text hangs past the width by as much of it as does
/// not fit, so the paragraph grows with the width while its line ends in one
/// place.
#[test]
pub(crate) fn a_space_at_the_end_is_measured_at_every_width() {
    let set = || painter(TextSpan::new("a label that ends in a space "));
    let fonts = fonts();
    let mut ctx = TextContext::new(&fonts);
    let mut fresh_ctx = keeping_nothing(&fonts);
    let mut moved = set();
    let mut sizes = Vec::new();
    for width in dragged(1.0) {
        moved.layout(&mut ctx, 0.0, width).expect("lays out");
        let mut fresh = set();
        fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
        assert_eq!(moved.size(), fresh.size(), "at {width}");
        let one_line = moved.line_metrics().len() == 1;
        sizes.extend(one_line.then(|| moved.width()));
    }
    sizes.dedup();
    assert!(
        sizes.len() > 3,
        "the space hangs by several widths: {sizes:?}"
    );
}

/// A width that moves no line of left-aligned text keeps what it was painted
/// as, the painter's own or one it shares with the rows of the same text: a
/// wider one always, a narrower one once a breaking found how far it can go.
/// Centred text is painted again in its new place.
#[test]
pub(crate) fn a_width_that_moves_no_line_keeps_the_painting() {
    let mut ctx = TextContext::new(&fonts());
    let mut rows: Vec<TextPainter> = (0..4).map(|_| painter(TextSpan::new("A label"))).collect();
    let mut lay_out = |row: &mut TextPainter, width: f64| {
        row.layout(&mut ctx, width, width).expect("lays out");
        painted(row)
    };
    let first: Vec<_> = rows.iter_mut().map(|row| lay_out(row, WIDE)).collect();
    assert!(!Arc::ptr_eq(&first[0], &first[3]), "the first is its own");
    assert!(
        Arc::ptr_eq(&first[2], &first[3]),
        "the later ones share one"
    );
    let mut kept_at = |widths: &[f64], painted: &[Arc<ShapedParagraph>]| {
        for &width in widths {
            for (row, painted) in rows.iter_mut().zip(painted) {
                assert!(Arc::ptr_eq(&lay_out(row, width), painted), "at {width}");
                assert_eq!(row.width(), width);
            }
        }
        rows.iter_mut()
            .map(|row| lay_out(row, WIDE - 1.0))
            .collect::<Vec<_>>()
    };
    let barely = first[0].size().width + 1.0;
    let narrower = kept_at(&[WIDE + 10.0, WIDE], &first);
    kept_at(&[NARROW, barely, WIDE + 10.0], &narrower);

    let mut centred = painter(TextSpan::new("A label")).with_text_align(TextAlign::Center);
    let first = lay_out(&mut centred, WIDE);
    let moved = lay_out(&mut centred, WIDE + 10.0);
    assert_eq!(
        moved.size().width,
        WIDE + 10.0,
        "centred text fills its box"
    );
    let x = |paragraph: &ShapedParagraph| {
        let run = paragraph.runs().next().expect("a run");
        run.glyphs()[0].x
    };
    assert!((x(&moved) - x(&first) - 5.0).abs() < 0.01, "half of 10 px");
}

/// The least width is part of what a paragraph was laid out at: one that moves no
/// line still moves its size, there and back, whichever width moved beside it.
#[test]
pub(crate) fn a_least_width_moves_the_size_where_no_line_moves() {
    let mut ctx = TextContext::new(&fonts());
    let mut label = painter(TextSpan::new("A label"));
    label.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    let own = label.width();
    let breakings = text_context_rebreaks(&ctx);
    for (least, most) in [
        (100.0, WIDE),
        (200.0, WIDE),
        (100.0, WIDE),
        (0.0, WIDE),
        (100.0, WIDE + 10.0),
        (0.0, WIDE + 10.0),
    ] {
        label.layout(&mut ctx, least, most).expect("lays out");
        assert_eq!(
            label.width(),
            f64::max(own, least),
            "from {least} to {most}"
        );
    }
    assert_eq!(text_context_rebreaks(&ctx), breakings, "no line was asked");
}

/// A measure that keeps nothing wraps where a layout does, and either refuses a
/// spacing no `f32` holds with an error.
#[test]
pub(crate) fn a_dry_measure_answers_as_a_layout_does() {
    let mut ctx = TextContext::new(&fonts());
    let sizing = TextSizing::fixed();
    let mut text = painter(TextSpan::new(PROSE));
    let mut heights = Vec::new();
    for width in [NARROW, 180.0, WIDE] {
        let dry = TextMeasurement::new(&mut ctx, &sizing)
            .dry_size(&text, TextConstraints::of_width(0.0, width))
            .expect("measures");
        text.layout(&mut ctx, 0.0, width).expect("lays out");
        assert_eq!(dry, text.size(), "at {width}");
        heights.push(text.height());
    }
    heights.dedup();
    assert_eq!(heights.len(), 3, "each width wraps elsewhere: {heights:?}");

    let spaced = TextStyle::new().with_letter_spacing(f64::MAX);
    let mut refused = painter(TextSpan::styled("A label", spaced));
    let dry = TextMeasurement::new(&mut ctx, &sizing)
        .dry_size(&refused, TextConstraints::of_width(0.0, WIDE));
    let laid_out = refused.layout(&mut ctx, 0.0, WIDE);
    for refusal in [dry.map(drop), laid_out] {
        assert!(
            matches!(
                refusal,
                Err(TextMeasurementError::Layout(
                    TextLayoutError::InvalidSpacing { .. }
                ))
            ),
            "{refusal:?}"
        );
    }
}

/// A line past the limit is not painted, so it widens neither the paragraph
/// nor what it is painted as.
#[test]
pub(crate) fn a_line_past_the_limit_widens_nothing() {
    let mut ctx = TextContext::new(&fonts());
    let mut short = painter(TextSpan::new("short"));
    let mut cut = painter(TextSpan::new("short\na line that is longer")).with_max_lines(Some(1));
    for painter in [&mut short, &mut cut] {
        painter.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    }
    assert_eq!(cut.size(), short.size());
    assert_eq!(painted(&cut).size(), painted(&short).size());
}

/// A recolour kept on the layout is kept when the layout is broken again:
/// the new lines paint the new colours.
#[test]
pub(crate) fn a_recoloured_layout_broken_again_paints_its_new_colours() {
    let green = TextStyle::new().with_color(Color::rgb(0, 160, 0));
    let recoloured = || {
        TextSpan::new("Rich text ")
            .with_style(TextStyle::new().with_color(Color::rgb(0, 0, 200)))
            .with_child(
                TextSpan::new("with a bold run that wraps ")
                    .with_style(green.clone().with_font_size(22.0)),
            )
            .with_child(TextSpan::new(
                "and a plain tail.\nThen a new line\r\nafter a CRLF.",
            ))
    };
    let text_len = rich().to_plain_text().len();
    let fonts = fonts();
    let mut ctx = TextContext::new(&fonts);
    let mut moved = painter(rich());
    moved.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    moved.set_text(Some(recoloured().into()));
    moved.layout(&mut ctx, 0.0, NARROW).expect("lays out");
    let mut fresh_ctx = keeping_nothing(&fonts);
    let mut fresh = painter(recoloured());
    fresh.layout(&mut fresh_ctx, 0.0, NARROW).expect("lays out");
    let colors = |painter: &TextPainter| {
        painted(painter)
            .runs()
            .map(|run| {
                (
                    run.fill().and_then(flui_painting::GlyphFill::color),
                    run.glyphs().len(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(colors(&moved), colors(&fresh));
    assert_eq!(
        format!("{:?}", moved.line_metrics()),
        format!("{:?}", fresh.line_metrics())
    );
    assert_eq!(
        format!("{:?}", moved.boxes_for_selection(0, text_len)),
        format!("{:?}", fresh.boxes_for_selection(0, text_len))
    );
}

/// A width that moves nothing asks the heap for nothing: the text, its styles
/// and its decorations stand as they were prepared. A wrapped text knows such
/// widths once a drag broke it.
#[test]
pub(crate) fn a_width_that_moves_no_line_asks_the_heap_for_nothing() {
    assert!(CountingAllocator::is_installed());
    let shadowed =
        TextStyle::new().with_shadow(Shadow::new(Color::BLACK, Offset::new(1.0, 1.0), 2.0));
    for (name, text) in [
        ("plain", TextSpan::new("A label")),
        ("rich", rich()),
        ("shadowed", TextSpan::styled("A label", shadowed)),
    ] {
        let mut ctx = TextContext::new(&fonts());
        let mut painter = painter(text).with_text_scale_factor(1.25);
        painter.layout(&mut ctx, 0.0, 2_000.0).expect("lays out");
        let size = painter.size();
        let (spent, ()) = HeapCounts::during(|| {
            for step in 1..20 {
                let width = 2_000.0 + f64::from(step);
                painter.layout(&mut ctx, 0.0, width).expect("lays out");
            }
        });
        assert_eq!((spent.allocations, spent.reallocations), (0, 0), "{name}");
        assert_eq!(painter.size(), size, "{name}");
    }

    let mut ctx = TextContext::new(&fonts());
    let mut dragged = painter(TextSpan::new(PROSE));
    for width in [WIDE, WIDE + 0.25] {
        dragged.layout(&mut ctx, 0.0, width).expect("lays out");
    }
    let lines = dragged.line_metrics().len();
    assert!(lines > 1, "the text wraps");
    let (spent, ()) = HeapCounts::during(|| {
        dragged.layout(&mut ctx, 0.0, WIDE + 0.5).expect("lays out");
    });
    assert_eq!((spent.allocations, spent.reallocations), (0, 0), "wrapped");
}

/// A paragraph collects its glyphs when it is first drawn and once: laying it
/// out again unseen, or recolouring it, builds nothing to draw.
#[test]
pub(crate) fn a_paragraph_collects_its_glyphs_when_it_is_drawn() {
    assert!(CountingAllocator::is_installed());
    let mut ctx = TextContext::new(&fonts());
    let mut unseen = painter(TextSpan::new(PROSE));
    unseen.layout(&mut ctx, 0.0, WIDE).expect("lays out");
    let draw = |painter: &TextPainter| HeapCounts::during(|| painted(painter)).0.allocations;
    let (first, again) = (draw(&unseen), draw(&unseen));
    assert!(
        first > again,
        "the first drawing builds the paragraph: {first} blocks, then {again}"
    );

    // The lines move, then a span takes another colour: each time the painting is
    // another, and the next drawing is what builds it.
    let tail = |color: Color| {
        TextSpan::new("root ")
            .with_child(TextSpan::styled(PROSE, TextStyle::new().with_color(color)))
    };
    let mut unseen = painter(tail(Color::BLUE));
    let layout = |painter: &mut TextPainter, ctx: &mut TextContext, width: f64| {
        painter.layout(ctx, 0.0, width).expect("lays out");
    };
    layout(&mut unseen, &mut ctx, WIDE);
    let first = draw(&unseen);
    let kept = draw(&unseen);
    layout(&mut unseen, &mut ctx, NARROW);
    let rebroken = draw(&unseen);
    unseen.set_text(Some(tail(Color::RED).into()));
    let recoloured = draw(&unseen);
    for (name, drawn) in [("broken again", rebroken), ("recoloured", recoloured)] {
        assert!(
            drawn > kept,
            "{name}: the drawing builds the paragraph: {drawn} blocks, {first} at first, \
             {kept} when nothing changed"
        );
    }
}

/// A recolour between a layout and its first drawing is drawn, over the root
/// colour the text has by then.
#[test]
pub(crate) fn a_recolour_before_the_first_drawing_is_drawn() {
    let colored = |root: Color, tail: Color| {
        TextSpan::styled("root ", TextStyle::new().with_color(root)).with_child(TextSpan::styled(
            "tail",
            TextStyle::new().with_color(tail).with_font_size(22.0),
        ))
    };
    let runs = |painter: &TextPainter| {
        painted(painter)
            .runs()
            .map(|run| run.fill().and_then(flui_painting::GlyphFill::color))
            .collect::<Vec<_>>()
    };
    let (red, blue) = (Color::RED, Color::BLUE);
    let mut ctx = TextContext::new(&fonts());
    for (name, (root, tail)) in [
        ("the root's", (blue, blue)),
        ("the tail's", (red, red)),
        ("both, swapped", (blue, red)),
    ] {
        let mut painter = painter(colored(red, blue));
        painter.layout(&mut ctx, 0.0, WIDE).expect("lays out");
        painter.set_text(Some(colored(root, tail).into()));
        let tail = (tail != root).then_some(tail);
        assert_eq!(runs(&painter), [None, tail], "{name} colour changed");
    }
    let mut unseen = painter(colored(red, red));
    let owed = unseen.set_text(Some(colored(blue, blue).into()));
    assert_eq!(owed, Invalidation::Paint, "a colour owes no layout");
}

/// Roboto under the family name `Rebato`, whose Latin letters are glyphs past
/// the 65 535 a font may hold: what a damaged or hostile `cmap` names.
fn face_with_glyphs_past_u16() -> Vec<u8> {
    let mut face = flui_painting::fonts::ROBOTO_REGULAR.to_vec();
    let u16_at = |face: &[u8], at: usize| usize::from(u16::from_be_bytes([face[at], face[at + 1]]));
    let u32_at = |face: &[u8], at: usize| {
        u32::from_be_bytes([face[at], face[at + 1], face[at + 2], face[at + 3]])
    };
    let offset = |face: &[u8], at: usize| usize::try_from(u32_at(face, at)).expect("a file offset");
    let cmap = (0..u16_at(&face, 4))
        .map(|table| 12 + 16 * table)
        .find(|&record| &face[record..record + 4] == b"cmap")
        .map(|record| offset(&face, record + 8))
        .expect("Roboto maps its characters");
    let mut moved = false;
    for encoding in 0..u16_at(&face, cmap + 2) {
        let subtable = cmap + offset(&face, cmap + 4 + 8 * encoding + 4);
        // Segmented coverage: groups of a first and last character and the
        // first one's glyph.
        if u16_at(&face, subtable) != 12 {
            continue;
        }
        for group in 0..offset(&face, subtable + 12) {
            let group = subtable + 16 + 12 * group;
            let (first, last) = (u32_at(&face, group), u32_at(&face, group + 4));
            let glyph = u32_at(&face, group + 8);
            if (first..=last).contains(&u32::from('A')) && glyph < 0x1_0000 {
                face[group + 8..group + 12].copy_from_slice(&(glyph + 0x1_0000).to_be_bytes());
                moved = true;
            }
        }
    }
    assert!(moved, "a segmented coverage table maps `A`");
    let utf16 = |name: &str| {
        name.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<u8>>()
    };
    let (own, other) = (utf16("Roboto"), utf16("Rebato"));
    let mut at = 0;
    while let Some(found) = face[at..].windows(own.len()).position(|bytes| bytes == own) {
        at += found;
        face[at..at + own.len()].copy_from_slice(&other);
    }
    face
}

thread_local! {
    /// The text [`PaintsWhatItHearsOf`] paints when an event reaches it.
    static HEARD_OF: std::cell::RefCell<Option<std::rc::Rc<TextPainter>>> =
        const { std::cell::RefCell::new(None) };
}

/// Paints [`HEARD_OF`]'s text once, at the first event, as a log view that shows its own
/// label would.
struct PaintsWhatItHearsOf;

impl tracing::Subscriber for PaintsWhatItHearsOf {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, _event: &tracing::Event<'_>) {
        let heard_of = HEARD_OF.with(|cell| cell.borrow_mut().take());
        if let Some(painter) = heard_of {
            painted(&painter);
        }
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// A drawing that reports a glyph no font can hold does so with nothing held: the
/// subscriber may draw the same text, shadow and all.
///
/// Fails by hanging: a `OnceLock` entered from its own closure never returns.
#[test]
pub(crate) fn a_subscriber_may_draw_the_text_whose_drawing_it_hears_of() {
    let fonts = fonts();
    fonts
        .register_font(face_with_glyphs_past_u16())
        .expect("the face loads");
    let plain = TextStyle::new().with_font_family("Rebato");
    let shadowed = plain
        .clone()
        .with_shadow(Shadow::new(Color::BLACK, Offset::new(1.0, 1.0), 2.0));
    for (name, style) in [("plain", plain), ("shadowed", shadowed)] {
        let mut ctx = TextContext::new(&fonts);
        let mut text = painter(TextSpan::styled("A label", style));
        text.layout(&mut ctx, 0.0, WIDE).expect("lays out");
        let text = std::rc::Rc::new(text);
        HEARD_OF.with(|cell| *cell.borrow_mut() = Some(std::rc::Rc::clone(&text)));
        let paragraph = tracing::subscriber::with_default(PaintsWhatItHearsOf, || {
            // Interest cached by an earlier dispatcher would hide this one.
            tracing::callsite::rebuild_interest_cache();
            painted(&text)
        });
        assert!(
            HEARD_OF.with(|cell| cell.borrow().is_none()),
            "{name}: the drawing reported a glyph"
        );
        let glyphs: usize = paragraph.runs().map(|run| run.glyphs().len()).sum();
        assert_eq!(glyphs, 0, "{name}: no face holds such a glyph");
        assert_eq!(
            paragraph.ink_bounds(),
            Some(Rect::ZERO),
            "{name}: a paragraph that draws nothing inks nothing"
        );
        // Of a shadow a measure does not learn that no glyph casts it.
        if name == "plain" {
            let mut measuring = MeasuringCanvas::new();
            text.paint(measuring.canvas(), Offset::ZERO);
            let drawn = flui_painting::testing::record(|canvas| text.paint(canvas, Offset::ZERO));
            assert_eq!(
                measuring.take().extent,
                drawn.damage_extent(),
                "{name}: a measure learns what the drawing reaches"
            );
        }
    }
}

/// Holds that `measured` has room for `drawn` and is no more than an ellipsis wide past it on
/// any side; where one of them says no box, both say the same.
fn assert_holds_closely(measured: Option<DamageExtent>, drawn: Option<DamageExtent>, at: &str) {
    let (Some(DamageExtent::Bounded(rect)), Some(DamageExtent::Bounded(ink))) = (measured, drawn)
    else {
        return assert_eq!(measured, drawn, "{at}");
    };
    assert!(
        rect.contains_rect(&ink) && ink.expand(16.0).contains_rect(&rect),
        "{at}: {rect:?} is measured and {ink:?} drawn"
    );
}

/// A canvas that measures learns of a drawn text the extent its drawing has. Of one with lines or
/// a background beside its glyphs it learns a box that holds that extent. Of one an ellipsis
/// may cut it learns a box that holds it and is an ellipsis wider at most, and it counts the
/// draws and answers the box it does, in every setting a layout depends on and wherever the
/// text is drawn, and collects no glyph for it: not of the text, and not of the shadow it casts.
#[test]
pub(crate) fn a_measuring_canvas_learns_the_extent_a_drawing_has() {
    assert!(CountingAllocator::is_installed());
    let shadow = |blur: f64| Shadow::new(Color::BLACK, Offset::new(4.0, 40.0), blur);
    let styled = |style: TextStyle| painter(TextSpan::styled(PROSE, style));
    let mut painters = cases()
        .into_iter()
        .map(|(name, painter, _)| (name, painter))
        .collect::<Vec<_>>();
    painters.extend(
        edge_cases()
            .into_iter()
            .map(|(name, text)| (name, painter(text))),
    );
    painters.extend([
        ("no text", painter(TextSpan::new(""))),
        (
            "of a weight and a slant its face is given",
            styled(
                TextStyle::new()
                    .with_font_weight(FontWeight::W900)
                    .with_font_style(FontStyle::Italic),
            ),
        ),
        (
            "shadowed",
            styled(TextStyle::new().with_shadow(shadow(6.0))),
        ),
        (
            "sharp shadow",
            styled(TextStyle::new().with_shadow(shadow(0.0))),
        ),
        (
            "underlined",
            styled(TextStyle::new().with_decoration(TextDecoration::UNDERLINE)),
        ),
        (
            "highlighted",
            styled(TextStyle::new().with_background_color(Color::GREEN)),
        ),
    ]);
    type Placed = fn(&mut Canvas);
    let placements: [(&str, Offset<f64>, Placed); 5] = [
        ("at the origin", Offset::ZERO, |_| {}),
        ("moved and clipped", Offset::new(-30.5, 12.25), |canvas| {
            canvas.clip_rect(Rect::from_ltrb(0.0, 0.0, 20.0, 20.0));
        }),
        ("turned", Offset::new(3.0, 4.0), |canvas| {
            canvas.translate(50.0, 60.0);
            canvas.rotate(0.7);
        }),
        ("under a map that is not finite", Offset::ZERO, |canvas| {
            canvas.scale(f64::NAN, 1.0);
        }),
        (
            "at no finite place",
            Offset::new(f64::INFINITY, 0.0),
            |_| {},
        ),
    ];
    let fonts = fonts();
    let mut ctx = TextContext::new(&fonts);
    let mut measuring = MeasuringCanvas::new();
    for (name, mut painter) in painters {
        for width in [WIDE, NARROW] {
            painter.layout(&mut ctx, 0.0, width).expect("lays out");
            for (place, offset, placed) in placements {
                let mut measure = || {
                    placed(measuring.canvas());
                    painter.paint(measuring.canvas(), offset);
                    let asked = (measuring.canvas().len(), measuring.canvas().bounds());
                    (measuring.take().extent, asked)
                };
                let measured = measure();
                let (spent, again) = HeapCounts::during(measure);
                assert_eq!(again, measured, "{name} {place}");
                assert_eq!(spent.allocations, 0, "{name} {place} measured again");
                let mut drawing = Canvas::new();
                placed(&mut drawing);
                painter.paint(&mut drawing, offset);
                let drawn = drawing.finish();
                let drawn = (drawn.damage_extent(), (drawn.len(), drawn.bounds()));
                let at = format!("{name} at a width of {width}, {place}");
                let beside = width == NARROW && matches!(name, "underlined" | "highlighted");
                if beside {
                    assert_holds_closely(measured.0, drawn.0, &at);
                } else if painter.overflow().is_ellipsis() {
                    assert_eq!(measured.1, drawn.1, "{at}");
                    assert_holds_closely(measured.0, drawn.0, &at);
                } else {
                    assert_eq!(measured, drawn, "{at}");
                }
            }
        }
    }
}

/// A measure leaves the glyphs of a text and of its shadows for a drawing to collect: the
/// first drawing after it builds as much as the first drawing of a text nothing measured.
/// Of a shadow only some spans cast it holds the drawn extent, which it learns no glyph to
/// tell apart.
#[test]
pub(crate) fn a_measure_collects_no_glyph() {
    assert!(CountingAllocator::is_installed());
    let shadowed =
        || TextStyle::new().with_shadow(Shadow::new(Color::BLACK, Offset::new(4.0, 40.0), 6.0));
    let fonts = fonts();
    let mut ctx = TextContext::new(&fonts);
    let mut measuring = MeasuringCanvas::new();
    let draw = |painter: &TextPainter| {
        HeapCounts::during(|| {
            let mut canvas = Canvas::new();
            painter.paint(&mut canvas, Offset::ZERO);
            canvas.finish().damage_extent()
        })
    };
    for (name, text) in [
        ("plain", TextSpan::new(PROSE)),
        ("shadowed", TextSpan::styled(PROSE, shadowed())),
        (
            "one word shadowed",
            TextSpan::new("root ")
                .with_child(TextSpan::styled("word", shadowed()))
                .with_child(TextSpan::new(PROSE)),
        ),
    ] {
        let mut unmeasured = painter(text.clone());
        let mut measured = painter(text);
        for painter in [&mut unmeasured, &mut measured] {
            painter.layout(&mut ctx, 0.0, NARROW).expect("lays out");
        }
        measured.paint(measuring.canvas(), Offset::ZERO);
        let Some(DamageExtent::Bounded(rect)) = measuring.take().extent else {
            panic!("{name}: a face with bounds bounds its text");
        };
        let (first, _) = draw(&unmeasured);
        let (after, extent) = draw(&measured);
        assert_eq!(after.allocations, first.allocations, "{name}");
        assert!(
            draw(&measured).0.allocations < first.allocations,
            "{name}: premise: the first drawing builds what later ones share"
        );
        let Some(DamageExtent::Bounded(ink)) = extent else {
            panic!("{name}: a face with bounds bounds its text");
        };
        let (reach, drawn) = (rect, ink);
        assert_eq!(
            reach.union(&drawn),
            reach,
            "{name}: {reach:?} holds {drawn:?}"
        );
    }
}

/// A line may end between two pieces of a word by its sum where the piece past the next one keeps
/// its width as well: a face that sets a letter by the two before it changes it from there. Of one
/// that does not Parley is asked.
#[test]
pub(crate) fn an_end_two_pieces_from_a_kerned_letter_is_asked_of_parley() {
    let breakings = |tail: &str| {
        let first = "nnnnnnnnnnnnnnnn\u{200b}";
        let mut ctx = TextContext::new(&fonts());
        let mut painter = painter(TextSpan::new(format!("{first}mmmmmm\u{200b}{tail}")));
        let mut lay_out = |width| {
            painter.layout(&mut ctx, 0.0, width).expect("lays out");
            let lines = painter.line_metrics();
            (lines[0].end_index, lines.len(), text_context_rebreaks(&ctx))
        };
        let width = (1..400_u32)
            .rev()
            .map(f64::from)
            .find(|&width| lay_out(width).0 == first.len())
            .expect("premise: a width ends a line after the first piece");
        let (_, whole, before) = lay_out(f64::INFINITY);
        let (end, lines, after) = lay_out(width);
        assert_eq!((whole, end, lines), (1, first.len(), 2), "premise");
        after - before
    };
    assert_eq!(breakings("n\u{200b}n"), 0, "each stands alone");
    assert!(
        breakings("T\u{200b}o") > 0,
        "the `T` is wider without the `o`"
    );
}

/// The fill of a text that is placed by its own lines is read by each measure: they are placed in the
/// layout of the text, and no measure copies it to read them.
#[test]
pub(crate) fn a_measure_of_a_gradient_copies_no_layout() {
    assert!(CountingAllocator::is_installed());
    let fonts = fonts();
    let mut ctx = TextContext::new(&fonts);
    let mut measuring = MeasuringCanvas::new();
    let link = TextStyle::new().with_decoration(TextDecoration::UNDERLINE);
    let text = TextSpan::new("ends hard after a space \n")
        .with_style(TextStyle::new().with_fill(red_to_blue()))
        .with_child(TextSpan::styled("a link ", link))
        .with_child(TextSpan::new(PROSE.repeat(8)));
    let mut painter = painter(text);
    let mut spent = Vec::new();
    for step in 0..20_u32 {
        let width = f64::from(step).mul_add(-7.0, 260.0);
        painter.layout(&mut ctx, 0.0, width).expect("lays out");
        let (heap, _) = HeapCounts::during(|| {
            painter.paint(measuring.canvas(), Offset::ZERO);
            measuring.take()
        });
        spent.push(heap.allocated_bytes);
    }
    let first = spent[0];
    assert!(spent.iter().all(|&bytes| bytes <= first), "{spent:?}");
}

fn red_to_blue() -> TextFill {
    let gradient = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    TextFill::from(Gradient::from(gradient))
}

/// Where the lines of a text are counted, a measure says a box its backgrounds and decorations
/// are drawn in and places none of them: a page of links out of view goes from width to width as
/// plain text does. The box holds what a drawing reaches, in every style of a line and beside an
/// ellipsis, and is not far from it.
#[test]
pub(crate) fn a_measure_places_no_line_for_what_is_beside_its_glyphs() {
    assert!(CountingAllocator::is_installed());
    let underlined = |style, thickness| {
        let lines = TextDecorationLines::UNDERLINE
            .union(TextDecorationLines::OVERLINE)
            .union(TextDecorationLines::LINE_THROUGH);
        TextDecoration::new(lines)
            .with_style(style)
            .with_thickness(DecorationThickness::try_new(thickness).expect("a thickness"))
    };
    let link = |style: TextStyle| {
        TextSpan::new("root ")
            .with_child(TextSpan::styled("a link of a few words ", style))
            .with_child(TextSpan::new(PROSE))
    };
    let highlight = TextStyle::new().with_background_color(Color::GREEN);
    let mut texts = vec![
        (
            "link of a gradient".to_owned(),
            1.0,
            link(
                TextStyle::new()
                    .with_decoration(TextDecoration::UNDERLINE)
                    .with_fill(red_to_blue()),
            ),
        ),
        ("highlight".to_owned(), 1.0, link(highlight.clone())),
        (
            "all highlighted".to_owned(),
            1.0,
            TextSpan::styled(PROSE, highlight),
        ),
        (
            "link".to_owned(),
            1.0,
            link(TextStyle::new().with_decoration(TextDecoration::UNDERLINE)),
        ),
    ];
    for style in [
        TextDecorationStyle::Solid,
        TextDecorationStyle::Double,
        TextDecorationStyle::Dotted,
        TextDecorationStyle::Dashed,
        TextDecorationStyle::Wavy,
    ] {
        for thickness in [0.5, 1.0, 4.0] {
            let of = TextStyle::new().with_decoration(underlined(style, thickness));
            texts.push((format!("{style:?} {thickness}"), thickness, link(of)));
        }
    }
    let fonts = fonts();
    let mut measuring = MeasuringCanvas::new();
    for (name, thickness, text) in texts {
        for (align, overflow, max_lines) in [
            (TextAlign::Start, TextOverflow::Visible, None),
            (TextAlign::Center, TextOverflow::Visible, None),
            (TextAlign::Right, TextOverflow::Ellipsis, Some(2)),
        ] {
            let mut ctx = TextContext::new(&fonts);
            let set = || {
                painter(text.clone())
                    .with_text_align(align)
                    .with_overflow(overflow)
                    .with_max_lines(max_lines)
            };
            let mut painter = set();
            let mut allocated = 0;
            for step in 0..40_u32 {
                let width = f64::from(step).mul_add(-3.0, 260.0);
                painter.layout(&mut ctx, 0.0, width).expect("lays out");
                let (spent, measured) = HeapCounts::during(|| {
                    painter.paint(measuring.canvas(), Offset::new(5.0, 7.0));
                    measuring.take()
                });
                allocated += if step > 1 { spent.allocations } else { 0 };
                let mut fresh = set();
                let mut canvas = Canvas::new();
                fresh.layout(&mut ctx, 0.0, width).expect("lays out");
                fresh.paint(&mut canvas, Offset::new(5.0, 7.0));
                let at = format!("{name}, {align:?}, {overflow:?}, at {width}");
                let drawn = canvas.finish().damage_extent();
                let (Some(DamageExtent::Bounded(measured)), Some(DamageExtent::Bounded(drawn))) =
                    (measured.extent, drawn)
                else {
                    panic!("{at}: a face with bounds bounds its text");
                };
                assert!(
                    measured.contains_rect(&drawn)
                        && drawn
                            .expand(16.0 + 8.0 * thickness)
                            .contains_rect(&measured),
                    "{at}: {measured:?} is measured and {drawn:?} drawn"
                );
            }
            assert_eq!(allocated, 0, "{name}, {align:?}, {overflow:?}");
        }
    }
}

/// A text taken from box to box, as `any_text_dragged_lays_out_what_a_fresh_one_does` takes one.
struct RewrapCase {
    /// What the last box shows that a box before it did not, or that is easy to measure wrong.
    what: &'static str,
    /// Each piece with its size and how far apart its letters and words stand.
    spans: &'static [(&'static str, f64, f64, f64)],
    align: TextAlign,
    direction: TextDirection,
    shown: (TextOverflow, TextWrap),
    indent: TextIndent,
    /// The width and the greatest height of each box.
    boxes: &'static [(f64, f64)],
}

const ANY_HEIGHT: f64 = f64::INFINITY;

/// Each case that `any_text_dragged_lays_out_what_a_fresh_one_does` found only among tens of
/// thousands: in the last box the text has the size, the lines and the glyphs a fresh one has there,
/// and is drawn within what a measure of it says.
#[test]
pub(crate) fn a_text_taken_to_another_box_is_what_a_fresh_one_is() {
    use TextAlign::{Justify, Start};
    use TextDirection::{Ltr, Rtl};
    use TextOverflow::{Ellipsis, StartEllipsis, Visible};
    use TextWrap::{Balance, NoWrap, Wrap};
    let cases = [
        RewrapCase {
            what: "a line of two fonts, the last its box may have and then not",
            spans: &[("illTo. \u{304b}\u{306a}\u{3002}", 15.4, 0.0, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Wrap),
            indent: TextIndent::None,
            boxes: &[(169.245, 1.2), (169.245, 49.2)],
        },
        RewrapCase {
            what: "a space that hangs past the left end of its line",
            spans: &[(" ", 10.0, 0.0, 0.0)],
            align: Start,
            direction: Rtl,
            shown: (Ellipsis, Balance),
            indent: TextIndent::None,
            boxes: &[(0.0, ANY_HEIGHT)],
        },
        RewrapCase {
            what: "a mark whose letter is spaced closer than it is wide",
            spans: &[(" \u{301}", 10.0, -0.5, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Balance),
            indent: TextIndent::None,
            boxes: &[(1.0, ANY_HEIGHT), (2.0, ANY_HEIGHT)],
        },
        RewrapCase {
            what: "an indented line that ends at the right",
            spans: &[(" ", 15.4, 0.0, 0.0)],
            align: Start,
            direction: Rtl,
            shown: (Ellipsis, Wrap),
            indent: TextIndent::FirstLine(1.5),
            boxes: &[(60.0, 1.2), (60.25, ANY_HEIGHT)],
        },
        RewrapCase {
            what: "letters that run back into the box they left",
            spans: &[("\u{6f22}\u{5b57}", 10.0, -8.0, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Wrap),
            indent: TextIndent::FirstLine(1.5),
            boxes: &[(0.0, 1.2), (0.0, 24.0)],
        },
        RewrapCase {
            what: "letters set far back over each other",
            spans: &[("  -1,234.5n\u{3000}", 11.3, -8.0, -10.0)],
            align: Start,
            direction: Rtl,
            shown: (Ellipsis, Balance),
            indent: TextIndent::Hanging(2.3),
            boxes: &[(0.0, ANY_HEIGHT)],
        },
        RewrapCase {
            what: "a ligature in the last line of a lower box",
            spans: &[("(or)(or)waffle", 15.4, 0.0, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Balance),
            indent: TextIndent::None,
            boxes: &[(60.0, 49.2), (120.0, 49.2), (120.25, 24.0)],
        },
        RewrapCase {
            what: "marks that move the pen themselves",
            spans: &[(
                "e\u{301}(or)\u{85}waffleAV\u{304b}\u{306a}\u{3002}\u{e01}\u{e25}\u{e49}\u{e27}\u{e22}",
                15.4,
                0.0,
                0.0,
            )],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Balance),
            indent: TextIndent::None,
            boxes: &[
                (60.0, ANY_HEIGHT),
                (120.0, ANY_HEIGHT),
                (180.0, ANY_HEIGHT),
                (240.0, ANY_HEIGHT),
                (241.0, 24.0),
            ],
        },
        RewrapCase {
            what: "a mark an edge had parted from its space",
            spans: &[
                (" \u{301}\u{5e9}\u{5dc}", 10.0, 0.0, 0.0),
                ("ill", 15.4, 2.0, 0.0),
            ],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Wrap),
            indent: TextIndent::None,
            boxes: &[(1.0, ANY_HEIGHT), (61.0, ANY_HEIGHT)],
        },
        RewrapCase {
            what: "a space that runs back into the box its word left",
            spans: &[(
                "(or)\u{b}\t\ta long word\u{e01}\u{e25}\u{e49}\u{e27}\u{e22}  ",
                10.0,
                2.0,
                -10.0,
            )],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, NoWrap),
            indent: TextIndent::None,
            boxes: &[
                (173.576_640_984_187_72, ANY_HEIGHT),
                (113.576_640_984_187_72, ANY_HEIGHT),
            ],
        },
        RewrapCase {
            what: "a space no longer kerned to the word after it",
            spans: &[("\nAV\u{b}To.wafflewaffleill To.", 10.0, 0.0, 0.0)],
            align: Start,
            direction: Rtl,
            shown: (Visible, Wrap),
            indent: TextIndent::None,
            boxes: &[
                (98.138_772_914_163_62, ANY_HEIGHT),
                (99.138_772_914_163_62, ANY_HEIGHT),
                (100.138_772_914_163_62, ANY_HEIGHT),
            ],
        },
        RewrapCase {
            what: "a letter wider than the last line its box may have",
            spans: &[("n", 16.0, 0.0, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (StartEllipsis, Wrap),
            indent: TextIndent::None,
            boxes: &[(0.0, ANY_HEIGHT), (0.0, 24.0)],
        },
        RewrapCase {
            what: "letters that run back into a wider and higher box",
            spans: &[("\u{304b}\u{306a}\u{3002}", 10.0, -8.0, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Wrap),
            indent: TextIndent::EachParagraph(0.7),
            boxes: &[(0.0, 1.2), (1.0, 24.0)],
        },
        RewrapCase {
            what: "a hard break past the last line its box may have",
            spans: &[("a long word\n", 16.0, 0.0, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Wrap),
            indent: TextIndent::None,
            boxes: &[(400.0, 24.0), (300.0, 24.0), (200.0, 24.0), (150.0, 24.0)],
        },
        RewrapCase {
            what: "a stretched line above the one that is cut",
            spans: &[("a long word", 16.0, 0.0, 0.0)],
            align: Justify,
            direction: Ltr,
            shown: (Ellipsis, Balance),
            indent: TextIndent::None,
            boxes: &[(64.552_750_134_669, ANY_HEIGHT), (65.552_750_134_669, 49.2)],
        },
        RewrapCase {
            what: "lines wider than their box, which round as they are placed",
            spans: &[("\u{b}AVnna long wordn1,234.5\r\n", 15.4, 0.0, 0.0)],
            align: Start,
            direction: Ltr,
            shown: (StartEllipsis, Wrap),
            indent: TextIndent::Hanging(2.3),
            boxes: &[(0.0, 49.2)],
        },
        RewrapCase {
            what: "a mark on a space that words set far back",
            spans: &[("n \u{301}", 11.3, 0.0, -10.0)],
            align: Start,
            direction: Ltr,
            shown: (Ellipsis, Wrap),
            indent: TextIndent::None,
            boxes: &[(1.0, ANY_HEIGHT)],
        },
        RewrapCase {
            what: "a last line that is not stretched",
            spans: &[(
                "\u{e01}\u{e25}\u{e49}\u{e27}\u{e22}\u{6f22}\u{5b57}",
                15.4,
                0.0,
                0.0,
            )],
            align: Justify,
            direction: Ltr,
            shown: (Ellipsis, Balance),
            indent: TextIndent::None,
            boxes: &[(95.393_406_423_767_35, 1.2), (95.643_406_423_767_35, 49.2)],
        },
    ];
    let fonts = fonts();
    let mut fresh_ctx = keeping_nothing(&fonts);
    let mut measuring = MeasuringCanvas::new();
    let mut failed = Vec::new();
    for case in &cases {
        let mut text = TextSpan::new("");
        for &(piece, size, letters, words) in case.spans {
            let mut style = TextStyle::new().with_font_size(size);
            if (letters, words) != (0.0, 0.0) {
                style = style.with_letter_spacing(letters).with_word_spacing(words);
            }
            text = text.with_child(TextSpan::new(piece).with_style(style));
        }
        let text_len = text.to_plain_text().len();
        let set = || {
            painter(text.clone())
                .with_text_align(case.align)
                .with_text_direction(case.direction)
                .with_overflow(case.shown.0)
                .with_wrap(case.shown.1)
                .with_indent(case.indent)
        };
        // As wide as its box or as its text, of a shaping the context keeps or its own, and measured
        // in each box or in the last alone.
        for (tight, kept, measured_on_the_way) in
            (0..8).map(|way| (way & 1 != 0, way & 2 != 0, way & 4 != 0))
        {
            let lay_out = |text: &mut TextPainter, ctx: &mut TextContext, at: usize| {
                let (width, height) = case.boxes[at];
                let least = if tight { width } else { 0.0 };
                let constraints = TextConstraints::of_width(least, width).with_max_height(height);
                TextMeasurement::new(ctx, &TextSizing::fixed())
                    .layout(text, constraints)
                    .expect("lays out");
            };
            let mut ctx = TextContext::new(&fonts);
            let (mut moved, mut fresh) = (set(), set());
            if kept {
                for _ in 0..2 {
                    lay_out(&mut set(), &mut ctx, 0);
                }
            }
            for at in 0..case.boxes.len() {
                lay_out(&mut moved, &mut ctx, at);
                if measured_on_the_way {
                    extent(&mut measuring, &moved);
                }
            }
            lay_out(&mut fresh, &mut fresh_ctx, case.boxes.len() - 1);
            let same_size = moved.size() == fresh.size();
            let measured = extent(&mut measuring, &moved);
            let drawn = painted(&moved).ink_bounds().expect("faces with bounds");
            let same = same_size
                && everything(&moved, &mut ctx, text_len)
                    == everything(&fresh, &mut fresh_ctx, text_len);
            if !same || !measured.contains_rect(&drawn) {
                let way = (tight, kept, measured_on_the_way);
                failed.push(format!(
                    "{}, {way:?}: the same {same}, {measured:?} measured, {drawn:?} drawn",
                    case.what
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// An ellipsis that has nothing to stand for leaves a text as it is without one: its lines, where
/// they start in each direction, its boxes and its glyphs.
///
/// Red-check: let the white space a right-to-left line ends with push it into its box.
/// ```diff
/// src/parley_text/shape/shown.rs
/// -            -cut.hang
/// +            0.0
/// ```
#[test]
pub(crate) fn an_ellipsis_that_hides_nothing_changes_nothing() {
    use TextAlign::{Center, End, Start};
    use TextDirection::{Ltr, Rtl};
    use TextWrap::{Balance, NoWrap, Wrap};
    let fonts = fonts();
    let mut ctx = keeping_nothing(&fonts);
    let mut failed = Vec::new();
    let mut compare =
        |(text, lines): (&str, u32), direction, shown: (TextAlign, TextWrap, TextIndent), width| {
            let laid_out = |overflow| {
                let mut painter = painter(TextSpan::new(text))
                    .with_text_direction(direction)
                    .with_text_align(shown.0)
                    .with_wrap(shown.1)
                    .with_indent(shown.2)
                    .with_max_lines(Some(lines))
                    .with_overflow(overflow);
                painter
                    .layout(&mut keeping_nothing(&fonts), width, width)
                    .expect("lays out");
                painter
            };
            let cut = laid_out(TextOverflow::Ellipsis);
            if cut.hidden_text().next().is_some() {
                // A line that does not wrap in the narrow box.
                assert_eq!((shown.1, width), (NoWrap, NARROW), "{text:?}");
                return;
            }
            let plain = everything(&laid_out(TextOverflow::Visible), &mut ctx, text.len());
            let cut = everything(&cut, &mut ctx, text.len());
            // The narrowest box has room for the ellipsis too.
            let others = plain
                .iter()
                .zip(&cut)
                .filter(|(plain, cut)| plain != cut && !plain.starts_with("Ok("));
            failed.extend(others.map(|(plain, cut)| {
                format!("{text:?}, {direction:?}, {shown:?} in {width}: {cut}, not {plain}")
            }));
        };
    // Boxes with room for the word and for a part of the white space after it, which the rest of
    // hangs past.
    let word = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let mut alone = painter(TextSpan::new(word));
    alone
        .layout(&mut keeping_nothing(&fonts), 0.0, f64::INFINITY)
        .expect("lays out");
    for direction in [Ltr, Rtl] {
        for align in [Start, Center, End] {
            for text in [(&*format!("{word}   "), 1), (&*format!("a\n{word}   "), 2)] {
                for past in [1.0, 5.0] {
                    let width = alone.size().width + past;
                    compare(text, direction, (align, Wrap, TextIndent::None), width);
                }
            }
        }
    }
    for text in [
        ("a few words of it  ", 9),
        ("two lines  \nand a longer one\n", 9),
        // White space alone is left out, which no ellipsis stands for.
        ("one line  \n \n", 1),
        (
            "\u{5e9}\u{5dc}\u{5d5}\u{5dd}  \n\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd} ",
            9,
        ),
        ("a co\u{ad}operative inter\u{ad}national of ours", 9),
        ("\n", 9),
    ] {
        for direction in [Ltr, Rtl] {
            for align in [Start, Center, End] {
                for wrap in [Wrap, NoWrap, Balance] {
                    for indent in [TextIndent::None, TextIndent::FirstLine(0.5)] {
                        for width in [NARROW, WIDE] {
                            compare(text, direction, (align, wrap, indent), width);
                        }
                    }
                }
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
