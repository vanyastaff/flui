//! Lines of about one length (`TextWrap::Balance`, ADR-0581).

use flui_painting::testing::{text_context_rebreaks, text_context_shapings};
use flui_painting::typography::{TextAlign, TextOverflow, TextSpan, TextStyle, TextWrap};
use flui_painting::{TextConstraints, TextContext, TextMeasurement, TextPainter, TextSizing};

use super::text_rewrap::{everything, fonts, keeping_nothing, painter};

const HEADING: &str = "Every line of a heading is about as long as the others are";

fn laid_out(painter: TextPainter, width: f64) -> TextPainter {
    let mut painter = painter;
    let mut ctx = keeping_nothing(&fonts());
    painter.layout(&mut ctx, 0.0, width).expect("lays out");
    painter
}

fn wrapped(text: impl Into<TextSpan>, wrap: TextWrap, width: f64) -> TextPainter {
    laid_out(painter(text.into()).with_wrap(wrap), width)
}

/// How wide each line is.
fn widths(painter: &TextPainter) -> Vec<f64> {
    let lines = painter.line_metrics();
    lines.iter().map(|line| line.width).collect()
}

fn widest(painter: &TextPainter) -> f64 {
    widths(painter).into_iter().fold(0.0, f64::max)
}

/// The texts whose lines are told in each way: by sums, by Parley's breaker alone (two sizes on
/// a line; ideographs, any two of which part; soft hyphens) and by each hard break.
fn texts() -> [(&'static str, TextSpan); 6] {
    let large = TextStyle::new().with_font_size(22.0);
    [
        ("words", TextSpan::new(HEADING)),
        (
            "two sizes",
            TextSpan::new("Every line of a ")
                .with_child(TextSpan::new("heading").with_style(large))
                .with_child(TextSpan::new(" is about as long as the others are")),
        ),
        (
            "a word with hyphens",
            TextSpan::new("A state-of-the-art heading has lines of one length or so"),
        ),
        (
            "ideographs",
            TextSpan::new("標題的每一行都和其他各行差不多一樣長不會只剩一個字"),
        ),
        (
            "soft hyphens",
            TextSpan::new(
                "Un\u{ad}for\u{ad}get\u{ad}table head\u{ad}ings have lines of about one length",
            ),
        ),
        (
            "a hard break",
            TextSpan::new("Balanced lines\nof a heading are about as long as the others"),
        ),
    ]
}

/// As many lines as in the box, none of which is as long as it could be: one pixel less and there
/// would be a line more.
#[test]
pub(crate) fn balanced_lines_are_as_many_and_as_short_as_they_can_be() {
    let mut evened = 0;
    for (name, text) in texts() {
        for box_width in [130.0, 170.0, 210.0, 250.0, 290.0] {
            let case = format!("{name} in {box_width}");
            let greedy = wrapped(text.clone(), TextWrap::Wrap, box_width);
            let balanced = wrapped(text.clone(), TextWrap::Balance, box_width);
            let lines = widths(&greedy).len();
            assert_eq!(widths(&balanced).len(), lines, "{case}");
            assert_eq!(balanced.height(), greedy.height(), "{case}");
            let reach = widest(&balanced);
            assert!(reach <= widest(&greedy) + 0.01, "{case}: {reach}");
            let narrower = wrapped(text.clone(), TextWrap::Wrap, reach - 0.6);
            assert!(
                widths(&narrower).len() > lines
                    || reach - 0.6
                        < balanced
                            .min_intrinsic_width(&mut keeping_nothing(&fonts()))
                            .expect("lays out"),
                "{case}: {lines} lines fit {} too",
                reach - 0.6
            );
            evened += usize::from(widest(&greedy) - reach > 10.0);
        }
    }
    assert!(evened >= 15, "only {evened} texts have shorter lines");
}

/// The lines are the same ones in every box that has as many of them, and in the one the
/// paragraph says it needs.
#[test]
pub(crate) fn balanced_lines_stay_while_the_box_has_as_many() {
    for (name, text) in texts() {
        let of = |width| wrapped(text.clone(), TextWrap::Balance, width);
        let ends = |painter: &TextPainter| -> Vec<usize> {
            let lines = painter.line_metrics();
            lines.iter().map(|line| line.end_index).collect()
        };
        let mut before: Option<Vec<usize>> = None;
        let mut moved = 0;
        for width in (120..=300).step_by(3).map(f64::from) {
            let laid = of(width);
            let ends_now = ends(&laid);
            assert_eq!(
                ends(&of(laid.width())),
                ends_now,
                "{name} in its own width of {width}"
            );
            if let Some(before) = &before
                && *before != ends_now
            {
                assert!(
                    ends_now.len() < before.len(),
                    "{name}: other lines of {width}, as many"
                );
                moved += 1;
            }
            before = Some(ends_now);
        }
        assert!(moved > 0, "{name}: one line count in every box");
    }
}

/// A text that does not fit has no room to give up, one of more than ten lines is no heading, and
/// a word wider than its box is cut in it.
#[test]
pub(crate) fn some_lines_are_not_balanced() {
    // One collection, whose faces both texts are drawn in.
    let fonts = fonts();
    let mut ctx = keeping_nothing(&fonts);
    let long = format!("{HEADING} {HEADING} {HEADING}");
    let cut = "An unbelievable heading of a few lines";
    let (visible, ellipsis) = (TextOverflow::Visible, TextOverflow::Ellipsis);
    for (name, text, max_lines, overflow, width) in [
        ("one line", "A heading", None, visible, 200.0),
        ("too many lines", long.as_str(), None, visible, 100.0),
        ("a line dropped", HEADING, Some(2), visible, 150.0),
        ("a line cut", HEADING, Some(2), ellipsis, 150.0),
        ("a word cut", cut, None, visible, 60.0),
        (
            "hard breaks alone",
            "a line  \nand another  ",
            None,
            visible,
            200.0,
        ),
    ] {
        let of = |wrap| {
            let painter = painter(TextSpan::new(text)).with_wrap(wrap);
            let painter = painter.with_max_lines(max_lines).with_overflow(overflow);
            let mut painter = painter;
            let mut ctx = keeping_nothing(&fonts);
            painter.layout(&mut ctx, 0.0, width).expect("lays out");
            painter
        };
        let (greedy, balanced) = (of(TextWrap::Wrap), of(TextWrap::Balance));
        assert_eq!(widths(&greedy).len() == 1, name == "one line", "{name}");
        assert_eq!(
            everything(&balanced, &mut ctx, text.len()),
            everything(&greedy, &mut ctx, text.len()),
            "{name}"
        );
    }
    // A word more takes the eleventh line, whose text stays as it was.
    let words = "a paragraph of words that go on and on ".repeat(4);
    let mut ends = [false; 2];
    for (end, _) in words.match_indices(' ') {
        let of = |wrap| wrapped(TextSpan::new(&words[..end]), wrap, 100.0);
        let (greedy, balanced) = (of(TextWrap::Wrap), of(TextWrap::Balance));
        let shorter = widest(&balanced) < widest(&greedy) - 1.0;
        match widths(&greedy).len() {
            10 => ends[0] |= shorter,
            11 => {
                assert_eq!(widths(&balanced), widths(&greedy));
                ends[1] = true;
            }
            _ => {}
        }
    }
    assert_eq!(ends, [true; 2], "ten lines are balanced, eleven are not");
}

/// `large` in 30 logical pixels between two texts of the usual size.
fn large_words(before: &str, large: &str, after: &str) -> TextSpan {
    let style = TextStyle::new().with_font_size(30.0);
    TextSpan::new(before.to_owned())
        .with_child(TextSpan::new(large.to_owned()).with_style(style))
        .with_child(TextSpan::new(after.to_owned()))
}

/// Lays `painter` out with `ctx` in a box `width` by `height` at most.
fn move_to(painter: &mut TextPainter, ctx: &mut TextContext, width: f64, height: f64) {
    let constraints = TextConstraints::of_width(0.0, width).with_max_height(height);
    TextMeasurement::new(ctx, &TextSizing::fixed())
        .layout(painter, constraints)
        .expect("lays out");
}

/// Balanced lines are no higher than the others, and an ellipsis hides nothing that it would not:
/// two large words are left on one line where each would make its own as high.
#[test]
pub(crate) fn balanced_lines_are_no_higher() {
    let fonts = fonts();
    for overflow in [TextOverflow::Visible, TextOverflow::Ellipsis] {
        for width in (178..=188).map(f64::from) {
            let of = |wrap, height| {
                let text = large_words("A ", "Large words", " it");
                let mut painter = painter(text).with_wrap(wrap).with_overflow(overflow);
                move_to(&mut painter, &mut keeping_nothing(&fonts), width, height);
                painter
            };
            let height = of(TextWrap::Wrap, f64::INFINITY).height();
            let balanced = of(TextWrap::Balance, height);
            assert_eq!(widths(&balanced).len(), 2, "{overflow:?} in {width}");
            assert_eq!(balanced.height(), height, "{overflow:?} in {width}");
            assert_eq!(balanced.hidden_text().count(), 0, "{overflow:?} in {width}");
        }
    }
}

/// Balanced lines that are lower than the ones that tell whether the text fits a box are laid out
/// again for a lower box, as a text that was in no other is.
#[test]
pub(crate) fn a_lower_box_balances_as_a_fresh_layout_does() {
    let fonts = fonts();
    let of = || {
        let text = large_words("A balanced heading ", "Hi Ho", " x");
        let painter = painter(text).with_wrap(TextWrap::Balance);
        painter.with_overflow(TextOverflow::Ellipsis)
    };
    let len = of().text().map_or(0, |text| text.to_plain_text().len());
    let mut hidden = [false; 2];
    for width in (160..=200).step_by(4).map(f64::from) {
        let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
        let mut moved = of();
        for height in [f64::INFINITY, 80.0, 70.0, 60.0, 50.0, 60.0, 80.0] {
            move_to(&mut moved, &mut ctx, width, height);
            let mut fresh = of();
            move_to(&mut fresh, &mut fresh_ctx, width, height);
            assert_eq!(
                everything(&moved, &mut ctx, len),
                everything(&fresh, &mut fresh_ctx, len),
                "{width} by {height}"
            );
            hidden[usize::from(fresh.hidden_text().count() > 0)] = true;
        }
    }
    assert_eq!(hidden, [true; 2], "some boxes hide text, and some do not");
}

/// Lines an ellipsis would cut, but which fit, are balanced as others are.
#[test]
pub(crate) fn a_text_an_ellipsis_leaves_whole_is_balanced() {
    for width in [150.0, 200.0, 250.0] {
        let text = || painter(TextSpan::new(HEADING)).with_wrap(TextWrap::Balance);
        let free = laid_out(text(), width);
        let cut = laid_out(
            text()
                .with_max_lines(Some(4))
                .with_overflow(TextOverflow::Ellipsis),
            width,
        );
        assert!(widths(&free).len() <= 4);
        assert_eq!(widths(&cut), widths(&free), "in {width}");
        assert_eq!(cut.hidden_text().count(), 0);
    }
}

/// The box places balanced lines, not the narrower one they are broken in.
#[test]
pub(crate) fn balanced_lines_are_aligned_in_their_box() {
    let mut text = painter(TextSpan::new(HEADING))
        .with_wrap(TextWrap::Balance)
        .with_text_align(TextAlign::Center);
    let mut ctx = keeping_nothing(&fonts());
    text.layout(&mut ctx, 250.0, 250.0).expect("lays out");
    let lines = text.line_metrics();
    assert!(lines.len() > 1);
    let free = wrapped(TextSpan::new(HEADING), TextWrap::Balance, 250.0);
    assert_eq!(widths(&text), widths(&free));
    for line in &lines {
        assert!(
            (line.left - (250.0 - line.width) / 2.0).abs() < 0.6,
            "a line {} wide starts at {}",
            line.width,
            line.left
        );
    }
}

/// A dragged heading is shaped once and, past the first two widths, broken by sums alone.
#[test]
pub(crate) fn a_dragged_heading_is_balanced_by_sums() {
    let mut ctx = TextContext::new(&fonts());
    let mut text = painter(TextSpan::new(HEADING)).with_wrap(TextWrap::Balance);
    for width in [300.0, 200.0, 120.0] {
        text.layout(&mut ctx, 0.0, width).expect("lays out");
    }
    let before = (text_context_shapings(&ctx), text_context_rebreaks(&ctx));
    let mut counts = std::collections::BTreeSet::new();
    for width in (110..=300).rev().map(f64::from) {
        text.layout(&mut ctx, 0.0, width).expect("lays out");
        counts.insert(text.height().to_bits());
    }
    assert!(counts.len() > 1, "the drag moves the lines");
    let after = (text_context_shapings(&ctx), text_context_rebreaks(&ctx));
    assert_eq!(after, before, "shapings and breakings");
}

/// A balanced text dragged through boxes has the lines a fresh one has, placed where it has them:
/// also a text Parley breaks at some of the widths and sums tell at the others.
#[test]
pub(crate) fn a_dragged_balanced_text_is_what_a_fresh_one_is() {
    let fonts = fonts();
    let parted = ("large words", large_words("A ", "Large words", " it"));
    for (name, text) in texts().into_iter().chain([parted]) {
        let len = text.to_plain_text().len();
        let (free, cut) = (
            (None, TextOverflow::Visible),
            (Some(2), TextOverflow::Ellipsis),
        );
        for (align, (max_lines, overflow)) in [
            (TextAlign::Left, free),
            (TextAlign::Center, free),
            (TextAlign::Justify, free),
            (TextAlign::Left, cut),
            (TextAlign::Left, (Some(2), TextOverflow::Visible)),
        ] {
            let of = || {
                let painter = painter(text.clone()).with_wrap(TextWrap::Balance);
                painter
                    .with_text_align(align)
                    .with_max_lines(max_lines)
                    .with_overflow(overflow)
            };
            let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
            let mut moved = of();
            for width in (260..=600)
                .rev()
                .step_by(3)
                .map(|halves| f64::from(halves) / 2.0)
            {
                for min_width in [0.0, width] {
                    moved.layout(&mut ctx, min_width, width).expect("lays out");
                    let mut fresh = of();
                    fresh
                        .layout(&mut fresh_ctx, min_width, width)
                        .expect("lays out");
                    assert_eq!(
                        everything(&moved, &mut ctx, len),
                        everything(&fresh, &mut fresh_ctx, len),
                        "{name}, {align:?}, from {min_width} to {width}"
                    );
                }
            }
        }
    }
}
