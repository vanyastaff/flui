//! The lines of a paragraph that stand in from the side it starts at.

use flui_foundation::TextDirection;
use flui_painting::testing::{text_context_rebreaks, text_context_shapings};
use flui_painting::typography::{
    LineMetrics, TextAlign, TextIndent, TextOverflow, TextPosition, TextSpan, TextStyle, TextWrap,
};
use flui_painting::{TextContext, TextLayoutError, TextMeasurementError, TextPainter};

use super::text_rewrap::{everything, fonts, keeping_nothing, painter};

const EM: f64 = 14.0;
const PARAGRAPHS: &str =
    "The first paragraph has a few lines in a narrow box.\nThe second one has a few of them too.";

fn laid_out(painter: TextPainter, width: f64) -> TextPainter {
    let mut painter = painter;
    let mut ctx = keeping_nothing(&fonts());
    painter.layout(&mut ctx, 0.0, width).expect("lays out");
    painter
}

/// Whether each line stands in by two ems, from the left; every other one stands at it.
fn standing_in(painter: &TextPainter) -> Vec<bool> {
    let lines = painter.line_metrics();
    let standing_in = lines.iter().map(|line| {
        assert!(
            line.left == 0.0 || (line.left - 2.0 * EM).abs() < 0.001,
            "{}",
            line.left
        );
        line.left > 0.0
    });
    standing_in.collect::<Vec<bool>>()
}

/// The lines an indent names stand in, and no line leaves the box.
#[test]
pub(crate) fn an_indent_moves_the_lines_it_names() {
    // What each starts: the text, a paragraph after a hard break, or neither.
    let cases: [(TextIndent, [bool; 3]); 4] = [
        (TextIndent::None, [false, false, false]),
        (TextIndent::FirstLine(2.0), [true, false, false]),
        (TextIndent::EachParagraph(2.0), [true, true, false]),
        (TextIndent::Hanging(2.0), [false, false, true]),
    ];
    for (indent, [text, paragraph, wrapped]) in cases {
        for width in [120.0, 160.0, 200.0] {
            let painter = laid_out(
                painter(TextSpan::new(PARAGRAPHS)).with_indent(indent),
                width,
            );
            let lines = painter.line_metrics();
            assert!(lines.len() >= 4, "{indent:?} in {width}");
            let mut before = None;
            let expected = lines.iter().map(|line| {
                let stands_in = match before {
                    None => text,
                    Some(true) => paragraph,
                    Some(false) => wrapped,
                };
                before = Some(line.hard_break);
                stands_in
            });
            let expected = expected.collect::<Vec<bool>>();
            assert_eq!(standing_in(&painter), expected, "{indent:?} in {width}");
            for line in lines {
                assert!(line.right() <= width + 0.001, "{indent:?}: {line:?}");
            }
        }
    }
}

/// The side a paragraph starts at is the right one for right-to-left text, and a centred line is in
/// the middle of what its indent leaves.
#[test]
pub(crate) fn an_indent_is_from_the_side_the_text_starts_at() {
    let of = |text: &str, direction, align, indent| {
        let painter = painter(TextSpan::new(text.to_owned()))
            .with_text_direction(direction)
            .with_text_align(align)
            .with_indent(indent);
        let mut painter = painter;
        let mut ctx = keeping_nothing(&fonts());
        painter.layout(&mut ctx, 200.0, 200.0).expect("lays out");
        let line = &painter.line_metrics()[0];
        (line.left, line.right())
    };
    let (none, two) = (TextIndent::None, TextIndent::FirstLine(2.0));
    for (direction, align, moved) in [
        (TextDirection::Ltr, TextAlign::Start, 2.0 * EM),
        (TextDirection::Ltr, TextAlign::Center, EM),
        (TextDirection::Ltr, TextAlign::End, 0.0),
        (TextDirection::Rtl, TextAlign::Start, -2.0 * EM),
        (TextDirection::Rtl, TextAlign::Center, -EM),
        (TextDirection::Rtl, TextAlign::End, 0.0),
    ] {
        let (plain, indented) = (
            of("words", direction, align, none),
            of("words", direction, align, two),
        );
        for (from, to) in [(plain.0, indented.0), (plain.1, indented.1)] {
            assert!(
                (to - from - moved).abs() < 0.01,
                "{direction:?} {align:?}: from {plain:?} to {indented:?}"
            );
        }
    }
}

/// A box as wide as the widest an indented text can be holds it on as many lines as it has hard
/// breaks, and one as narrow as its narrowest breaks no word.
#[test]
pub(crate) fn an_indented_text_fits_the_widths_it_says() {
    let mut ctx = keeping_nothing(&fonts());
    let small = (1_u8..40).map(|step| TextIndent::EachParagraph(f32::from(step) * 0.13));
    let named = [
        TextIndent::FirstLine(0.3),
        TextIndent::EachParagraph(1.7),
        TextIndent::Hanging(2.0),
    ];
    for indent in named.into_iter().chain(small) {
        for text in ["AVAWA waffle", PARAGRAPHS, "one\ntwo"] {
            let of = |width| {
                let painter = painter(TextSpan::new(text)).with_indent(indent);
                laid_out(painter, width)
            };
            let widest = of(1000.0).max_intrinsic_width(&mut ctx).expect("has one");
            let hard = text.lines().count();
            assert_eq!(of(widest).line_metrics().len(), hard, "{indent:?}: {text}");
            assert!(
                of(widest - 0.5).line_metrics().len() > hard || text == "one\ntwo",
                "{indent:?}: {text}"
            );
            let narrowest = of(1000.0).min_intrinsic_width(&mut ctx).expect("has one");
            let narrow = of(narrowest);
            for line in narrow.line_metrics() {
                let after = text[line.end_index..].chars().next();
                assert!(
                    text[..line.end_index].ends_with([' ', '\n'])
                        || after.is_none_or(|next| next == ' ' || next == '\n'),
                    "{indent:?}: {text} is broken at {}",
                    line.end_index
                );
            }
        }
    }
}

/// A line an ellipsis cuts stands in as any other, and is cut to what its indent leaves.
#[test]
pub(crate) fn a_cut_line_stands_in() {
    for overflow in [
        TextOverflow::Ellipsis,
        TextOverflow::StartEllipsis,
        TextOverflow::MiddleEllipsis,
    ] {
        for (indent, max_lines, wrap, stands_in) in [
            (TextIndent::FirstLine(2.0), Some(1), TextWrap::Wrap, true),
            (TextIndent::Hanging(2.0), Some(2), TextWrap::Wrap, true),
            (TextIndent::EachParagraph(2.0), None, TextWrap::NoWrap, true),
            (TextIndent::FirstLine(2.0), Some(2), TextWrap::Wrap, false),
        ] {
            let case = format!("{overflow:?} {indent:?} {wrap:?}");
            let painter = painter(TextSpan::new(PARAGRAPHS)).with_indent(indent);
            let painter = painter.with_overflow(overflow).with_max_lines(max_lines);
            let painter = laid_out(painter.with_wrap(wrap), 120.0);
            assert!(painter.hidden_text().count() > 0, "{case}");
            let lines = painter.line_metrics();
            let last = lines.last().expect("a line");
            let left = if stands_in { 2.0 * EM } else { 0.0 };
            assert!((last.left - left).abs() < 0.001, "{case}: {last:?}");
            assert!(last.right() <= 120.001, "{case}: {last:?}");
            assert!(last.right() > 80.0, "{case}: {last:?}");
        }
    }
}

/// The caret of an empty text stands where its first letter will.
#[test]
pub(crate) fn the_caret_of_an_empty_text_stands_in() {
    let caret = |text: &str| {
        let painter =
            painter(TextSpan::new(text.to_owned())).with_indent(TextIndent::FirstLine(2.0));
        let painter = laid_out(painter, 200.0);
        painter.offset_for_caret(TextPosition::downstream(0)).dx
    };
    assert!((caret("a") - 2.0 * EM).abs() < 0.001, "{}", caret("a"));
    assert_eq!(caret(""), caret("a"));
}

/// An indented paragraph dragged through the widths of a box is counted by sums, as any other.
#[test]
pub(crate) fn a_dragged_indented_paragraph_asks_nothing_of_parley() {
    let fonts = fonts();
    for indent in [
        TextIndent::FirstLine(1.5),
        TextIndent::EachParagraph(1.5),
        TextIndent::Hanging(1.5),
    ] {
        let of = || painter(TextSpan::new(PARAGRAPHS)).with_indent(indent);
        let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
        let mut moved = of();
        for width in [300.0, 120.0, 299.0] {
            moved.layout(&mut ctx, 0.0, width).expect("lays out");
        }
        let asked = |ctx: &TextContext| (text_context_rebreaks(ctx), text_context_shapings(ctx));
        let before = asked(&ctx);
        let mut lines = Vec::new();
        for width in (100..=298).rev().map(f64::from) {
            moved.layout(&mut ctx, 0.0, width).expect("lays out");
            let mut fresh = of();
            fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
            assert_eq!(
                everything(&moved, &mut ctx, PARAGRAPHS.len()),
                everything(&fresh, &mut fresh_ctx, PARAGRAPHS.len()),
                "{indent:?} in {width}"
            );
            lines.push(moved.line_metrics().len());
        }
        assert_eq!(asked(&ctx), before, "{indent:?}");
        lines.dedup();
        assert!(lines.len() > 3, "{indent:?}: the drag moves its lines");
    }
}

/// An indent that is no length, or that no box has room to measure, is refused.
#[test]
pub(crate) fn an_indent_that_is_no_length_is_refused() {
    for em in [-1.0, f32::NAN, f32::INFINITY, f32::MAX] {
        let mut painter = painter(TextSpan::new("words")).with_indent(TextIndent::FirstLine(em));
        let refused = painter.layout(&mut keeping_nothing(&fonts()), 0.0, 100.0);
        assert!(
            matches!(
                refused,
                Err(TextMeasurementError::Layout(
                    TextLayoutError::InvalidIndent { .. }
                ))
            ),
            "{em}: {refused:?}"
        );
    }
}

/// A box as narrow as a text says it can be shows the ellipsis of the line it cuts, and one of an
/// empty text its caret.
#[test]
pub(crate) fn the_narrowest_box_has_room_for_what_stands_in() {
    let mut ctx = keeping_nothing(&fonts());
    for (indent, max_lines) in [
        (TextIndent::FirstLine(2.0), 1),
        (TextIndent::Hanging(2.0), 2),
    ] {
        let of = |width| {
            let painter = painter(TextSpan::new("i i i i i i i i")).with_indent(indent);
            let painter = painter.with_max_lines(Some(max_lines));
            laid_out(painter.with_overflow(TextOverflow::Ellipsis), width)
        };
        let narrowest = of(1000.0).min_intrinsic_width(&mut ctx).expect("has one");
        let narrow = of(narrowest);
        assert_eq!(narrow.hidden_text().count(), 1, "{indent:?}");
        let cut = narrow.line_metrics().last().map(LineMetrics::right);
        let cut = cut.expect("a line");
        assert!(cut <= narrowest, "{indent:?}: {cut} in {narrowest}");
    }
    let empty = painter(TextSpan::new("")).with_indent(TextIndent::FirstLine(2.0));
    let empty = laid_out(empty, 200.0);
    let widths = [
        empty.min_intrinsic_width(&mut ctx).expect("has one"),
        empty.max_intrinsic_width(&mut ctx).expect("has one"),
    ];
    assert_eq!(widths, [empty.width(); 2]);
    assert!(empty.width() >= 2.0 * EM - 0.001, "{}", empty.width());
}

/// An empty line needs its indent in a box that has no room for it, whichever box came before.
#[test]
pub(crate) fn an_empty_line_stands_in_past_a_narrow_box() {
    let fonts = fonts();
    for (text, indent, max_lines) in [
        ("\nill", TextIndent::FirstLine(2.0), None),
        ("\nill", TextIndent::FirstLine(2.0), Some(1)),
        ("ill\n\nill", TextIndent::EachParagraph(2.0), None),
    ] {
        let of = || {
            let painter = painter(TextSpan::new(text)).with_text_align(TextAlign::Center);
            let painter = painter.with_indent(indent);
            painter.with_max_lines(max_lines)
        };
        let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
        let mut moved = of();
        for width in [300.0, 120.0, 50.0, 24.0, 23.0, 22.0] {
            moved.layout(&mut ctx, 0.0, width).expect("lays out");
            let mut fresh = of();
            fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
            assert_eq!(
                everything(&moved, &mut ctx, text.len()),
                everything(&fresh, &mut fresh_ctx, text.len()),
                "{text:?} in {width}"
            );
        }
    }
}

/// Texts alike but for their indent are laid out apart by a context that keeps them.
#[test]
pub(crate) fn a_text_is_kept_apart_from_the_same_one_with_another_indent() {
    let fonts = fonts();
    let mut ctx = TextContext::new(&fonts);
    let indents = [
        TextIndent::None,
        TextIndent::FirstLine(1.0),
        TextIndent::FirstLine(2.0),
        TextIndent::EachParagraph(2.0),
        TextIndent::Hanging(2.0),
    ];
    for _ in 0..3 {
        for indent in indents {
            let of = || painter(TextSpan::new(PARAGRAPHS)).with_indent(indent);
            let lefts = |painter: &TextPainter| {
                let lines = painter.line_metrics();
                lines.iter().map(|line| line.left).collect::<Vec<f64>>()
            };
            let mut kept = of();
            kept.layout(&mut ctx, 0.0, 160.0).expect("lays out");
            assert_eq!(lefts(&kept), lefts(&laid_out(of(), 160.0)), "{indent:?}");
        }
    }
}

/// Balanced lines, and those that end at a soft hyphen, are broken in what their indent leaves.
#[test]
pub(crate) fn balanced_and_hyphenated_lines_stand_in() {
    let indent = TextIndent::Hanging(2.0);
    let heading = "Every line of a heading is about as long as the others are";
    let of = |wrap, width| {
        laid_out(
            painter(TextSpan::new(heading))
                .with_indent(indent)
                .with_wrap(wrap),
            width,
        )
    };
    let mut narrower = 0;
    for width in [160.0, 180.0, 200.0, 220.0, 240.0] {
        let (wrapped, balanced) = (of(TextWrap::Wrap, width), of(TextWrap::Balance, width));
        assert_eq!(wrapped.line_metrics().len(), balanced.line_metrics().len());
        narrower += u32::from(balanced.width() < wrapped.width());
        assert!(
            standing_in(&balanced)[1..]
                .iter()
                .all(|stands_in| *stands_in)
        );
    }
    assert!(narrower >= 3, "{narrower}");

    let mut ctx = keeping_nothing(&fonts());
    let of = |indent, width| {
        laid_out(
            painter(TextSpan::new("inter\u{ad}national")).with_indent(indent),
            width,
        )
    };
    let first = TextIndent::FirstLine(2.0);
    let [plain, narrowest] = [TextIndent::None, first].map(|indent| {
        let painter = of(indent, 1000.0);
        painter.min_intrinsic_width(&mut ctx).expect("has one")
    });
    assert!(narrowest > plain, "{narrowest} and {plain}");
    let narrow = of(first, narrowest);
    let ends = narrow
        .line_metrics()
        .iter()
        .map(|line| line.end_index)
        .collect::<Vec<usize>>();
    assert_eq!(ends, ["inter\u{ad}".len(), "inter\u{ad}national".len()]);
    assert!(narrow.width() <= narrowest, "{}", narrow.width());

    // A hyphen that does not fit beside the indent parts no word.
    let of = |text: &str, width| {
        let painter = painter(TextSpan::new(text.to_owned())).with_indent(first);
        laid_out(painter, width)
    };
    let needs = of("an inter\u{2010}", 1000.0).width();
    for (width, first_line) in [(needs + 0.1, "an inter\u{ad}"), (needs - 1.0, "an ")] {
        let lines = of("an inter\u{ad}national", width);
        let end = lines.line_metrics()[0].end_index;
        assert_eq!(end, first_line.len(), "in {width}");
    }

    // An indent wider than the box leaves no cluster in it, a hyphen that gives way included.
    let closer = TextStyle::new()
        .with_font_size(10.0)
        .with_letter_spacing(-3.0);
    let text = TextSpan::new("ill \u{ad}e\u{301}").with_style(closer);
    let closed = laid_out(painter(text).with_indent(TextIndent::Hanging(2.3)), 0.0);
    assert_eq!(
        closed.line_metrics().last().map(|line| line.end_index),
        Some(9)
    );
}
