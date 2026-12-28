//! A text context keeps the paragraphs it lays out a second time, and a
//! third layout of the same spec shares the kept layout instead of shaping.

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::memory::MemoryPressureLevel;
use flui_painting::parley_text::ParagraphSpec;
use flui_painting::styling::{Color, ColorStop, Gradient, LinearGradient};
use flui_painting::testing::{
    bound_shape_cache, idle_text_bytes, kept_text_bytes, text_context_shapings,
};
use flui_painting::typography::{FontWeight, TextAlign, TextOverflow, TextSpan, TextStyle};

use flui_painting::{
    FontCollection, PlacedGradient, TextConstraints, TextContext, TextLayoutResult,
    TextMeasurement, TextPainter, TextSizing,
};

use crate::text_overflow::in_box;
use crate::text_rewrap::{edge_cases, everything, keeping_nothing, painted};

const ROBOTO: &[u8] = include_bytes!("../assets/fonts/Roboto-Regular.ttf");
const PROBE_MONO: &[u8] = include_bytes!("../assets/fonts/probe-mono-100.ttf");
const TEXT: &str = "Kept paragraphs are shared, not shaped again.";

fn fonts() -> FontCollection {
    let fonts = FontCollection::new();
    fonts.register_font(ROBOTO).expect("the fixture font loads");
    fonts
}

fn spec(spans: &[(String, Option<TextStyle>)]) -> ParagraphSpec<'_> {
    ParagraphSpec {
        spans,
        inline_boxes: &[],
        default_style: None,
        font_size: 16.0,
        font_weight_adjustment: 0,
        max_width: Some(400.0),
        min_width: 0.0,
        text_align: TextAlign::Start,
        line_height: None,
        direction: TextDirection::Ltr,
        max_lines: None,
        wrap: true,
        overflow: TextOverflow::Visible,
        max_height: None,
    }
}

fn plain(text: &str) -> Vec<(String, Option<TextStyle>)> {
    vec![(text.to_owned(), None)]
}

/// Lays `spec` out and returns its metrics and how many shapings it took.
fn lay_out(context: &mut TextContext, spec: &ParagraphSpec<'_>) -> (TextLayoutResult, u64) {
    let before = text_context_shapings(context);
    let layout = context.shape(spec).expect("the fixture spec shapes");
    let metrics = layout.metrics();
    (metrics, text_context_shapings(context) - before)
}

fn extent(metrics: &TextLayoutResult) -> (f64, f64, usize) {
    (metrics.width, metrics.height, metrics.line_count)
}

/// Lays `spec` out twice, so the context keeps it.
fn keep(context: &mut TextContext, spec: &ParagraphSpec<'_>) {
    for _ in 0..2 {
        lay_out(context, spec);
    }
}

/// The first two layouts shape; the third shares the kept layout, which
/// measures what the shaped one did, after another paragraph came between.
pub(crate) fn a_paragraph_laid_out_a_third_time_is_not_shaped() {
    let mut context = TextContext::new(&fonts());
    let spans = plain(TEXT);
    let paragraph = spec(&spans);
    let (first, shaped_first) = lay_out(&mut context, &paragraph);
    let (_, shaped_second) = lay_out(&mut context, &paragraph);
    let other = plain("Another paragraph between them, on two lines at this width.");
    let mut narrow = spec(&other);
    narrow.max_width = Some(120.0);
    let (between, _) = lay_out(&mut context, &narrow);
    let (third, shaped_third) = lay_out(&mut context, &paragraph);
    assert_eq!(
        (shaped_first, shaped_second, shaped_third),
        (1, 1, 0),
        "a paragraph is kept on its second layout and shared on its third"
    );
    assert_eq!(
        extent(&third),
        extent(&first),
        "the kept layout measures as the shaped one"
    );
    assert_ne!(
        extent(&between),
        extent(&third),
        "the kept layout is the paragraph's own, not the last one laid out"
    );
}

/// A layout seen once is not kept: a paragraph that comes back only after
/// more distinct ones than the context remembers is shaped every time.
pub(crate) fn a_paragraph_seen_once_is_not_kept() {
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, 128, usize::MAX, 64);
    let spans = plain(TEXT);
    let paragraph = spec(&spans);
    let rows: Vec<_> = (0..600).map(|row| plain(&format!("Row {row}"))).collect();
    for _ in 0..3 {
        let (_, shaped) = lay_out(&mut context, &paragraph);
        assert_eq!(
            shaped, 1,
            "a paragraph between hundreds of others is shaped again"
        );
        for row in &rows {
            lay_out(&mut context, &spec(row));
        }
    }
}

/// A kept text is shaped again only for a field of the spec that says what its glyphs are.
/// For one that ends its lines, places them or paints them the kept shaping is laid out,
/// as a text shaped for that spec is.
pub(crate) fn a_kept_text_is_shaped_again_only_for_other_glyphs() {
    let fonts = fonts();
    let mut context = TextContext::new(&fonts);
    let mut shaped_for_it = keeping_nothing(&fonts);
    let unstyled = TextStyle::default();
    let bold = TextStyle::default().with_font_weight(FontWeight::W700);
    let red = TextStyle::default().with_color(Color::rgb(255, 0, 0));
    let of_style = |style: &TextStyle| vec![(TEXT.to_owned(), Some(style.clone()))];
    let (spans, bolder, recolored) = (of_style(&unstyled), of_style(&bold), of_style(&red));
    let (head, tail) = TEXT.split_at(4);
    let split = vec![
        (head.to_owned(), Some(unstyled.clone())),
        (tail.to_owned(), Some(unstyled.clone())),
    ];
    let base = ParagraphSpec {
        default_style: Some(&unstyled),
        max_width: Some(200.0),
        ..spec(&spans)
    };
    let cut = ParagraphSpec {
        overflow: TextOverflow::Ellipsis,
        max_lines: Some(1),
        ..base
    };
    // The ellipsis is a text of its own, which every text of its style shares.
    let other = vec![("Another text, cut too.".to_owned(), Some(unstyled.clone()))];
    keep(
        &mut context,
        &ParagraphSpec {
            spans: &other,
            max_width: Some(60.0),
            ..cut
        },
    );
    keep(&mut context, &base);
    let (of_base, shaped) = lay_out(&mut context, &base);
    assert_eq!(shaped, 0, "the base spec is kept");

    let lines: [(&str, ParagraphSpec<'_>); 6] = [
        (
            "max_width",
            ParagraphSpec {
                max_width: Some(120.0),
                ..base
            },
        ),
        (
            "min_width",
            ParagraphSpec {
                min_width: 200.0,
                ..base
            },
        ),
        (
            "text_align",
            ParagraphSpec {
                text_align: TextAlign::Justify,
                ..base
            },
        ),
        (
            "max_lines",
            ParagraphSpec {
                max_lines: Some(1),
                ..base
            },
        ),
        (
            "wrap",
            ParagraphSpec {
                wrap: false,
                ..base
            },
        ),
        ("overflow", cut),
    ];
    let paints: [(&str, ParagraphSpec<'_>); 2] = [
        (
            "a span's colour",
            ParagraphSpec {
                spans: &recolored,
                ..base
            },
        ),
        (
            "the default style's colour",
            ParagraphSpec {
                default_style: Some(&red),
                ..base
            },
        ),
    ];
    let glyphs: [(&str, ParagraphSpec<'_>); 7] = [
        (
            "line_height",
            ParagraphSpec {
                line_height: Some(30.0),
                ..base
            },
        ),
        (
            "direction",
            ParagraphSpec {
                direction: TextDirection::Rtl,
                ..base
            },
        ),
        (
            "font_size",
            ParagraphSpec {
                font_size: 17.0,
                ..base
            },
        ),
        (
            "font_weight_adjustment",
            ParagraphSpec {
                font_weight_adjustment: 100,
                ..base
            },
        ),
        (
            "default_style",
            ParagraphSpec {
                default_style: Some(&bold),
                ..base
            },
        ),
        (
            "a span's style",
            ParagraphSpec {
                spans: &bolder,
                ..base
            },
        ),
        (
            "the spans' boundaries",
            ParagraphSpec {
                spans: &split,
                ..base
            },
        ),
    ];
    let same = |one: &TextLayoutResult, other: &TextLayoutResult| {
        format!("{one:?}") == format!("{other:?}")
    };
    for (rows, shapes, moves) in [
        (&lines[..], 0, Some(true)),
        (&paints[..], 0, Some(false)),
        (&glyphs[..], 1, None),
    ] {
        for (field, variant) in rows {
            let (metrics, shaped) = lay_out(&mut context, variant);
            assert_eq!(shaped, shapes, "{field}: shapings");
            let (own, _) = lay_out(&mut shaped_for_it, variant);
            assert!(same(&metrics, &own), "{field}: {metrics:?}, not {own:?}");
            if let Some(moves) = moves {
                assert_ne!(same(&metrics, &of_base), moves, "{field}: {metrics:?}");
            }
        }
    }
}

/// The greatest height of its box is part of what a kept paragraph is found by where the paragraph
/// reads it, a text of several lines an ellipsis cuts, and nowhere else: painters of it in boxes
/// of any height then paint the glyphs the first one built.
pub(crate) fn a_height_keys_only_a_paragraph_that_reads_it() {
    for (name, overflow, max_lines, reads) in [
        ("visible", TextOverflow::Visible, None, false),
        ("clipped", TextOverflow::Clip, None, false),
        ("one line", TextOverflow::Ellipsis, Some(1), false),
        ("cut", TextOverflow::Ellipsis, None, true),
        ("of three", TextOverflow::MiddleEllipsis, Some(3), true),
    ] {
        let mut context = TextContext::new(&fonts());
        let mut within = |max_height| {
            let mut painter = TextPainter::new()
                .with_text(TextSpan::new(TEXT))
                .with_text_direction(TextDirection::Ltr)
                .with_max_lines(max_lines)
                .with_overflow(overflow);
            in_box(&mut painter, &mut context, 100.0, max_height);
            painted(&painter)
        };
        within(20.0);
        let kept = within(20.0);
        assert!(Arc::ptr_eq(&within(20.0), &kept), "{name}: kept");
        for other in [60.0, f64::INFINITY] {
            assert_eq!(
                Arc::ptr_eq(&within(other), &kept),
                !reads,
                "{name} in a box {other:?} high"
            );
        }
    }
}

/// A text shaped twice is kept whatever boxes it was laid out in, and is shaped for none
/// after them.
pub(crate) fn a_text_is_kept_the_second_time_it_is_shaped_in_any_box() {
    let mut context = TextContext::new(&fonts());
    let spans = plain(TEXT);
    let shapings = [400.0, 300.0, 200.0, 90.0, 400.0].map(|width| {
        let within = ParagraphSpec {
            max_width: Some(width),
            ..spec(&spans)
        };
        lay_out(&mut context, &within).1
    });
    assert_eq!(shapings, [1, 1, 0, 0, 0]);
}

/// A kept text laid out in any box and by any rules lays out what it does where it is shaped
/// for them, and so do the layouts of it that are kept after the first.
pub(crate) fn a_kept_text_lays_out_what_one_shaped_for_its_box_does() {
    type Rules = fn(TextPainter) -> TextPainter;
    let rules: [(&str, Rules); 9] = [
        ("start", |text| text),
        ("center", |text| text.with_text_align(TextAlign::Center)),
        ("justify", |text| text.with_text_align(TextAlign::Justify)),
        ("two lines", |text| text.with_max_lines(Some(2))),
        ("not wrapped", |text| text.with_wrap(false)),
        ("cut to two lines", |text| {
            text.with_max_lines(Some(2))
                .with_overflow(TextOverflow::Ellipsis)
        }),
        ("cut in the middle of a line", |text| {
            text.with_max_lines(Some(1))
                .with_overflow(TextOverflow::MiddleEllipsis)
        }),
        ("cut lines, not wrapped", |text| {
            text.with_wrap(false)
                .with_overflow(TextOverflow::StartEllipsis)
        }),
        ("cut, at the right", |text| {
            text.with_overflow(TextOverflow::Ellipsis)
                .with_text_align(TextAlign::Right)
        }),
    ];
    let boxes = [
        (320.0, f64::INFINITY),
        (96.0, f64::INFINITY),
        (f64::INFINITY, f64::INFINITY),
        (61.0, 50.0),
        (180.0, 30.0),
    ];
    // Which rules and box the text is kept in.
    let kept = [
        (0, 0, TextDirection::Ltr),
        (2, 1, TextDirection::Ltr),
        (5, 1, TextDirection::Ltr),
        (4, 3, TextDirection::Rtl),
    ];
    for (name, text) in edge_cases() {
        for (first, first_box, direction) in kept {
            let fonts = FontCollection::new();
            let mut context = TextContext::new(&fonts);
            let mut shaped_for_it = keeping_nothing(&fonts);
            let text_len = text.to_plain_text().len();
            let lay_out = |context: &mut TextContext, rules: Rules, (width, height)| {
                let mut painter = rules(
                    TextPainter::new()
                        .with_text(text.clone())
                        .with_text_direction(direction),
                );
                in_box(&mut painter, context, width, height);
                everything(&painter, context, text_len)
            };
            for _ in 0..2 {
                lay_out(&mut context, rules[first].1, boxes[first_box]);
            }
            let before = text_context_shapings(&context);
            for (rule, rules) in rules {
                for within in boxes {
                    let own = lay_out(&mut shaped_for_it, rules, within);
                    // From the first one kept, twice, and then from the second time's.
                    for time in 1..=3 {
                        assert_eq!(
                            lay_out(&mut context, rules, within),
                            own,
                            "{name}, {direction:?}: {rule} in {within:?}, time {time}, where the \
                             text is kept in {:?}",
                            boxes[first_box]
                        );
                    }
                }
            }
            let shaped = text_context_shapings(&context) - before;
            assert!(shaped <= 2, "{name}: {shaped}, two of its ellipsis");
        }
    }
}

/// Where the lines of a kept text may end was read without what an ellipsis hides: a layout
/// that cuts the same text reads it again, and is cut at every width as one shaped for it.
pub(crate) fn a_text_cut_from_a_kept_one_is_cut_right_at_every_width() {
    let fonts = fonts();
    let mut context = TextContext::new(&fonts);
    let mut shaped_for_it = keeping_nothing(&fonts);
    let whole = || {
        TextPainter::new()
            .with_text(TextSpan::new(TEXT))
            .with_text_direction(TextDirection::Ltr)
    };
    let cut = || {
        whole()
            .with_max_lines(Some(2))
            .with_overflow(TextOverflow::Ellipsis)
    };
    let widths = [300.0, 220.0, 160.0, 120.0, 80.0];
    // The second is kept. The third moves with what is kept of it, and its second move reads
    // where the lines of that shaping may end.
    for _ in 0..3 {
        let mut text = whole();
        for width in widths {
            in_box(&mut text, &mut context, width, f64::INFINITY);
        }
    }
    let before = text_context_shapings(&context);
    let (mut text, mut own) = (cut(), cut());
    for width in widths {
        in_box(&mut text, &mut context, width, f64::INFINITY);
        in_box(&mut own, &mut shaped_for_it, width, f64::INFINITY);
        assert_eq!(
            everything(&text, &mut context, TEXT.len()),
            everything(&own, &mut shaped_for_it, TEXT.len()),
            "in a box {width} wide"
        );
    }
    assert!(own.hidden_text().next().is_some(), "the text is cut");
    let shaped = text_context_shapings(&context) - before;
    assert_eq!(shaped, 1, "the ellipsis, and not the text");
}

/// A face registered on the collection may shape the same text in another
/// face: the kept paragraphs are dropped and the next layout shapes.
pub(crate) fn a_registered_face_drops_the_kept_paragraphs() {
    let fonts = fonts();
    let mut context = TextContext::new(&fonts);
    let spans = plain(TEXT);
    let paragraph = spec(&spans);
    keep(&mut context, &paragraph);
    assert_eq!(
        lay_out(&mut context, &paragraph).1,
        0,
        "the paragraph is kept"
    );
    fonts
        .register_font(PROBE_MONO)
        .expect("the probe font loads");
    assert_eq!(
        lay_out(&mut context, &paragraph).1,
        1,
        "a registration drops what was shaped on the fonts before it"
    );
}

/// Memory pressure drops the kept paragraphs with the other rebuildable
/// buffers.
pub(crate) fn reclaim_drops_the_kept_paragraphs() {
    let mut context = TextContext::new(&fonts());
    let spans = plain(TEXT);
    let paragraph = spec(&spans);
    keep(&mut context, &paragraph);
    assert_eq!(
        lay_out(&mut context, &paragraph).1,
        0,
        "the paragraph is kept"
    );
    context.reclaim(MemoryPressureLevel::Moderate);
    assert_eq!(
        lay_out(&mut context, &paragraph).1,
        1,
        "reclaim drops the kept paragraphs"
    );
}

/// A paragraph past the size an entry may have is shaped every time.
pub(crate) fn a_long_paragraph_is_not_kept() {
    let mut context = TextContext::new(&fonts());
    let spans = plain(&TEXT.repeat(40));
    let paragraph = spec(&spans);
    keep(&mut context, &paragraph);
    assert_eq!(
        lay_out(&mut context, &paragraph).1,
        1,
        "a paragraph of 1800 characters is not kept"
    );
}

/// The painting a kept paragraph remembers counts toward the size an entry
/// may have: 600 characters lay out within it, and their glyphs painted take
/// them past it, so they are shaped every time.
pub(crate) fn a_paragraph_whose_painting_passes_the_entry_size_is_not_kept() {
    let mut context = TextContext::new(&fonts());
    let text = TEXT.chars().cycle().take(600).collect::<String>();
    let spans = plain(&text);
    let paragraph = spec(&spans);
    keep(&mut context, &paragraph);
    assert_eq!(
        lay_out(&mut context, &paragraph).1,
        1,
        "a painted paragraph of 600 characters is not kept"
    );
}

/// Past the count the context keeps, the paragraph kept longest ago that was not found since leaves
/// first, and the one used since stays.
pub(crate) fn the_least_recently_used_paragraph_leaves_first() {
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, 128, usize::MAX, 64);
    let rows: Vec<_> = (0..130).map(|row| plain(&format!("Row {row}"))).collect();
    for row in &rows[..128] {
        keep(&mut context, &spec(row));
    }
    assert_eq!(
        lay_out(&mut context, &spec(&rows[0])).1,
        0,
        "the oldest row is used again"
    );
    keep(&mut context, &spec(&rows[128]));
    keep(&mut context, &spec(&rows[129]));
    for kept in [0, 3, 127, 128, 129] {
        assert_eq!(
            lay_out(&mut context, &spec(&rows[kept])).1,
            0,
            "row {kept} stayed: it was used after rows 1 and 2"
        );
    }
    for left in [1, 2] {
        assert_eq!(
            lay_out(&mut context, &spec(&rows[left])).1,
            1,
            "row {left} left: the two rows past the count push out the two used longest ago"
        );
    }
}

/// A context that has shaped nothing counts no shaping, and its first layout
/// counts one.
pub(crate) fn a_fresh_context_counts_its_first_shaping() {
    let mut context = TextContext::new(&fonts());
    assert_eq!(text_context_shapings(&context), 0, "nothing shaped yet");
    let spans = plain(TEXT);
    lay_out(&mut context, &spec(&spans));
    assert_eq!(
        text_context_shapings(&context),
        1,
        "one paragraph shaped once"
    );
}

/// Two paragraphs laid out in turn, a label toggling between two strings,
/// are both kept and both shared from their third layout on.
pub(crate) fn two_paragraphs_in_turn_are_both_kept() {
    let mut context = TextContext::new(&fonts());
    let first = plain("label 1");
    let second = plain("label 2");
    for _ in 0..2 {
        lay_out(&mut context, &spec(&first));
        lay_out(&mut context, &spec(&second));
    }
    assert_eq!(
        (
            lay_out(&mut context, &spec(&first)).1,
            lay_out(&mut context, &spec(&second)).1
        ),
        (0, 0),
        "both strings are kept"
    );
}

/// A kept paragraph whose lines were cut at an ellipsis is shared with the
/// cut: it measures and reports truncation as the shaped one did.
pub(crate) fn a_kept_ellipsized_paragraph_stays_truncated() {
    let mut context = TextContext::new(&fonts());
    let spans = plain(TEXT);
    let paragraph = ParagraphSpec {
        max_width: Some(120.0),
        max_lines: Some(1),
        overflow: TextOverflow::Ellipsis,
        ..spec(&spans)
    };
    let (shaped, _) = lay_out(&mut context, &paragraph);
    lay_out(&mut context, &paragraph);
    let (kept, shapings) = lay_out(&mut context, &paragraph);
    assert_eq!(shapings, 0, "the ellipsized paragraph is kept");
    assert!(shaped.truncated, "the fixture is cut at the ellipsis");
    assert_eq!(
        (kept.truncated, extent(&kept)),
        (shaped.truncated, extent(&shaped)),
        "the kept paragraph is cut where the shaped one was"
    );
}

/// The bytes bound evicts before the count does: paragraphs of a few
/// hundred characters fill it with far fewer than 128 entries, and the
/// first of them leaves. Each is small enough to be kept on its own.
pub(crate) fn the_bytes_bound_evicts_before_the_count() {
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, 128, 512 * 1024, 64);
    let paragraphs: Vec<_> = (0..64)
        .map(|index| plain(&format!("{index} {}", TEXT.repeat(8))))
        .collect();
    let first = spec(&paragraphs[0]);
    keep(&mut context, &first);
    assert_eq!(
        lay_out(&mut context, &first).1,
        0,
        "a 370-character paragraph is kept"
    );
    for paragraph in &paragraphs[1..] {
        keep(&mut context, &spec(paragraph));
    }
    context.trim();
    for recent in [63, 62] {
        assert_eq!(
            lay_out(&mut context, &spec(&paragraphs[recent])).1,
            0,
            "paragraph {recent} stayed: an eviction gives back the bytes of what it drops"
        );
    }
    assert_eq!(
        lay_out(&mut context, &first).1,
        1,
        "64 such paragraphs pass the bytes bound, and the oldest left"
    );
}

/// A painter laid out again after its text changed builds into the layout it
/// replaces: the second layout allocates less than the first did on the
/// same, already warm, context.
pub(crate) fn a_relayout_builds_into_the_layout_it_replaces() {
    let mut context = TextContext::new(&fonts());
    let painter = |text: &str| {
        TextPainter::new()
            .with_text(TextSpan::new(text))
            .with_text_direction(TextDirection::Ltr)
    };
    let mut warm = painter("Warms the context's fonts and scratch.");
    warm.layout(&mut context, 0.0, 100.0)
        .expect("the fixture lays out");
    let mut subject = painter("First text, laid out into a new layout, on several lines.");
    let (fresh, ()) = crate::foreign_image::allocations_during(|| {
        subject
            .layout(&mut context, 0.0, 100.0)
            .expect("the fixture lays out");
    });
    subject.set_text(Some(
        TextSpan::new("Second text, into the first one's, on as many lines.").into(),
    ));
    let (reused, ()) = crate::foreign_image::allocations_during(|| {
        subject
            .layout(&mut context, 0.0, 100.0)
            .expect("the fixture lays out");
    });
    assert!(
        reused + 8 <= fresh,
        "a relayout into the replaced layout asked the heap for {reused} blocks, a fresh one {fresh}"
    );
}

/// A paragraph that comes back after 40 others is still remembered from its
/// first layout, and kept on its second.
pub(crate) fn a_paragraph_back_after_forty_others_is_kept() {
    let mut context = TextContext::new(&fonts());
    let spans = plain(TEXT);
    let paragraph = spec(&spans);
    let rows: Vec<_> = (0..40).map(|row| plain(&format!("Row {row}"))).collect();
    lay_out(&mut context, &paragraph);
    for row in &rows {
        lay_out(&mut context, &spec(row));
    }
    lay_out(&mut context, &paragraph);
    assert_eq!(
        lay_out(&mut context, &paragraph).1,
        0,
        "the second layout, 40 paragraphs after the first, kept it"
    );
}

/// A page of a thousand labels shown a second time keeps every label, and
/// shown a third time shapes none: a page switch back to it shares the
/// shapings of its last visit.
pub(crate) fn a_page_of_labels_shown_again_is_not_shaped() {
    let mut context = TextContext::new(&fonts());
    let labels: Vec<_> = (0..1000)
        .map(|row| plain(&format!("Order {row}")))
        .collect();
    for _ in 0..2 {
        for label in &labels {
            lay_out(&mut context, &spec(label));
        }
    }
    let shaped: u64 = labels
        .iter()
        .map(|label| lay_out(&mut context, &spec(label)).1)
        .sum();
    assert_eq!(
        shaped, 0,
        "the page's labels were kept from its second visit"
    );
}

/// A painter of `span`, laid out on `context` at 400 pixels.
fn laid_out(context: &mut TextContext, span: TextSpan) -> TextPainter {
    let mut painter = TextPainter::new()
        .with_text(span)
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(context, 0.0, 400.0)
        .expect("the fixture lays out");
    painter
}

/// The painter whose layout the context keeps paints the glyphs it built,
/// and every later painter of that paragraph paints those same glyphs
/// instead of collecting them from the layout again; the painter before the
/// paragraph was kept built its own.
pub(crate) fn the_painters_of_a_kept_paragraph_share_its_glyphs() {
    let mut context = TextContext::new(&fonts());
    let first = laid_out(&mut context, TextSpan::new(TEXT));
    let kept = laid_out(&mut context, TextSpan::new(TEXT));
    let shared = laid_out(&mut context, TextSpan::new(TEXT));
    assert!(
        Arc::ptr_eq(&painted(&kept), &painted(&shared)),
        "a layout of a kept paragraph paints the glyphs its first painting built"
    );
    assert!(
        !Arc::ptr_eq(&painted(&first), &painted(&kept)),
        "a paragraph laid out once is not kept, and its painter's glyphs are its own"
    );
    let glyphs = |painter: &TextPainter| -> Vec<flui_painting::ShapedGlyph> {
        painted(painter)
            .runs()
            .flat_map(|run| run.glyphs().to_vec())
            .collect()
    };
    assert_eq!(
        glyphs(&first),
        glyphs(&shared),
        "the shared glyphs are the ones the layout gives"
    );
}

/// A colour is no part of what a kept paragraph is found by, a span's or the root's: a painter
/// of the text in other colours shapes nothing and paints glyphs of its own, and one in the
/// colours it was first painted in shares those.
pub(crate) fn a_kept_paragraph_in_another_colour_is_painted_apart() {
    let mut context = TextContext::new(&fonts());
    let [red, green, blue] = [(255, 0, 0), (0, 255, 0), (0, 0, 255)]
        .map(|(red, green, blue)| Color::rgb(red, green, blue));
    let of = |root: Color, span: Color| {
        TextSpan::with_children(vec![TextSpan::styled(
            TEXT,
            TextStyle::default().with_color(span),
        )])
        .with_style(TextStyle::default().with_color(root))
    };
    let colors = |painter: &TextPainter| -> Vec<_> {
        painted(painter)
            .runs()
            .map(|run| run.fill().and_then(flui_painting::GlyphFill::color))
            .collect()
    };
    laid_out(&mut context, of(red, blue));
    let kept = laid_out(&mut context, of(red, blue));
    assert_eq!(colors(&kept), [Some(blue)]);
    let before = text_context_shapings(&context);
    // The colour of the root is the command's, which no glyph names.
    for (root, span, runs, shared) in [
        (red, green, Some(green), false),
        (green, blue, Some(blue), true),
        (blue, blue, None, false),
        (red, blue, Some(blue), true),
    ] {
        let other = laid_out(&mut context, of(root, span));
        assert_eq!(colors(&other), [runs], "{span:?} under {root:?}");
        assert_eq!(
            Arc::ptr_eq(&painted(&kept), &painted(&other)),
            shared,
            "{span:?} under {root:?}: whether the kept painting is its own"
        );
    }
    assert_eq!(text_context_shapings(&context), before, "none is shaped");
}

/// A label that fits its box is one shaping and one painting in every box it fits, however many
/// painters it has; a box too narrow for it breaks its lines, and it is kept so the second time.
pub(crate) fn a_kept_label_shares_its_glyphs_in_every_box_it_fits() {
    let mut context = TextContext::new(&fonts());
    let within = |context: &mut TextContext, width| {
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new("Some words, then more\nof them"))
            .with_text_direction(TextDirection::Ltr);
        painter.layout(context, 0.0, width).expect("lays out");
        painter
    };
    within(&mut context, 400.0);
    let kept = within(&mut context, 400.0);
    let fitted = kept.width();
    for width in [fitted, 300.0, f64::INFINITY, 1000.0, fitted + 0.5] {
        let other = within(&mut context, width);
        assert_eq!((other.width(), other.line_metrics().len()), (fitted, 2));
        assert!(Arc::ptr_eq(&painted(&other), &painted(&kept)), "{width}");
    }
    for width in [fitted - 1.0, 60.0] {
        let [first, second, third] = [0; 3].map(|_| {
            let narrow = within(&mut context, width);
            assert!(narrow.line_metrics().len() > 2, "{width} wraps it");
            painted(&narrow)
        });
        assert!(!Arc::ptr_eq(&first, &painted(&kept)), "{width}");
        assert!(!Arc::ptr_eq(&first, &second), "{width}: not kept yet");
        assert!(Arc::ptr_eq(&second, &third), "{width}: kept");
    }
}

/// A text is found in a box it was not laid out in by any of its kept layouts, the first of them or
/// not, and its layouts leave one by one.
pub(crate) fn a_text_is_found_while_any_of_its_layouts_is_kept() {
    let spans = plain(TEXT);
    let within = |width| ParagraphSpec {
        max_width: Some(width),
        ..spec(&spans)
    };
    let others = [plain("Another row"), plain("One more row")];

    // Used since, in the second box alone, between two other rows.
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, 3, usize::MAX, 64);
    keep(&mut context, &within(400.0));
    keep(&mut context, &within(90.0));
    keep(&mut context, &spec(&others[0]));
    assert_eq!(lay_out(&mut context, &within(90.0)).1, 0, "it is kept");
    keep(&mut context, &spec(&others[1]));
    assert_eq!(
        lay_out(&mut context, &spec(&others[0])).1,
        1,
        "the row before the last left for it"
    );
    assert_eq!(
        lay_out(&mut context, &within(200.0)).1,
        0,
        "the text is still found in a third box"
    );

    // Not laid out again: the row takes the room of the second box, not of the text.
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, 2, usize::MAX, 64);
    keep(&mut context, &within(400.0));
    keep(&mut context, &within(90.0));
    keep(&mut context, &spec(&others[0]));
    assert_eq!(
        lay_out(&mut context, &within(200.0)).1,
        0,
        "the text is found in a third box"
    );

    // Room for one: the second box takes the text's place and is what it is found by.
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, 1, usize::MAX, 64);
    keep(&mut context, &within(400.0));
    keep(&mut context, &within(90.0));
    assert_eq!(
        lay_out(&mut context, &within(200.0)).1,
        0,
        "the text is found by its layout in the second box"
    );

    // The second box on screen while other pages come and go: the layout of the first leaves.
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, usize::MAX, 64 * 1024, 4096);
    let first = [200.0; 2].map(|width| painted(&cut(&mut context, 0, width)));
    cut(&mut context, 0, 110.0);
    let _shown = cut(&mut context, 0, 110.0);
    for _ in 0..4 {
        page(&mut context, "Orders", 200);
        context.trim();
    }
    let before = text_context_shapings(&context);
    let third = cut(&mut context, 0, 150.0);
    let again = painted(&cut(&mut context, 0, 200.0));
    assert!(!Arc::ptr_eq(&again, &first[1]), "the first box's has left");
    assert_eq!(
        text_context_shapings(&context),
        before,
        "the text is found by the layout on screen"
    );
    assert!(third.width() <= 150.0);
}

/// A text kept both on several lines and on one is laid out in another box from the one its lines fit
/// there, and shares its painting, whichever was kept first; so is one in two sizes, whose lines are
/// broken again in each box and tell nothing of a narrower one.
pub(crate) fn a_text_in_a_new_box_shares_the_layout_it_fits() {
    let larger = TextStyle::default().with_font_size(18.0);
    let texts = [
        TextSpan::new(TEXT),
        TextSpan::with_children(vec![
            TextSpan::new("Kept paragraphs are shared, "),
            TextSpan::styled("not shaped again.", larger),
        ]),
    ];
    let within = |context: &mut TextContext, text: &TextSpan, width: f64| {
        let mut painter = TextPainter::new()
            .with_text(text.clone())
            .with_text_direction(TextDirection::Ltr);
        painter.layout(context, 0.0, width).expect("lays out");
        painter
    };
    for (text, boxes) in texts
        .iter()
        .flat_map(|text| [[90.0, 400.0], [400.0, 90.0]].map(|boxes| (text, boxes)))
    {
        let mut context = TextContext::new(&fonts());
        for width in boxes {
            within(&mut context, text, width);
            within(&mut context, text, width);
        }
        let kept = kept_text_bytes(&context);
        let on_one_line = painted(&within(&mut context, text, 400.0));
        for width in [380.0, 380.0, 500.0, 500.0] {
            let shown = painted(&within(&mut context, text, width));
            assert!(
                Arc::ptr_eq(&shown, &on_one_line),
                "{text:?} in {boxes:?}: {width} wide, it is on one line"
            );
        }
        assert_eq!(
            kept_text_bytes(&context),
            kept,
            "{text:?} in {boxes:?}: none is made"
        );
    }
}

/// A text is kept in sixteen boxes at the most, however many it is shown in, and shaped for none of
/// the others: where painters hold them all its layout in one more is each painter's own, and the one
/// kept first goes for it once none holds that, after the one it was laid out from.
pub(crate) fn a_text_is_kept_in_so_many_boxes() {
    const KEPT: usize = 16;
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, usize::MAX, usize::MAX, 4096);
    let in_column = |context: &mut TextContext, column: usize| {
        let width = 100.0 + 10.0 * column as f64;
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new("Paid"))
            .with_text_align(TextAlign::Right)
            .with_text_direction(TextDirection::Ltr);
        painter.layout(context, width, width).expect("lays out");
        painter
    };
    let in_one_painting = |context: &mut TextContext, column: usize| {
        let [one, other] = [0; 2].map(|_| painted(&in_column(context, column)));
        Arc::ptr_eq(&one, &other)
    };
    in_column(&mut context, 0);
    let on_screen: Vec<TextPainter> = (0..KEPT)
        .map(|column| {
            in_column(&mut context, column);
            in_column(&mut context, column)
        })
        .collect();
    let kept = kept_text_bytes(&context);
    let shapings = text_context_shapings(&context);
    for column in KEPT..2 * KEPT {
        in_column(&mut context, column);
        assert!(!in_one_painting(&mut context, column), "{column}: no room");
    }
    for column in 0..KEPT {
        assert!(in_one_painting(&mut context, column), "{column} is kept");
    }
    assert_eq!(kept_text_bytes(&context), kept, "painters hold them all");

    drop(on_screen);
    for column in KEPT..2 * KEPT {
        in_column(&mut context, column);
        assert!(in_one_painting(&mut context, column), "{column} is kept");
        assert!(
            in_one_painting(&mut context, KEPT - 1),
            "{column}: the last"
        );
        assert_eq!(kept_text_bytes(&context), kept, "{column}: in one's place");
        if column == 2 * KEPT - 3 {
            break;
        }
    }
    assert_eq!(text_context_shapings(&context), shapings, "nothing shapes");
}

/// The lines of a text are kept though painters hold it as a label in as many boxes as one is kept in:
/// of the painters that break it the first shapes it, and none after.
pub(crate) fn the_lines_of_a_label_are_kept_whoever_holds_it() {
    const KEPT: usize = 16;
    let mut context = TextContext::new(&fonts());
    let in_box = |context: &mut TextContext, width: f64| {
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new("Paid in full"))
            .with_text_align(TextAlign::Right)
            .with_text_direction(TextDirection::Ltr);
        painter.layout(context, width, width).expect("lays out");
        painter
    };
    let _on_screen: Vec<TextPainter> = (0..3 * KEPT)
        .map(|at| in_box(&mut context, 200.0 + 10.0 * (at / 3) as f64))
        .collect();
    let shapings = text_context_shapings(&context);
    let broken = [40.0, 40.0, 50.0, 60.0].map(|width| in_box(&mut context, width));
    assert_eq!(text_context_shapings(&context), shapings + 1);
    // Nor do labels in further boxes push them out once no painter holds them.
    drop(broken);
    for width in [500.0, 500.0, 510.0, 510.0, 40.0] {
        in_box(&mut context, width);
    }
    assert_eq!(text_context_shapings(&context), shapings + 1);
}

/// A label lent to a measurement is kept in the box it is laid out in, as one never measured is.
pub(crate) fn a_measured_label_is_kept_where_it_is_laid_out() {
    let mut context = TextContext::new(&fonts());
    let mut painted_in = |width: f64, is_measured: bool| {
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new("Paid in full"))
            .with_text_align(TextAlign::Right)
            .with_text_direction(TextDirection::Ltr);
        if is_measured {
            TextMeasurement::new(&mut context, &TextSizing::fixed())
                .dry_size(&painter, TextConstraints::of_width(200.0, 200.0))
                .expect("measures");
        }
        painter
            .layout(&mut context, width, width)
            .expect("lays out");
        painted(&painter)
    };
    for _ in 0..2 {
        painted_in(200.0, false);
    }
    let [_, second, third] = [300.0; 3].map(|width| painted_in(width, true));
    assert!(Arc::ptr_eq(&second, &third));
}

/// What a painting holds of gradients is counted for each box a text is kept in, beside those of the
/// key, which its boxes share.
pub(crate) fn a_gradient_is_counted_in_every_box() {
    let added = |style: &TextStyle| {
        let mut context = TextContext::new(&fonts());
        let mut kept_with = |text: &str, width: f64| {
            for _ in 0..2 {
                let mut painter = TextPainter::new()
                    .with_text(TextSpan::styled(text, style.clone()))
                    .with_text_direction(TextDirection::Ltr)
                    .with_wrap(false)
                    .with_overflow(TextOverflow::Ellipsis);
                painter.layout(&mut context, 0.0, width).expect("lays out");
            }
            kept_text_bytes(&context)
        };
        // The mark a text is cut with is kept beside it.
        let mut before = kept_with("Another text is cut before it.", 110.0);
        [200.0, 110.0, 130.0].map(|width| {
            let kept = kept_with(TEXT, width);
            kept - std::mem::replace(&mut before, kept)
        })
    };
    let plain = added(&TextStyle::new());
    let filled = added(&in_gradient([Color::RED, Color::YELLOW, Color::RED]));
    let of_gradient = [0, 1, 2].map(|at| filled[at] - plain[at]);
    let held = size_of::<Gradient>() + 3 * size_of::<ColorStop>();
    assert_eq!(of_gradient[0], of_gradient[1] + held, "the key's");
    assert_eq!(of_gradient[1], of_gradient[2]);
    assert!(of_gradient[1] >= held + size_of::<PlacedGradient>());
}

/// The painting of a kept paragraph is kept in the gradients of its first painter, which may be others
/// than the text is counted with, where they take no more; otherwise it is that painter's own, and the
/// next to paint has its painting kept.
pub(crate) fn a_painting_is_kept_in_gradients_its_text_is_counted_for() {
    let laid = |context: &mut TextContext, style: &TextStyle| {
        let filled = TextSpan::styled("not shaped again.", style.clone());
        let text = TextSpan::with_children(vec![TextSpan::new("Kept paragraphs are "), filled]);
        laid_out(context, text)
    };
    let plain = TextStyle::new();
    let warm = in_gradient([Color::RED, Color::YELLOW, Color::RED]);
    let cold = in_gradient([Color::BLUE, Color::GREEN, Color::BLUE]);
    for (kept_in, painted_in, is_kept) in [
        (&plain, &plain, true),
        (&plain, &warm, false),
        (&warm, &warm, true),
        (&warm, &cold, true),
        (&warm, &plain, true),
    ] {
        let mut context = TextContext::new(&fonts());
        for _ in 0..2 {
            laid(&mut context, kept_in);
        }
        let [first, second] = [0; 2].map(|_| painted(&laid(&mut context, painted_in)));
        let what = format!("kept in {kept_in:?}, painted in {painted_in:?}");
        assert_eq!(Arc::ptr_eq(&first, &second), is_kept, "{what}");
        if !is_kept {
            let [first, second] = [0; 2].map(|_| painted(&laid(&mut context, kept_in)));
            assert!(Arc::ptr_eq(&first, &second), "{what}: the next is kept");
        }
    }
}

/// A style that fills its text with a gradient of three `colors`.
fn in_gradient(colors: [Color; 3]) -> TextStyle {
    TextStyle::new().with_gradient(LinearGradient::horizontal(colors))
}

/// A trim comes down to the bound past a page on screen, whose texts the hand goes by, and through one
/// that was found for as long as it was shown.
pub(crate) fn a_trim_comes_down_to_the_bound_past_a_page_on_screen() {
    const LABELS: usize = 200;
    let whole = bytes_of_a_page(LABELS);
    let label = whole / LABELS * 2;
    for share in [2, 4, 16] {
        let room = whole / share;
        let mut context = TextContext::new(&fonts());
        bound_shape_cache(&mut context, usize::MAX, room, 4096);
        page(&mut context, "Orders", LABELS);
        let _shown = page(&mut context, "Orders", LABELS);
        page(&mut context, "Clients", LABELS);
        let kept = page(&mut context, "Clients", LABELS);
        let found = page(&mut context, "Clients", LABELS);
        drop((kept, found));
        assert!(idle_text_bytes(&context) > whole * 9 / 10, "both are kept");
        context.trim();
        let idle = idle_text_bytes(&context);
        assert!(
            idle <= room && idle + label > room,
            "{idle} idle bytes left of {whole}, in the room of {room}"
        );
    }
}

/// The painters of a page of `labels` rows named `page`.
fn page(context: &mut TextContext, page: &str, labels: usize) -> Vec<TextPainter> {
    (0..labels)
        .map(|row| laid_out(context, TextSpan::new(format!("{page} number {row}"))))
        .collect()
}

/// How many bytes the context keeps of a page of `labels` once nothing shows it.
fn bytes_of_a_page(labels: usize) -> usize {
    let mut context = TextContext::new(&fonts());
    for _ in 0..2 {
        page(&mut context, "Orders", labels);
    }
    idle_text_bytes(&context)
}

/// Two pages shown in turn shape nothing from their third visit, where the bound has room for one:
/// the page shown is held by its painters and takes none of it, whether it is laid out before the
/// other is taken away or after.
pub(crate) fn pages_shown_in_turn_each_have_the_whole_bound() {
    const LABELS: usize = 200;
    let room = bytes_of_a_page(LABELS) * 5 / 4;
    for before_the_other_goes in [false, true] {
        let mut context = TextContext::new(&fonts());
        bound_shape_cache(&mut context, usize::MAX, room, 4096);
        let mut shown = Vec::new();
        let mut shapings = Vec::new();
        for visit in 0..8 {
            if !before_the_other_goes {
                shown.clear();
            }
            let before = text_context_shapings(&context);
            let name = ["Orders", "Customers"][visit % 2];
            shown = page(&mut context, name, LABELS);
            shapings.push(text_context_shapings(&context) - before);
            context.trim();
            assert!(idle_text_bytes(&context) <= room, "{name}, visit {visit}");
        }
        assert_eq!(
            shapings,
            [200, 200, 200, 200, 0, 0, 0, 0],
            "laid out before the other goes: {before_the_other_goes}"
        );
        drop(shown);
    }
}

/// A page twice as long as the bound has room for comes back with the bound's worth of its labels
/// each time, rather than with none; and what no painter holds is within the bound once the
/// context trims it.
pub(crate) fn a_page_past_the_bound_comes_back_with_the_bounds_worth() {
    const LABELS: usize = 400;
    let room = bytes_of_a_page(LABELS) / 2;
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, usize::MAX, room, 4096);
    let mut shapings = Vec::new();
    for _ in 0..8 {
        let before = text_context_shapings(&context);
        let shown = page(&mut context, "Orders", LABELS);
        shapings.push(text_context_shapings(&context) - before);
        drop(shown);
        context.trim();
        assert!(
            idle_text_bytes(&context) <= room,
            "{} idle bytes in the room of {room}",
            idle_text_bytes(&context)
        );
    }
    assert_eq!(shapings[..2], [400, 400]);
    assert!(
        shapings[2..]
            .iter()
            .all(|shaped| (190..=210).contains(shaped)),
        "{shapings:?} of {LABELS} labels were shaped, visit by visit"
    );
}

/// Two pages twice as large as the bound, shown in turn, each come back with the bound's worth of
/// their labels at every visit: the page shown shapes the rest, whatever the other one left.
pub(crate) fn pages_past_the_bound_shown_in_turn_each_keep_the_bounds_worth() {
    const LABELS: usize = 400;
    let room = bytes_of_a_page(LABELS) / 2;
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, usize::MAX, room, 4096);
    let mut shown = Vec::new();
    let mut shapings = Vec::new();
    for visit in 0..16 {
        shown.clear();
        let before = text_context_shapings(&context);
        shown = page(&mut context, ["Orders", "Clients"][visit % 2], LABELS);
        shapings.push(text_context_shapings(&context) - before);
        context.trim();
        assert!(idle_text_bytes(&context) <= room, "visit {visit}");
    }
    drop(shown);
    assert_eq!(shapings[..4], [400; 4], "a text is kept the second time");
    assert!(
        shapings[4..]
            .iter()
            .all(|shaped| (190..=210).contains(shaped)),
        "{shapings:?} of {LABELS} labels were shaped, visit by visit"
    );
}

/// Until the context is trimmed, what no painter holds is within the bound or, where that is more,
/// what the context kept in all when it last was.
pub(crate) fn texts_measured_and_dropped_do_not_pile_up_before_a_trim() {
    const LABELS: usize = 200;
    let whole = bytes_of_a_page(LABELS);
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, usize::MAX, whole / 2, 4096);
    let measured = |context: &mut TextContext, within: usize| {
        for name in ["Orders", "Orders", "Clients", "Clients", "Carts", "Carts"] {
            for row in 0..LABELS {
                laid_out(context, TextSpan::new(format!("{name} number {row}")));
            }
            // The last one laid out comes after the look at the bound.
            let idle = idle_text_bytes(context);
            let last = whole / LABELS * 2;
            assert!(idle <= within + last, "{name}: {idle} within {within}");
        }
    };
    measured(&mut context, whole / 2);

    context.trim();
    page(&mut context, "Goods", LABELS);
    let shown = page(&mut context, "Goods", LABELS);
    context.trim();
    let held = kept_text_bytes(&context);
    assert!(held > whole, "the page shown and the bound");
    drop(shown);
    let before = text_context_shapings(&context);
    page(&mut context, "Goods", LABELS);
    assert_eq!(
        text_context_shapings(&context),
        before,
        "nothing of a page left for a moment is let go"
    );
    measured(&mut context, held);
    assert_eq!(
        kept_text_bytes(&context),
        idle_text_bytes(&context),
        "what left is counted no more, and nothing holds the rest"
    );
}

/// A painter whose lines moved holds the shaping it had, and the paragraph kept from it is none the
/// more idle; so does one laid out from it in a box of its own. It lets go once it has a copy, which
/// lines counted at the new width are placed in where something reads them.
pub(crate) fn a_paragraph_whose_lines_moved_is_held_until_it_has_a_copy() {
    type Case = (&'static str, bool, fn(TextPainter) -> TextPainter);
    let cases: [Case; 4] = [
        ("wrapped", true, |text| text),
        ("at the right", true, |text| {
            text.with_text_align(TextAlign::Right)
        }),
        ("cut", false, |text| {
            text.with_wrap(false).with_overflow(TextOverflow::Ellipsis)
        }),
        ("cut in the middle", false, |text| {
            text.with_wrap(false)
                .with_overflow(TextOverflow::MiddleEllipsis)
        }),
    ];
    for (name, copies, styled) in cases {
        let mut context = TextContext::new(&fonts());
        let within = |context: &mut TextContext, width| {
            let mut painter = styled(
                TextPainter::new()
                    .with_text(TextSpan::new(TEXT))
                    .with_text_direction(TextDirection::Ltr),
            );
            painter.layout(context, 0.0, width).expect("lays out");
            painter
        };
        within(&mut context, 200.0);
        let kept = within(&mut context, 200.0);
        let others = idle_text_bytes(&context);
        drop(kept);
        let idle = idle_text_bytes(&context);
        assert!(idle > others, "{name}: the text is kept");
        // The first width that moves the lines of a shaping copies it.
        let mut first = within(&mut context, 200.0);
        first.layout(&mut context, 0.0, 190.0).expect("lays out");
        drop(first);
        assert_eq!(idle_text_bytes(&context), idle, "{name}");

        let narrow = within(&mut context, 110.0);
        assert_eq!(
            idle_text_bytes(&context),
            others,
            "{name}: in another box from the first"
        );
        drop(narrow);
        let mut shown = within(&mut context, 200.0);
        for width in [150.0, 120.0, 90.0] {
            shown.layout(&mut context, 0.0, width).expect("lays out");
            assert_eq!(idle_text_bytes(&context), others, "{name}: {width}");
        }
        painted(&shown);
        shown.layout(&mut context, 0.0, 150.0).expect("lays out");
        assert_eq!(
            idle_text_bytes(&context),
            if copies { idle } else { others },
            "{name}: read, and moved again"
        );
        drop(shown);
        assert_eq!(idle_text_bytes(&context), idle, "{name}: none holds it");
    }
}

/// What a painter holds stays whatever else comes and goes: a later painter shares its glyphs.
/// Its bytes count as idle from the time its last painter goes.
pub(crate) fn a_paragraph_a_painter_holds_never_leaves() {
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, usize::MAX, 64 * 1024, 4096);
    laid_out(&mut context, TextSpan::new(TEXT));
    let shown = laid_out(&mut context, TextSpan::new(TEXT));
    let again = laid_out(&mut context, TextSpan::new(TEXT));
    let held = kept_text_bytes(&context);
    assert!(held > 0, "the text is kept");
    assert_eq!(idle_text_bytes(&context), 0, "and two painters hold it");

    for _ in 0..3 {
        page(&mut context, "Orders", 200);
        context.trim();
    }
    drop(again);
    let before = text_context_shapings(&context);
    let last = laid_out(&mut context, TextSpan::new(TEXT));
    assert_eq!(text_context_shapings(&context), before, "it is kept yet");
    assert!(Arc::ptr_eq(&painted(&shown), &painted(&last)));

    let idle = idle_text_bytes(&context);
    drop(shown);
    assert_eq!(idle_text_bytes(&context), idle, "one painter holds it");
    drop(last);
    assert_eq!(idle_text_bytes(&context), idle + held, "none does");
}

/// Where as many paragraphs are kept as may be and painters hold them all, one more is not kept,
/// and is once some of them go.
pub(crate) fn a_paragraph_past_the_count_waits_for_room() {
    let mut context = TextContext::new(&fonts());
    bound_shape_cache(&mut context, 8, usize::MAX, 64);
    page(&mut context, "Orders", 8);
    let shown = page(&mut context, "Orders", 8);
    let late = plain(TEXT);
    for _ in 0..4 {
        assert_eq!(lay_out(&mut context, &spec(&late)).1, 1, "no room");
    }
    drop(shown);
    keep(&mut context, &spec(&late));
    assert_eq!(lay_out(&mut context, &spec(&late)).1, 0, "it is kept");
}

/// Paragraphs with identical text and size that differ in font weight or
/// alignment must hash to distinct slots instead of evicting each other.
pub(crate) fn same_text_with_distinct_styles_coexists_in_shape_cache() {
    let mut context = TextContext::new(&fonts());
    let normal = TextSpan::styled(
        "Save",
        TextStyle::default().with_font_weight(flui_painting::typography::FontWeight::NORMAL),
    );
    let bold = TextSpan::styled(
        "Save",
        TextStyle::default().with_font_weight(flui_painting::typography::FontWeight::BOLD),
    );
    for _ in 0..2 {
        laid_out(&mut context, normal.clone());
        laid_out(&mut context, bold.clone());
    }
    let before = text_context_shapings(&context);
    laid_out(&mut context, normal);
    laid_out(&mut context, bold);
    assert_eq!(
        text_context_shapings(&context) - before,
        0,
        "distinct font weights over the same text must both hit the shape cache"
    );
}

/// An entry whose total byte size exceeds the cache byte budget must be
/// rejected before evicting live entries already cached.
pub(crate) fn oversized_offer_does_not_evict_live_entries() {
    let mut context = TextContext::new(&fonts());
    // Tight byte cap: fits a short word, rejects a long paragraph.
    bound_shape_cache(&mut context, 8, 8192, 8);
    let small = plain("Hi");
    let small_spec = spec(&small);
    keep(&mut context, &small_spec);

    let (_, small_hit) = lay_out(&mut context, &small_spec);
    assert_eq!(small_hit, 0, "short paragraph fits within the byte cap");

    let large_text = "x".repeat(12_000);
    let large = plain(&large_text);
    let large_spec = spec(&large);
    keep(&mut context, &large_spec);

    let (_, still_cached) = lay_out(&mut context, &small_spec);
    assert_eq!(
        still_cached, 0,
        "an entry larger than the byte budget must not evict live entries"
    );
}

/// The text of `row`, cut to `width`: it shares its shaping with the one it is cut from, whatever
/// width that was laid out at.
fn cut(context: &mut TextContext, row: usize, width: f64) -> TextPainter {
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(format!("{TEXT} In row {row}.")))
        .with_text_direction(TextDirection::Ltr)
        .with_wrap(false)
        .with_overflow(TextOverflow::Ellipsis);
    painter.layout(context, 0.0, width).expect("lays out");
    painter
}

/// The paragraphs a cut text is kept as in several boxes share its shaping, which is counted once, and
/// is in use while any of them is shown.
pub(crate) fn a_shaping_kept_in_several_boxes_is_counted_once() {
    const WIDTHS: [f64; 4] = [200.0, 110.0, 130.0, 90.0];
    let mut context = TextContext::new(&fonts());
    // The mark a text is cut with is kept beside it.
    cut(&mut context, 1, 200.0);
    cut(&mut context, 1, 200.0);
    let mut whole = idle_text_bytes(&context);
    let added = WIDTHS.map(|width| {
        cut(&mut context, 0, width);
        cut(&mut context, 0, width);
        let added = idle_text_bytes(&context) - whole;
        whole += added;
        added
    });
    assert_eq!(kept_text_bytes(&context), whole, "nothing is shown");
    let first = added[0];
    for (width, added) in WIDTHS.into_iter().zip(added).skip(1) {
        assert!(added > 0, "{width}: a paragraph of its own");
        assert!(
            added * 2 < first,
            "{width}: {added} beside a shaping, {first} with one"
        );
    }

    let in_use = WIDTHS.map(|width| {
        let shown = cut(&mut context, 0, width);
        let in_use = whole - idle_text_bytes(&context);
        drop(shown);
        assert_eq!(idle_text_bytes(&context), whole, "{width}: given back");
        in_use
    });
    assert_eq!(in_use[0], first, "the box it was shaped for");
    let shapings = [1, 2, 3].map(|at| in_use[at] - added[at]);
    assert_eq!(shapings, [shapings[0]; 3], "one shaping in every box");
    assert!(shapings[0] * 2 > first, "{} of {first}", shapings[0]);
}

/// A trim takes what is over the bound and little more, also where the texts share their shapings
/// from box to box.
pub(crate) fn a_trim_takes_no_more_of_shared_shapings_than_it_has_to() {
    const ROWS: usize = 40;
    let shown = |context: &mut TextContext| -> Vec<TextPainter> {
        [200.0, 200.0, 110.0, 110.0, 110.0]
            .into_iter()
            .flat_map(|width| (0..ROWS).map(move |row| (row, width)))
            .map(|(row, width)| cut(context, row, width))
            .collect()
    };
    let mut context = TextContext::new(&fonts());
    drop(shown(&mut context));
    let whole = idle_text_bytes(&context);
    let text = whole / ROWS;
    for bound in [whole - 1, whole / 2, whole / 4] {
        bound_shape_cache(&mut context, usize::MAX, bound, 4096);
        drop(shown(&mut context));
        assert_eq!(
            idle_text_bytes(&context),
            whole,
            "all of it stays while it is shown"
        );
        context.trim();
        let left = idle_text_bytes(&context);
        assert!(
            left <= bound && left + text > bound,
            "{left} left of {whole}, with {bound} to keep"
        );
    }
}
