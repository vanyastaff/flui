//! A painter laid out again at another width breaks the text it shaped
//! into new lines instead of shaping it again, and lays out exactly what a
//! fresh shaping at that width lays out.

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_painting::styling::Color;
use flui_painting::testing::text_context_shapings;
use flui_painting::typography::{InlineSpan, TextAlign, TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter};

const WIDE: f64 = 320.0;
const NARROW: f64 = 96.0;
const PROSE: &str = "A paragraph long enough to wrap onto several lines at a narrow width.";

fn fonts() -> FontCollection {
    FontCollection::new()
}

fn painter(text: impl Into<InlineSpan>) -> TextPainter {
    TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr)
}

/// The paragraph `paint` records for `painter`.
fn painted(painter: &TextPainter) -> Arc<ShapedParagraph> {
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
fn everything(painter: &TextPainter, ctx: &mut TextContext, text_len: usize) -> Vec<String> {
    let paragraph = painted(painter);
    let mut out = vec![
        paragraph.text().to_owned(),
        format!("{:?}", paragraph.size()),
        paragraph.line_count().to_string(),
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
    out.extend(paragraph.runs().map(|run| {
        format!(
            "{:?} {:?} {:?} {:?} {:?}",
            run.face().key(),
            run.font_size(),
            run.baseline(),
            run.color(),
            run.glyphs()
        )
    }));
    out
}

/// A painter laid out at a new width shapes nothing: the text it shaped at
/// the old width is broken into lines again.
pub(crate) fn a_new_width_breaks_the_shaped_text_again_without_shaping() {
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
/// a layout shaped is broken again.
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
fn cases() -> Vec<(&'static str, TextPainter, usize)> {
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
                .with_ellipsis(Some("…".to_owned())),
            len,
        ),
    ]
}

/// A layout broken again at a new width lays out what a painter laid out
/// at that width alone does, in every setting a layout depends on, from
/// wide to narrow and back.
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
            let mut fresh_ctx = TextContext::new(&fonts);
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

/// A recolour kept on the layout is kept when the layout is broken again:
/// the new lines paint the new colours.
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
    let mut fresh_ctx = TextContext::new(&fonts);
    let mut fresh = painter(recoloured());
    fresh.layout(&mut fresh_ctx, 0.0, NARROW).expect("lays out");
    let colors = |painter: &TextPainter| {
        painted(painter)
            .runs()
            .map(|run| (run.color(), run.glyphs().len()))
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
