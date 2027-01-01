use std::sync::Arc;

use crate::typography::{
    Hyphens, SharedText, TextAlign, TextIndent, TextOverflow, TextStyle, TextWrap,
};
use flui_foundation::TextDirection;

use parley::Layout;

use super::{NoBrush, ParagraphLayout, ParagraphSpec, ReusableShaping};
use crate::text_layout::{FontCollection, TextContext};

type Spans = Vec<(SharedText, Option<TextStyle>)>;

fn spans(texts: &[&str]) -> Spans {
    texts.iter().map(|&text| (text.into(), None)).collect()
}

fn spec(spans: &Spans, max_width: f32) -> ParagraphSpec<'_> {
    ParagraphSpec {
        font_weight_adjustment: 0,
        spans,
        inline_boxes: &[],
        default_style: None,
        font_size: 16.0,
        max_width: Some(max_width),
        min_width: 0.0,
        text_align: TextAlign::Start,
        line_height: None,
        language: None,
        direction: TextDirection::Ltr,
        max_lines: None,
        wrap: TextWrap::Wrap,
        overflow: TextOverflow::Visible,
        hyphens: Hyphens::Manual,
        word_break: crate::typography::WordBreak::Normal,
        indent: TextIndent::None,
        max_height: None,
    }
}

/// What a layout lays out: its text and its metrics.
fn laid_out(layout: &ParagraphLayout) -> (String, String) {
    (
        layout.shaping.text.to_string(),
        format!("{:?}", layout.metrics()),
    )
}

fn fresh(fonts: &FontCollection, paragraph: &ParagraphSpec<'_>) -> (String, String) {
    laid_out(
        &TextContext::new(fonts)
            .shape(paragraph)
            .expect("the fixture shapes"),
    )
}

/// A space the font kerns is narrower between two words than at the end of a line,
/// where it is shaped on its own. Set close enough, it moves the pen back in the
/// one place alone, so the answer of one breaking does not stand for the next.
#[test]
fn letters_set_closer_are_asked_at_each_breaking() {
    const TEXT: &str = "HHH THH";
    let fonts = FontCollection::new();
    let mut ctx = TextContext::new(&fonts);
    let mut shaped = |letter_spacing: f64, max_width: f32| {
        let style = TextStyle::new().with_letter_spacing(letter_spacing);
        let spans: Spans = vec![(TEXT.into(), Some(style))];
        let paragraph = spec(&spans, max_width);
        let mut shaped = ctx
            .shape_spans(&paragraph, None, super::Purpose::Measure)
            .expect("the fixture shapes");
        let shaped = Arc::get_mut(&mut shaped).expect("nothing else holds it");
        let steps_back = shaped.steps_back();
        shaped.layout_mut().break_all_lines(None);
        (steps_back, shaped.steps_back(), shaped.laid_out().clone())
    };
    let space = |layout: &Layout<NoBrush>| {
        layout
            .lines()
            .flat_map(|line| line.runs())
            .flat_map(|run| run.clusters())
            .find(|cluster| cluster.text_range() == (3..4))
            .expect("the text holds a space")
            .advance()
    };
    let (_, _, mut layout) = shaped(0.0, 400.0);
    let between = space(&layout);
    layout.break_all_lines(Some(40.0));
    let at_the_end = space(&layout);
    assert!(
        0.0 < between && between < at_the_end,
        "Roboto kerns a space with the T after it: {between} and {at_the_end}"
    );

    let (wrapped, unwrapped, _) = shaped(-f64::midpoint(between.into(), at_the_end.into()), 30.0);

    assert_eq!((wrapped, unwrapped), (false, true));
}

/// The widest line a paragraph reports is the widest of the lines it keeps, as
/// they are set: trailing spaces hang, letters are spaced and justified lines
/// are stretched. An indent is a part of its line.
#[test]
fn the_widest_line_is_the_widest_kept_line() {
    const PROSE: &str = "A paragraph long enough to wrap onto several lines at a narrow width.";
    let spaced = TextStyle::new()
        .with_letter_spacing(1.5)
        .with_word_spacing(3.0);
    let cut = "a\nlonger than it\nand the longest line";
    let mut ctx = TextContext::new(&FontCollection::new());
    let (visible, ellipsis) = (TextOverflow::Visible, TextOverflow::Ellipsis);
    let (none, hanging) = (TextIndent::None, TextIndent::Hanging(2.0));
    let (first, each) = (TextIndent::FirstLine(2.0), TextIndent::EachParagraph(2.0));
    for (name, text, style, text_align, (max_lines, overflow), indent) in [
        (
            "plain",
            PROSE,
            None,
            TextAlign::Start,
            (None, visible),
            none,
        ),
        (
            "spaced",
            PROSE,
            Some(spaced),
            TextAlign::Start,
            (None, visible),
            none,
        ),
        (
            "justified",
            PROSE,
            None,
            TextAlign::Justify,
            (None, visible),
            none,
        ),
        (
            "centred",
            PROSE,
            None,
            TextAlign::Center,
            (None, visible),
            none,
        ),
        ("cut", cut, None, TextAlign::Start, (Some(2), visible), none),
        (
            "standing in",
            PROSE,
            None,
            TextAlign::Start,
            (None, visible),
            hanging,
        ),
        (
            "justified, standing in",
            PROSE,
            None,
            TextAlign::Justify,
            (None, visible),
            first,
        ),
        (
            "cut, standing in",
            cut,
            None,
            TextAlign::Justify,
            (Some(2), ellipsis),
            each,
        ),
    ] {
        let spans = [(text.into(), style)];
        for width in [96.0, 140.0, 320.0] {
            let layout = ctx
                .shape(&ParagraphSpec {
                    spans: &spans,
                    inline_boxes: &[],
                    default_style: None,
                    font_size: 16.0,
                    font_weight_adjustment: 0,
                    max_width: Some(width),
                    min_width: width,
                    text_align,
                    line_height: None,
                    language: None,
                    direction: TextDirection::Ltr,
                    max_lines,
                    wrap: TextWrap::Wrap,
                    overflow,
                    hyphens: Hyphens::Manual,
                    word_break: crate::typography::WordBreak::Normal,
                    indent,
                    max_height: None,
                })
                .expect("the fixture shapes");
            let lines = layout.line_metrics();
            let widest = lines.iter().map(|line| match text_align {
                TextAlign::Center => line.width,
                _ => line.right(),
            });
            let widest = widest.fold(0.0, f64::max);
            let reported = layout.metrics().max_line_width;
            assert!(
                (reported - widest).abs() < 0.01,
                "{name} at {width}: {reported} for {widest}"
            );
        }
    }
}

/// A painted paragraph holds the text of the shaping it was painted
/// from, shared, and so does one painted after
/// the shaping is broken again at another width.
#[test]
fn a_painted_paragraph_shares_its_shaping_text() {
    let fonts = FontCollection::new();
    let words = spans(&["Some words ", "that wrap here"]);
    let mut ctx = TextContext::new(&fonts);
    let layout = ctx.shape(&spec(&words, 400.0)).expect("the fixture shapes");
    let painted = layout.to_shaped();
    assert!(painted.text.as_ptr() == layout.shaping.text.as_ptr());
    assert_eq!(painted.text(), "Some words that wrap here");
    let text = layout.shaping.text.clone();
    let narrow = ctx
        .relayout(
            &spec(&words, 60.0),
            Some(ReusableShaping::Shaping(layout)),
            super::Purpose::Measure,
        )
        .expect("the fixture breaks again");
    assert!(narrow.metrics().line_count > 1, "the fixture wraps at 60");
    assert!(
        narrow.shaping.text.as_ptr() == text.as_ptr(),
        "breaking again keeps the text"
    );
    assert!(narrow.to_shaped().text.as_ptr() == text.as_ptr());
}

/// A `before` shaped from other spans is shaped again, never broken
/// again: other text, the same text split into other spans, or another span
/// count. One an ellipsis cut holds the whole text, and is broken again as any is.
#[test]
fn a_layout_of_other_spans_is_shaped_again() {
    let fonts = FontCollection::new();
    let wanted = spans(&["Some words ", "that wrap here"]);
    let three = spans(&["Some ", "words ", "that wrap here"]);
    let pairs = [
        (&wanted, spans(&["Other words ", "that wrap here"])),
        (&wanted, spans(&["Same words ", "that wrap here"])),
        (&wanted, spans(&["Some words that", " wrap here"])),
        (&wanted, spans(&["Some words that wrap here"])),
        (&wanted, spans(&["Some words ", "that wrap here", ""])),
        (&three, spans(&["Some ", "words that", " wrap here"])),
    ];
    for (wanted, other) in &pairs {
        let mut ctx = TextContext::new(&fonts);
        let before = ctx.shape(&spec(other, 300.0)).expect("the fixture shapes");
        let shaped = ctx.shaped;
        let after = ctx
            .relayout(
                &spec(wanted, 90.0),
                Some(ReusableShaping::Shaping(before)),
                super::Purpose::Measure,
            )
            .expect("the fixture shapes");
        assert_eq!(ctx.shaped - shaped, 1, "{other:?} is shaped again");
        assert_eq!(laid_out(&after), fresh(&fonts, &spec(wanted, 90.0)));
    }

    let mut ctx = TextContext::new(&fonts);
    let mut cut = spec(&wanted, 60.0);
    cut.max_lines = Some(1);
    cut.overflow = TextOverflow::Ellipsis;
    let before = ctx.shape(&cut).expect("the fixture shapes");
    assert!(before.is_truncated(), "the fixture is cut");
    let shaped = ctx.shaped;
    let mut wide = cut;
    wide.max_width = Some(400.0);
    let after = ctx
        .relayout(
            &wide,
            Some(ReusableShaping::Shaping(before)),
            super::Purpose::Measure,
        )
        .expect("the fixture shapes");
    assert_eq!(ctx.shaped, shaped, "a cut text is not shaped again");
    assert_eq!(laid_out(&after), fresh(&fonts, &wide));
}

/// A `before` the shape cache still holds is broken again from a copy of
/// its shaping, not shaped again, and the cache's shaping stays as it
/// was.
#[test]
fn a_layout_the_cache_holds_is_broken_from_a_copy() {
    let fonts = FontCollection::new();
    let text = spans(&["Kept twice, shared on the third layout"]);
    let mut ctx = TextContext::new(&fonts);
    for _ in 0..2 {
        ctx.shape(&spec(&text, 300.0)).expect("the fixture shapes");
    }
    let held = ctx.shape(&spec(&text, 300.0)).expect("the fixture shapes");
    let shaped = ctx.shaped;
    let after = ctx
        .relayout(
            &spec(&text, 90.0),
            Some(ReusableShaping::Shaping(held)),
            super::Purpose::Measure,
        )
        .expect("the fixture shapes");
    assert_eq!(ctx.shaped, shaped);
    assert_eq!(laid_out(&after), fresh(&fonts, &spec(&text, 90.0)));
    let again = ctx.shape(&spec(&text, 300.0)).expect("the fixture shapes");
    assert_eq!(laid_out(&again), fresh(&fonts, &spec(&text, 300.0)));
}

#[test]
fn an_ellipsis_on_an_empty_line_keeps_the_break_above_it() {
    let fonts = FontCollection::new();
    let text = spans(&["abc\n\nhello"]);
    let mut s = spec(&text, 300.0);
    s.max_lines = Some(2);
    s.overflow = TextOverflow::Ellipsis;
    let mut ctx = TextContext::new(&fonts);
    let layout = ctx.shape(&s).expect("the fixture shapes");
    assert_eq!(
        layout.line_metrics().len(),
        2,
        "empty second line must keep the first line's break intact"
    );
}

#[test]
fn shape_cache_shares_layout_across_paint_only_decoration_changes() {
    use crate::typography::TextDecoration;

    let fonts = FontCollection::new();
    let plain = vec![("Hover link".into(), Some(TextStyle::new()))];
    let underlined = vec![(
        "Hover link".into(),
        Some(TextStyle::new().with_decoration(TextDecoration::UNDERLINE)),
    )];
    let mut ctx = TextContext::new(&fonts);
    for _ in 0..2 {
        ctx.shape(&spec(&plain, 300.0)).expect("the fixture shapes");
    }
    let shaped_before = ctx.shaped;
    ctx.shape(&spec(&underlined, 300.0))
        .expect("the fixture shapes");
    assert_eq!(
        ctx.shaped, shaped_before,
        "paint-only decoration change must hit the cached shaped layout"
    );
}

#[test]
fn shape_cache_rejects_oversized_truncated_spec_before_evicting_cache() {
    let fonts = FontCollection::new();
    let small = spans(&["Cached label"]);
    let huge = vec![("x".repeat(64 * 1024).into(), None)];
    let mut huge_spec = spec(&huge, 80.0);
    huge_spec.max_lines = Some(1);
    huge_spec.overflow = TextOverflow::Ellipsis;
    let mut ctx = TextContext::new(&fonts);
    for _ in 0..2 {
        ctx.shape(&spec(&small, 300.0)).expect("the fixture shapes");
    }
    for _ in 0..2 {
        ctx.shape(&huge_spec).expect("the fixture shapes");
    }
    let shaped_before_huge = ctx.shaped;
    ctx.shape(&huge_spec).expect("the fixture shapes");
    assert!(
        ctx.shaped > shaped_before_huge,
        "oversized truncated spec must not be cached"
    );
    let shaped_before_small = ctx.shaped;
    ctx.shape(&spec(&small, 300.0)).expect("the fixture shapes");
    assert_eq!(
        ctx.shaped, shaped_before_small,
        "oversized truncated spec must not evict existing cached entries"
    );
}
