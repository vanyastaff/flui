//! The boxes a text's placeholders reserve on its lines: where each stands, what makes a line
//! break beside it, and what a box of another size costs (ADR-0452 §3, §4).

use flui_foundation::TextDirection;

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::testing::heap::HeapCounts;
use flui_painting::parley_text::{InlineBoxSpec, ParagraphSpec};
use flui_painting::styling::{Color, LinearGradient};
use flui_painting::testing::{
    kept_text_bytes, record, text_context_rebreaks, text_context_shapings,
};
use flui_painting::typography::{
    FontWeight, InlineSpan, PlaceholderAlignment, PlaceholderDimensions, PlaceholderOrdinal,
    PlaceholderSpan, SharedText, TextAlign, TextBaseline, TextDecoration, TextDecorationSkipInk,
    TextIndent, TextOverflow, TextPosition, TextSpan, TextStyle, TextWrap,
};
use flui_painting::{
    DrawOp, GlyphFill, LongTextPainter, TextConstraints, TextContext, TextLayoutError,
    TextMeasurement, TextMeasurementError, TextPainter, TextSizing,
};

use skrifa::MetadataProvider;

use crate::text_rewrap::{NARROW, PROSE, WIDE, fonts, keeping_nothing, painted, painter};

const SIZE: f64 = 16.0;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

fn context() -> TextContext {
    TextContext::new(&fonts())
}

fn styled(text: &str, size: f64) -> TextSpan {
    TextSpan::styled(text, TextStyle::new().with_font_size(size))
}

/// Text in the font size of these tests.
fn root(text: &str) -> TextSpan {
    styled(text, SIZE)
}

fn measured() -> PlaceholderSpan {
    PlaceholderSpan::measured(PlaceholderAlignment::Baseline)
}

const fn sized(width: f64, height: f64) -> PlaceholderDimensions {
    PlaceholderDimensions::new(Size::new(width, height))
}

fn lay_out(
    painter: &mut TextPainter,
    context: &mut TextContext,
    width: f64,
    boxes: &[PlaceholderDimensions],
) -> Result<(), TextMeasurementError> {
    TextMeasurement::new(context, &TextSizing::fixed())
        .placeholders(boxes)
        .layout(painter, TextConstraints::of_width(0.0, width))
}

/// `text` laid out in a box `width` wide with `boxes` for its measured placeholders.
fn laid_out(
    text: impl Into<InlineSpan>,
    width: f64,
    boxes: &[PlaceholderDimensions],
) -> TextPainter {
    let mut painter = painter(text);
    lay_out(&mut painter, &mut context(), width, boxes).expect("lays out");
    painter
}

/// How many shapings and how many breakings.
type Costs = (u64, u64);

/// What `work` costs in `context`.
fn costs(context: &mut TextContext, work: impl FnOnce(&mut TextContext)) -> Costs {
    let before = (
        text_context_shapings(context),
        text_context_rebreaks(context),
    );
    work(context);
    (
        text_context_shapings(context) - before.0,
        text_context_rebreaks(context) - before.1,
    )
}

fn caret(painter: &TextPainter, offset: usize) -> Offset<f64> {
    painter.offset_for_caret(TextPosition::downstream(offset))
}

fn baseline(painter: &TextPainter) -> f64 {
    painter.compute_distance_to_actual_baseline(TextBaseline::Alphabetic)
}

fn glyphs(painter: &TextPainter) -> usize {
    painted(painter).runs().map(|run| run.glyphs().len()).sum()
}

fn only_rect(painter: &TextPainter) -> Rect<f64> {
    match painter.placeholder_rects() {
        [Some(rect)] => *rect,
        rects => panic!("one box is shown: {rects:?}"),
    }
}

/// The ordinals of `text`'s measured placeholders.
fn ordinals(text: &InlineSpan) -> Vec<PlaceholderOrdinal> {
    let offsets = text.placeholder_offsets();
    offsets.into_iter().filter_map(|(_, at)| at).collect()
}

/// A caret stands before a box and after it and nowhere in it, a tap goes to the nearer side,
/// a selection of its character is as wide as it, and it is a word of its own.
#[test]
fn a_placeholder_takes_one_text_position() {
    let text: InlineSpan = root("ab")
        .with_child(measured())
        .with_child(TextSpan::new("cd"))
        .into();
    assert_eq!(text.to_plain_text(), "ab\u{FFFC}cd");
    let painter = laid_out(text, WIDE, &[sized(40.0, 10.0)]);
    let rect = only_rect(&painter);
    assert!(near(rect.width(), 40.0) && near(rect.height(), 10.0));
    let (before, after) = (2, 2 + '\u{FFFC}'.len_utf8());
    assert!(near(caret(&painter, before).dx, rect.left()));
    assert!(near(caret(&painter, after).dx, rect.right()));
    let y = rect.center().y;
    for (x, offset) in [(rect.left() + 5.0, before), (rect.right() - 5.0, after)] {
        let position = painter.position_for_offset(Offset::new(x, y));
        assert_eq!(position.offset, offset, "a tap at {x}");
    }
    match &painter.boxes_for_selection(before, after)[..] {
        [selected] => assert!(near(selected.rect.width(), 40.0), "{selected:?}"),
        boxes => panic!("a character is selected in one box: {boxes:?}"),
    }
    let word = painter.word_boundary(TextPosition::downstream(before));
    assert_eq!((word.start, word.end), (before, after));
}

/// The box moves what stands after it by its width, no glyph is drawn for its character, and
/// each box of a tree is found at its own place whichever span holds it.
#[test]
fn a_nested_placeholder_reserves_its_box_on_the_line() {
    let text = |boxed: bool| {
        let nested = TextSpan::new("bb");
        let nested = if boxed {
            nested.with_child(measured())
        } else {
            nested
        };
        root("aa ")
            .with_child(nested)
            .with_child(TextSpan::new("cc"))
    };
    let boxes = [sized(30.0, 12.0)];
    let (with, without) = (
        laid_out(text(true), WIDE, &boxes),
        laid_out(text(false), WIDE, &[]),
    );
    let rect = only_rect(&with);
    assert!(near(rect.left(), caret(&without, 5).dx));
    assert!(near(rect.width(), 30.0) && near(rect.height(), 12.0));
    assert!(near(with.width(), without.width() + 30.0));
    let object = '\u{FFFC}'.len_utf8();
    assert!(near(
        caret(&with, 5 + object).dx,
        caret(&without, 5).dx + 30.0
    ));
    assert_eq!(glyphs(&with), glyphs(&without));
}

/// A box in a span of another font size stands against that span's font, not the paragraph's.
#[test]
fn a_nested_placeholder_is_aligned_against_the_span_that_holds_it() {
    let boxes = [sized(20.0, 6.0)];
    // How far above the baseline a box aligned with the top of its text starts.
    let over = |text: TextSpan| {
        let painter = laid_out(text, WIDE, &boxes);
        baseline(&painter) - only_rect(&painter).top()
    };
    let top = PlaceholderSpan::measured(PlaceholderAlignment::Top);
    let in_text = |size| over(styled("Ag", size).with_child(top.clone()));
    let (small, large) = (in_text(12.0), in_text(24.0));
    assert!(large > small + 5.0, "{large} over {small}");
    let nested = over(styled("Ag", 12.0).with_child(styled("Ag", 24.0).with_child(top.clone())));
    assert!(near(nested, large), "{nested}, {large} in its own size");
    // Its span holds nothing else.
    let alone = over(styled("Ag", 12.0).with_child(
        TextSpan::with_children(vec![top]).with_style(TextStyle::new().with_font_size(24.0)),
    ));
    assert!(near(alone, large), "{alone}, {large} beside text");
}

/// A U+FFFC an application writes in a span's text is a character: a glyph is drawn for it, it
/// asks for no box and has none.
#[test]
fn an_object_replacement_character_in_a_spans_text_is_shaped_as_text() {
    let painter = laid_out(root("a\u{FFFC}b"), WIDE, &[]);
    assert_eq!(painter.placeholder_rects(), []);
    assert_eq!(
        glyphs(&painter),
        glyphs(&laid_out(root("a b"), WIDE, &[])),
        "three characters, three glyphs"
    );
    // Beside a box it stays one.
    let beside = root("a\u{FFFC}b").with_child(measured());
    let painter = laid_out(beside, WIDE, &[sized(20.0, 10.0)]);
    let object = '\u{FFFC}'.len_utf8();
    let rect = only_rect(&painter);
    assert!(near(rect.left(), caret(&painter, 2 + object).dx));
    assert_eq!(glyphs(&painter), 3);
}

/// The boxes a measurement gives are those of the measured placeholders alone, and so are the
/// rectangles it answers: a fixed box takes its size from its span and no ordinal.
#[test]
fn a_measured_placeholder_after_a_fixed_one_is_found_at_its_own_ordinal() {
    let text: InlineSpan = root("a")
        .with_child(PlaceholderSpan::fixed(
            50.0,
            8.0,
            PlaceholderAlignment::Baseline,
        ))
        .with_child(measured())
        .with_child(TextSpan::new(" b "))
        .with_child(measured())
        .into();
    let ordinals = ordinals(&text);
    let painter = laid_out(text, WIDE, &[sized(20.0, 10.0), sized(30.0, 12.0)]);
    let rects: Vec<_> = ordinals
        .iter()
        .map(|&at| painter.placeholder_rect(at).expect("is shown"))
        .collect();
    assert_eq!(
        painter.placeholder_rects(),
        [Some(rects[0]), Some(rects[1])]
    );
    assert!(near(rects[0].width(), 20.0) && near(rects[1].width(), 30.0));
    assert!(near(rects[0].left(), caret(&painter, 1).dx + 50.0));
    assert!(rects[1].left() > rects[0].right());
    assert_eq!(
        laid_out(root("no box"), WIDE, &[]).placeholder_rect(ordinals[1]),
        None,
        "an ordinal the text does not hold"
    );
}

/// A box that is cut, by a line limit or behind an ellipsis, has no rectangle, and the others
/// keep theirs at their own ordinals: also one that stands after the hidden stretch.
#[test]
fn a_hidden_placeholder_has_no_rect_and_the_others_keep_theirs() {
    let words = "one two three four five six seven";
    // Three boxes: at the start, in the middle and at the end.
    let text = || -> InlineSpan {
        root("")
            .with_child(measured())
            .with_child(TextSpan::new(words))
            .with_child(measured())
            .with_child(TextSpan::new(words))
            .with_child(measured())
            .into()
    };
    let boxes = [sized(20.0, 10.0), sized(21.0, 11.0), sized(22.0, 12.0)];
    let rows = [
        (TextOverflow::Clip, [true, false, false]),
        (TextOverflow::Ellipsis, [true, false, false]),
        (TextOverflow::StartEllipsis, [false, false, true]),
        (TextOverflow::MiddleEllipsis, [true, false, true]),
    ];
    for (overflow, shown) in rows {
        let mut painter = painter(text())
            .with_max_lines(Some(1))
            .with_overflow(overflow);
        lay_out(&mut painter, &mut context(), 160.0, &boxes).expect("lays out");
        let rects = painter.placeholder_rects().to_vec();
        let are_shown: Vec<bool> = rects.iter().map(Option::is_some).collect();
        assert_eq!(are_shown, shown, "{overflow:?}: {rects:?}");
        for (rect, size) in rects.iter().zip(&boxes) {
            let Some(rect) = rect else { continue };
            assert!(near(rect.width(), size.width) && near(rect.height(), size.height));
            assert!(
                rect.left() >= -0.01 && rect.right() <= 160.01,
                "{overflow:?}: {rect:?} is in the box"
            );
        }
        if let (TextOverflow::StartEllipsis, Some(last)) = (overflow, rects[2]) {
            // It ends the line, behind the ellipsis and the text that is kept.
            assert!(near(last.right(), painter.width()), "{last:?}");
            assert!(last.left() > 100.0, "{last:?}");
        }
    }
}

/// A line is as tall as a box it shows, and a tall box an ellipsis hides gives its line no
/// height.
#[test]
fn a_line_is_as_tall_as_the_boxes_it_shows() {
    let plain = laid_out(root("words"), WIDE, &[]).height();
    let tall = [sized(10.0, 80.0)];
    let text = || root("words that are cut before the ").with_child(measured());
    let whole = laid_out(text(), 1000.0, &tall);
    assert!(whole.height() > 80.0, "{}", whole.height());
    assert!(near(only_rect(&whole).bottom(), baseline(&whole)));
    for limited_by_height in [false, true] {
        let mut cut = painter(text()).with_overflow(TextOverflow::Ellipsis);
        if !limited_by_height {
            cut.set_max_lines(Some(1));
        }
        TextMeasurement::new(&mut context(), &TextSizing::fixed())
            .placeholders(&tall)
            .layout(
                &mut cut,
                TextConstraints::of_width(0.0, 100.0).with_max_height(if limited_by_height {
                    plain
                } else {
                    f64::INFINITY
                }),
            )
            .expect("lays out");
        assert_eq!(cut.placeholder_rects(), [None]);
        assert!(near(cut.height(), plain), "{} of {plain}", cut.height());
    }
    // One it shows makes the cut line as tall.
    let mut cut = painter(
        root("a ")
            .with_child(measured())
            .with_child(TextSpan::new(" and a text that is cut")),
    )
    .with_overflow(TextOverflow::Ellipsis)
    .with_max_lines(Some(1));
    lay_out(&mut cut, &mut context(), 100.0, &tall).expect("lays out");
    assert!(near(only_rect(&cut).height(), 80.0));
    assert!(cut.height() > 80.0);
    assert!(near(only_rect(&cut).bottom(), baseline(&cut)));
}

/// A line below one an ellipsis made lower keeps its baseline as far under it as its font says.
#[test]
fn a_line_below_a_lowered_one_stands_on_its_own_baseline() {
    let text = || {
        root("words that are cut before the ")
            .with_child(measured())
            .with_child(TextSpan::new("\nsecond"))
    };
    let mut cut = painter(text())
        .with_wrap(TextWrap::NoWrap)
        .with_overflow(TextOverflow::Ellipsis);
    lay_out(&mut cut, &mut context(), 90.0, &[sized(10.0, 80.0)]).expect("lays out");
    let [first, second] = &cut.line_metrics()[..] else {
        panic!("two lines")
    };
    assert!(first.height < 40.0, "the box is hidden: {first:?}");
    assert!(
        near(second.baseline, first.height + first.baseline),
        "{first:?}, {second:?}"
    );
    assert!(near(cut.height(), 2.0 * first.height), "{}", cut.height());
}

/// Each alignment puts the box where it says against the text of its span.
#[test]
fn every_placeholder_alignment_places_its_box_against_its_span() {
    use PlaceholderAlignment as Align;

    const HEIGHT: f64 = 6.0;
    let rect_of = |alignment, baseline_offset| {
        let text = root("Agx").with_child(PlaceholderSpan::measured(alignment));
        let painter = laid_out(
            text,
            WIDE,
            &[sized(10.0, HEIGHT).with_baseline_offset(baseline_offset)],
        );
        let rect = only_rect(&painter);
        // From the baseline, down.
        (
            rect.top() - baseline(&painter),
            rect.bottom() - baseline(&painter),
        )
    };
    let shaped = painted(&laid_out(root("Agx"), WIDE, &[]));
    let run = shaped.runs().next().expect("a run");
    let bytes = run.face().blob().bytes();
    let font = skrifa::FontRef::new((**bytes).as_ref()).expect("a face");
    let size = skrifa::instance::Size::new(run.font_size());
    let metrics = font.metrics(size, skrifa::instance::LocationRef::default());
    let (ascent, descent) = (f64::from(metrics.ascent), f64::from(-metrics.descent));
    let x_height = f64::from(metrics.x_height.expect("the face says how high an x is"));
    for (alignment, own, top) in [
        (Align::Baseline, Some(4.0), -4.0),
        (Align::Baseline, None, -HEIGHT),
        (Align::AboveBaseline, Some(4.0), -HEIGHT),
        (Align::BelowBaseline, Some(4.0), 0.0),
        (Align::Top, Some(4.0), -ascent),
        (Align::Bottom, Some(4.0), descent - HEIGHT),
        (Align::Middle, Some(4.0), -(x_height + HEIGHT) / 2.0),
    ] {
        let rect = rect_of(alignment, own);
        assert!(
            near(rect.0, top) && near(rect.1, top + HEIGHT),
            "{alignment:?}, {own:?}: {rect:?}, its top at {top}"
        );
    }
}

/// The baseline a measured box has stands on the text's, however much of the box is below it.
#[test]
fn a_baseline_placeholder_sits_on_the_baseline() {
    let without = laid_out(root("Agx"), WIDE, &[]);
    for (height, own) in [(10.0, 7.0), (60.0, 45.0), (60.0, 0.0), (60.0, 60.0)] {
        let painter = laid_out(
            root("Agx").with_child(measured()),
            WIDE,
            &[sized(20.0, height).with_baseline_offset(own)],
        );
        let rect = only_rect(&painter);
        assert!(
            near(rect.top() + own, baseline(&painter)),
            "{height} high, its baseline at {own}: {rect:?} beside {}",
            baseline(&painter)
        );
        assert!(rect.top() > -0.51 && rect.bottom() < painter.height() + 0.51);
        assert!(painter.height() >= without.height());
    }
}

/// A box takes the direction of the text around it: it stands where its character is seen.
#[test]
fn placeholders_in_right_to_left_text_are_ordered_with_their_runs() {
    let boxes = [sized(20.0, 10.0), sized(30.0, 10.0)];
    let laid = |text: TextSpan| {
        let mut painter = painter(text).with_text_direction(TextDirection::Rtl);
        lay_out(&mut painter, &mut context(), WIDE, &boxes).expect("lays out");
        let [Some(first), Some(second)] = *painter.placeholder_rects() else {
            panic!("both are shown: {:?}", painter.placeholder_rects());
        };
        (painter, first, second)
    };
    let hebrew = "\u{5D0}\u{5D1}";
    let (painter, first, second) = laid(
        root(hebrew)
            .with_child(measured())
            .with_child(TextSpan::new(hebrew))
            .with_child(measured()),
    );
    assert!(second.right() < first.left(), "{first:?}, {second:?}");
    // The text before a box is on its right.
    assert!(near(caret(&painter, hebrew.len()).dx, first.right()));
    assert!(near(second.left(), 0.0), "{second:?} ends the line");

    // Among letters that read from the left the boxes do too.
    let (_, first, second) = laid(
        root(hebrew)
            .with_child(TextSpan::new(" ab"))
            .with_child(measured())
            .with_child(TextSpan::new("cd"))
            .with_child(measured())
            .with_child(TextSpan::new("ef")),
    );
    assert!(first.right() < second.left(), "{first:?}, {second:?}");
}

/// A justified line spreads its spaces, and the boxes behind them go along.
#[test]
fn a_justified_line_moves_its_placeholders() {
    let boxes = [sized(20.0, 10.0), sized(20.0, 10.0)];
    let text = || {
        root("aa ")
            .with_child(measured())
            .with_child(TextSpan::new(" bb "))
            .with_child(measured())
            .with_child(TextSpan::new(" ccccccccccccccc"))
    };
    let rects = |align| {
        let mut painter = painter(text()).with_text_align(align);
        TextMeasurement::new(&mut context(), &TextSizing::fixed())
            .placeholders(&boxes)
            .layout(&mut painter, TextConstraints::of_width(130.0, 130.0))
            .expect("lays out");
        assert_eq!(painter.line_metrics().len(), 2);
        let [Some(first), Some(second)] = *painter.placeholder_rects() else {
            panic!("both are shown: {:?}", painter.placeholder_rects());
        };
        assert!(near(first.left(), caret(&painter, 3).dx), "at its caret");
        (first, second)
    };
    let (start, justified) = (rects(TextAlign::Start), rects(TextAlign::Justify));
    let (by_first, by_second) = (
        justified.0.left() - start.0.left(),
        justified.1.left() - start.1.left(),
    );
    assert!(by_first > 1.0, "{by_first}");
    assert!(by_second > by_first + 1.0, "{by_first}, then {by_second}");
    assert!(near(justified.0.width(), 20.0), "its size is its own");
    assert!(near(justified.1.right(), 130.0), "{:?}", justified.1);
}

/// A line breaks beside a box as beside the character it stands for: a mark that closes stays
/// with the box before it and an opening one with the box after it, and a space or a letter
/// leaves the break.
#[test]
fn a_box_keeps_the_punctuation_beside_it_on_its_line() {
    const BOX: f64 = 40.0;
    let widths = |text: &str| laid_out(root(text), 1000.0, &[]).width();
    let object = '\u{FFFC}'.len_utf8();
    let forms: [(&str, PlaceholderSpan, &[PlaceholderDimensions]); 2] = [
        (
            "fixed",
            PlaceholderSpan::fixed(BOX, 10.0, PlaceholderAlignment::Baseline),
            &[],
        ),
        ("measured", measured(), &[sized(BOX, 10.0)]),
    ];
    for (form, placeholder, boxes) in forms {
        let laid = |before: &str, after: &str, width: f64| {
            let text = root(before)
                .with_child(placeholder.clone())
                .with_child(TextSpan::new(after));
            laid_out(text, width, boxes)
        };
        let line_of = |painter: &TextPainter, at| painter.line_of(TextPosition::downstream(at));
        for mark in [",", ".", ")"] {
            // Room for the word and the box, and not for the mark: both go down.
            let width = widths("aa a") - widths("a") + BOX + 1.0;
            let painter = laid("aa ", &format!("{mark} bb"), width);
            let at = "aa ".len();
            assert_eq!(line_of(&painter, 0), 0);
            assert_eq!(line_of(&painter, at), 1, "{form}, {mark}: the box");
            assert_eq!(line_of(&painter, at + object), 1, "{form}, {mark}");
            // Room for the box with its mark, and not for the next word.
            let width = BOX + widths(mark) + 1.0;
            let painter = laid(
                "",
                &format!("{mark} bbbbbb"),
                width.max(widths("bbbbbb") + 1.0),
            );
            assert_eq!(line_of(&painter, object), 0, "{form}, {mark}");
            assert_eq!(line_of(&painter, object + 2), 1, "{form}, the word after");
        }
        // An opening bracket that has room and whose box has not goes down with it.
        let painter = laid("aa (", " bb", widths("aa (") + BOX / 2.0);
        assert_eq!(line_of(&painter, 1), 0);
        assert_eq!(line_of(&painter, "aa ".len()), 1, "{form}, the bracket");
        assert_eq!(line_of(&painter, "aa (".len()), 1, "{form}, its box");
        // A letter before a box does not, and neither does a word after a space.
        let painter = laid("aaa", " bbb", BOX + 1.0);
        assert_eq!(line_of(&painter, 0), 0);
        assert_eq!(line_of(&painter, "aaa".len()), 1, "{form}, after a letter");
        assert_eq!(
            line_of(&painter, "aaa".len() + object + 1),
            2,
            "{form}, after a space"
        );
    }
}

/// A text whose weight is synthesized is built twice: the box and the cluster of a U+FFFC with
/// no box are in the layout that stays, once.
#[test]
fn a_box_in_a_text_with_a_synthesized_weight_is_placed_once() {
    // A mark behind the character, which UAX #29 has in its cluster.
    let words = "\u{FFFC}\u{301} bold";
    let style = TextStyle::new()
        .with_font_size(SIZE)
        .with_font_weight(FontWeight::W900);
    let text = TextSpan::with_children(vec![
        InlineSpan::from(TextSpan::new(words)),
        measured().into(),
        TextSpan::new(" text").into(),
    ])
    .with_style(style.clone());
    let painter = laid_out(text, WIDE, &[sized(40.0, 10.0)]);
    let shaped = painted(&painter);
    let is_bolder = |run: flui_painting::ShapedRun<'_>| run.synthesis().embolden_weight > 0;
    assert!(shaped.runs().all(is_bolder), "{shaped:?}");
    let rect = only_rect(&painter);
    assert!(near(rect.left(), caret(&painter, words.len()).dx));
    let after = words.len() + '\u{FFFC}'.len_utf8();
    assert!(near(caret(&painter, after).dx, rect.right()));
    // As wide as it is alone: a cluster shared with the mark would halve it.
    let object = '\u{FFFC}'.len_utf8();
    let alone = laid_out(root("\u{FFFC}").with_style(style), WIDE, &[]);
    assert!(near(caret(&painter, object).dx, alone.width()));
}

/// A label is shaped again where its box breaks it, and a text with a table of its lines' ends
/// is broken by sums; one with a box in it is broken by Parley from its first shaping on.
#[test]
fn a_text_with_a_box_is_no_label_and_has_no_table_of_line_ends() {
    let boxes = [sized(20.0, 10.0)];
    // What a layout and two narrower ones cost.
    let moved = |text: InlineSpan, boxes: &[PlaceholderDimensions], widths: [f64; 3]| {
        let mut painter = painter(text);
        let mut context = context();
        widths.map(|width| {
            costs(&mut context, |context| {
                lay_out(&mut painter, context, width, boxes).expect("lays out");
            })
        })
    };
    let short = "a short text";
    let one_line = [WIDE, 60.0, 50.0];
    assert_eq!(
        moved(root(short).into(), &[], one_line),
        [(1, 0), (1, 0), (0, 1)]
    );
    let text = root(short).with_child(measured()).into();
    assert_eq!(moved(text, &boxes, one_line), [(1, 0), (0, 1), (0, 1)]);

    // Where the lines may end is read at the second width that moves them.
    let lines = [WIDE, NARROW, 180.0];
    assert_eq!(
        moved(root(PROSE).into(), &[], lines),
        [(1, 0), (0, 1), (0, 0)]
    );
    let text = root(PROSE).with_child(measured()).into();
    assert_eq!(moved(text, &boxes, lines), [(1, 0), (0, 1), (0, 1)]);
}

fn given<'a>(
    context: &'a mut TextContext,
    sizing: &'a TextSizing,
    boxes: &'a [PlaceholderDimensions],
) -> TextMeasurement<'a> {
    TextMeasurement::new(context, sizing).placeholders(boxes)
}

/// A measurement gives one box for each measured placeholder, and one that does not is refused
/// with both numbers, by every question and by both painters.
#[test]
fn a_painter_without_a_placeholders_dimensions_returns_an_error() {
    let text = || root("a").with_child(measured()).with_child(measured());
    let three = [sized(1.0, 1.0); 3];
    for supplied in [0, 1, 3] {
        let boxes = &three[..supplied];
        let mut painter = painter(text());
        lay_out(&mut painter, &mut context(), WIDE, &three[..2]).expect("lays out");
        let mut long = LongTextPainter::new("", TextStyle::new(), TextDirection::Ltr);
        let _ = long.set_text("a\u{FFFC}\u{FFFC}", &[1, 4]);
        let mut context = context();
        let sizing = TextSizing::fixed();

        let errors = [
            given(&mut context, &sizing, boxes)
                .dry_size(&painter, TextConstraints::of_width(0.0, WIDE))
                .err(),
            given(&mut context, &sizing, boxes)
                .min_intrinsic_width(&painter)
                .err(),
            given(&mut context, &sizing, boxes)
                .layout(&mut painter, TextConstraints::of_width(0.0, WIDE))
                .err(),
            long.dry_size(&mut given(&mut context, &sizing, boxes), 0.0, WIDE)
                .err(),
            long.layout(&mut given(&mut context, &sizing, boxes), 0.0, WIDE)
                .err(),
        ];
        for (question, error) in errors.iter().enumerate() {
            let is_count = matches!(
                error,
                Some(TextMeasurementError::Layout(TextLayoutError::PlaceholderCount {
                    measured: 2,
                    supplied: given,
                })) if *given == supplied
            );
            assert!(is_count, "question {question}, {supplied} boxes: {error:?}");
        }
        let message = errors[0].as_ref().expect("an error").to_string();
        assert!(
            message.contains('2') && message.contains(&supplied.to_string()),
            "{message}"
        );
        assert!(!painter.has_layout() && !long.has_layout());
    }
}

/// A box no line can hold is refused by the length that is wrong, whoever states its size, and
/// the painter has no layout until it is given another.
#[test]
fn a_placeholder_size_that_is_not_finite_is_refused() {
    let same = |one: f64, other: f64| one.to_bits() == other.to_bits();
    let refused = |error: Result<(), TextMeasurementError>, bad: PlaceholderDimensions| match error
    {
        Err(TextMeasurementError::Layout(TextLayoutError::InvalidPlaceholderSize {
            width,
            height,
        })) => bad.baseline_offset.is_none() && same(width, bad.width) && same(height, bad.height),
        Err(TextMeasurementError::Layout(TextLayoutError::InvalidPlaceholderBaseline {
            offset,
        })) => bad.baseline_offset.is_some_and(|given| same(offset, given)),
        _ => false,
    };
    let with_baseline = |offset| sized(1.0, 1.0).with_baseline_offset(offset);
    for bad in [
        sized(f64::NAN, 1.0),
        sized(1.0, f64::INFINITY),
        sized(-1.0, 1.0),
        sized(1.0, 1e300),
        with_baseline(f64::NAN),
        with_baseline(-1.0),
    ] {
        let mut painter = painter(root("a").with_child(measured()));
        let mut context = context();
        let laid = lay_out(&mut painter, &mut context, WIDE, &[bad]);
        assert!(refused(laid, bad), "{bad:?}");
        assert!(!painter.has_layout());
        let laid = lay_out(&mut painter, &mut context, WIDE, &[sized(1.0, 1.0)]);
        assert!(laid.is_ok(), "after {bad:?}: {laid:?}");
        if bad.baseline_offset.is_none() {
            let span = PlaceholderSpan::fixed(bad.width, bad.height, PlaceholderAlignment::Top);
            let mut fixed = self::painter(root("a").with_child(span));
            assert!(refused(lay_out(&mut fixed, &mut context, WIDE, &[]), bad));
        }
    }
    // A size each `f32` holds, and a line of two that no `f32` does.
    let mut painter = painter(root("a").with_child(measured()).with_child(measured()));
    let laid = lay_out(&mut painter, &mut context(), WIDE, &[sized(3e38, 1.0); 2]);
    assert!(
        matches!(
            laid,
            Err(TextMeasurementError::Layout(
                TextLayoutError::NonFiniteGeometry
            ))
        ),
        "{laid:?}"
    );
    // An offset of a long text where it has no U+FFFC, and two at one.
    for offsets in [&[0][..], &[2], &[9], &[1, 1], &[4, 1]] {
        let mut long = LongTextPainter::new("", TextStyle::new(), TextDirection::Ltr);
        let _ = long.set_text("a\u{FFFC}\u{FFFC}", offsets);
        let boxes = [sized(1.0, 1.0); 2];
        let mut context = context();
        let laid = long.layout(
            &mut TextMeasurement::new(&mut context, &TextSizing::fixed())
                .placeholders(&boxes[..offsets.len()]),
            0.0,
            WIDE,
        );
        assert!(
            matches!(
                laid,
                Err(TextMeasurementError::Layout(
                    TextLayoutError::InvalidPlaceholderOffset { .. }
                ))
            ),
            "{offsets:?}: {laid:?}"
        );
    }
}

/// A box of another size costs one breaking of its text and no shaping, whatever the text is,
/// and lays it out as a fresh shaping does. Lines the box places take a second breaking, which
/// sets them in the width the first one finds, as at any width that moves them.
#[test]
fn a_changed_placeholder_size_breaks_lines_again_without_shaping() {
    let text = |style: TextStyle| {
        TextSpan::with_children(vec![
            InlineSpan::from(TextSpan::new(PROSE)),
            measured().into(),
            TextSpan::new(PROSE).into(),
        ])
        .with_style(style.with_font_size(SIZE))
    };
    let wrapped = || painter(text(TextStyle::new()));
    let cut = wrapped()
        .with_max_lines(Some(9))
        .with_overflow(TextOverflow::Ellipsis);
    let bold = painter(text(TextStyle::new().with_font_weight(FontWeight::W900)));
    let aligned = |align| wrapped().with_text_align(align);
    let rtl = wrapped().with_text_direction(TextDirection::Rtl);
    for (name, mut painter, breakings) in [
        ("wrapped", wrapped(), 1),
        ("cut", cut, 1),
        ("bold", bold, 1),
        ("centred", aligned(TextAlign::Center), 2),
        ("right", aligned(TextAlign::Right), 2),
        ("justified", aligned(TextAlign::Justify), 2),
        ("right to left", rtl, 2),
    ] {
        let mut context = context();
        lay_out(&mut painter, &mut context, NARROW, &[sized(20.0, 10.0)]).expect("lays out");
        let other = [sized(50.0, 40.0)];
        let cost = costs(&mut context, |context| {
            lay_out(&mut painter, context, NARROW, &other).expect("lays out");
        });
        assert_eq!(cost, (0, breakings), "{name}: shapings and breakings");
        let rect = only_rect(&painter);
        assert!(near(rect.width(), 50.0) && near(rect.height(), 40.0));

        let fonts = fonts();
        let mut fresh = self::painter(painter.text().cloned().expect("a text"))
            .with_max_lines(painter.max_lines())
            .with_overflow(painter.overflow())
            .with_text_align(painter.text_align())
            .with_text_direction(painter.text_direction().expect("a direction"));
        lay_out(&mut fresh, &mut keeping_nothing(&fonts), NARROW, &other).expect("lays out");
        assert_eq!(painter.placeholder_rects(), fresh.placeholder_rects());
        assert_eq!(painter.size(), fresh.size(), "{name}");
        assert_eq!(painter.line_layouts(), fresh.line_layouts(), "{name}");
        let min = |painter: &TextPainter| {
            TextMeasurement::new(&mut self::context(), &TextSizing::fixed())
                .placeholders(&other)
                .min_intrinsic_width(painter)
                .expect("measures")
        };
        assert!(near(min(&painter), min(&fresh)), "{name}");
    }
}

/// `count` numbered lines, enough of them for many blocks.
fn numbered(count: usize) -> Vec<String> {
    let line = |index| format!("line {index} of a text that is long\n");
    (0..count).map(line).collect()
}

/// `lines` with a box in front of each of the lines `at`, and the bytes the boxes stand at.
fn with_boxes(lines: &[String], at: &[usize]) -> (String, Vec<usize>) {
    let (mut text, mut offsets) = (String::new(), Vec::new());
    for (index, line) in lines.iter().enumerate() {
        if at.contains(&index) {
            offsets.push(text.len());
            text.push('\u{FFFC}');
        }
        text.push_str(line);
    }
    (text, offsets)
}

fn lay_out_long(
    long: &mut LongTextPainter,
    context: &mut TextContext,
    boxes: &[PlaceholderDimensions],
) {
    long.layout(
        &mut TextMeasurement::new(context, &TextSizing::fixed()).placeholders(boxes),
        0.0,
        WIDE,
    )
    .expect("lays out");
}

fn long_painter() -> LongTextPainter {
    let style = TextStyle::new().with_font_size(SIZE);
    LongTextPainter::new("", style, TextDirection::Ltr)
}

/// A box of a long text that changes its size has its own block broken again, once, and no
/// block shaped.
#[test]
fn a_changed_placeholder_size_lays_out_its_block_alone() {
    let lines = numbered(600);
    let (text, offsets) = with_boxes(&lines, &[2, 300, 599]);
    let mut context = context();
    let mut long = long_painter();
    let _ = long.set_text(&text, &offsets);
    let mut boxes = [sized(20.0, 10.0); 3];
    lay_out_long(&mut long, &mut context, &boxes);
    assert!(long.line_layouts().count() > 3, "a text of several blocks");
    let height = long.size().height;
    boxes[1] = sized(30.0, 100.0);
    let cost = costs(&mut context, |context| {
        lay_out_long(&mut long, context, &boxes);
    });
    assert_eq!(cost, (0, 1), "shapings and breakings");
    let ordinal = ordinals(&spans_of(&text, &offsets))[1];
    let rect = long.placeholder_rect(ordinal).expect("is in the text");
    assert!(near(rect.height(), 100.0), "{rect:?}");
    assert!(long.size().height > height + 70.0);
    let same = costs(&mut context, |context| {
        lay_out_long(&mut long, context, &boxes);
    });
    assert_eq!(same, (0, 0), "nothing has changed");

    // Centred lines are set in the width of the widest, which the box now makes. A block without a
    // box moves there by the ends of its lines, and one that holds a box breaks once more.
    for (at, breakings) in [(&[300][..], 2), (&[2, 300, 599], 4)] {
        let (text, offsets) = with_boxes(&lines, at);
        let mut centred = long_painter();
        let _ = centred.set_text_align(TextAlign::Center);
        let _ = centred.set_text(&text, &offsets);
        let mut boxes = vec![sized(20.0, 10.0); at.len()];
        lay_out_long(&mut centred, &mut context, &boxes);
        boxes[at.len() / 2] = sized(300.0, 100.0);
        let cost = costs(&mut context, |context| {
            lay_out_long(&mut centred, context, &boxes);
        });
        assert_eq!(cost, (0, breakings), "boxes at {at:?}");
    }
}
/// `text` with a measured placeholder at each of `offsets`, as the spans of one paragraph.
fn spans_of(text: &str, offsets: &[usize]) -> InlineSpan {
    let mut spans = root("");
    let mut from = 0;
    for &offset in offsets {
        spans = spans
            .with_child(TextSpan::new(&text[from..offset]))
            .with_child(measured());
        from = offset + '\u{FFFC}'.len_utf8();
    }
    spans.with_child(TextSpan::new(&text[from..])).into()
}

/// The boxes of a long text stand where one paragraph has them, in whichever block they are,
/// and an edit takes one along to another. A character that becomes a box, and a box that
/// becomes one, is laid out again.
#[test]
fn a_long_text_places_a_box_in_the_block_that_holds_it() {
    let lines = numbered(600);
    let mut long = long_painter();
    let mut context = context();
    let boxes = [sized(20.0, 30.0), sized(25.0, 10.0), sized(30.0, 40.0)];
    let mut lay_out_as_one = |text: &str, offsets: &[usize], what: &str| {
        let _ = long.set_text(text, offsets);
        let boxes = &boxes[..offsets.len()];
        lay_out_long(&mut long, &mut context, boxes);
        let spans = spans_of(text, offsets);
        let ordinals = ordinals(&spans);
        let one = laid_out(spans, WIDE, boxes);
        for &ordinal in &ordinals {
            let rects = [
                long.placeholder_rect(ordinal).expect("is in the text"),
                one.placeholder_rect(ordinal).expect("is in the text"),
            ];
            let sides = rects.map(|rect| [rect.left(), rect.top(), rect.right(), rect.bottom()]);
            assert!(
                (0..4).all(|side| (sides[0][side] - sides[1][side]).abs() < 0.1),
                "{what}, {ordinal:?}: {sides:?}"
            );
        }
        assert!((long.size().height - one.height()).abs() < 0.1, "{what}");
        assert_eq!(long.placeholder_rect(after(&ordinals)), None, "{what}");
    };
    // The first block, a middle one and the last.
    let (text, offsets) = with_boxes(&lines, &[0, 300, 599]);
    lay_out_as_one(&text, &offsets, "three boxes");
    let (moved, there) = with_boxes(&lines, &[0, 450, 599]);
    lay_out_as_one(&moved, &there, "a box moved to another block");
    let longer = format!("{}{moved}", numbered(40).concat());
    let shifted: Vec<usize> = there
        .iter()
        .map(|at| at + longer.len() - moved.len())
        .collect();
    lay_out_as_one(&longer, &shifted, "text before the boxes");
    lay_out_as_one(&longer, &shifted[1..], "a box that became a character");
    lay_out_as_one(&longer, &shifted, "a character that became a box");
    lay_out_as_one(&longer, &[], "no box");
}

/// An ordinal behind all of `held`.
fn after(held: &[PlaceholderOrdinal]) -> PlaceholderOrdinal {
    let more = (0..=held.len()).fold(root(""), |text, _| text.with_child(measured()));
    ordinals(&more.into())[held.len()]
}

/// The boxes are an input of the layout: with others the same painter in the same box, fonts and
/// sizing is laid out again, and its rectangles are the new ones.
#[test]
fn a_layout_asked_again_with_other_boxes_is_laid_out_again() {
    let mut painter = painter(root("aa ").with_child(measured()).with_child(root(" bb")));
    let mut context = context();
    let small = [sized(20.0, 10.0)];
    lay_out(&mut painter, &mut context, WIDE, &small).expect("lays out");
    let (width, height) = (painter.width(), painter.height());
    assert!(near(only_rect(&painter).width(), 20.0));
    let again = costs(&mut context, |context| {
        lay_out(&mut painter, context, WIDE, &small).expect("lays out");
    });
    assert_eq!(again, (0, 0), "the same boxes");
    lay_out(&mut painter, &mut context, WIDE, &[sized(50.0, 90.0)]).expect("lays out");
    assert!(near(only_rect(&painter).width(), 50.0));
    assert!(near(painter.width(), width + 30.0));
    assert!(painter.height() > height + 70.0);
    // A box that only its baseline moves.
    let lower = sized(50.0, 90.0).with_baseline_offset(45.0);
    lay_out(&mut painter, &mut context, WIDE, &[lower]).expect("lays out");
    assert!(near(only_rect(&painter).top() + 45.0, baseline(&painter)));
}

/// The same text with a box where it had a character, or the other way round, is another text
/// to the shaper.
#[test]
fn a_placeholder_that_became_a_character_is_shaped_again() {
    let as_box = || root("aa").with_child(measured());
    let as_character = || root("aa").with_child(TextSpan::new("\u{FFFC}"));
    let boxes = [sized(70.0, 10.0)];
    let mut context = context();
    let mut painter = painter(as_box());
    lay_out(&mut painter, &mut context, WIDE, &boxes).expect("lays out");
    let width = painter.width();
    let cost = costs(&mut context, |context| {
        let _ = painter.set_text(Some(as_character().into()));
        lay_out(&mut painter, context, WIDE, &[]).expect("lays out");
    });
    assert_eq!(cost.0, 1, "a character is shaped");
    assert_eq!(painter.placeholder_rects(), []);
    assert_eq!(glyphs(&painter), 3);
    assert!(painter.width() < width);
    // Shaped once more each, both are kept, and each is found by its own key.
    let mut shown = |painter: &mut TextPainter, text: TextSpan, boxes: &[PlaceholderDimensions]| {
        let _ = painter.set_text(Some(text.into()));
        lay_out(painter, &mut context, WIDE, boxes).expect("lays out");
    };
    shown(&mut painter, as_box(), &boxes);
    shown(&mut painter, as_character(), &[]);
    let cost = costs(&mut context, |context| {
        let _ = painter.set_text(Some(as_box().into()));
        lay_out(&mut painter, context, WIDE, &boxes).expect("lays out");
    });
    assert_eq!(cost.0, 0, "found among the kept ones");
    assert!(near(only_rect(&painter).width(), 70.0));
    assert!(near(painter.width(), width));
}

fn widths(
    painter: &TextPainter,
    context: &mut TextContext,
    [least, most]: [&[PlaceholderDimensions]; 2],
) -> (f64, f64) {
    let sizing = TextSizing::fixed();
    let mut asked = |boxes| {
        let mut measurement = TextMeasurement::new(context, &sizing).placeholders(boxes);
        (
            measurement.min_intrinsic_width(painter).expect("measures"),
            measurement.max_intrinsic_width(painter).expect("measures"),
        )
    };
    (asked(least).0, asked(most).1)
}

/// The narrowest and the widest width are asked with the children's own narrowest and widest,
/// after the text is laid out around others: none of it is shaped.
#[test]
fn an_intrinsic_width_asked_with_other_boxes_shapes_nothing() {
    let mut painter = painter(root("aa bb ").with_child(measured()));
    let mut context = context();
    lay_out(&mut painter, &mut context, WIDE, &[sized(60.0, 10.0)]).expect("lays out");
    let cost = costs(&mut context, |context| {
        for _ in 0..2 {
            let (least, most) = widths(
                &painter,
                context,
                [&[sized(40.0, 10.0)], &[sized(200.0, 10.0)]],
            );
            assert!(near(least, 40.0), "{least}");
            assert!(most > 200.0, "{most}");
        }
    });
    assert_eq!(cost.0, 0, "shapings");
}

/// The first question about a text shapes it, and the ones after it and the layout, each with
/// boxes of other sizes, start from that shaping.
#[test]
fn an_intrinsic_width_asked_first_shapes_once() {
    let mut painter = painter(root("aa bb ").with_child(measured()));
    let mut context = context();
    let cost = costs(&mut context, |context| {
        let _ = widths(
            &painter,
            context,
            [&[sized(40.0, 10.0)], &[sized(200.0, 10.0)]],
        );
        lay_out(&mut painter, context, WIDE, &[sized(60.0, 10.0)]).expect("lays out");
    });
    assert_eq!(cost.0, 1, "shapings");
    assert!(near(only_rect(&painter).width(), 60.0));
}

/// An intrinsic width and a dry size are of the boxes the question brings, and the layout the
/// painter shows is as it was.
#[test]
fn an_intrinsic_width_reads_the_boxes_it_is_asked_with() {
    let text = || root("aa bb ").with_child(measured());
    let mut painter = painter(text());
    let mut context = context();
    let committed = [sized(60.0, 10.0)];
    lay_out(&mut painter, &mut context, WIDE, &committed).expect("lays out");
    let (size, rect) = (painter.size(), only_rect(&painter));
    for width in [30.0, 150.0, 60.0] {
        let boxes = [sized(width, 50.0)];
        let fresh = laid_out(text(), WIDE, &boxes);
        let (least, most) = widths(&painter, &mut context, [&boxes, &boxes]);
        assert!(
            near(least, width.max(widths_of_a_word())),
            "{width}: {least}"
        );
        assert!(near(most, fresh.width()), "{width}: {most}");
        let dry = TextMeasurement::new(&mut context, &TextSizing::fixed())
            .placeholders(&boxes)
            .dry_size(&painter, TextConstraints::of_width(0.0, WIDE))
            .expect("measures");
        assert_eq!(dry, fresh.size(), "{width}");
        assert_eq!((painter.size(), only_rect(&painter)), (size, rect));
    }
}

fn widths_of_a_word() -> f64 {
    laid_out(root("bb"), WIDE, &[]).width()
}

/// Two paragraphs of one text share its shaping until one has a box of another size: each keeps
/// its own rectangles.
#[test]
fn a_shared_shaping_is_copied_before_a_box_is_edited() {
    let text = || root(PROSE).with_child(measured());
    let mut context = context();
    let (first, second) = ([sized(20.0, 10.0)], [sized(70.0, 30.0)]);
    // A text is kept from its second shaping on.
    lay_out(&mut painter(text()), &mut context, NARROW, &first).expect("lays out");
    let mut one = painter(text());
    lay_out(&mut one, &mut context, NARROW, &first).expect("lays out");
    let mut two = painter(text());
    let cost = costs(&mut context, |context| {
        lay_out(&mut two, context, NARROW, &first).expect("lays out");
        lay_out(&mut two, context, NARROW, &second).expect("lays out");
    });
    assert_eq!(cost.0, 0, "it is shaped once for both");
    assert!(near(only_rect(&one).width(), 20.0));
    assert!(near(only_rect(&two).width(), 70.0));
    for (painter, boxes) in [(&one, &first), (&two, &second)] {
        let fonts = fonts();
        let mut fresh = self::painter(text());
        lay_out(&mut fresh, &mut keeping_nothing(&fonts), NARROW, boxes).expect("lays out");
        assert_eq!(only_rect(painter), only_rect(&fresh));
        assert_eq!(painter.line_layouts(), fresh.line_layouts());
    }
    // A third is found as the first was.
    let mut three = painter(text());
    let cost = costs(&mut context, |context| {
        lay_out(&mut three, context, NARROW, &first).expect("lays out");
    });
    assert_eq!(cost, (0, 0));
    assert_eq!(only_rect(&three), only_rect(&one));
}

/// A text with no box in it costs what it does where no text can hold one: a label is shaped again
/// for the first box that breaks it, a text of several lines has them added up from the second
/// width that moves them on, and a cut one is laid out from the shaping it has.
#[test]
fn text_without_placeholders_shapes_as_before() {
    let label = ("a label", TextOverflow::Visible, 30.0);
    let lines = (PROSE, TextOverflow::Visible, NARROW);
    let cut = (PROSE, TextOverflow::Ellipsis, NARROW);
    let rows: [(_, [Costs; 4]); 3] = [
        (label, [(1, 0), (1, 0), (0, 1), (0, 1)]),
        (lines, [(1, 0), (0, 1), (0, 0), (0, 0)]),
        (cut, [(2, 0), (0, 1), (0, 0), (0, 0)]),
    ];
    for ((words, overflow, narrow), expected) in rows {
        let text = || {
            painter(root(words))
                .with_overflow(overflow)
                .with_max_lines(Some(3))
        };
        let (mut painter, mut context) = (text(), context());
        let spent = [WIDE, narrow, WIDE - 1.0, narrow + 1.0].map(|width| {
            costs(&mut context, |context| {
                lay_out(&mut painter, context, width, &[]).expect("lays out");
            })
        });
        assert_eq!(spent, expected, "{words}, {overflow:?}");
    }
}

/// A tall box makes its line as deep as it hangs, and the text's own foot stays as far below the
/// baseline as it is without the box: on a line that wraps, on one an ellipsis cuts, also at
/// another width, and on the first line of a long text.
#[test]
fn a_box_below_the_baseline_leaves_the_ideographic_baseline_at_the_foot_of_the_text() {
    let foot = |painter: &TextPainter| {
        painter.compute_distance_to_actual_baseline(TextBaseline::Ideographic) - baseline(painter)
    };
    let hanging = |under: f64| sized(10.0, 5.0 + under).with_baseline_offset(5.0);
    let words = " and words that go on past the line";
    // The span with the lowest text on the line is another than the root.
    let plain = || styled("ag", 12.0).with_child(styled("ag", 24.0));
    let boxed = || {
        plain()
            .with_child(measured())
            .with_child(TextSpan::new(words))
    };
    let expected = foot(&laid_out(plain(), WIDE, &[]));
    for overflow in [TextOverflow::Visible, TextOverflow::Ellipsis] {
        for max_lines in [None, Some(1), Some(2)] {
            let mut painter = painter(boxed())
                .with_max_lines(max_lines)
                .with_overflow(overflow);
            let mut context = context();
            for (under, width) in [(1.0, 160.0), (60.0, 160.0), (60.0, 130.0)] {
                let case = format!("{overflow:?}, {max_lines:?}, {under} under, {width} wide");
                lay_out(&mut painter, &mut context, width, &[hanging(under)]).expect("lays out");
                assert!(only_rect(&painter).bottom() > baseline(&painter), "{case}");
                assert!(near(foot(&painter), expected), "{case}: {}", foot(&painter));
            }
        }
    }
    // One an ellipsis hides says nothing of the line, and neither does the text it hides.
    let mut hidden = painter(
        styled("a start that is long enough ", 12.0)
            .with_child(styled("ag", 24.0))
            .with_child(measured()),
    )
    .with_max_lines(Some(1))
    .with_overflow(TextOverflow::Ellipsis);
    lay_out(&mut hidden, &mut context(), 80.0, &[hanging(60.0)]).expect("lays out");
    assert_eq!(hidden.placeholder_rects(), [None]);
    let small = foot(&laid_out(styled("a", 12.0), WIDE, &[]));
    assert!(near(foot(&hidden), small), "{}", foot(&hidden));

    let mut long = long_painter();
    let mut first_baseline = |at: &[usize], boxes: &[PlaceholderDimensions], baseline| {
        let (text, offsets) = with_boxes(&numbered(600), at);
        let _ = long.set_text(&text, &offsets);
        let (mut context, sizing) = (context(), TextSizing::fixed());
        let mut measurement = TextMeasurement::new(&mut context, &sizing).placeholders(boxes);
        long.dry_baseline(&mut measurement, 0.0, WIDE, baseline)
            .expect("measures")
    };
    let mut long_foot = |at: &[usize], boxes: &[PlaceholderDimensions]| {
        first_baseline(at, boxes, TextBaseline::Ideographic)
            - first_baseline(at, boxes, TextBaseline::Alphabetic)
    };
    assert!(near(long_foot(&[0], &[hanging(60.0)]), long_foot(&[], &[])));

    // Nor does the break that ends the line, however large its span is and low the box hangs.
    for overflow in [TextOverflow::Visible, TextOverflow::Ellipsis] {
        let broken = styled("ag ", 12.0)
            .with_child(measured())
            .with_child(TextSpan::new(" and words that go on past the line"))
            .with_child(styled("\nmore", 40.0));
        let mut painter = painter(broken)
            .with_wrap(TextWrap::NoWrap)
            .with_overflow(overflow);
        for under in [1.0, 60.0] {
            lay_out(&mut painter, &mut context(), 100.0, &[hanging(under)]).expect("lays out");
            let foot = foot(&painter);
            assert!(near(foot, small), "{overflow:?}, {under} under: {foot}");
        }
    }
}

/// A line an ellipsis cuts is as tall as the span of a box it shows, also where that span holds
/// nothing else, and as the same line that fits.
#[test]
fn a_cut_line_is_as_tall_as_the_span_a_box_stands_alone_in() {
    let alone = |alignment| {
        let holds = PlaceholderSpan::fixed(6.0, 6.0, alignment);
        let large = TextStyle::new().with_font_size(40.0);
        styled("a ", 12.0).with_child(TextSpan::with_children(vec![holds]).with_style(large))
    };
    for alignment in [PlaceholderAlignment::Baseline, PlaceholderAlignment::Top] {
        let whole = laid_out(alone(alignment), WIDE, &[]);
        let words = TextSpan::new(" and words that the ellipsis stands for");
        let mut cut = painter(alone(alignment).with_child(words))
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::Ellipsis);
        lay_out(&mut cut, &mut context(), 80.0, &[]).expect("lays out");
        assert!(cut.did_exceed_max_lines());
        assert!(
            near(cut.height(), whole.height()) && near(baseline(&cut), baseline(&whole)),
            "{alignment:?}: {} and {}",
            cut.height(),
            whole.height()
        );
    }
}

/// How far a span reaches is read from its font and not from a box in it: a box an ellipsis hides
/// leaves the line as tall as the box it shows of the same span makes it, and that box where it
/// stands. A box 100 000 px tall does so however it is aligned. One that hangs from the top of its
/// text does at any height; one aligned otherwise puts the baseline Parley sets the line on as far
/// down as it is tall, where `f32` is no finer than 1/16 px at a million.
#[test]
fn a_hidden_box_leaves_the_reach_of_its_span_to_its_font() {
    let measure = |alignment, hidden: f64| {
        let large = TextStyle::new().with_font_size(40.0);
        let boxes = TextSpan::with_children(vec![
            InlineSpan::from(PlaceholderSpan::measured(alignment)),
            InlineSpan::from(measured()),
        ])
        .with_style(large);
        let mut cut = painter(styled("a ", 12.0).with_child(boxes))
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::StartEllipsis);
        let sizes = [sized(100.0, hidden), sized(6.0, 6.0)];
        lay_out(&mut cut, &mut context(), 80.0, &sizes).expect("lays out");
        let &[None, Some(shown)] = cut.placeholder_rects() else {
            panic!("premise: the first box is hidden");
        };
        [cut.height(), baseline(&cut), shown.top(), shown.bottom()]
    };
    let any_height = &[1e5, 1e6, 1e7, 1e8][..];
    for (alignment, heights) in [
        (PlaceholderAlignment::Top, any_height),
        (PlaceholderAlignment::Baseline, &[1e5]),
        (PlaceholderAlignment::AboveBaseline, &[1e5]),
        (PlaceholderAlignment::BelowBaseline, &[1e5]),
        (PlaceholderAlignment::Middle, &[1e5]),
        (PlaceholderAlignment::Bottom, &[1e5]),
    ] {
        let low = measure(alignment, 6.0);
        for &tall in heights {
            let cut = measure(alignment, tall);
            assert!(
                cut.iter().zip(low).all(|(&cut, low)| near(cut, low)),
                "{alignment:?}, {tall} tall: {cut:?} and {low:?}"
            );
        }
    }
}

/// A box is a span of the text that has no glyph to fill: the spans behind it keep their own
/// fills, and a gradient behind it is laid over its own text.
#[test]
fn a_span_behind_a_box_is_painted_with_its_own_fill() {
    let gradient = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    let painter = laid_out(
        root("aa")
            .with_child(measured())
            .with_child(TextSpan::styled(
                "bb",
                TextStyle::new().with_color(Color::RED),
            ))
            .with_child(TextSpan::styled(
                "cc",
                TextStyle::new().with_gradient(gradient),
            )),
        WIDE,
        &[sized(20.0, 10.0)],
    );
    let shaped = painted(&painter);
    let mut runs = shaped.runs().map(|run| (run.glyphs().len(), run.fill()));
    assert!(matches!(runs.next(), Some((2, None))), "aa");
    assert!(
        matches!(runs.next(), Some((2, Some(GlyphFill::Color(color)))) if *color == Color::RED),
        "bb"
    );
    let Some((2, Some(GlyphFill::Gradient(placed)))) = runs.next() else {
        panic!("cc has its gradient");
    };
    let start = "aa".len() + PlaceholderSpan::TEXT.len() + "bb".len();
    let bounds = placed.bounds();
    assert!(near(bounds.left(), caret(&painter, start).dx), "{bounds:?}");
    assert!(near(bounds.right(), painter.width()), "{bounds:?}");
}

/// An underline goes to the box and on behind it: a box has no face to say where one lies.
#[test]
fn no_decoration_is_drawn_through_a_box() {
    let underlined = TextStyle::new()
        .with_font_size(SIZE)
        .with_decoration(TextDecoration::UNDERLINE);
    let text = TextSpan::styled("aa", underlined)
        .with_child(measured())
        .with_child(TextSpan::new("bb"));
    let painter = laid_out(text, WIDE, &[sized(20.0, 10.0)]);
    let list = record(|canvas| painter.paint(canvas, Offset::ZERO));
    let lines: Vec<Rect<f64>> = list
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect();
    let [before, after] = lines[..] else {
        panic!("one line on each side: {lines:?}");
    };
    let rect = only_rect(&painter);
    assert!(near(before.left(), 0.0) && near(before.right(), rect.left()));
    assert!(near(after.left(), rect.right()) && near(after.right(), painter.width()));
}

/// How much lower the first glyph's face has its baseline is asked of the first glyph, which is
/// not a box before it.
#[test]
fn the_first_glyph_of_a_text_is_the_first_behind_its_boxes() {
    let fonts = fonts();
    fonts
        .register_font(include_bytes!("../assets/fonts/MaterialIcons-Regular.ttf"))
        .expect("the icon face loads");
    // The first family has no such glyph.
    let style = TextStyle::new()
        .with_font_family("Roboto")
        .with_font_family_fallback(["Material Icons"])
        .with_font_size(40.0);
    let icon = "\u{E88A}";
    let drop = |text: TextSpan, boxes: &[PlaceholderDimensions]| {
        let mut painter = painter(text.with_style(style.clone()));
        lay_out(&mut painter, &mut TextContext::new(&fonts), WIDE, boxes).expect("lays out");
        painter.first_glyph_drop()
    };
    let alone = drop(TextSpan::new(icon), &[]);
    assert!(alone.abs() > 1.0, "{alone}");
    let behind = TextSpan::new("")
        .with_child(measured())
        .with_child(TextSpan::new(icon));
    assert!(near(drop(behind, &[sized(20.0, 10.0)]), alone));
}

/// A paragraph of `spans` with `boxes` at their U+FFFC, in 16px text, wrapped `width` wide.
fn spec<'a>(
    spans: &'a [(SharedText, Option<TextStyle>)],
    boxes: &'a [InlineBoxSpec],
    width: f32,
) -> ParagraphSpec<'a> {
    ParagraphSpec::new(spans, 16.0, TextDirection::Ltr)
        .inline_boxes(boxes)
        .max_width(width)
}

/// A paragraph built by hand is refused where one of its boxes is none a line can hold.
#[test]
fn a_paragraph_spec_with_a_box_no_line_can_hold_is_refused() {
    let spans = [("a\u{FFFC}".into(), None)];
    let lower = InlineBoxSpec::new(1, 1.0, 1.0).baseline_offset(-1.0);
    for bad in [
        InlineBoxSpec::new(1, f32::NAN, 1.0),
        InlineBoxSpec::new(1, 1.0, -1.0),
        lower,
        InlineBoxSpec::new(0, 1.0, 1.0),
    ] {
        let boxes = [bad];
        let shaped = context().shape(&spec(&spans, &boxes, 100.0));
        assert!(
            matches!(
                shaped,
                Err(TextLayoutError::InvalidPlaceholderSize { .. }
                    | TextLayoutError::InvalidPlaceholderBaseline { .. }
                    | TextLayoutError::InvalidPlaceholderOffset { .. })
            ),
            "{bad:?}"
        );
    }
}

/// Boxes that each `f32` holds are refused where together they make a geometry none does:
/// lines too high in all, a text too wide on one line after it was laid out with other sizes, and
/// an ellipsis of the paragraph's own style that is too wide though the spans are not.
#[test]
fn a_geometry_past_f32_is_refused() {
    let refused = |result: Result<(), TextMeasurementError>| {
        matches!(
            result,
            Err(TextMeasurementError::Layout(
                TextLayoutError::NonFiniteGeometry
            ))
        )
    };
    let two = || painter(root("a ").with_child(measured()).with_child(measured()));

    // Each on a line of its own.
    let high = [sized(20.0, 3e38); 2];
    assert!(refused(lay_out(&mut two(), &mut context(), 30.0, &high)));

    // Each on a line of its own that is finite; the widest the text can be is not.
    let (mut shown, mut context) = (two(), context());
    lay_out(&mut shown, &mut context, 30.0, &[sized(5.0, 5.0); 2]).expect("lays out");
    let wide = [sized(3e38, 5.0); 2];
    assert!(refused(lay_out(&mut shown, &mut context, 30.0, &wide)));

    let style = TextStyle::new().with_letter_spacing(f64::from(f32::MAX));
    let spans = [(
        "aaaa bbbb".into(),
        Some(
            TextStyle::new()
                .with_letter_spacing(0.0)
                .with_font_size(16.0),
        ),
    )];
    let cut = ParagraphSpec::new(&spans, 1e38, TextDirection::Ltr)
        .default_style(&style)
        .max_width(10.0)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let shaped = context.shape(&cut);
    assert!(
        matches!(shaped, Err(TextLayoutError::NonFiniteGeometry)),
        "{:?}",
        shaped.map(|layout| layout.metrics())
    );
}

/// A long text refuses a box no line can hold, when it is laid out and when its size is asked.
#[test]
fn a_long_text_refuses_a_box_no_line_can_hold() {
    let (text, offsets) = with_boxes(&numbered(3), &[0, 1]);
    let mut long = long_painter();
    let _ = long.set_text(&text, &offsets);
    let (mut context, sizing) = (context(), TextSizing::fixed());
    let bad = [sized(f64::NAN, 1.0), sized(1.0, 1.0)];
    let laid = long.layout(
        &mut TextMeasurement::new(&mut context, &sizing).placeholders(&bad),
        0.0,
        WIDE,
    );
    assert!(
        matches!(
            laid,
            Err(TextMeasurementError::Layout(
                TextLayoutError::InvalidPlaceholderSize { .. }
            ))
        ),
        "{laid:?}"
    );
    lay_out_long(&mut long, &mut context, &[sized(1.0, 1.0); 2]);
    let huge = [sized(3e38, 3e38); 2];
    let asked = long.dry_size(
        &mut TextMeasurement::new(&mut context, &sizing).placeholders(&huge),
        0.0,
        WIDE,
    );
    assert!(
        matches!(
            asked,
            Err(TextMeasurementError::Layout(
                TextLayoutError::NonFiniteGeometry
            ))
        ),
        "{asked:?}"
    );
}

/// Where the boxes are told follows the lines when another width moves them, in a painter and
/// in a long text.
#[test]
fn a_placeholder_rect_follows_its_line_to_another_width() {
    let centred = || {
        painter(
            root("aa bb ")
                .with_child(measured())
                .with_child(root(" cc")),
        )
        .with_text_align(TextAlign::Center)
        // Cut lines that end at hard breaks move in place, without a new layout.
        .with_wrap(TextWrap::NoWrap)
        .with_overflow(TextOverflow::Ellipsis)
    };
    let (mut moved, mut context) = (centred(), context());
    let boxes = [sized(20.0, 10.0)];
    for width in [400.0, 300.0, 40.0, 400.0] {
        lay_out(&mut moved, &mut context, width, &boxes).expect("lays out");
        let mut fresh = centred();
        lay_out(&mut fresh, &mut self::context(), width, &boxes).expect("lays out");
        assert_eq!(
            moved.placeholder_rects(),
            fresh.placeholder_rects(),
            "{width}"
        );
    }

    let (text, offsets) = with_boxes(&numbered(3), &[1]);
    let ordinal = ordinals(&spans_of(&text, &offsets))[0];
    let centred = || {
        let mut long = long_painter();
        let _ = long.set_text_align(TextAlign::Center);
        let _ = long.set_text(&text, &offsets);
        long
    };
    let mut moved = centred();
    let at = |long: &mut LongTextPainter, context: &mut TextContext, width| {
        long.layout(
            &mut TextMeasurement::new(context, &TextSizing::fixed()).placeholders(&boxes),
            0.0,
            width,
        )
        .expect("lays out");
        long.placeholder_rect(ordinal).expect("is in the text")
    };
    for width in [400.0, 300.0, 400.0] {
        let fresh = at(&mut centred(), &mut self::context(), width);
        assert_eq!(at(&mut moved, &mut context, width), fresh, "{width}");
    }
}

/// A long text asked for a size with boxes of other sizes, or under another sizing, answers as
/// one laid out so, and breaks its blocks again from the shaping where the sizing is the same.
#[test]
fn a_long_text_answers_for_the_boxes_and_the_sizing_it_is_asked_with() {
    let (text, offsets) = with_boxes(&numbered(3), &[1]);
    let long = || {
        let mut long = long_painter();
        let _ = long.set_text(&text, &offsets);
        long
    };
    let ask = |long: &LongTextPainter, context: &mut TextContext, sizing: &TextSizing, boxes| {
        long.dry_size(
            &mut TextMeasurement::new(context, sizing).placeholders(boxes),
            0.0,
            WIDE,
        )
        .expect("measures")
    };
    let fixed = TextSizing::fixed();
    let double = TextSizing::linear(2.0).expect("a factor");
    let (small, large) = ([sized(20.0, 10.0)], [sized(30.0, 100.0)]);
    let (mut laid, mut context) = (long(), context());
    lay_out_long(&mut laid, &mut context, &small);

    let mut answer = None;
    let cost = costs(&mut context, |context| {
        answer = Some(ask(&laid, context, &fixed, &large));
    });
    assert_eq!(cost.0, 0, "shapings");
    let mut fresh = self::context();
    assert_eq!(answer, Some(ask(&long(), &mut fresh, &fixed, &large)));
    assert_eq!(
        ask(&laid, &mut context, &double, &large),
        ask(&long(), &mut fresh, &double, &large)
    );
}

/// Spans and boxes of one paragraph: each piece of text in its size, `□` standing for the next
/// box.
fn paragraph(
    pieces: &[(&str, TextStyle)],
    sizes: &[(f32, f32)],
) -> (Vec<(SharedText, Option<TextStyle>)>, Vec<InlineBoxSpec>) {
    let spans: Vec<(SharedText, Option<TextStyle>)> = pieces
        .iter()
        .map(|(text, style)| (text.replace('□', "\u{FFFC}").into(), Some(style.clone())))
        .collect();
    let joined: String = spans.iter().map(|(text, _)| text.as_str()).collect();
    let boxes = joined
        .match_indices('\u{FFFC}')
        .zip(sizes)
        .map(|((offset, _), &(width, height))| InlineBoxSpec::new(offset, width, height))
        .collect();
    (spans, boxes)
}

fn size(size: f64) -> TextStyle {
    TextStyle::new().with_font_size(size)
}

/// A line an ellipsis cuts is as tall as what it shows: every box and every span of it, and
/// none of what the ellipsis stands for. Each cut paragraph is as tall as the one that holds
/// only what it shows.
#[test]
fn a_cut_line_is_as_tall_as_what_it_shows() {
    let (text, large) = (size(16.0), size(48.0));
    let long = "b".repeat(40);
    let long = long.as_str();
    let tall = (6.0, 100.0);
    // What is cut, its boxes, and what a line shows of it, whose boxes are the first ones.
    type Row<'a> = (
        &'a str,
        Vec<(&'a str, TextStyle)>,
        Vec<(f32, f32)>,
        Vec<(&'a str, TextStyle)>,
        Vec<(f32, f32)>,
    );
    let rows: Vec<Row<'_>> = vec![
        (
            "a box the ellipsis stands for",
            vec![("aaaa□", text.clone()), (long, text.clone())],
            vec![(200.0, 100.0)],
            vec![("aaaa", text.clone())],
            vec![],
        ),
        (
            "a box before all the text",
            vec![("□", text.clone()), (long, text.clone())],
            vec![tall],
            vec![("□a", text.clone())],
            vec![tall],
        ),
        (
            "a taller span the ellipsis starts in",
            vec![("aaaaaa", text.clone()), ("BBBBBBBBBBBB", large.clone())],
            vec![],
            vec![("a", text.clone())],
            vec![],
        ),
        (
            "boxes alone in their spans",
            vec![
                ("aa", text.clone()),
                ("□", size(30.0)),
                ("□", size(50.0)),
                (long, text.clone()),
            ],
            vec![(5.0, 5.0), (5.0, 5.0)],
            vec![("aa", text.clone()), ("□", size(30.0)), ("□", size(50.0))],
            vec![(5.0, 5.0), (5.0, 5.0)],
        ),
        (
            "a larger span after a box",
            vec![
                ("□", text.clone()),
                ("BB", large.clone()),
                (long, text.clone()),
            ],
            vec![(5.0, 5.0)],
            vec![("□", text.clone()), ("BB", large)],
            vec![(5.0, 5.0)],
        ),
        (
            "a span with a line height of its own",
            vec![("aa", size(16.0).with_height(3.0)), (long, text)],
            vec![],
            vec![("aa", size(16.0).with_height(3.0))],
            vec![],
        ),
    ];
    let mut context = context();
    let mut height = |pieces: &[(&str, TextStyle)], sizes: &[(f32, f32)], cut: bool| {
        let (spans, boxes) = paragraph(pieces, sizes);
        let spec = spec(&spans, &boxes, 80.0)
            .max_lines(cut.then_some(1))
            .overflow(if cut {
                TextOverflow::Ellipsis
            } else {
                TextOverflow::Visible
            })
            .wrap(if cut {
                TextWrap::Wrap
            } else {
                TextWrap::NoWrap
            });
        context.shape(&spec).expect("lays out").metrics().height
    };
    for (name, pieces, sizes, shown, shown_sizes) in rows {
        let (cut, whole) = (
            height(&pieces, &sizes, true),
            height(&shown, &shown_sizes, false),
        );
        assert!(near(cut, whole), "{name}: {cut} and {whole}");
    }
}

/// The root of a cut line's height is the box of the first span that has text, whatever the
/// paragraph's own size is, also where that text is a break alone: an empty span before it
/// gives none.
#[test]
fn a_cut_line_stands_on_the_box_of_the_first_text() {
    let long = "b".repeat(40);
    let long = long.as_str();
    let rows = [
        (
            "a break",
            vec![("\n", size(10.0)), ("a", size(12.0)), (long, size(30.0))],
        ),
        (
            "a break after an empty span",
            vec![
                ("", size(30.0)),
                ("\n", size(10.0)),
                ("a", size(12.0)),
                (long, size(30.0)),
            ],
        ),
    ];
    for (name, pieces) in rows {
        let (spans, _) = paragraph(&pieces, &[]);
        let cut = ParagraphSpec::new(&spans, 30.0, TextDirection::Ltr)
            .max_width(38.0)
            .max_lines(2)
            .overflow(TextOverflow::Ellipsis);
        let height = context().shape(&cut).expect("lays out").metrics().height;
        assert!(near(height, 12.0 + 14.4), "{name}: {height}");
    }
}

/// Lines an ellipsis cuts in a box too low for them are tried again with one more line than
/// fit: the last of them is lower where what made it high is hidden.
#[test]
fn a_cut_text_keeps_a_line_that_is_lower_once_it_is_the_last() {
    let (spans, boxes) = paragraph(&[("aa\nbbbb□\ncc", size(16.0))], &[(60.0, 100.0)]);
    let cut = spec(&spans, &boxes, 100.0)
        .overflow(TextOverflow::Ellipsis)
        .max_height(40.0);
    let height = context().shape(&cut).expect("lays out").metrics().height;
    assert!(near(height, 38.4), "two lines: {height}");
}

/// The foot of the first line's text is the foot of that line where no box hangs from it, the
/// break that ends it included.
#[test]
fn the_ideographic_baseline_of_a_line_without_a_box_is_its_foot() {
    let (spans, _) = paragraph(
        &[("aa", size(16.0)), ("\n", size(60.0)), ("bb", size(16.0))],
        &[],
    );
    let laid = context()
        .shape(&spec(&spans, &[], 200.0))
        .expect("lays out");
    let metrics = laid.metrics();
    let under = metrics.ideographic_baseline - metrics.alphabetic_baseline;
    assert!(under > 10.0, "{under} under the baseline");
}

/// The first line of text that ends at hard breaks alone has its own box below the baseline,
/// not what another line's ellipsis says is hidden.
#[test]
fn a_first_line_cut_at_a_hard_break_leaves_its_own_hidden_text_out() {
    let pieces = [
        ("x□aaaaaaaaaaaaaaaaaaaaaaaa", size(16.0)),
        ("BB", size(60.0)),
        ("\nshort", size(16.0)),
    ];
    let (spans, boxes) = paragraph(&pieces, &[(5.0, 5.0)]);
    let cut = spec(&spans, &boxes, 100.0)
        .wrap(TextWrap::NoWrap)
        .overflow(TextOverflow::Ellipsis);
    let metrics = context().shape(&cut).expect("lays out").metrics();
    let under = metrics.ideographic_baseline - metrics.alphabetic_baseline;
    assert!(under < 8.0, "{under} under the baseline");
}

/// Boxes a right-to-left line shows count towards its height when the ones it hides come first
/// in the order they are seen.
#[test]
fn a_cut_right_to_left_line_is_as_tall_as_the_boxes_it_shows() {
    let pieces = [("□□□□□□□□□□□□□□□□□□□□", size(16.0))];
    let mut sizes = vec![(10.0, 10.0); 20];
    sizes[0] = (10.0, 100.0);
    let (spans, boxes) = paragraph(&pieces, &sizes);
    let cut = ParagraphSpec::new(&spans, 16.0, TextDirection::Rtl)
        .inline_boxes(&boxes)
        .max_width(80.0)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let height = context().shape(&cut).expect("lays out").metrics().height;
    assert!(height > 100.0, "{height}");
}

/// Once a question about other boxes has been answered, the same one is answered again with
/// nothing shaped or broken, whether or not the layout was asked for in between.
#[test]
fn a_question_about_other_boxes_is_answered_again_without_breaking() {
    let mut painter = painter(root(PROSE).with_child(measured()));
    // No cache of shaped texts answers in the place of what the painter keeps.
    let fonts = fonts();
    let mut context = keeping_nothing(&fonts);
    let committed = [sized(20.0, 10.0)];
    lay_out(&mut painter, &mut context, NARROW, &committed).expect("lays out");
    let other = [sized(40.0, 10.0)];
    let _ = widths(&painter, &mut context, [&other, &other]);
    let ask = |painter: &TextPainter, context: &mut TextContext| {
        costs(context, |context| {
            let _ = widths(painter, context, [&other, &other]);
        })
    };
    assert_eq!(ask(&painter, &mut context), (0, 0), "asked again");
    lay_out(&mut painter, &mut context, NARROW, &committed).expect("lays out");
    assert_eq!(ask(&painter, &mut context), (0, 0), "after the layout");
}

/// What a question under another sizing left is not kept past the next layout of a text
/// with no box.
#[test]
fn a_layout_forgets_what_was_asked_under_another_sizing() {
    let fonts = fonts();
    let mut context = keeping_nothing(&fonts);
    let mut painter = painter(root(PROSE));
    let (fixed, double) = (
        TextSizing::fixed(),
        TextSizing::linear(2.0).expect("a factor"),
    );
    lay_out(&mut painter, &mut context, NARROW, &[]).expect("lays out");
    let ask = |painter: &TextPainter, context: &mut TextContext| {
        costs(context, |context| {
            let _ = TextMeasurement::new(context, &double).min_intrinsic_width(painter);
        })
    };
    assert_eq!(ask(&painter, &mut context).0, 1, "shapings");
    assert_eq!(ask(&painter, &mut context).0, 0, "shapings");
    TextMeasurement::new(&mut context, &fixed)
        .layout(&mut painter, TextConstraints::of_width(0.0, NARROW))
        .expect("lays out");
    assert_eq!(ask(&painter, &mut context).0, 1, "shapings");
}

/// A size the laid-out lines answer puts nothing in the cache of shaped texts.
#[test]
fn a_size_the_laid_out_lines_answer_is_not_cached() {
    let text = || painter(root(PROSE));
    let mut context = context();
    let mut shown = text();
    lay_out(&mut shown, &mut context, NARROW, &[]).expect("lays out");
    lay_out(&mut shown, &mut context, NARROW - 40.0, &[]).expect("lays out");
    let size = |context: &mut TextContext| {
        TextMeasurement::new(context, &TextSizing::fixed())
            .dry_size(&shown, TextConstraints::of_width(0.0, NARROW + 40.0))
            .expect("measures")
    };
    let kept = kept_text_bytes(&context);
    for _ in 0..3 {
        let _ = size(&mut context);
    }
    assert_eq!(kept_text_bytes(&context), kept);
}

/// A box that takes another size at each layout has nothing kept for it in the cache of
/// shaped texts, whichever of its width, height or alignment is the one that changes.
#[test]
fn a_box_of_a_new_size_each_time_keeps_nothing() {
    let spans = [(format!("{PROSE}\u{FFFC}").into(), None)];
    let first = InlineBoxSpec::new(PROSE.len(), 20.0, 10.0);
    let others = [
        (
            "widths",
            [
                InlineBoxSpec::new(first.offset, 30.0, first.height),
                InlineBoxSpec::new(first.offset, 40.0, first.height),
            ],
        ),
        (
            "heights",
            [
                InlineBoxSpec::new(first.offset, first.width, 30.0),
                InlineBoxSpec::new(first.offset, first.width, 40.0),
            ],
        ),
        (
            "alignments",
            [
                first.alignment(PlaceholderAlignment::Top),
                first.alignment(PlaceholderAlignment::Middle),
            ],
        ),
    ];
    for (name, boxes) in others {
        let mut context = context();
        let shape = |context: &mut TextContext, boxed: InlineBoxSpec| {
            drop(
                context
                    .shape(&spec(&spans, &[boxed], 100.0))
                    .expect("lays out"),
            );
        };
        // A text is kept from its second shaping on.
        shape(&mut context, first);
        shape(&mut context, first);
        let kept = kept_text_bytes(&context);
        for boxed in boxes {
            shape(&mut context, boxed);
        }
        assert_eq!(kept_text_bytes(&context), kept, "{name}");
    }
}

/// What the painter kept of a question answers the same one again without asking the heap for
/// anything.
#[test]
fn a_question_asked_again_allocates_nothing() {
    let mut painter = painter(root(PROSE).with_child(measured()));
    let mut context = context();
    lay_out(&mut painter, &mut context, NARROW, &[sized(20.0, 10.0)]).expect("lays out");
    let (other, sizing) = ([sized(40.0, 10.0)], TextSizing::fixed());
    let mut ask = || {
        TextMeasurement::new(&mut context, &sizing)
            .placeholders(&other)
            .min_intrinsic_width(&painter)
            .expect("measures")
    };
    let first = ask();
    let (heap, again) = HeapCounts::during(ask);
    assert_eq!((again, heap.allocations), (first, 0));
}

/// A size asked of a text whose layout has the boxes of the question leaves the painter
/// holding what it held: the layout answers the next one too.
#[test]
fn a_size_asked_of_a_laid_out_text_is_not_kept_beside_the_layout() {
    let fonts = fonts();
    let boxes = [sized(20.0, 10.0)];
    let held = |asked: bool| {
        let mut context = keeping_nothing(&fonts);
        let mut painter = painter(root(PROSE).with_child(measured()));
        lay_out(&mut painter, &mut context, NARROW, &boxes).expect("lays out");
        if asked {
            TextMeasurement::new(&mut context, &TextSizing::fixed())
                .placeholders(&boxes)
                .dry_size(&painter, TextConstraints::of_width(0.0, NARROW + 40.0))
                .expect("measures");
        }
        let (heap, ()) = HeapCounts::during(|| drop(painter));
        heap.live_bytes.wrapping_neg()
    };
    assert_eq!(held(true), held(false), "bytes held by the painter");
}

/// The words a narrow box cut apart stay counted when a box of another size has the lines of
/// the text broken again: their pieces are held beside it.
#[test]
fn words_cut_apart_stay_counted_when_a_box_changes_its_size() {
    let word = format!("{}\u{FFFC}", "a".repeat(30));
    let spans = [(word.into(), None)];
    let [whole, cut] = [1000.0, 40.0].map(|first| {
        let mut context = context();
        let mut kept_after = |width: f32, boxed: f32| {
            let boxes = [InlineBoxSpec::new(30, boxed, 10.0)];
            // A layout is kept from its second shaping on.
            for _ in 0..2 {
                drop(
                    context
                        .shape(&spec(&spans, &boxes, width))
                        .expect("lays out"),
                );
            }
            kept_text_bytes(&context)
        };
        let before = kept_after(first, 10.0);
        kept_after(1000.0, 20.0) - before
    });
    assert!(cut > whole, "{cut} bytes against {whole}");
}

/// A cut text of two spans whose lines are all as high is counted from its shaping at another
/// width, as a text of one span is.
#[test]
fn a_cut_text_of_two_alike_spans_is_counted_as_one_span_is() {
    let text = root(PROSE).with_child(TextSpan::styled(
        PROSE,
        TextStyle::new().with_color(Color::RED),
    ));
    let mut painter = painter(text)
        .with_overflow(TextOverflow::Ellipsis)
        .with_max_lines(Some(3));
    let mut context = context();
    let spent = [WIDE, NARROW, WIDE - 1.0, NARROW + 1.0].map(|width| {
        costs(&mut context, |context| {
            lay_out(&mut painter, context, width, &[]).expect("lays out");
        })
    });
    assert_eq!(spent, [(2, 0), (0, 1), (0, 0), (0, 0)]);
}

/// Beside boxes, a U+FFFC written in a span's text is still a character with a face: the
/// underline runs through it and under no box.
#[test]
fn an_underline_runs_through_a_written_character_beside_boxes() {
    let underlined = TextStyle::new()
        .with_font_size(SIZE)
        .with_decoration(TextDecoration::UNDERLINE.with_skip_ink(TextDecorationSkipInk::None));
    let text = TextSpan::styled("aa", underlined)
        .with_child(measured())
        .with_child(TextSpan::new("bb\u{FFFC}cc"))
        .with_child(measured())
        .with_child(TextSpan::new("dd"));
    let painter = laid_out(text, WIDE, &[sized(20.0, 10.0); 2]);
    let list = record(|canvas| painter.paint(canvas, Offset::ZERO));
    let underlined: f64 = list
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, .. } => Some(rect.width()),
            _ => None,
        })
        .sum();
    assert!(
        near(underlined, painter.width() - 40.0),
        "{underlined} of {}",
        painter.width()
    );
}

/// A written U+FFFC with no box breaks its line as the text around it says: an opening
/// quotation mark inside a word allows the break after the space that follows it.
#[test]
fn a_written_object_character_breaks_as_text_does() {
    let text = "aaaa a\u{201C} \u{FFFC}";
    let before = laid_out(root("aaaa a\u{201C} "), WIDE, &[]).width();
    let painter = laid_out(root(text), before + 1.0, &[]);
    let object = text.len() - '\u{FFFC}'.len_utf8();
    assert!(near(
        caret(&painter, "aaaa ".len()).dy,
        caret(&painter, 0).dy
    ));
    assert!(caret(&painter, object).dy > caret(&painter, 0).dy);
}

/// A mark that is prepended to what follows it is not one cluster with a written U+FFFC: a
/// selection of the character is as wide as the character.
#[test]
fn a_prepended_mark_takes_none_of_a_written_object_character() {
    let alone = laid_out(root("\u{FFFC}"), WIDE, &[]).width();
    let painter = laid_out(root("a\u{D4E}\u{FFFC}b"), WIDE, &[]);
    let object = "a\u{D4E}".len();
    let selected = painter.boxes_for_selection(object, object + '\u{FFFC}'.len_utf8());
    let [selected] = &selected[..] else {
        panic!("one box: {selected:?}");
    };
    assert!(near(selected.rect.width(), alone), "{selected:?}, {alone}");
}

/// The narrowest and the widest width of an indented text have room for its indent with boxes of
/// another size too.
#[test]
fn an_indent_stays_beside_a_box_of_another_size() {
    let mut context = context();
    let boxes = [sized(90.0, 10.0)];
    let mut of = |indent| {
        let mut painter = painter(root("").with_child(measured())).with_indent(indent);
        lay_out(&mut painter, &mut context, WIDE, &[sized(60.0, 10.0)]).expect("lays out");
        let asked = widths(&painter, &mut context, [&boxes, &boxes]);
        lay_out(&mut painter, &mut context, asked.0, &boxes).expect("lays out");
        assert!(painter.width() <= asked.0, "{indent:?}");
        (asked, only_rect(&painter).left())
    };
    let ((least, most), left) = of(TextIndent::None);
    let ((indented, widest), stands_in) = of(TextIndent::FirstLine(1.5));
    let by = 1.5 * SIZE;
    assert!(
        near(indented, least + by) && near(widest, most + by),
        "{indented}, {widest} beside {least}, {most}"
    );
    assert!(near(stands_in, left + by), "{stands_in}");
}
