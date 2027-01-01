//! A text that does not fit its box (ADR-0503): which of it an ellipsis stands for, where the
//! ellipsis is, how it is painted, and what a reader of the text finds there.

use std::collections::BTreeSet;
use std::ops::Range;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_painting::styling::{Color, Shadow};
use flui_painting::testing::{text_context_rebreaks, text_context_shapings};
use flui_painting::typography::{
    TextAlign, TextBaseline, TextDecoration, TextOverflow, TextPosition, TextSpan, TextStyle,
    TextWrap,
};
use flui_painting::{
    Canvas, DisplayList, DrawOp, Invalidation, MeasuringCanvas, TextConstraints, TextContext,
    TextMeasurement, TextPainter, TextSizing,
};
use proptest::collection::vec;
use proptest::prelude::{ProptestConfig, prop_assert, prop_assert_eq};
use proptest::sample::select;
use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};

use crate::text_rewrap::{PROSE, everything, extent, fonts, keeping_nothing, painted, painter};

const CUTS: [TextOverflow; 3] = [
    TextOverflow::Ellipsis,
    TextOverflow::StartEllipsis,
    TextOverflow::MiddleEllipsis,
];
/// A name written from right to left, and a word of the same.
const HEBREW: &str = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}\u{5e2}\u{5d5}\u{5dc}\u{5dd}";

/// Two letters the probe face draws as one glyph, as Arabic does.
const LAM_ALEF: &str = "\u{644}\u{627}";
/// One character of three.
const FAMILY: &str = "\u{1f469}\u{200d}\u{1f467}";
const PROBE_ARABIC: &[u8] = include_bytes!("../assets/fonts/probe-arabic-ligature.ttf");

fn label(text: TextSpan, overflow: TextOverflow) -> TextPainter {
    painter(text)
        .with_wrap(TextWrap::NoWrap)
        .with_overflow(overflow)
}

fn laid_out(mut painter: TextPainter, width: f64) -> TextPainter {
    painter
        .layout(&mut TextContext::new(&fonts()), 0.0, width)
        .expect("lays out");
    painter
}

fn hidden(painter: &TextPainter) -> Vec<Range<usize>> {
    painter.hidden_text().collect()
}

/// How wide the text of `range` is in `painter`, whose lines are all of it.
fn advance(painter: &TextPainter, range: Range<usize>) -> f64 {
    let boxes = painter.boxes_for_selection(range.start, range.end);
    boxes.iter().map(|text| text.rect.width()).sum()
}

fn ellipsis_width() -> f64 {
    laid_out(painter(TextSpan::new("…")), f64::INFINITY).width()
}

/// From where to where the text of `range` is seen in `painter`, on one line.
fn seen(painter: &TextPainter, range: Range<usize>) -> (f64, f64) {
    let boxes = painter.boxes_for_selection(range.start, range.end);
    let sides = boxes
        .iter()
        .map(|text| (text.rect.left(), text.rect.right()));
    sides
        .reduce(|(left, right), next| (left.min(next.0), right.max(next.1)))
        .expect("the text is on a line")
}

/// What no cut goes through: a character with its marks.
struct Unit {
    text: Range<usize>,
    advance: f64,
    blank: bool,
}

/// What an ellipsis stands for of `line`, a line of a text `len` bytes long, in a box `width`
/// wide: found among every start and every end of it that could be kept. `None` where it is shown
/// whole. With text `below` that is left out the line loses its end. `Err` where a rounding decides.
fn hidden_of(
    line: &[Unit],
    ends_at: usize,
    width: f64,
    overflow: TextOverflow,
    below: Option<usize>,
) -> Result<Option<(Range<usize>, f64)>, ()> {
    let sum = |units: &[Unit]| units.iter().map(|unit| unit.advance).sum::<f64>();
    let fits = |shown: f64| match shown - width {
        over if over.abs() < 0.05 => Err(()),
        over => Ok(over < 0.0),
    };
    let ink: Vec<usize> = (0..line.len()).filter(|at| !line[*at].blank).collect();
    let end = ink.last().map_or(0, |last| last + 1);
    if below.is_none() && (end == 0 || fits(sum(&line[..end]))?) {
        return Ok(None);
    }
    let overflow = below.map_or(overflow, |_| TextOverflow::Ellipsis);
    // How many characters of the start are kept, then how many of the end: by their ink, since the
    // white space beside the ellipsis is hidden.
    let start_of = |kept: usize| kept.checked_sub(1).map_or(0, |last| ink[last] + 1);
    let end_of = |kept: usize| {
        kept.checked_sub(1)
            .map_or(end, |last| ink[ink.len() - 1 - last])
    };
    let start = |kept: usize| sum(&line[..start_of(kept)]);
    let finish = |kept: usize| sum(&line[end_of(kept)..end]);
    let mut widest = (0, 0, ellipsis_width());
    for first in 0..=ink.len() {
        for last in 0..=ink.len() - first {
            // Something is hidden, or the ellipsis stands for what is below.
            if first + last == ink.len() && below.is_none() {
                continue;
            }
            let asked_for = match overflow {
                TextOverflow::Ellipsis => last == 0,
                TextOverflow::StartEllipsis => first == 0,
                // Each character went to the side that was the narrower then, the start where
                // neither was.
                _ => {
                    (first == 0 || start(first - 1) <= finish(last))
                        && (last == 0 || finish(last - 1) < start(first))
                }
            };
            if !asked_for {
                continue;
            }
            let shown = start(first) + finish(last) + ellipsis_width();
            // The candidates hold one another, so of two as wide the later keeps more.
            if (first, last) != (0, 0) && fits(shown)? && shown >= widest.2 {
                widest = (first, last, shown);
            }
        }
    }
    let (first, last, shown) = widest;
    let byte = |at: usize| line.get(at).map_or(ends_at, |unit| unit.text.start);
    let to = match below {
        Some(len) => len,
        None if last == 0 => ends_at,
        None => byte(end_of(last)),
    };
    Ok(Some((byte(start_of(first))..to, shown)))
}

/// What is kept of a line is the longest that fits beside the ellipsis: the longest start, the
/// longest end, or both, grown by turns; and of the last line the longest start, where text goes
/// on below it.
///
/// The texts are random, over characters that join, combine, are drawn as one and read from right to
/// left, with blanks and hard breaks among them, in boxes from nothing to the whole line.
#[test]
pub(crate) fn what_is_kept_is_the_longest_that_fits() {
    let piece = select(vec![
        "a", "W", "i", ".", "7", "e\u{301}", "\u{5e9}", "\u{5dc}", "\u{645}", "\u{628}",
        "\u{6f22}", LAM_ALEF, FAMILY, " ", " ", "\u{3000}", "\n",
    ]);
    let case = (
        vec(piece, 1..16),
        select(CUTS.to_vec()),
        select(vec![TextDirection::Ltr, TextDirection::Rtl]),
        select(vec![None, Some(1), Some(2)]),
        0.0..1.2_f64,
    );
    let config = ProptestConfig {
        cases: 600,
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    // The same cases in every run: a rare one is not another change's failure.
    let mut runner =
        TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    // The face with the ligature sets what it can, the default one the rest.
    let fonts = fonts();
    fonts
        .register_font(PROBE_ARABIC)
        .expect("the probe face loads");
    let style = || TextStyle::new().with_font_family("FLUI Probe Arabic");
    let laid_out = |mut painter: TextPainter, width: f64| {
        painter
            .layout(&mut TextContext::new(&fonts), 0.0, width)
            .expect("lays out");
        painter
    };
    let ligature = laid_out(painter(TextSpan::styled(LAM_ALEF, style())), f64::INFINITY);
    let glyphs: usize = painted(&ligature)
        .runs()
        .map(|run| run.glyphs().len())
        .sum();
    assert_eq!(glyphs, 1, "premise: the two letters are drawn as one");
    let mut cut_lines = 0;
    let cut_lines = std::cell::RefCell::new(&mut cut_lines);
    let run = runner.run(
        &case,
        |(pieces, overflow, direction, max_lines, of_whole)| {
            let text = pieces.concat();
            let whole = laid_out(
                label(
                    TextSpan::styled(text.as_str(), style()),
                    TextOverflow::Visible,
                )
                .with_text_direction(direction),
                f64::INFINITY,
            );
            let mut lines: Vec<(Vec<Unit>, usize)> = vec![(Vec::new(), 0)];
            let mut at = 0;
            for piece in &pieces {
                let range = at..at + piece.len();
                at = range.end;
                if *piece == "\n" {
                    lines.push((Vec::new(), at));
                    continue;
                }
                let (line, ends_at) = lines.last_mut().expect("a text has a line");
                *ends_at = range.end;
                line.push(Unit {
                    advance: advance(&whole, range.clone()),
                    blank: piece.chars().all(char::is_whitespace),
                    text: range,
                });
            }
            let width = whole.width() * of_whole;
            let kept = max_lines.map_or(lines.len(), |most: u32| lines.len().min(most as usize));
            let goes_on = lines[kept..]
                .iter()
                .any(|(line, _)| line.iter().any(|unit| !unit.blank));
            let mut expected = Vec::new();
            let mut widest = 0.0_f64;
            for (at, (line, ends_at)) in lines[..kept].iter().enumerate() {
                let below = (goes_on && at + 1 == kept).then_some(text.len());
                let Ok(found) = hidden_of(line, *ends_at, width, overflow, below) else {
                    return Ok(());
                };
                if let Some((range, shown)) = found {
                    expected.push(range);
                    widest = widest.max(shown.min(width));
                }
            }
            let cut = laid_out(
                label(TextSpan::styled(text.as_str(), style()), overflow)
                    .with_text_direction(direction)
                    .with_max_lines(max_lines),
                width,
            );
            prop_assert_eq!(hidden(&cut), &expected[..], "{:?} at {}", text, width);
            prop_assert!(cut.width() > widest - 0.05 && cut.width() <= width + 0.05);
            **cut_lines.borrow_mut() += expected.len();
            Ok(())
        },
    );
    if let Err(error) = run {
        panic!("{error}");
    }
    assert!(
        cut_lines.into_inner() > &mut 400,
        "most of the texts are cut"
    );
}

/// The lines above the last are those the text has in its box, and the last is filled up to the
/// ellipsis: a word too long for it is cut, not left out.
#[test]
pub(crate) fn a_cut_word_is_filled_up_to_the_ellipsis() {
    let whole = laid_out(painter(TextSpan::new(PROSE)), 96.0);
    let cut = laid_out(
        painter(TextSpan::new(PROSE))
            .with_max_lines(Some(2))
            .with_overflow(TextOverflow::Ellipsis),
        96.0,
    );
    assert_eq!(cut.line_layouts()[0], whole.line_layouts()[0]);
    let second = whole.line_layouts()[1].start;
    assert_eq!(cut.line_layouts()[1].start, second);
    let long = laid_out(
        painter(TextSpan::new("An uninterruptedly-long-word"))
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::Ellipsis),
        96.0,
    );
    let from = hidden(&long)[0].start;
    assert!(from > "An uninter".len(), "cut at {from}");
}

/// A carriage return before the line feed that ends a cut line takes no room there: the line stands,
/// is painted and is found where one that ends in a line feed alone does.
#[test]
pub(crate) fn a_carriage_return_takes_no_room_beside_the_ellipsis() {
    let red = || TextStyle::new().with_background_color(Color::RED);
    for (name, direction) in [
        ("several words of a name", TextDirection::Ltr),
        (HEBREW, TextDirection::Rtl),
    ] {
        let whole = laid_out(painter(TextSpan::new(name)), f64::INFINITY);
        let width = (whole.width() * 0.7).round();
        for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
            for below in ["", "x"] {
                let ends_in = |end: &str| {
                    let text = format!("{name}{end}{below}");
                    let label = label(TextSpan::styled(text, red()), TextOverflow::Ellipsis);
                    let mut label = label.with_text_direction(direction).with_text_align(align);
                    label
                        .layout(&mut TextContext::new(&fonts()), width, width)
                        .expect("lays out");
                    label
                };
                let (one, two) = (ends_in("\n"), ends_in("\r\n"));
                let case = format!("{direction:?}, {align:?}, {below:?} below");
                assert_eq!(hidden(&two)[0], hidden(&one)[0], "{case}");
                assert_eq!(
                    seen(&two, 0..name.len() + 1),
                    seen(&one, 0..name.len() + 1),
                    "{case}: a selection of the line"
                );
                assert_eq!(
                    rects(&recorded(&two))[0],
                    rects(&recorded(&one))[0],
                    "{case}: the background"
                );
                for at in 0..=name.len() {
                    let caret = |painter: &TextPainter| {
                        painter.offset_for_caret(TextPosition::downstream(at))
                    };
                    assert_eq!(caret(&two), caret(&one), "{case}: a caret at {at}");
                }
                let first = |painter: &TextPainter| {
                    let paragraph = painted(painter);
                    let run = paragraph.runs().next().expect("a run");
                    run.glyphs()
                        .iter()
                        .map(|glyph| (glyph.id, glyph.x))
                        .collect::<Vec<_>>()
                };
                let (one, two) = (first(&one), first(&two));
                assert!(
                    one.iter().all(|glyph| two.contains(glyph)),
                    "{case}: {two:?} against {one:?}"
                );
            }
        }
    }
}

/// A box too narrow for one character beside the ellipsis shows the ellipsis alone, and one too
/// narrow for that is as wide as it says. The least width a text asks for has room for the
/// ellipsis, or for the whole text where that is narrower.
#[test]
pub(crate) fn a_box_without_room_shows_the_ellipsis_alone() {
    let ellipsis = ellipsis_width();
    for overflow in CUTS {
        for (width, says) in [(0.0, 0.0), (1.0, 1.0), (ellipsis + 1.0, ellipsis)] {
            let cut = laid_out(label(TextSpan::new("Wide words"), overflow), width);
            assert_eq!(
                hidden(&cut),
                std::slice::from_ref(&(0..10)),
                "{overflow:?} at {width}"
            );
            assert!((cut.width() - says).abs() < 0.01, "{overflow:?} at {width}");
            assert_eq!(cut.line_metrics().len(), 1);
            let glyphs: usize = painted(&cut).runs().map(|run| run.glyphs().len()).sum();
            assert_eq!(glyphs, 1, "{overflow:?} at {width}: the ellipsis alone");
        }
        let mut ctx = TextContext::new(&fonts());
        let mut least = |text: &str, overflow| {
            let asked = painter(TextSpan::new(text)).with_overflow(overflow);
            asked.min_intrinsic_width(&mut ctx).expect("measures")
        };
        let narrow = least("i", TextOverflow::Visible);
        assert!(
            narrow < ellipsis,
            "premise: a letter narrower than the ellipsis"
        );
        assert_eq!(least("i", overflow), narrow);
        assert_eq!(least("", overflow), 0.0);
        assert!((least("i i i i i", overflow) - ellipsis).abs() < 0.01);
        let word = least("i Wider", TextOverflow::Visible);
        assert_eq!(least("i Wider", overflow), word);
        let own = laid_out(label(TextSpan::new("i"), overflow), narrow);
        assert_eq!(
            hidden(&own),
            Vec::<Range<usize>>::new(),
            "a box as wide as the text asks for shows it"
        );
    }
}

/// Where the ellipsis is seen beside what is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Left,
    Right,
    /// Right of the start that is kept, left of the end, or the other way about.
    Between,
}

/// The ellipsis stands where the text goes on: beside the letter that is hidden next, on the side
/// it has in the whole line, whichever way the letters and the paragraph read. The line that is
/// left is placed by its alignment as any line that ends hard is.
#[test]
pub(crate) fn the_ellipsis_stands_where_the_text_goes_on() {
    use TextDirection::{Ltr, Rtl};
    use TextOverflow::{Ellipsis, MiddleEllipsis, StartEllipsis};
    let latin = "A long name";
    let behind_a_word = format!("{} file {HEBREW} {HEBREW}", &HEBREW[..8]);
    let behind_a_number = format!("{} 1234 {HEBREW} {HEBREW}", &HEBREW[..8]);
    // The text, how the paragraph reads, what is hidden, about how much of the text its box has
    // room for, and where the ellipsis is beside what is kept next to it.
    let rows: [(&str, &str, TextDirection, TextOverflow, f64, Side); 13] = [
        ("in a word", latin, Ltr, Ellipsis, 0.4, Side::Right),
        (
            "between two words",
            "A long name",
            Ltr,
            Ellipsis,
            0.75,
            Side::Right,
        ),
        (
            "left to right in right to left",
            latin,
            Rtl,
            Ellipsis,
            0.5,
            Side::Right,
        ),
        ("right to left", HEBREW, Rtl, Ellipsis, 0.5, Side::Left),
        (
            "right to left in left to right",
            HEBREW,
            Ltr,
            Ellipsis,
            0.5,
            Side::Left,
        ),
        (
            "behind a word of the other",
            &behind_a_word,
            Rtl,
            Ellipsis,
            0.52,
            Side::Left,
        ),
        (
            "behind a number",
            &behind_a_number,
            Rtl,
            Ellipsis,
            0.52,
            Side::Left,
        ),
        ("the start", latin, Ltr, StartEllipsis, 0.5, Side::Left),
        (
            "the start, right to left",
            HEBREW,
            Rtl,
            StartEllipsis,
            0.5,
            Side::Right,
        ),
        (
            "the start in the other",
            HEBREW,
            Ltr,
            StartEllipsis,
            0.5,
            Side::Right,
        ),
        ("the middle", latin, Ltr, MiddleEllipsis, 0.6, Side::Between),
        (
            "the middle, right to left",
            HEBREW,
            Rtl,
            MiddleEllipsis,
            0.7,
            Side::Between,
        ),
        (
            "the middle in the other",
            HEBREW,
            Ltr,
            MiddleEllipsis,
            0.7,
            Side::Between,
        ),
    ];
    for (name, text, direction, overflow, room, side) in rows {
        let own = |overflow| label(TextSpan::new(text), overflow).with_text_direction(direction);
        let whole = laid_out(own(TextOverflow::Visible), f64::INFINITY).width();
        let width = whole * room;
        for align in [
            TextAlign::Start,
            TextAlign::End,
            TextAlign::Left,
            TextAlign::Right,
            TextAlign::Center,
            TextAlign::Justify,
        ] {
            let at = format!("{name}, {align:?}");
            let mut cut = own(overflow).with_text_align(align);
            cut.layout(&mut TextContext::new(&fonts()), width, width)
                .expect("lays out");
            let [range] = &hidden(&cut)[..] else {
                panic!("{at}: one line is cut");
            };
            let ellipsis = seen(&cut, range.clone());
            assert!(
                ((ellipsis.1 - ellipsis.0) - ellipsis_width()).abs() < 0.01,
                "{at}: the hidden text is as wide as the ellipsis"
            );
            // The letters next to the hidden ones, on either side of them in the text.
            let before = text[..range.start]
                .char_indices()
                .rfind(|(_, letter)| !letter.is_whitespace())
                .map(|(at, letter)| seen(&cut, at..at + letter.len_utf8()));
            let after = text[range.end..]
                .chars()
                .next()
                .map(|letter| seen(&cut, range.end..range.end + letter.len_utf8()));
            let is_left_of = |a: (f64, f64), b: (f64, f64)| a.1 <= b.0 + 0.01;
            let found = match (before, after) {
                (Some(kept), None) | (None, Some(kept)) if is_left_of(ellipsis, kept) => Side::Left,
                (Some(kept), None) | (None, Some(kept)) if is_left_of(kept, ellipsis) => {
                    Side::Right
                }
                (Some(before), Some(after))
                    if is_left_of(before, ellipsis) && is_left_of(ellipsis, after)
                        || is_left_of(after, ellipsis) && is_left_of(ellipsis, before) =>
                {
                    Side::Between
                }
                _ => panic!("{at}: {ellipsis:?} beside {before:?} and {after:?}"),
            };
            assert_eq!(found, side, "{at}");

            // Nothing stands between what is seen: the line is one stretch, set as it is aligned.
            let line = &cut.line_metrics()[0];
            let (left, right) = seen(&cut, 0..text.len());
            assert!((right - left - line.width).abs() < 0.02, "{at}: no gap");
            let free = width - (right - left);
            let to_the_left = match align {
                TextAlign::Right => free,
                TextAlign::Center => free / 2.0,
                TextAlign::End if direction == Ltr => free,
                TextAlign::Start | TextAlign::Justify if direction == Rtl => free,
                _ => 0.0,
            };
            assert!((left - to_the_left).abs() < 0.02, "{at}: starts at {left}");
        }
    }
}

/// A cut line is as high as what it shows makes it, and the lines below it follow: a span larger
/// than the rest counts where some of it is shown and not where it is hidden whole.
#[test]
pub(crate) fn a_cut_line_has_the_box_of_what_it_shows() {
    let sized = |size: f64| TextStyle::new().with_font_size(size);
    // Eleven letters of 14, five of 40, and a line below.
    let text = || {
        TextSpan::styled("small words ", sized(14.0))
            .with_child(TextSpan::styled("LARGE", sized(40.0)))
            .with_child(TextSpan::styled("\nbelow", sized(14.0)))
    };
    let whole = laid_out(label(text(), TextOverflow::Visible), f64::INFINITY);
    let small = laid_out(
        label(
            TextSpan::styled("small", sized(14.0)),
            TextOverflow::Visible,
        ),
        f64::INFINITY,
    );
    let (high, low) = (
        whole.line_metrics()[0].height,
        small.line_metrics()[0].height,
    );
    assert!(
        high > low + 10.0,
        "premise: a larger span makes a higher line"
    );
    let before_large = advance(&whole, 0..12);
    for (name, overflow, width, height) in [
        ("hidden whole", TextOverflow::Ellipsis, before_large, low),
        (
            "shown in part",
            TextOverflow::Ellipsis,
            before_large + 60.0,
            high,
        ),
        (
            "at the end that is kept",
            TextOverflow::StartEllipsis,
            60.0,
            high,
        ),
        ("on both sides", TextOverflow::MiddleEllipsis, 100.0, high),
        ("the ellipsis alone", TextOverflow::Ellipsis, 1.0, low),
    ] {
        let cut = laid_out(label(text(), overflow), width);
        let lines = cut.line_metrics();
        assert_eq!(lines[0].height, height, "{name}");
        let below = cut.line_bounds(1).expect("a line below");
        for (is, expected) in [
            (below.top, height),
            (below.bottom, height + low),
            (cut.height(), height + low),
        ] {
            assert!(
                (is - expected).abs() < 0.01,
                "{name}: {is} and not {expected}"
            );
        }
        let shown = if height == high { &whole } else { &small };
        assert_eq!(
            lines[0].baseline,
            shown.line_metrics()[0].baseline,
            "{name}"
        );
        let first_run = painted(&cut);
        let glyph_line = first_run.runs().next().expect("a run").baseline();
        assert!(
            (f64::from(glyph_line) - lines[0].baseline).abs() < 0.01,
            "{name}: the glyphs stand on the line's baseline"
        );
    }
}

/// What `painter` records.
fn recorded(painter: &TextPainter) -> DisplayList {
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    canvas.finish()
}

fn rects(list: &DisplayList) -> Vec<Rect<f64>> {
    let rects = list.iter().filter_map(|command| match &command.op {
        DrawOp::Rect { rect, .. } => Some(*rect),
        _ => None,
    });
    rects.collect()
}

/// The colour behind a text reaches under the white space its lines end with, and the box a text is
/// measured to draw in has it, cut by an ellipsis or not.
#[test]
pub(crate) fn what_is_drawn_behind_hanging_space_is_measured() {
    let coloured = TextStyle::new().with_background_color(Color::RED);
    let shallow = format!("a line    \nwith what it ends with{}", " ".repeat(20));
    for (text, wrap, width) in [
        (shallow.as_str(), TextWrap::NoWrap, 200.0),
        (shallow.as_str(), TextWrap::Wrap, 60.0),
        ("one incomprehensibility   ", TextWrap::Wrap, 60.0),
        ("a\nb          \n", TextWrap::Wrap, 30.0),
    ] {
        for (align, direction) in [
            (TextAlign::Start, TextDirection::Ltr),
            (TextAlign::Start, TextDirection::Rtl),
            (TextAlign::Center, TextDirection::Ltr),
        ] {
            let text = TextSpan::styled(text, coloured.clone());
            let painter = painter(text).with_wrap(wrap).with_text_align(align);
            let painter = painter.with_overflow(TextOverflow::Ellipsis);
            let painter = laid_out(painter.with_text_direction(direction), width);
            let measured = extent(&mut MeasuringCanvas::new(), &painter);
            let drawn = rects(&recorded(&painter));
            assert_ne!(drawn.len(), 0);
            for rect in drawn {
                assert!(
                    measured.contains_rect(&rect),
                    "{wrap:?}, {align:?}, {direction:?} in {width}: {rect:?} of {measured:?}"
                );
            }
        }
    }
}

/// The ellipsis is painted as the text of the root is, not as the span it follows: in its colour,
/// its weight and its size, over its background, under its decoration and with its shadow, and the
/// ink of the paragraph holds it.
#[test]
pub(crate) fn the_ellipsis_is_painted_as_the_root_is() {
    let child = "the child is long enough to be cut";
    let red = Color::rgb(200, 0, 0);
    let two = |root: TextStyle, of_child: TextStyle| {
        TextSpan::styled("Root, ", root).with_child(TextSpan::styled(child, of_child))
    };
    let cut = |text: TextSpan| laid_out(label(text, TextOverflow::Ellipsis), 120.0);
    let plain = TextStyle::new;

    let coloured = cut(two(
        plain().with_color(red),
        plain().with_color(Color::GREEN),
    ));
    let place = seen(&coloured, hidden(&coloured)[0].clone());
    let paragraph = painted(&coloured);
    let runs: Vec<_> = paragraph.runs().collect();
    let last = runs.last().expect("the ellipsis is a run");
    assert_eq!(last.fill(), None, "the fill of the command");
    assert_eq!(last.glyphs().len(), 1);
    assert!((f64::from(last.glyphs()[0].x) - place.0).abs() < 0.01);
    let ink = paragraph.ink_bounds().expect("faces with bounds");
    assert!(
        ink.right() > place.1,
        "{ink:?} holds the ellipsis at {place:?}"
    );

    let sized = cut(two(
        plain().with_font_size(12.0),
        plain().with_font_size(20.0),
    ));
    let paragraph = painted(&sized);
    assert_eq!(
        paragraph.runs().last().map(|run| run.font_size()),
        Some(12.0)
    );

    // Its background, shadow and decoration are the root's: with a root that has none, nothing is
    // drawn where the ellipsis is, and with one that does, the drawing reaches past it.
    let highlighted = |color| plain().with_background_color(color);
    let shadow = Shadow::new(Color::BLACK, Offset::new(0.0, 30.0), 0.0);
    for (name, style) in [
        ("background", highlighted(Color::GREEN)),
        (
            "decoration",
            plain().with_decoration(TextDecoration::UNDERLINE),
        ),
    ] {
        let of_root = cut(two(style.clone(), plain()));
        let of_child = cut(two(plain(), style));
        let ends = |painter: &TextPainter| {
            let drawn = rects(&recorded(painter));
            assert!(!drawn.is_empty(), "{name}: drawn as rectangles");
            drawn.iter().map(Rect::right).fold(0.0, f64::max)
        };
        let place = seen(&of_root, hidden(&of_root)[0].clone());
        assert!(
            (ends(&of_root) - place.1).abs() < 0.6,
            "{name}: under the ellipsis"
        );
        assert!(
            (ends(&of_child) - place.0).abs() < 0.6,
            "{name}: up to the ellipsis"
        );
    }
    let shadowed = |text| {
        let list = recorded(&cut(text));
        let shadow = list.iter().find_map(|command| match &command.op {
            DrawOp::ParagraphShadow { paragraph, .. } => Some(std::sync::Arc::clone(paragraph)),
            _ => None,
        });
        let first = shadow.expect("the text casts a shadow");
        first.runs().map(|run| run.glyphs().len()).sum::<usize>()
    };
    let all = painted(&cut(two(plain(), plain())));
    let all: usize = all.runs().map(|run| run.glyphs().len()).sum();
    let (of_root, of_child) = (
        shadowed(two(plain().with_shadow(shadow), plain())),
        shadowed(two(plain(), plain().with_shadow(shadow))),
    );
    assert_eq!(of_root, all, "the child has the root's shadow too");
    assert_eq!(
        of_child,
        all - "Root, ".len() - 1,
        "the child's letters alone"
    );

    // A recolour of the root is of the command alone.
    let mut painter = coloured;
    let before = painted(&painter);
    let other = two(
        plain().with_color(Color::BLUE),
        plain().with_color(Color::GREEN),
    );
    assert_eq!(painter.set_text(Some(other.into())), Invalidation::Paint);
    assert!(std::sync::Arc::ptr_eq(&before, &painted(&painter)));
}

pub(crate) fn in_box(
    painter: &mut TextPainter,
    ctx: &mut TextContext,
    width: f64,
    max_height: f64,
) {
    let constraints = TextConstraints::of_width(0.0, width).with_max_height(max_height);
    TextMeasurement::new(ctx, &TextSizing::fixed())
        .layout(painter, constraints)
        .expect("lays out");
}

/// A text an ellipsis cuts keeps the lines that end within the height of its box, one at least, and
/// no more than it is told to. A dry layout and a dry baseline are of the same lines, a box that
/// changes in height alone has them at once, and no height cuts a text that is only clipped.
#[test]
pub(crate) fn a_box_keeps_the_lines_it_is_high_for() {
    let mut ctx = TextContext::new(&fonts());
    let set = |overflow| painter(TextSpan::new(PROSE)).with_overflow(overflow);
    let whole = laid_out(set(TextOverflow::Visible), 96.0);
    let (all, line) = (whole.line_metrics().len(), whole.line_metrics()[0].height);
    assert!(all > 4, "premise: the text has lines to lose");
    let mut moved = set(TextOverflow::Ellipsis);
    for (name, height, max_lines, kept) in [
        ("none", 0.0, None, 1),
        ("less than one", line * 0.5, None, 1),
        ("three", line * 3.0, None, 3),
        ("three, by a rounding less", line * 3.0 - 0.005, None, 3),
        ("almost three", line * 3.0 - 0.1, None, 2),
        ("three of at most two", line * 3.0, Some(2), 2),
        ("two of at most three", line * 2.0, Some(3), 2),
        ("any", f64::INFINITY, None, all),
        ("a thousand", line * 1000.0, None, all),
    ] {
        let mut fresh = set(TextOverflow::Ellipsis).with_max_lines(max_lines);
        in_box(&mut fresh, &mut TextContext::new(&fonts()), 96.0, height);
        assert_eq!(fresh.line_metrics().len(), kept, "{name}");
        assert_eq!(hidden(&fresh).is_empty(), kept == all, "{name}");
        moved.set_max_lines(max_lines);
        in_box(&mut moved, &mut ctx, 96.0, height);
        assert_eq!(moved.size(), fresh.size(), "{name}: moved in height alone");
        assert_eq!(
            hidden(&moved),
            hidden(&fresh),
            "{name}: moved in height alone"
        );

        let constraints = TextConstraints::of_width(0.0, 96.0).with_max_height(height);
        let dry = set(TextOverflow::Ellipsis).with_max_lines(max_lines);
        let sizing = TextSizing::fixed();
        let mut measurement = TextMeasurement::new(&mut ctx, &sizing);
        assert_eq!(
            measurement.dry_size(&dry, constraints).expect("measures"),
            fresh.size(),
            "{name}: dry"
        );
        assert_eq!(
            measurement
                .dry_baseline(&dry, constraints, TextBaseline::Alphabetic)
                .expect("measures"),
            Some(fresh.compute_distance_to_actual_baseline(TextBaseline::Alphabetic)),
            "{name}: dry baseline"
        );
    }
    for overflow in [TextOverflow::Visible, TextOverflow::Clip] {
        let mut text = set(overflow);
        in_box(&mut text, &mut ctx, 96.0, line);
        assert_eq!(
            text.line_metrics().len(),
            all,
            "{overflow:?} keeps every line"
        );
        assert_eq!(hidden(&text), Vec::<Range<usize>>::new());
    }

    // Where only blanks are left below there is nothing to tell the reader.
    let mut blank = painter(TextSpan::new("One line\n  \n ")).with_overflow(TextOverflow::Ellipsis);
    in_box(&mut blank, &mut ctx, 200.0, line);
    assert_eq!((blank.line_metrics().len(), hidden(&blank)), (1, vec![]));

    // Lines of two heights are kept while they end within the box.
    let sized = |size: f64| TextStyle::new().with_font_size(size);
    let mixed = TextSpan::styled("small\n", sized(14.0))
        .with_child(TextSpan::styled("LARGE\n", sized(40.0)))
        .with_child(TextSpan::styled("small again\nand more", sized(14.0)));
    let whole = laid_out(painter(mixed.clone()), 300.0);
    let bottoms: Vec<f64> = (0..4)
        .map(|line| whole.line_bounds(line).expect("four lines").bottom)
        .collect();
    for (kept, height) in [
        (1, 0.0),
        (1, bottoms[0] + 1.0),
        (2, bottoms[1]),
        (3, bottoms[2] + 1.0),
    ] {
        let mut cut = painter(mixed.clone()).with_overflow(TextOverflow::Ellipsis);
        in_box(&mut cut, &mut ctx, 300.0, height);
        assert_eq!(cut.line_metrics().len(), kept, "in a box {height} high");
        assert_eq!(hidden(&cut).len(), 1, "in a box {height} high");
    }

    // A line a height leaves out at one width is back at a width that hides what made it high.
    let high = TextSpan::styled("abc\nsmall words ", sized(14.0))
        .with_child(TextSpan::styled("LARGE", sized(40.0)));
    let mut dragged = label(high.clone(), TextOverflow::Ellipsis);
    let mut counts = BTreeSet::new();
    for width in (20..=300).rev().step_by(4).map(f64::from) {
        let mut fresh = label(high.clone(), TextOverflow::Ellipsis);
        in_box(&mut fresh, &mut TextContext::new(&fonts()), width, 40.0);
        in_box(&mut dragged, &mut ctx, width, 40.0);
        assert_eq!(dragged.size(), fresh.size(), "dragged to {width}");
        assert_eq!(hidden(&dragged), hidden(&fresh), "dragged to {width}");
        counts.insert(fresh.line_metrics().len());
    }
    assert_eq!(counts, BTreeSet::from([1, 2]));

    // A break of its own size makes its line and an empty one behind it as high as text would.
    let spaced = TextSpan::styled("one\ntwo", sized(14.0))
        .with_child(TextSpan::styled("\n", sized(40.0)))
        .with_child(TextSpan::styled("three\nfour", sized(14.0)));
    for wrap in [TextWrap::Wrap, TextWrap::NoWrap] {
        let set = |overflow| {
            painter(spaced.clone())
                .with_wrap(wrap)
                .with_overflow(overflow)
        };
        let whole = laid_out(set(TextOverflow::Visible), 300.0);
        let bottoms: Vec<f64> = (0..4)
            .map(|line| whole.line_bounds(line).expect("four lines").bottom)
            .collect();
        for (kept, height) in [
            (1, bottoms[0]),
            // The line of the break is as low as its text once the ellipsis ends it.
            (2, bottoms[0] * 2.0 + 0.5),
            (2, bottoms[1]),
            (3, bottoms[2]),
            (4, bottoms[3]),
        ] {
            let mut cut = set(TextOverflow::Ellipsis);
            in_box(&mut cut, &mut ctx, 300.0, height);
            let lines = cut.line_metrics().len();
            assert_eq!(lines, kept, "{wrap:?}, in a box {height} high");
            assert!(cut.height() <= height + 0.01, "{wrap:?}, {height} high");
        }
    }
}

/// To a reader the ellipsis is one character that spans the hidden text: a caret in that text
/// stands in it, a hit answers the nearer end, a selection of the text highlights it, and
/// a word that is cut is still the whole word.
#[test]
pub(crate) fn the_ellipsis_is_the_place_of_the_hidden_text() {
    let text = "report-2027.pdf";
    let whole = laid_out(
        label(TextSpan::new(text), TextOverflow::Visible),
        f64::INFINITY,
    );
    let middle = laid_out(
        label(TextSpan::new(text), TextOverflow::MiddleEllipsis),
        whole.width() * 0.7,
    );
    let [range] = &hidden(&middle)[..] else {
        panic!("the name is cut");
    };
    assert!(range.start > 0 && range.end < text.len());
    let (left, right) = seen(&middle, range.clone());
    let caret = |at: usize| middle.offset_for_caret(TextPosition::downstream(at)).dx;
    for at in range.clone() {
        let stands = caret(at);
        assert!(
            (left - 0.01..=right + 0.01).contains(&stands),
            "a caret at {at} stands at {stands}, the ellipsis from {left} to {right}"
        );
    }
    assert!(
        (caret(range.end) - right).abs() < 0.01,
        "the kept end follows"
    );
    // The letters behind the ellipsis are drawn where the text says they are.
    let drawn = painted(&middle);
    let runs = drawn.runs().filter(|run| run.glyphs().len() > 1);
    let last = runs.filter_map(|run| run.glyphs().last().map(|glyph| f64::from(glyph.x)));
    let last = last.fold(0.0, f64::max);
    let stands = caret(text.len() - 1);
    assert!((last - stands).abs() < 0.01, "{last}, not {stands}");
    let hit = |x: f64| middle.position_for_offset(Offset::new(x, 5.0)).offset;
    let quarter = (right - left) / 4.0;
    assert_eq!(hit(left + quarter), range.start);
    assert_eq!(hit(right - quarter), range.end);
    let all = middle.boxes_for_selection(0, text.len());
    let covered: f64 = all.iter().map(|text| text.rect.width()).sum();
    assert!(
        (covered - middle.width()).abs() < 0.01,
        "a selection has no gap"
    );

    // Cut at its start, the line is one of the whole text.
    let end = laid_out(
        label(TextSpan::new(text), TextOverflow::StartEllipsis),
        80.0,
    );
    assert_eq!(hidden(&end)[0].start, 0);
    let lines = end.line_metrics();
    let ranges = lines.iter().map(|line| (line.start_index, line.end_index));
    assert_eq!(ranges.collect::<Vec<_>>(), [(0, text.len())]);

    let words = "one incomprehensibility";
    let cut = laid_out(label(TextSpan::new(words), TextOverflow::Ellipsis), 80.0);
    let [range] = &hidden(&cut)[..] else {
        panic!("the word is cut");
    };
    for at in [5, range.start, range.end - 2] {
        let word = cut.word_boundary(TextPosition::downstream(at));
        assert_eq!((word.start, word.end), (4, words.len()), "the word at {at}");
    }

    // The hard break that ends a cut line is not hidden with it: a caret behind it is on the line
    // below. Where the lines below are left out it is.
    let two = "one incomprehensibility\nbelow";
    let cut = laid_out(label(TextSpan::new(two), TextOverflow::Ellipsis), 80.0);
    assert_eq!(hidden(&cut)[0].end, words.len());
    let behind = TextPosition::downstream(words.len() + 1);
    assert_eq!(cut.line_of(behind), 1);
    assert_eq!(cut.offset_for_caret(behind).dx, 0.0);
    let first = laid_out(
        label(TextSpan::new(two), TextOverflow::Ellipsis).with_max_lines(Some(1)),
        80.0,
    );
    assert_eq!(hidden(&first)[0].end, two.len());
    assert_eq!(first.line_of(behind), 0);

    // A text cut at its edge is laid out whole: nothing stands for any of it.
    let clipped = laid_out(label(TextSpan::new(words), TextOverflow::Clip), 80.0);
    assert_eq!(hidden(&clipped), Vec::<Range<usize>>::new());
    assert_eq!(clipped.width(), 80.0);
    assert!(
        clipped
            .offset_for_caret(TextPosition::downstream(words.len()))
            .dx
            > 80.0
    );
}

/// Dragged over widths that cut it anew, a label is shaped once and the ellipsis of its style is
/// shared: nothing is shaped again, nothing is broken again, and while nobody reads the label
/// nothing is asked of the heap.
#[test]
pub(crate) fn a_drag_of_a_cut_label_shapes_nothing() {
    assert!(CountingAllocator::is_installed());
    let wrapped = |overflow| {
        painter(TextSpan::new(PROSE))
            .with_max_lines(Some(2))
            .with_overflow(overflow)
    };
    let one_line = |overflow| label(TextSpan::new(PROSE), overflow);
    for overflow in CUTS {
        let sets: [(&str, &dyn Fn() -> TextPainter); 2] = [
            ("wrapped", &|| wrapped(overflow)),
            ("one line", &|| one_line(overflow)),
        ];
        for (name, set) in sets {
            let fonts = fonts();
            let mut dragged = set();
            let mut ctx = TextContext::new(&fonts);
            dragged.layout(&mut ctx, 0.0, 300.0).expect("lays out");
            // The first width that moves the lines reads where they may end.
            dragged.layout(&mut ctx, 0.0, 150.0).expect("lays out");
            dragged.layout(&mut ctx, 0.0, 140.0).expect("lays out");
            let (shaped, broken) = (text_context_shapings(&ctx), text_context_rebreaks(&ctx));
            let mut cuts = Vec::new();
            for step in 0..60 {
                let width = 60.0 + f64::from(step) * 2.0;
                let (asked, ()) = HeapCounts::during(|| {
                    dragged.layout(&mut ctx, 0.0, width).expect("lays out");
                });
                assert_eq!(
                    asked.allocations, 0,
                    "{name}, {overflow:?} at {width}, unread"
                );
                cuts.extend(hidden(&dragged));
            }
            cuts.dedup();
            assert!(
                cuts.len() > 10,
                "{name}, {overflow:?}: premise: the cut moves"
            );
            assert_eq!(text_context_shapings(&ctx), shaped, "{name}, {overflow:?}");
            assert_eq!(text_context_rebreaks(&ctx), broken, "{name}, {overflow:?}");
            let mut fresh_ctx = keeping_nothing(&fonts);
            let mut fresh = set();
            fresh.layout(&mut fresh_ctx, 0.0, 178.0).expect("lays out");
            assert_eq!(
                everything(&dragged, &mut ctx, PROSE.len()),
                everything(&fresh, &mut fresh_ctx, PROSE.len()),
                "{name}, {overflow:?}"
            );
        }
    }
    // The labels of one style have one ellipsis between them.
    let mut ctx = TextContext::new(&fonts());
    for (at, name) in ["First label", "Second label", "Third label", "Fourth"]
        .into_iter()
        .enumerate()
    {
        let before = text_context_shapings(&ctx);
        label(TextSpan::new(name), TextOverflow::Ellipsis)
            .layout(&mut ctx, 0.0, 40.0)
            .expect("lays out");
        let shaped = text_context_shapings(&ctx) - before;
        // The cache keeps what it sees a second time.
        assert_eq!(shaped, if at < 2 { 2 } else { 1 }, "{name}");
    }
}

/// A cut label whose text holds a character that moves the pen back, dragged pixel by pixel, hides
/// what a fresh one hides: the box has room for the character before that one too.
#[test]
pub(crate) fn a_drag_over_letters_set_back_hides_what_a_fresh_label_does() {
    let style = |size, spacing| {
        let style = TextStyle::new().with_font_size(size);
        style.with_letter_spacing(spacing)
    };
    let text = TextSpan::new("")
        .with_child(TextSpan::new("1,234.5n\u{a0}").with_style(style(10.0, -3.0)))
        .with_child(TextSpan::new("a long word").with_style(style(32.0, -3.0)));
    let fonts = fonts();
    for overflow in CUTS {
        let mut moved = label(text.clone(), overflow);
        let mut ctx = TextContext::new(&fonts);
        let mut cuts = BTreeSet::new();
        for width in (600..=1700)
            .rev()
            .step_by(3)
            .map(|tenths| f64::from(tenths) / 10.0)
        {
            moved.layout(&mut ctx, 0.0, width).expect("lays out");
            let mut fresh = label(text.clone(), overflow);
            fresh
                .layout(&mut keeping_nothing(&fonts), 0.0, width)
                .expect("lays out");
            assert_eq!(hidden(&moved), hidden(&fresh), "{overflow:?} in {width}");
            assert_eq!(moved.size(), fresh.size(), "{overflow:?} in {width}");
            cuts.extend(hidden(&fresh).into_iter().map(|cut| (cut.start, cut.end)));
        }
        assert!(cuts.len() > 5, "{overflow:?}: {cuts:?}");
    }
}
