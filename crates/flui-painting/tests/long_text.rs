//! A text laid out in blocks answers what the same text answers as one paragraph,
//! after any run of edits, and an edit shapes the blocks it touches alone.

use std::ops::Range;

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{TextDirection, TextScaleProfile, TextSize, TextSizeRequest};
use flui_painting::styling::{Color, Shadow};
use flui_painting::testing::{text_context_lends, text_context_rebreaks, text_context_shapings};
use flui_painting::typography::{
    FontWeight, TextAlign, TextBaseline, TextDecoration, TextLanguage, TextPosition, TextSpan,
    TextStyle,
};
use flui_painting::{
    Canvas, DisplayList, DrawOp, FontCollection, Invalidation, LongTextPainter, MeasuringCanvas,
    ShapedParagraph, TextContext, TextMeasurement, TextMeasurementError, TextPainter, TextSizing,
};
use proptest::collection::vec;
use proptest::prelude::{ProptestConfig, any};
use proptest::sample::select;
use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};

use crate::text_rewrap::keeping_nothing;

/// Everything a layout is made from.
#[derive(Clone, Debug)]
struct Setting {
    style: TextStyle,
    align: TextAlign,
    direction: TextDirection,
    /// The least and the most width.
    widths: (f64, f64),
    weight: i32,
    language: Option<TextLanguage>,
    sizing: TextSizing,
}

impl Setting {
    fn plain(width: f64) -> Self {
        Self {
            style: TextStyle::new().with_font_size(16.0),
            align: TextAlign::Start,
            direction: TextDirection::Ltr,
            widths: (width, width),
            weight: 0,
            language: None,
            sizing: TextSizing::fixed(),
        }
    }
}

fn lay_out(painter: &mut LongTextPainter, context: &mut TextContext, widths: (f64, f64)) {
    painter
        .layout(
            &mut TextMeasurement::new(context, &TextSizing::fixed()),
            widths.0,
            widths.1,
        )
        .expect("lays out");
}

/// `text` as one paragraph.
fn as_one(text: &str, setting: &Setting, context: &mut TextContext) -> TextPainter {
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(text, setting.style.clone()))
        .with_text_align(setting.align)
        .with_text_direction(setting.direction)
        .with_text_sizing(Some(setting.sizing.clone()));
    painter.set_font_weight_adjustment(setting.weight);
    let _ = painter.set_language(setting.language);
    painter
        .layout(context, setting.widths.0, setting.widths.1)
        .expect("lays out");
    painter
}

/// A painter of `text`, not laid out.
fn in_blocks(text: &str, setting: &Setting) -> LongTextPainter {
    let mut painter = LongTextPainter::new(text, setting.style.clone(), setting.direction);
    let _ = painter.set_text_align(setting.align);
    let _ = painter.set_text_sizing(Some(setting.sizing.clone()));
    let _ = painter.set_font_weight_adjustment(setting.weight);
    let _ = painter.set_language(setting.language);
    painter
}

fn everywhere() -> Range<f64> {
    f64::NEG_INFINITY..f64::INFINITY
}

/// How far apart two heights may be: one paragraph adds its lines up in `f32`.
const ROUNDING: f64 = 1e-2;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < ROUNDING
}

/// A glyph or its shadow as a raster at one scale draws it: its face, id, x and row of pixels,
/// or no row where the two sums round on opposite sides of a half.
type Drawn = (String, u16, u32, Option<f64>);

fn glyphs(list: &DisplayList, scale: f64) -> Vec<Drawn> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph, offset, ..
            }
            | DrawOp::ParagraphShadow {
                paragraph, offset, ..
            } => Some((paragraph, offset)),
            _ => None,
        })
        .flat_map(|(paragraph, offset)| {
            paragraph.runs().flat_map(move |run| {
                let baseline = f64::from(run.baseline()) * scale;
                let clear = (baseline.rem_euclid(1.0) - 0.5).abs() > ROUNDING;
                let row = (offset.dy * scale).floor() + baseline.round();
                run.glyphs().iter().map(move |glyph| {
                    let face = format!("{:?} {:?}", run.face().key(), run.font_size());
                    let x = (glyph.x + offset.dx as f32).to_bits();
                    (face, glyph.id, x, clear.then_some(row))
                })
            })
        })
        .collect()
}

/// Everything the text answers in blocks and as one paragraph, compared; the first
/// answer that differs.
fn differs(blocks: &LongTextPainter, one: &TextPainter) -> Result<(), String> {
    let text = blocks.text();
    let same = |what: &str, blocks: String, one: String| {
        if blocks == one {
            Ok(())
        } else {
            Err(format!("{what}: {blocks} in blocks, {one} in one"))
        }
    };
    let (size, whole) = (blocks.size(), one.size());
    if size.width.to_bits() != whole.width.to_bits() || !near(size.height, whole.height) {
        return Err(format!("size: {size:?} in blocks, {whole:?} in one"));
    }
    for baseline in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
        same(
            "baseline",
            blocks.first_baseline(baseline).to_string(),
            one.compute_distance_to_actual_baseline(baseline)
                .to_string(),
        )?;
    }

    let mut line = 0;
    while let Some(whole) = one.line_bounds(line) {
        let bounds = blocks.line_bounds(line);
        if !bounds.as_ref().is_some_and(|bounds| {
            near(bounds.top, whole.top)
                && near(bounds.bottom, whole.bottom)
                && bounds.text == whole.text
        }) {
            return Err(format!(
                "line {line}: {bounds:?} in blocks, {whole:?} in one"
            ));
        }
        line += 1;
    }
    same(
        "lines",
        format!("{:?}", blocks.line_bounds(line)),
        "None".to_owned(),
    )?;

    for offset in 0..=text.len() + 1 {
        for position in [
            TextPosition::downstream(offset),
            TextPosition::upstream(offset),
        ] {
            let (caret, whole) = (
                blocks.offset_for_caret(position),
                one.offset_for_caret(position),
            );
            if caret.dx.to_bits() != whole.dx.to_bits() || !near(caret.dy, whole.dy) {
                return Err(format!(
                    "caret at {position:?}: {caret:?} in blocks, {whole:?} in one, line {:?}",
                    text.get(one.line_bounds(one.line_of(position)).expect("a line").text)
                ));
            }
            same(
                &format!("line of {position:?}"),
                blocks.line_of(position).to_string(),
                one.line_of(position).to_string(),
            )?;
            same(
                &format!("word at {position:?}"),
                format!("{:?}", blocks.word_boundary(position)),
                format!("{:?}", one.word_boundary(position)),
            )?;
        }
    }

    let line_height = whole.height / line as f64;
    for row in -1..=2 * line as i32 + 1 {
        // A quarter into a line and three, away from the edge the sums round at.
        let y = (f64::from(row) + 0.5) * line_height / 2.0;
        for column in -1..=9 {
            let point = Offset::new(f64::from(column) * whole.width / 8.0 + 0.3, y);
            same(
                &format!("position at {point:?}"),
                format!("{:?}", blocks.position_for_offset(point)),
                format!("{:?}", one.position_for_offset(point)),
            )?;
        }
        for shown in [0.5, 2.0, 40.0] {
            let bottom = y + shown * line_height;
            same(
                &format!("lines between {y} and {bottom}"),
                format!("{:?}", blocks.lines_between(y, bottom)),
                format!("{:?}", one.lines_between(y, bottom)),
            )?;
        }
    }

    let (nan, far) = (f64::NAN, f64::INFINITY);
    for (top, bottom) in [
        (-far, far),
        (far, -far),
        (far, far),
        (nan, nan),
        (nan, far),
        (0.0, nan),
        (whole.height + 1.0, far),
    ] {
        same(
            &format!("lines between {top} and {bottom}"),
            format!("{:?}", blocks.lines_between(top, bottom)),
            format!("{:?}", one.lines_between(top, bottom)),
        )?;
    }
    for y in [-far, far, nan] {
        let point = Offset::new(0.0, y);
        same(
            &format!("position at {point:?}"),
            format!("{:?}", blocks.position_for_offset(point)),
            format!("{:?}", one.position_for_offset(point)),
        )?;
    }

    for (start, end) in [
        (0, text.len()),
        (0, 0),
        (text.len() / 3, text.len() / 2),
        (text.len() / 2, text.len()),
        (1, text.len() + 5),
    ] {
        let of = |boxes: Vec<flui_painting::typography::TextBox>| {
            boxes
                .into_iter()
                .map(|text_box| {
                    let (rect, tops) = (text_box.rect, |y: f64| (y * 10.0).round() / 10.0);
                    format!(
                        "{} {} {} {} {:?}",
                        rect.left(),
                        rect.right(),
                        tops(rect.top()),
                        tops(rect.bottom()),
                        text_box.direction
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        same(
            &format!("boxes of {start}..{end}"),
            of(blocks.boxes_for_selection(start, end)),
            of(one.boxes_for_selection(start, end)),
        )?;
    }

    let runs = |start: usize, line: &flui_painting::typography::TextLineLayout| {
        let runs: Vec<String> = line
            .runs
            .iter()
            .map(|run| {
                let characters: Vec<_> = run
                    .characters
                    .iter()
                    .map(|character| {
                        let range = &character.range;
                        (
                            range.start + start..range.end + start,
                            character.left,
                            character.right,
                        )
                    })
                    .collect();
                format!("{:?} {characters:?}", run.direction)
            })
            .collect();
        format!("{} {runs:?}", line.start + start)
    };
    same(
        "runs",
        blocks
            .line_layouts()
            .flat_map(|few| few.lines.iter().map(move |line| runs(few.start, line)))
            .collect::<Vec<_>>()
            .join("\n"),
        one.line_layouts()
            .iter()
            .map(|line| runs(0, line))
            .collect::<Vec<_>>()
            .join("\n"),
    )?;

    let offset = Offset::new(3.0, 0.37);
    for scale in [1.0, 1.1, 1.25, 4.0 / 3.0, 2.0] {
        let mut canvas = (Canvas::new(), Canvas::new());
        blocks.paint(&mut canvas.0, offset, everywhere(), &[]);
        one.paint(&mut canvas.1, offset);
        let (blocks, one) = (canvas.0.finish(), canvas.1.finish());
        let (blocks, one) = (glyphs(&blocks, scale), glyphs(&one, scale));
        if blocks.len() != one.len() {
            return Err(format!(
                "{} glyphs in blocks, {} in one",
                blocks.len(),
                one.len()
            ));
        }
        for (blocks, one) in blocks.iter().zip(&one) {
            let row = blocks.3.zip(one.3).is_none_or(|(a, b)| a == b);
            if (&blocks.0, blocks.1, blocks.2) != (&one.0, one.1, one.2) || !row {
                return Err(format!(
                    "glyph at scale {scale}: {blocks:?} in blocks, {one:?} in one"
                ));
            }
        }
    }
    Ok(())
}

/// What generated texts are made of: scripts of both directions, characters of
/// several scalars, embeddings and isolates left open, and every character that
/// ends a line, a paragraph or neither.
const PIECES: &[&str] = &[
    "word",
    "AV To.",
    "a few words to wrap",
    " ",
    "   ",
    "\t",
    "e\u{301}",
    "\u{1f469}\u{200d}\u{1f467}",
    "\u{6f22}\u{5b57}",
    "\u{5e9}\u{5dc}\u{5d5}\u{5dd}",
    "\u{645}\u{631}\u{62d}\u{628}\u{627}",
    "x1 (2)",
    "\u{202e}",
    "\u{202c}",
    "\u{2067}",
    "\u{2069}",
    "\u{200b}",
    "\n",
    "\n",
    "\n",
    "\n",
    "a\n",
    "b\n\n",
    "\r",
    "\r\n",
    "\u{2029}",
    "\u{2028}",
    "\u{000B}",
    "\u{000C}",
    "\u{0085}",
];

/// `text` with a letter before every paragraph that begins with none: digits,
/// spaces and marks that begin a paragraph take their script from the text before
/// it, which may be another block's (ADR-0492 §1).
fn lettered(text: &str) -> String {
    let ends_paragraph = |c| matches!(c, '\n' | '\r' | '\u{2029}');
    let mut lettered = String::new();
    for c in text.chars() {
        let begins = lettered.is_empty() || lettered.ends_with(ends_paragraph);
        if begins && !c.is_alphabetic() && !ends_paragraph(c) {
            lettered.push('q');
        }
        lettered.push(c);
    }
    lettered
}

/// A paragraph longer than a block of several may be.
fn long_paragraph() -> String {
    "sixty-four bytes of one paragraph that wraps over several lines. ".repeat(9)
}

/// Generated pieces, `most` of them at most, and in one text of four a paragraph
/// that is a block of its own.
fn pieces(most: usize) -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy as _;
    (
        vec(select(PIECES), 0..most),
        select(vec![false, false, false, true]),
    )
        .prop_map(|(mut pieces, long)| {
            let long = if long {
                long_paragraph()
            } else {
                String::new()
            };
            pieces.insert(pieces.len() / 2, &long);
            pieces.concat()
        })
}

fn settings() -> impl proptest::strategy::Strategy<Value = Setting> {
    use proptest::strategy::Strategy as _;
    (
        select(vec![
            TextStyle::new().with_font_size(16.0),
            TextStyle::new()
                .with_font_size(13.0)
                .with_height(1.7)
                .with_letter_spacing(0.4),
            TextStyle::new()
                .with_font_size(11.5)
                .with_font_weight(FontWeight::BOLD)
                .with_color(Color::rgb(10, 20, 30))
                .with_shadow(Shadow::new(Color::BLACK, Offset::new(0.5, 1.0), 0.0)),
        ]),
        select(vec![
            TextAlign::Start,
            TextAlign::End,
            TextAlign::Center,
            TextAlign::Justify,
        ]),
        select(vec![TextDirection::Ltr, TextDirection::Rtl]),
        select(vec![
            (200.0, 200.0),
            (90.0, 90.0),
            (0.0, 200.0),
            (0.0, f64::INFINITY),
            (300.0, f64::INFINITY),
        ]),
    )
        .prop_map(|(style, align, direction, widths)| Setting {
            style,
            align,
            direction,
            widths,
            ..Setting::plain(widths.0)
        })
}

/// The same cases in every run: a rare one is not another change's failure.
fn runner(cases: u32) -> TestRunner {
    let config = ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha))
}

fn check(result: Result<(), String>) -> Result<(), proptest::test_runner::TestCaseError> {
    result.map_err(proptest::test_runner::TestCaseError::fail)
}

/// Any text answers in blocks what it answers as one paragraph: its size, lines,
/// carets, selection boxes, words, hits, runs and glyphs.
#[test]
pub(crate) fn a_long_text_answers_as_one_paragraph_does() {
    let fonts = FontCollection::new();
    let cut = std::cell::Cell::new(0);
    let run = runner(300).run(&(pieces(140), settings()), |(text, setting)| {
        let text = lettered(&text);
        let mut contexts = (keeping_nothing(&fonts), TextContext::new(&fonts));
        let one = as_one(&text, &setting, &mut contexts.0);
        let mut blocks = in_blocks(&text, &setting);
        lay_out(&mut blocks, &mut contexts.1, setting.widths);
        cut.set(cut.get() + usize::from(blocks.line_layouts().count() > 1));
        check(differs(&blocks, &one))
    });
    if let Err(failure) = run {
        panic!("{failure}");
    }
    assert!(cut.get() > 100, "{} texts were cut", cut.get());
}

/// `text` with the characters from the `from`-th on, `gone` of them, replaced by
/// `with`: positions wrap around the text, so any numbers name an edit of it.
fn edited(text: &str, from: usize, gone: usize, with: &str) -> String {
    let count = text.chars().count();
    let from = from % (count + 1);
    let byte = |nth: usize| {
        text.char_indices()
            .nth(nth)
            .map_or(text.len(), |(byte, _)| byte)
    };
    // Everything goes from the start, wherever the edit is.
    let from = if gone > count { 0 } else { from };
    let (start, end) = (byte(from), byte((from + gone).min(count)));
    format!("{}{with}{}", &text[..start], &text[end..])
}

/// After any run of edits, some of them between two layouts, at one width and then
/// another, a text answers what it answers laid out afresh; and it is in fewer than
/// twice the blocks a fresh one is in.
#[test]
pub(crate) fn an_edited_text_is_the_text_laid_out_afresh() {
    let fonts = FontCollection::new();
    let edit = (
        any::<u16>(),
        select(vec![0_usize, 0, 1, 1, 2, 7, 40, 300, usize::MAX / 2]),
        pieces(6),
        // Whether a layout follows the edit, and the width it is at.
        any::<bool>(),
        select(vec![
            None,
            None,
            None,
            Some((90.0, 90.0)),
            Some((0.0, 140.0)),
        ]),
    );
    let run = runner(200).run(
        &(pieces(140), settings(), vec(edit, 1..10)),
        |(text, mut setting, edits)| {
            let mut text = lettered(&text);
            let mut contexts = (keeping_nothing(&fonts), TextContext::new(&fonts));
            let mut blocks = in_blocks(&text, &setting);
            lay_out(&mut blocks, &mut contexts.1, setting.widths);
            for (from, gone, with, laid_out, widths) in edits {
                let after = lettered(&edited(&text, usize::from(from), gone, &with));
                let invalidation = blocks.set_text(&after, &[]);
                assert_eq!(invalidation == Invalidation::None, after == text);
                assert_eq!(blocks.text(), after);
                text = after;
                if !laid_out {
                    continue;
                }
                setting.widths = widths.unwrap_or(setting.widths);
                lay_out(&mut blocks, &mut contexts.1, setting.widths);
                let one = as_one(&text, &setting, &mut contexts.0);
                check(differs(&blocks, &one))?;
                let mut fresh = in_blocks(&text, &setting);
                lay_out(&mut fresh, &mut contexts.1, setting.widths);
                let (kept, fresh) = (blocks.line_layouts().count(), fresh.line_layouts().count());
                assert!(kept < 2 * fresh, "{kept} blocks, {fresh} afresh");
            }
            Ok(())
        },
    );
    if let Err(failure) = run {
        panic!("{failure}");
    }
}

/// `count` lines of 16 bytes: 16 of them in a block.
fn numbered(count: usize) -> String {
    use std::fmt::Write as _;
    (0..count).fold(String::new(), |mut text, line| {
        let _ = writeln!(text, "line {line:05} here");
        text
    })
}

/// An edit shapes the blocks it touches, whatever the length of the text, and
/// breaks no other's lines; a second layout does neither.
#[test]
pub(crate) fn an_edit_shapes_only_the_blocks_it_touches() {
    const LINE: usize = 16;
    let lines = |lines: usize| lines * LINE;
    assert_eq!(numbered(1).len(), LINE);
    let pasted = numbered(100);
    // What the edit puts in place of which bytes, and how many blocks that makes.
    let edits: [(&str, Range<usize>, &str, u64); 12] = [
        ("a letter", lines(500) + 3..lines(500) + 3, "x", 1),
        ("a letter gone", lines(500) + 3..lines(500) + 4, "", 1),
        ("a letter at the start", 0..0, "x", 1),
        ("a letter at the end", lines(1000)..lines(1000), "x", 1),
        ("a letter at a cut", lines(160)..lines(160), "x", 1),
        // One line more than a block holds.
        ("a break", lines(500) + 3..lines(500) + 3, "\n", 2),
        ("two lines joined", lines(501) - 1..lines(501), " ", 1),
        (
            "two lines joined at a cut",
            lines(160) - 1..lines(160),
            " ",
            2,
        ),
        ("a line pasted at a cut", lines(160)..lines(160), "one\n", 1),
        ("a paste", lines(500)..lines(500), &pasted, 8),
        ("a cut across blocks", lines(300) + 2..lines(400) + 2, "", 2),
        ("everything", 0..lines(1000), "anew", 1),
    ];
    let fonts = FontCollection::new();
    for (align, direction) in [
        (TextAlign::Start, TextDirection::Ltr),
        (TextAlign::Center, TextDirection::Rtl),
    ] {
        let setting = Setting {
            align,
            direction,
            ..Setting::plain(300.0)
        };
        for (name, range, with, most) in edits.clone() {
            let mut text = numbered(1000);
            let mut context = TextContext::new(&fonts);
            let mut blocks = in_blocks(&text, &setting);
            lay_out(&mut blocks, &mut context, setting.widths);
            text.replace_range(range, with);
            assert_eq!(blocks.set_text(&text, &[]), Invalidation::Layout);
            assert!(!blocks.has_layout(), "{name}: the text is not laid out yet");
            let count = |context: &TextContext| {
                (
                    text_context_shapings(context),
                    text_context_rebreaks(context),
                )
            };
            let before = count(&context);
            lay_out(&mut blocks, &mut context, setting.widths);
            let after = count(&context);
            let shaped = after.0 - before.0;
            assert!(
                (1..=most).contains(&shaped),
                "{name}: {shaped} blocks shaped, at most {most}"
            );
            // Placing a block's lines in its box breaks them once more.
            let placed = if align == TextAlign::Center {
                shaped
            } else {
                0
            };
            assert_eq!(after.1 - before.1, placed, "{name}: lines broken again");
            assert_eq!(blocks.set_text(&text, &[]), Invalidation::None);
            lay_out(&mut blocks, &mut context, setting.widths);
            assert_eq!(count(&context), after, "{name}: laid out already");
        }
    }
}

/// Enter after Enter in the middle of a text, and letters after them, shape a
/// block or two each and leave no trail of small blocks.
#[test]
pub(crate) fn typing_on_and_on_stays_in_a_block_or_two() {
    let setting = Setting::plain(300.0);
    let mut context = TextContext::new(&FontCollection::new());
    let mut text = numbered(400);
    let mut blocks = in_blocks(&text, &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let mut at = text.len() / 2 + 5;
    for key in "a few words\n".repeat(60).chars() {
        text.insert(at, key);
        at += key.len_utf8();
        let before = text_context_shapings(&context);
        let _ = blocks.set_text(&text, &[]);
        lay_out(&mut blocks, &mut context, setting.widths);
        assert!(
            text_context_shapings(&context) - before <= 2,
            "{key:?} at {at}"
        );
    }
    let mut fresh = in_blocks(&text, &setting);
    lay_out(&mut fresh, &mut context, setting.widths);
    let (kept, fresh) = (blocks.line_layouts().count(), fresh.line_layouts().count());
    assert!(kept <= fresh + 3, "{kept} blocks, {fresh} afresh");
}

/// The edits a block's bounds are most easily wrong after, each laid out before
/// the next: a text that empties and fills again, a block that becomes the last
/// or stops being it, and a break split by a cut.
#[test]
pub(crate) fn an_edit_at_an_end_or_a_cut_is_laid_out_afresh() {
    let long = long_paragraph();
    let lines = numbered(16);
    let with = |parts: &[&str]| parts.concat();
    let chains: [(&str, Vec<String>); 7] = [
        ("cleared", with_empty(&[&lines, &numbered(40), "one"])),
        (
            "cleared of a paragraph that is a block, its break after it",
            with_empty(&[&with(&[&long, "\n"]), &long, "\n", "\n\n", &long]),
        ),
        (
            "all of the last block gone",
            vec![
                with(&[&lines, "last"]),
                lines.clone(),
                with(&[&lines, &long]),
                lines.clone(),
                with(&[&lines, "last\n"]),
            ],
        ),
        (
            "all of the first block gone",
            vec![with(&[&lines, "last"]), "last".to_owned()],
        ),
        (
            "a LF typed after a CR at a cut, and taken out",
            vec![
                with(&[&long, "\r", &long]),
                with(&[&long, "\r\n", &long]),
                with(&[&long, "\r", &long]),
                with(&[&long, "\n", &long]),
                with(&[&long, &long]),
            ],
        ),
        (
            "a CR typed before a LF at the start of a block",
            vec![
                with(&[&long, "\n", &long]),
                with(&[&long, "\n\n", &long]),
                with(&[&long, "\r\n\n", &long]),
                with(&[&long, "\r\n\r\n", &long]),
            ],
        ),
        (
            "a break of three bytes cut to another character of three",
            vec![
                with(&[&long, "\u{2029}", &long]),
                with(&[&long, "\u{2028}", &long]),
                with(&[&long, "\u{2029}", &long]),
            ],
        ),
    ];
    let fonts = FontCollection::new();
    let mut contexts = (TextContext::new(&fonts), keeping_nothing(&fonts));
    let setting = Setting::plain(300.0);
    for (name, texts) in chains {
        let mut blocks = in_blocks(&texts[0], &setting);
        lay_out(&mut blocks, &mut contexts.0, setting.widths);
        for (step, text) in texts.iter().enumerate().skip(1) {
            let _ = blocks.set_text(text, &[]);
            lay_out(&mut blocks, &mut contexts.0, setting.widths);
            let one = as_one(text, &setting, &mut contexts.1);
            if let Err(difference) = differs(&blocks, &one) {
                panic!("{name}, step {step}: {difference}");
            }
            // A block painted before the edit is painted as it stands after it.
            let mut canvas = (Canvas::new(), Canvas::new());
            blocks.paint(&mut canvas.0, Offset::ZERO, everywhere(), &[]);
            one.paint(&mut canvas.1, Offset::ZERO);
            assert_eq!(
                painted_lines(&canvas.0.finish()),
                painted_lines(&canvas.1.finish()),
                "{name}, step {step}"
            );
            if text.is_empty() {
                assert_eq!(blocks.line_layouts().count(), 1, "{name}, step {step}");
            }
        }
    }
}

/// How many lines the paragraphs that `list` draws have.
fn painted_lines(list: &DisplayList) -> usize {
    list.iter()
        .map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => paragraph.line_count(),
            _ => 0,
        })
        .sum()
}

/// What an edit leaves on both sides of it goes into one block where one holds
/// it, also when the edit took out all that lay between and put nothing in.
#[test]
pub(crate) fn blocks_that_fit_in_one_become_one() {
    let setting = Setting::plain(300.0);
    let mut context = TextContext::new(&FontCollection::new());
    // Three blocks: 16 lines, 16 and 4. Each starts with a letter of its own, so
    // what an edit takes out of the text is the lines it names, to the byte.
    let mut text = [
        "a line\n".repeat(16),
        "b line\n".repeat(16),
        "c line\n".repeat(4),
    ]
    .concat();
    let mut blocks = in_blocks(&text, &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let line = text.len() / 36;
    for (gone, left) in [(9..16, 3), (9..25, 1)] {
        text.replace_range(gone.start * line..gone.end * line, "");
        let _ = blocks.set_text(&text, &[]);
        lay_out(&mut blocks, &mut context, setting.widths);
        assert_eq!(blocks.line_layouts().count(), left, "without {gone:?}");
        let one = as_one(&text, &setting, &mut context);
        differs(&blocks, &one)
            .unwrap_or_else(|difference| panic!("without {gone:?}: {difference}"));
    }
}

/// The block that edits touch is laid out into its own buffers, whose text it no longer is.
#[test]
pub(crate) fn a_block_that_changes_is_laid_out_into_its_own_buffers() {
    assert!(CountingAllocator::is_installed());
    let setting = Setting::plain(300.0);
    let mut context = TextContext::new(&FontCollection::new());
    let mut text = numbered(160);
    let blocks = 10;
    // The first layout finds the fonts, which none after it does.
    lay_out(
        &mut in_blocks(&text, &setting),
        &mut context,
        setting.widths,
    );
    let mut painter = in_blocks(&text, &setting);
    let mut allocations = |painter: &mut LongTextPainter| {
        let (spent, ()) = HeapCounts::during(|| lay_out(painter, &mut context, (300.0, 300.0)));
        spent.allocations
    };
    let fresh = allocations(&mut painter);
    assert_eq!(painter.line_layouts().count() as u64, blocks);
    for letter in ['x', 'y', 'z'] {
        text.insert(text.len() / 2 + 5, letter);
        let _ = painter.set_text(&text, &[]);
        let edited = allocations(&mut painter);
        assert!(
            edited < fresh / blocks,
            "{edited} allocations after {letter:?}, {fresh} for {blocks} blocks afresh"
        );
    }
}

/// Lines centred in a box as wide as the widest of them are placed again when an
/// edit changes how wide that is: every block stands where one paragraph has it, and
/// Parley finds the lines of the block the edit touched alone.
#[test]
pub(crate) fn a_new_widest_line_breaks_the_touched_block_alone() {
    let widest = "the widest line of all, and by far";
    let mut lines = vec!["short"; 160];
    lines[70] = widest;
    let text = lines.join("\n");
    let setting = Setting {
        align: TextAlign::Center,
        widths: (150.0, 600.0),
        ..Setting::plain(0.0)
    };
    let fonts = FontCollection::new();
    let at = text.find(widest).expect("the widest line");
    for (name, range, with) in [
        ("a letter in a short line", 3..3, "x"),
        ("a letter in the widest", at..at, "x"),
        ("the widest gone", at..at + widest.len(), ""),
    ] {
        let mut context = TextContext::new(&fonts);
        let mut blocks = in_blocks(&text, &setting);
        lay_out(&mut blocks, &mut context, setting.widths);
        assert_eq!(blocks.line_layouts().count(), 10);
        let mut edited = text.clone();
        edited.replace_range(range, with);
        let _ = blocks.set_text(&edited, &[]);
        let before = text_context_rebreaks(&context);
        lay_out(&mut blocks, &mut context, setting.widths);
        assert_eq!(text_context_rebreaks(&context) - before, 1, "{name}");
        let one = as_one(&edited, &setting, &mut context);
        differs(&blocks, &one).unwrap_or_else(|difference| panic!("{name}: {difference}"));
    }
}

/// `texts`, with the empty text before each, between two and at the end.
fn with_empty(texts: &[&str]) -> Vec<String> {
    let mut chain = vec![String::new()];
    for text in texts {
        chain.extend([(*text).to_owned(), String::new()]);
    }
    chain
}

/// What shapes a text lays every block out again and answers as one paragraph
/// does; what only paints it shapes nothing.
#[test]
pub(crate) fn a_setting_that_shapes_lays_every_block_out() {
    let text = numbered(60);
    let fonts = FontCollection::new();
    let mut context = TextContext::new(&fonts);
    let mut setting = Setting::plain(300.0);
    let mut blocks = in_blocks(&text, &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let count = blocks.line_layouts().count() as u64;
    let mut shaped = text_context_shapings(&context);
    let mut lay_out_again = |blocks: &mut LongTextPainter, setting: &Setting| {
        lay_out(blocks, &mut context, setting.widths);
        let one = as_one(&text, setting, &mut TextContext::new(&fonts));
        if let Err(difference) = differs(blocks, &one) {
            panic!("{setting:?}: {difference}");
        }
        let before = std::mem::replace(&mut shaped, text_context_shapings(&context));
        shaped - before
    };

    setting.style = setting.style.with_font_size(20.0);
    assert_eq!(
        blocks.set_style(setting.style.clone()),
        Invalidation::Layout
    );
    assert_eq!(lay_out_again(&mut blocks, &setting), count, "a size");
    // A width no `f32` holds: the nearest is less.
    setting.widths = (320.4, 320.4);
    assert_eq!(lay_out_again(&mut blocks, &setting), 0, "a wider box");
    assert_eq!(blocks.size().width, 320.4);
    setting.align = TextAlign::Center;
    assert_eq!(blocks.set_text_align(setting.align), Invalidation::Layout);
    assert_eq!(lay_out_again(&mut blocks, &setting), count, "an alignment");
    setting.direction = TextDirection::Rtl;
    assert_eq!(
        blocks.set_text_direction(setting.direction),
        Invalidation::Layout
    );
    assert_eq!(lay_out_again(&mut blocks, &setting), count, "a direction");
    setting.language = "ro".parse::<TextLanguage>().ok();
    assert!(setting.language.is_some());
    assert_eq!(blocks.set_language(setting.language), Invalidation::Layout);
    assert_eq!(blocks.language(), setting.language);
    assert_eq!(lay_out_again(&mut blocks, &setting), count, "a language");
    assert_eq!(blocks.set_language(setting.language), Invalidation::None);

    for width in [120.0, 320.4, 120.0] {
        setting.widths = (width, width);
        assert_eq!(lay_out_again(&mut blocks, &setting), 0, "{width} wide");
    }
    setting.style = setting
        .style
        .with_color(Color::rgb(1, 2, 3))
        .with_decoration(TextDecoration::UNDERLINE);
    assert_eq!(blocks.set_style(setting.style.clone()), Invalidation::Paint);
    assert!(blocks.has_layout(), "a colour is painted over the layout");
    assert_eq!(lay_out_again(&mut blocks, &setting), 0, "a colour");

    setting.weight = 300;
    assert_eq!(
        blocks.set_font_weight_adjustment(setting.weight),
        Invalidation::Layout
    );
    assert_eq!(lay_out_again(&mut blocks, &setting), count, "a weight");
    setting.sizing = TextSizing::linear(1.5).expect("a factor");
    assert_eq!(
        blocks.set_text_sizing(Some(setting.sizing.clone())),
        Invalidation::Layout
    );
    assert!(!blocks.has_layout(), "laid out at another size");
    assert_eq!(blocks.text_sizing(), Some(&setting.sizing));
    assert_eq!(lay_out_again(&mut blocks, &setting), count, "a sizing");

    // A font registered since shapes what an edit did not touch as well.
    fonts
        .register_font(flui_painting::testing::PROBE_MONO_100)
        .expect("a valid font");
    assert_eq!(lay_out_again(&mut blocks, &setting), count, "a font");

    // Set to what it is, a setting changes nothing.
    for unchanged in [
        blocks.set_text(&text, &[]),
        blocks.set_style(setting.style.clone()),
        blocks.set_text_align(setting.align),
        blocks.set_text_direction(setting.direction),
        blocks.set_font_weight_adjustment(setting.weight),
        blocks.set_text_sizing(Some(setting.sizing.clone())),
    ] {
        assert_eq!(unchanged, Invalidation::None);
    }
    assert!(blocks.has_layout());
    drop(lay_out_again);

    // Without a sizing of its own the text takes the one it is measured with.
    let _ = blocks.set_text_sizing(None);
    for factor in [1.5, 1.5, 2.0] {
        let sizing = TextSizing::linear(factor).expect("a factor");
        blocks
            .layout(
                &mut TextMeasurement::new(&mut context, &sizing),
                setting.widths.0,
                setting.widths.1,
            )
            .expect("lays out");
        setting.sizing = sizing;
        let one = as_one(&text, &setting, &mut TextContext::new(&fonts));
        assert_eq!(differs(&blocks, &one), Ok(()), "measured at {factor}");
    }
}

/// A layout that is refused leaves no layout to read, and the next lays the text
/// out whole. A dry measurement that is refused leaves the one there is.
#[test]
pub(crate) fn a_refused_layout_leaves_none_to_read() {
    let text = numbered(60);
    let setting = Setting::plain(300.0);
    let fonts = FontCollection::new();
    let mut context = TextContext::new(&fonts);
    let mut blocks = in_blocks(&text, &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    blocks
        .dry_size(
            &mut TextMeasurement::new(&mut context, &TextSizing::fixed()),
            f64::NAN,
            300.0,
        )
        .expect_err("a width that is no number");
    blocks
        .dry_baseline(
            &mut TextMeasurement::new(&mut context, &TextSizing::fixed()),
            f64::NAN,
            300.0,
            TextBaseline::Alphabetic,
        )
        .expect_err("a width that is no number");
    assert!(blocks.has_layout());
    blocks
        .layout(
            &mut TextMeasurement::new(&mut context, &TextSizing::fixed()),
            f64::NAN,
            300.0,
        )
        .expect_err("a width that is no number");
    assert!(!blocks.has_layout());
    let word = blocks.word_boundary(TextPosition::downstream(2));
    assert_eq!((word.start, word.end), (0, 4), "a word needs no layout");
    let _ = blocks.set_style(setting.style.clone().with_font_size(-1.0));
    blocks
        .layout(
            &mut TextMeasurement::new(&mut context, &TextSizing::fixed()),
            300.0,
            300.0,
        )
        .expect_err("a negative size");
    assert!(!blocks.has_layout());
    let _ = blocks.set_style(setting.style.clone());
    lay_out(&mut blocks, &mut context, setting.widths);
    let one = as_one(&text, &setting, &mut context);
    assert_eq!(differs(&blocks, &one), Ok(()));
}

/// A layout that is kept hands the attempt it is asked in, for a layout or a dry
/// measurement, the sizes it was made with: they hold for all of the attempt, also
/// once the painter is gone.
#[test]
pub(crate) fn a_layout_that_is_kept_hands_its_sizes_to_the_attempt() {
    let size = |value| TextSize::try_new(value).expect("a size");
    let request = TextSizeRequest {
        size: size(16.0),
        profile: TextScaleProfile::Body,
    };
    let lay_out = |painter: &mut LongTextPainter, measurement: &mut TextMeasurement<'_>| {
        painter.layout(measurement, 0.0, 200.0)
    };
    let measure = |painter: &mut LongTextPainter, measurement: &mut TextMeasurement<'_>| {
        painter.dry_size(measurement, 0.0, 200.0).map(|_| ())
    };
    let baseline = |painter: &mut LongTextPainter, measurement: &mut TextMeasurement<'_>| {
        painter
            .dry_baseline(measurement, 0.0, 200.0, TextBaseline::Alphabetic)
            .map(|_| ())
    };
    let natural = |painter: &mut LongTextPainter, measurement: &mut TextMeasurement<'_>| {
        painter.intrinsic_widths(measurement).map(|_| ())
    };
    type Ask =
        fn(&mut LongTextPainter, &mut TextMeasurement<'_>) -> Result<(), TextMeasurementError>;
    for ask in [
        lay_out as Ask,
        measure as Ask,
        baseline as Ask,
        natural as Ask,
    ] {
        let (sizing, mut admission) = TextSizing::captured();
        admission.set_warm_capacity(0);
        let mut context = TextContext::new(&FontCollection::new());
        let mut painter = in_blocks(&numbered(40), &Setting::plain(200.0));
        let _ = painter.set_text_sizing(None);
        let mut asked_in = |attempt: &TextSizing, painter: &mut LongTextPainter, ask: Ask| {
            let lent = text_context_lends(&context);
            let answer = ask(painter, &mut TextMeasurement::new(&mut context, attempt));
            assert_eq!(text_context_lends(&context), lent + 1);
            answer
        };

        let first = sizing.begin_cohort();
        assert!(matches!(
            asked_in(&first.policy(), &mut painter, ask),
            Err(TextMeasurementError::Pending(_))
        ));
        admission
            .admit([(request, size(21.0))])
            .expect("the platform's answer");
        asked_in(&first.policy(), &mut painter, lay_out).expect("lays out");
        drop(first);

        let second = sizing.begin_cohort();
        asked_in(&second.policy(), &mut painter, ask).expect("keeps its layout");
        drop(painter);
        assert_eq!(
            second
                .policy()
                .resolve(request)
                .expect("the attempt holds the size")
                .value(),
            21.0
        );
        drop(second);
        assert!(matches!(
            sizing.resolve(request),
            Err(TextMeasurementError::Pending(_))
        ));
    }
}

/// A point on the edge two lines share is on the lower one, at a cut between two
/// blocks as inside one, and a caret after the last break of the text is on the
/// line that break opens. A vertical tab or a form feed at the end of the text
/// opens none.
#[test]
pub(crate) fn an_edge_belongs_to_the_line_below_it() {
    let mut setting = Setting::plain(300.0);
    setting.style = setting.style.with_height(1.25);
    let mut context = TextContext::new(&FontCollection::new());
    let mut blocks = in_blocks(&numbered(40), &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    assert!((blocks.size().height - 41.0 * 20.0).abs() < f64::EPSILON);
    for line in 0..=40_u8 {
        let point = Offset::new(0.0, f64::from(line) * 20.0);
        let position = blocks.position_for_offset(point);
        assert_eq!(position.offset, usize::from(line) * 16);
        assert_eq!(blocks.line_of(position), usize::from(line));
        let shown = blocks.lines_between(point.dy, point.dy + 60.0);
        assert_eq!(shown, usize::from(line)..41.min(usize::from(line) + 3));
    }

    for (text, line) in [("a\n", 1), ("a\u{B}", 0), ("a\u{C}", 0)] {
        blocks = in_blocks(text, &setting);
        lay_out(&mut blocks, &mut context, setting.widths);
        let end = TextPosition::downstream(text.len());
        assert_eq!(blocks.line_of(end), line, "after {text:?}");
        assert!(blocks.line_bounds(line + 1).is_none());
    }
}

/// What a layout would measure is answered without one, before the first layout,
/// after an edit and beside a layout at another width, and changes none.
#[test]
pub(crate) fn a_dry_measurement_is_what_a_layout_gives() {
    let fonts = FontCollection::new();
    let mut context = TextContext::new(&fonts);
    let setting = Setting::plain(200.0);
    let mut text = lettered(&PIECES.concat().repeat(4));
    let mut blocks = in_blocks(&text, &setting);
    let mut one_context = TextContext::new(&fonts);
    for step in 0..3 {
        for widths in [
            (200.0, 200.0),
            (200.4, 200.4),
            (0.0, 90.0),
            (0.0, f64::INFINITY),
        ] {
            let lent = text_context_lends(&context);
            let sizing = TextSizing::fixed();
            let mut measurement = TextMeasurement::new(&mut context, &sizing);
            let has_layout = blocks.has_layout();
            let size = blocks
                .dry_size(&mut measurement, widths.0, widths.1)
                .expect("measures");
            let baseline = blocks
                .dry_baseline(
                    &mut measurement,
                    widths.0,
                    widths.1,
                    TextBaseline::Alphabetic,
                )
                .expect("measures");
            let intrinsic = blocks.intrinsic_widths(&mut measurement).expect("measures");
            assert_eq!(blocks.has_layout(), has_layout);
            assert_eq!(text_context_lends(&context), lent + 3);

            let one = as_one(
                &text,
                &Setting {
                    widths,
                    ..setting.clone()
                },
                &mut one_context,
            );
            let mut laid_out = in_blocks(&text, &setting);
            lay_out(&mut laid_out, &mut one_context, widths);
            assert_eq!(size, laid_out.size(), "{widths:?} at step {step}");
            assert!(near(size.height, one.size().height));
            assert_eq!(
                baseline,
                one.compute_distance_to_actual_baseline(TextBaseline::Alphabetic)
            );
            let whole = (
                one.min_intrinsic_width(&mut one_context).expect("measures"),
                one.max_intrinsic_width(&mut one_context).expect("measures"),
            );
            assert_eq!(intrinsic, whole);
        }
        if step == 0 {
            lay_out(&mut blocks, &mut context, setting.widths);
        }
        text.insert(text.len() / 2 + 1, 'q');
        let _ = blocks.set_text(&lettered(&text), &[]);
        blocks.text().clone_into(&mut text);
    }

    // The widest paragraph counts wherever it is, and no text has no width.
    let first_is_widest = "the widest paragraph is the first\n".to_owned() + &numbered(40);
    for text in ["", &first_is_widest] {
        let one = as_one(text, &setting, &mut context);
        let whole = (
            one.min_intrinsic_width(&mut context).expect("measures"),
            one.max_intrinsic_width(&mut context).expect("measures"),
        );
        let widths = in_blocks(text, &setting)
            .intrinsic_widths(&mut TextMeasurement::new(
                &mut context,
                &TextSizing::fixed(),
            ))
            .expect("measures");
        assert_eq!(widths, whole);
    }
}

/// A dry measurement at the width of the layout shapes the blocks an edit left
/// without one, none where every block has it, and all at another width.
#[test]
pub(crate) fn a_dry_measurement_shapes_what_no_layout_holds() {
    let setting = Setting::plain(300.0);
    let mut context = TextContext::new(&FontCollection::new());
    let mut blocks = in_blocks(&numbered(100), &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let shaped = |blocks: &LongTextPainter, context: &mut TextContext, width: f64| {
        let before = text_context_shapings(context);
        let sizing = TextSizing::fixed();
        blocks
            .dry_size(&mut TextMeasurement::new(context, &sizing), width, width)
            .expect("measures");
        text_context_shapings(context) - before
    };
    assert_eq!(shaped(&blocks, &mut context, 300.0), 0);
    assert_eq!(shaped(&blocks, &mut context, 200.0), 7);
    let sizing = TextSizing::fixed();
    let mut measurement = TextMeasurement::new(&mut context, &sizing);
    let (_, widest) = blocks.intrinsic_widths(&mut measurement).expect("measures");
    let mut height = |width| {
        blocks
            .dry_size(&mut measurement, 0.0, width)
            .expect("measures")
            .height
    };
    assert!(height(widest - 0.5) > height(widest), "half a pixel wraps");
    let mut text = blocks.text().to_owned();
    text.insert(800, 'q');
    let _ = blocks.set_text(&text, &[]);
    assert_eq!(shaped(&blocks, &mut context, 300.0), 1);
}

/// The kind of what each command draws, repeats left out.
fn layers(list: &DisplayList) -> Vec<String> {
    let mut layers: Vec<String> = list
        .iter()
        .map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => format!("bar {:?}", paint.color),
            DrawOp::ParagraphShadow { color, .. } => format!("shadow {color:?}"),
            DrawOp::Paragraph { fill, .. } => {
                format!("text {:?}", fill.color().expect("a text of one colour"))
            }
            other => panic!("not a text's: {other:?}"),
        })
        .collect();
    layers.dedup();
    layers
}

/// A block laid out in one colour is painted in the next: what it keeps of its
/// layout names no colour.
#[test]
pub(crate) fn a_colour_set_after_a_layout_is_the_one_painted() {
    let text = numbered(40);
    let mut setting = Setting::plain(300.0);
    let mut context = TextContext::new(&FontCollection::new());
    setting.style = setting.style.with_color(Color::rgb(1, 0, 0));
    let mut blocks = in_blocks(&text, &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let next = Color::rgb(0, 2, 0);
    let recoloured = setting.style.with_color(next);
    assert_eq!(blocks.set_style(recoloured), Invalidation::Paint);

    let mut canvas = Canvas::new();
    blocks.paint(&mut canvas, Offset::ZERO, everywhere(), &[]);
    let mut painted = Vec::new();
    for command in &canvas.finish() {
        if let DrawOp::Paragraph {
            paragraph, fill, ..
        } = &command.op
        {
            painted.extend(paragraph.runs().map(|run| {
                run.fill()
                    .and_then(flui_painting::GlyphFill::color)
                    .or(fill.color())
            }));
        }
    }
    assert!(painted.len() > 1);
    assert_eq!(painted, vec![Some(next); painted.len()]);
}

/// A text in blocks lies in the layers one paragraph does, each over the whole
/// text before the next, so nothing of one block covers another's: backgrounds,
/// the shadows in list order, the lines under the glyphs, the glyphs, the lines
/// over them. A range decorated across a cut is drawn in both blocks.
#[test]
pub(crate) fn blocks_are_painted_as_one_paragraph() {
    let text = numbered(40);
    let shadow = |red, dy| Shadow::new(Color::rgb(red, 0, 0), Offset::new(0.0, dy), 2.0);
    let mut setting = Setting::plain(300.0);
    setting.style = setting
        .style
        .with_color(Color::rgb(0, 0, 9))
        .with_shadow(shadow(100, 30.0))
        .with_shadow(shadow(200, -30.0))
        .with_decoration(TextDecoration::UNDERLINE);
    setting.style = setting.style.with_background_color(Color::rgb(0, 200, 0));
    let mut context = TextContext::new(&FontCollection::new());
    let one = as_one(&text, &setting, &mut context);
    // Painted first in a style that shapes alike and draws none of it: what a
    // block keeps of that is not painted again.
    let mut blocks = in_blocks(&text, &Setting::plain(300.0));
    lay_out(&mut blocks, &mut context, setting.widths);
    blocks.paint(&mut Canvas::new(), Offset::ZERO, everywhere(), &[]);
    assert_eq!(blocks.set_style(setting.style.clone()), Invalidation::Paint);
    assert!(blocks.line_layouts().count() > 1);

    // Empty lines have no glyphs, and cast no shadow.
    let empty = "\n".repeat(40);
    let mut canvas = (Canvas::new(), Canvas::new());
    let mut lines = in_blocks(&empty, &setting);
    lay_out(&mut lines, &mut context, setting.widths);
    lines.paint(&mut canvas.0, Offset::ZERO, everywhere(), &[]);
    as_one(&empty, &setting, &mut context).paint(&mut canvas.1, Offset::ZERO);
    assert_eq!(
        layers(&canvas.0.finish()),
        layers(&canvas.1.finish()),
        "empty lines"
    );

    let across = 16 * 16 - 9..16 * 16 + 7;
    // The first range is empty, as where nothing is being composed.
    let struck = [
        (3..3, TextDecoration::UNDERLINE),
        (
            across,
            TextDecoration::LINE_THROUGH.with_color(Color::rgb(7, 7, 7)),
        ),
    ];
    let mut canvas = (Canvas::new(), Canvas::new());
    blocks.paint(&mut canvas.0, Offset::ZERO, everywhere(), &struck);
    one.paint_with_decorations(&mut canvas.1, Offset::ZERO, &struck);
    let (blocks, one) = (canvas.0.finish(), canvas.1.finish());
    assert_eq!(layers(&blocks), layers(&one));
    assert_eq!(layers(&one).len(), 6, "{:?}", layers(&one));
    // What the glyphs cover, which a partial repaint is cut to, and where the box
    // of the last paragraph ends.
    let covered = |list: &DisplayList| {
        let mut covered: Option<Rect<f64>> = None;
        let mut bottom = 0.0;
        for command in list {
            if let DrawOp::Paragraph {
                paragraph, offset, ..
            } = &command.op
            {
                let ink = paragraph
                    .ink_bounds()
                    .expect("the face has bounds")
                    .translate_offset(*offset);
                covered = Some(covered.map_or(ink, |covered| covered.union(&ink)));
                bottom = offset.dy + paragraph.size().height;
            }
        }
        let covered = covered.expect("glyphs are painted");
        [
            covered.left(),
            covered.right(),
            covered.top(),
            covered.bottom(),
            bottom,
        ]
    };
    for (blocks, one) in covered(&blocks).into_iter().zip(covered(&one)) {
        assert!(near(blocks, one), "{blocks} in blocks, {one} in one");
    }
    let bars = |list: &DisplayList| -> Vec<_> {
        list.iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect()
    };
    let (blocks, one) = (bars(&blocks), bars(&one));
    assert_eq!(blocks.len(), one.len());
    for (blocks, one) in blocks.iter().zip(&one) {
        assert!(
            blocks.left() == one.left()
                && blocks.right() == one.right()
                && near(blocks.top(), one.top())
                && near(blocks.bottom(), one.bottom()),
            "{blocks:?} in blocks, {one:?} in one"
        );
    }
}

/// A viewport records the blocks it shows, whatever the text's length, with every
/// glyph the whole text has there; scrolling and recolouring draw them again as
/// they are.
#[test]
pub(crate) fn a_viewport_paints_the_blocks_it_shows() {
    let setting = Setting::plain(300.0);
    let mut context = TextContext::new(&FontCollection::new());
    let mut blocks = in_blocks(&numbered(2000), &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let line = blocks.size().height / 2001.0;
    let paint = |blocks: &LongTextPainter, shown: Range<f64>| {
        let mut canvas = Canvas::new();
        blocks.paint(&mut canvas, Offset::ZERO, shown, &[]);
        canvas.finish()
    };
    let paragraphs = |list: &DisplayList| -> Vec<_> {
        list.iter()
            .filter_map(|command| match &command.op {
                DrawOp::Paragraph {
                    paragraph,
                    offset,
                    fill,
                } => Some((std::sync::Arc::clone(paragraph), *offset, fill.clone())),
                _ => None,
            })
            .collect()
    };
    let whole = glyphs(&paint(&blocks, everywhere()), 1.0);
    for from in [0.0, 333.0, 15_000.0, blocks.size().height - 400.0] {
        let shown = from..from + 400.0;
        let list = paint(&blocks, shown.clone());
        assert!((1..=4).contains(&paragraphs(&list).len()), "from {from}");
        let in_view = |glyphs: &[Drawn]| -> Vec<Drawn> {
            glyphs
                .iter()
                .filter(|glyph| {
                    glyph
                        .3
                        .is_some_and(|row| row > shown.start - line && row < shown.end + line)
                })
                .cloned()
                .collect()
        };
        assert_eq!(in_view(&glyphs(&list, 1.0)), in_view(&whole), "from {from}");
    }

    let before = paragraphs(&paint(&blocks, 1000.0..1400.0));
    let red = Color::rgb(200, 0, 0);
    let _ = blocks.set_style(setting.style.with_color(red));
    let after = paragraphs(&paint(&blocks, 1010.0..1410.0));
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(&after) {
        assert!(std::sync::Arc::ptr_eq(&before.0, &after.0), "built again");
        assert_eq!((after.1, &after.2), (before.1, &red.into()));
    }
}

/// A canvas that only measures answers of a view what a drawing of it does, how far it reaches
/// and how many draws it holds in which box, and collects no glyph: the drawing after it builds
/// what the drawing of a text nothing measured builds.
#[test]
pub(crate) fn a_measured_view_reaches_where_it_is_drawn_and_collects_no_glyph() {
    assert!(CountingAllocator::is_installed());
    let plain = Setting::plain(300.0);
    let shadowed = Setting {
        style: plain.style.clone().with_shadow(Shadow::new(
            Color::BLACK,
            Offset::new(4.0, -9.0),
            6.0,
        )),
        ..plain.clone()
    };
    let text = numbered(6000);
    let mut context = TextContext::new(&FontCollection::new());
    let mut measuring = MeasuringCanvas::new();
    let place = Offset::new(7.0, -14_000.0);
    for (name, setting) in [("plain", plain), ("shadowed", shadowed)] {
        let mut laid = || {
            let mut painter = in_blocks(&text, &setting);
            lay_out(&mut painter, &mut context, setting.widths);
            painter
        };
        let (measured, unmeasured) = (laid(), laid());
        let ranges = [(0..text.len(), TextDecoration::LINE_THROUGH)];
        // The last view is far enough down for its lines to start from another place.
        for from in [0.0, 15_000.0, 100_000.0] {
            let shown = from..from + 400.0;
            assert!(
                shown.end < measured.size().height,
                "premise: {from} is in the text"
            );
            let paint = |blocks: &LongTextPainter, canvas: &mut Canvas| {
                blocks.paint(
                    canvas,
                    place,
                    shown.clone(),
                    &ranges[..usize::from(from > 0.0)],
                );
            };
            let draw = |blocks: &LongTextPainter| {
                HeapCounts::during(|| {
                    let mut canvas = Canvas::new();
                    paint(blocks, &mut canvas);
                    canvas.finish()
                })
            };
            paint(&measured, measuring.canvas());
            let asked = (measuring.canvas().len(), measuring.canvas().bounds());
            let extent = measuring.take().extent;

            let (first, _) = draw(&unmeasured);
            let (after, drawn) = draw(&measured);
            assert_eq!(after.allocations, first.allocations, "{name} from {from}");
            assert!(
                draw(&measured).0.allocations < first.allocations,
                "{name} from {from}: premise: the first drawing builds what later ones share"
            );
            assert_eq!(
                (extent, asked),
                (drawn.damage_extent(), (drawn.len(), drawn.bounds())),
                "{name} from {from}"
            );
        }
    }
}
/// Lines far down a long text are as many rows of pixels apart as their heights ask
/// for, rounded, at scales that make no distance between two blocks whole pixels,
/// wherever the text is scrolled to; and up to 65 536 pixels down they are on the
/// rows of one paragraph.
#[test]
pub(crate) fn lines_far_down_keep_their_distances_at_any_scale() {
    let mut setting = Setting::plain(300.0);
    let fall = Offset::new(0.0, 1.0);
    setting.style = setting
        .style
        .with_shadow(Shadow::new(Color::BLACK, fall, 0.0));
    let baselines = |paragraph: &ShapedParagraph| {
        paragraph
            .runs()
            .map(|run| run.baseline())
            .collect::<Vec<_>>()
    };
    let mut context = TextContext::new(&FontCollection::new());
    let mut blocks = in_blocks(&numbered(5000), &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let pitch = blocks.size().height / 5001.0;
    for scrolled in [0.0, 1000.37, 4090.0, 9001.8, 65_530.6, 81_000.1] {
        let mut canvas = Canvas::new();
        blocks.paint(
            &mut canvas,
            Offset::new(0.0, -scrolled),
            scrolled..scrolled + 900.0,
            &[],
        );
        let shown = canvas.finish();
        // A shadow falls as many rows from its glyphs as its own offset says: it is
        // drawn from the place they are.
        let (mut cast, mut casting) = (Vec::new(), Vec::new());
        for command in &shown {
            match &command.op {
                DrawOp::ParagraphShadow {
                    paragraph, offset, ..
                } => cast.push((baselines(paragraph), offset.dy)),
                DrawOp::Paragraph {
                    paragraph, offset, ..
                } => casting.push((baselines(paragraph), offset.dy + fall.dy)),
                other => panic!("not a text's: {other:?}"),
            }
        }
        assert!(casting.len() > 1);
        assert_eq!(cast, casting, "from {scrolled}");
        for scale in [1.0, 1.1, 1.15, 1.25, 4.0 / 3.0, 1.5] {
            let rows: Vec<(f64, f64)> = shown
                .iter()
                .filter_map(|command| match &command.op {
                    DrawOp::Paragraph {
                        paragraph, offset, ..
                    } => Some((paragraph, offset.dy)),
                    _ => None,
                })
                .flat_map(|(paragraph, dy)| {
                    paragraph.runs().map(move |run| {
                        let baseline = f64::from(run.baseline());
                        let row = (dy * scale).floor() + (baseline * scale).round();
                        (scrolled + dy + baseline, row)
                    })
                })
                .collect();
            assert!(rows.len() > 40, "{} lines from {scrolled}", rows.len());
            for pair in rows.windows(2) {
                let apart = pair[1].1 - pair[0].1;
                assert!(
                    (apart - pitch * scale).abs() < 1.0 + ROUNDING,
                    "{apart} rows apart at {scale}, from {scrolled}"
                );
            }
            if scrolled < 65_536.0 {
                let from = (-scrolled * scale).floor();
                for (baseline, row) in rows {
                    let own = baseline * scale;
                    // Clear of a half, which the `f32` of a baseline rounds over.
                    let clear = (own.rem_euclid(1.0) - 0.5).abs() > 2.0 * ROUNDING;
                    assert!(
                        !clear || row == from + own.round(),
                        "{baseline} is in row {row} at {scale}, from {scrolled}"
                    );
                }
            }
        }
    }
}

/// Millions of pixels down, where an `f32` holds an eighth of one, a line is still
/// painted where it is laid out, on a screen's height of the text and on all of it.
#[test]
pub(crate) fn a_line_is_painted_where_it_lies_however_far_down() {
    let mut setting = Setting::plain(300.0);
    setting.style = setting.style.with_font_size(400.0);
    let mut context = TextContext::new(&FontCollection::new());
    let mut blocks = in_blocks(&numbered(5000), &setting);
    lay_out(&mut blocks, &mut context, setting.widths);
    let baseline = blocks.first_baseline(TextBaseline::Alphabetic);
    let lies: Vec<f64> = blocks
        .line_layouts()
        .flat_map(|block| {
            let lines = block.lines.iter();
            lines.map(move |line| block.top + line.top + baseline)
        })
        .collect();
    let height = blocks.size().height;
    assert!(height > 2_000_000.0, "{height}");
    for shown in [height - 30_000.3..height - 10_000.0, everywhere()] {
        let mut canvas = Canvas::new();
        blocks.paint(&mut canvas, Offset::ZERO, shown.clone(), &[]);
        let list = canvas.finish();
        let mut painted: Vec<f64> = Vec::new();
        for command in &list {
            if let DrawOp::Paragraph {
                paragraph, offset, ..
            } = &command.op
            {
                painted.extend(
                    paragraph
                        .runs()
                        .map(|run| offset.dy + f64::from(run.baseline())),
                );
            }
        }
        painted.dedup();
        let first = lies.partition_point(|line| *line < painted[0] - 1.0);
        assert!(painted.len() > 40, "{} lines of {shown:?}", painted.len());
        for (painted, lies) in painted.iter().zip(&lies[first..]) {
            assert!(
                (painted - lies).abs() < 1.0 / 50.0,
                "{painted} for {lies}, of {shown:?}"
            );
        }
    }
}

/// A block out of view is painted where its ink reaches into it: a shadow, a
/// thick line of the text's own or of a range, an accent. One out of the reach of
/// ink is not.
#[test]
pub(crate) fn ink_that_reaches_into_view_is_painted() {
    let text = numbered(64);
    let plain = Setting::plain(300.0);
    let thick = TextDecoration::UNDERLINE
        .with_style(flui_painting::typography::TextDecorationStyle::Double)
        .with_thickness(flui_painting::typography::DecorationThickness::MAX);
    let shadowed = |dy: f64, blur: f64| {
        let style = plain.style.clone();
        style.with_shadow(Shadow::new(Color::BLACK, Offset::new(0.0, dy), blur))
    };
    let unseen = Shadow::new(Color::TRANSPARENT, Offset::new(0.0, 200.0), 0.0);
    // The style, the decoration of the whole range, and how far below the first
    // block's last line the view starts, where it is still painted and where not.
    let cases = [
        ("a glyph", plain.style.clone(), None, 60.0, 70.0),
        ("a shadow", shadowed(200.0, 0.0), None, 260.0, 270.0),
        ("a shadow above", shadowed(-200.0, 0.0), None, 260.0, 270.0),
        ("a blur", shadowed(0.0, 100.0), None, 235.0, 245.0),
        ("the widest blur", shadowed(0.0, 1e9), None, 445.0, 455.0),
        // A radius below zero is sharp, and one that is not finite draws nothing.
        ("no blur", shadowed(200.0, -100.0), None, 260.0, 270.0),
        (
            "no shadow",
            shadowed(200.0, f64::INFINITY),
            None,
            60.0,
            70.0,
        ),
        ("nowhere", shadowed(f64::INFINITY, 0.0), None, 60.0, 70.0),
        (
            "a shadow unseen",
            plain.style.clone().with_shadow(unseen),
            None,
            60.0,
            70.0,
        ),
        (
            "a line and a shadow",
            shadowed(200.0, 0.0).with_decoration(thick),
            None,
            260.0,
            270.0,
        ),
        (
            "a line",
            plain.style.clone().with_decoration(thick),
            None,
            125.0,
            130.0,
        ),
        (
            "a range's line",
            plain.style.clone(),
            Some(thick),
            125.0,
            130.0,
        ),
    ];
    for (name, style, decoration, reached, out) in cases {
        let setting = Setting {
            style,
            ..plain.clone()
        };
        let mut context = TextContext::new(&FontCollection::new());
        let mut blocks = in_blocks(&text, &setting);
        lay_out(&mut blocks, &mut context, setting.widths);
        let bottom = blocks
            .line_bounds(15)
            .expect("the block's last line")
            .bottom;
        let ranges: Vec<_> = decoration
            .map(|decoration| (0..text.len(), decoration))
            .into_iter()
            .collect();
        for (below, painted) in [(reached, true), (out, false)] {
            let mut canvas = Canvas::new();
            blocks.paint(
                &mut canvas,
                Offset::ZERO,
                bottom + below..bottom + below + 1.0,
                &ranges,
            );
            let first = canvas.finish().iter().any(|command| {
                matches!(&command.op, DrawOp::Paragraph { paragraph, .. }
                    if paragraph.text().starts_with("line 00000"))
            });
            assert_eq!(first, painted, "{name}, {below} below");
        }
    }
}

#[test]
pub(crate) fn justified_and_centered_fixed_width_edits_rebreak_only_the_edited_block() {
    let fonts = FontCollection::new();
    let base = numbered(160);
    for align in [TextAlign::Justify, TextAlign::Center, TextAlign::Right] {
        let setting = Setting {
            align,
            widths: (240.0, 240.0),
            ..Setting::plain(240.0)
        };
        let mut context = TextContext::new(&fonts);
        let mut blocks = in_blocks(&base, &setting);
        lay_out(&mut blocks, &mut context, setting.widths);
        assert_eq!(blocks.line_layouts().count(), 10);

        let mut edited = base.clone();
        // Edit near the end of the 10-block document so incremental placement also updates the tail.
        edited.insert_str(edited.len() - 12, " extra words");
        let _ = blocks.set_text(&edited, &[]);
        let before = text_context_rebreaks(&context);
        lay_out(&mut blocks, &mut context, setting.widths);
        assert_eq!(
            text_context_rebreaks(&context) - before,
            1,
            "{align:?} fixed-width edit must rebreak only the touched block"
        );
        let one = as_one(&edited, &setting, &mut context);
        differs(&blocks, &one).unwrap_or_else(|difference| panic!("{align:?}: {difference}"));
    }
}
