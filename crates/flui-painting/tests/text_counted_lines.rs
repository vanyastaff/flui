//! The lines of a paragraph at a width, added up from what its shaping holds: they
//! are the breaker's to the bit, and what was read off the ones before goes with them.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_painting::styling::{Color, Shadow};
use flui_painting::typography::{
    TextAlign, TextDecoration, TextOverflow, TextPosition, TextSpan, TextStyle,
};
use flui_painting::{
    Canvas, CommandValues, DisplayList, LongTextPainter, TextContext, TextMeasurement, TextPainter,
    TextSizing,
};

use super::text_rewrap::{
    NARROW, PROSE, WIDE, dragged, everything, fonts, keeping_nothing, painted, painter,
};

/// A text laid out in a box as wide as it said it is has the lines it said it has, and
/// says so again: alone in its box or widest of its lines, however long the line, at
/// sizes whose advances no `f32` adds up exactly, laid out anew or moved there. As wide
/// as its widest intrinsic width it stands on one line.
#[test]
pub(crate) fn a_text_fits_the_width_it_says_it_has() {
    let long = "a long line of waffle, e\u{301}clairs and one more word ".repeat(24);
    for size in [11.0, 12.0, 14.0, 15.4, 16.0] {
        for (letters, text) in [
            (0.0, PROSE),
            (0.1, PROSE),
            (0.0, long.trim_end()),
            (0.1, long.trim_end()),
        ] {
            let style = TextStyle::new()
                .with_font_size(size)
                .with_letter_spacing(letters);
            let set = || painter(TextSpan::new(text).with_style(style.clone()));
            let fonts = fonts();
            let mut ctx = keeping_nothing(&fonts);
            let mut fresh = |width: f64| {
                let mut text = set();
                text.layout(&mut ctx, 0.0, width).expect("lays out");
                (text.line_metrics().len(), text.width())
            };
            let mut moved_ctx = TextContext::new(&fonts);
            let mut moved = set();
            for width in [f64::INFINITY, WIDE, NARROW] {
                moved.layout(&mut moved_ctx, 0.0, width).expect("lays out");
            }
            let widest = moved.max_intrinsic_width(&mut moved_ctx).expect("measures");
            assert_eq!(
                (fresh(f64::INFINITY), fresh(widest)),
                ((1, widest), (1, widest)),
                "size {size}, spacing {letters}, {} characters",
                text.len()
            );
            for width in std::iter::once(widest).chain(dragged(9.7)) {
                let said = fresh(width);
                assert!(said.1 <= width, "at {width}: {said:?}");
                assert_eq!(
                    fresh(said.1),
                    said,
                    "size {size}, spacing {letters}, at {width}"
                );
                for width in [width, said.1] {
                    moved.layout(&mut moved_ctx, 0.0, width).expect("lays out");
                    // Counted first, and placed where that count is read.
                    assert_eq!(moved.width(), said.1, "size {size}, moved to {width}");
                    let lines = moved.line_metrics();
                    assert_eq!(lines.len(), said.0, "size {size}, moved to {width}");
                    let end = lines.last().map(|line| line.end_index);
                    assert_eq!(end, Some(text.len()), "size {size}, moved to {width}");
                }
            }
        }
    }
}

/// A font may set a space closer to the letter past it. A line that ends with such a space
/// has it shaped again and Parley corrects the sum of the line by the difference; the line
/// fits a box as wide as its words, which no correction rounds.
///
/// Fails against a width read back off the corrected sum: it is the next `f32` down at one
/// size in ten, and the last word moves to a line of its own.
#[test]
pub(crate) fn a_line_whose_last_space_is_shaped_again_fits_its_own_width() {
    let fonts = fonts();
    let mut ctx = keeping_nothing(&fonts);
    let mut kerned = 0;
    for size in (800..4000).step_by(7).map(|size| f64::from(size) / 100.0) {
        let mut fresh = |text: &str, width: f64| {
            let style = TextStyle::new().with_font_size(size);
            let mut text = painter(TextSpan::new(text).with_style(style));
            text.layout(&mut ctx, 0.0, width).expect("lays out");
            (text.line_metrics().len(), text.width())
        };
        let (_, whole) = fresh("Open the Tab", f64::INFINITY);
        let (_, apart) = fresh("Open the ab", f64::INFINITY);
        let (_, letter) = fresh("Tab", f64::INFINITY);
        let (_, other) = fresh("ab", f64::INFINITY);
        kerned += usize::from(whole - letter < apart - other - 0.01);
        let said = fresh("Open the Tab", whole - 1.0);
        assert_eq!(said, (2, fresh("Open the", f64::INFINITY).1), "size {size}");
        assert_eq!(fresh("Open the Tab", said.1), said, "size {size}");
    }
    assert_eq!(kerned, 458, "the space before the T is the narrower one");
}

/// The caret behind the break a text ends with stands on the line the break opens, however many
/// lines the widths before it had.
///
/// Fails against a paragraph that asks how many lines there are of the layout its counted ones
/// left behind: the caret is at the top of the text.
#[test]
pub(crate) fn a_caret_behind_the_last_break_is_on_the_line_it_opens() {
    let text = format!("{PROSE}\n");
    let fonts = fonts();
    let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
    let mut heights = Vec::new();
    for width in dragged(31.0) {
        let caret =
            |text: &TextPainter| text.offset_for_caret(TextPosition::downstream(PROSE.len() + 1));
        // Read at none of the widths before, so its lines are counted at each.
        let mut moved = painter(TextSpan::new(text.as_str()));
        for width in [WIDE, NARROW, WIDE, width] {
            moved.layout(&mut ctx, 0.0, width).expect("lays out");
        }
        let mut fresh = painter(TextSpan::new(text.as_str()));
        fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
        assert_eq!(caret(&moved), caret(&fresh), "at {width}");
        assert!(caret(&fresh).dy > 0.0);
        heights.push(caret(&fresh).dy.to_bits());
    }
    heights.dedup();
    assert!(
        heights.len() > 2,
        "the drag changes how many lines there are"
    );
}

/// A width that no longer holds a text in the lines it may have gives it its ellipsis, after
/// widths at which its lines were added up, in a text that started from a layout others share.
#[test]
pub(crate) fn a_width_that_drops_lines_sets_the_ellipsis() {
    let set = || {
        painter(TextSpan::new(PROSE))
            .with_max_lines(Some(3))
            .with_overflow(TextOverflow::Ellipsis)
    };
    let fonts = fonts();
    let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
    // The third shares the layout the second left, and reads where its lines may end.
    for widths in [&[600.0][..], &[600.0], &[600.0, 400.0]] {
        let mut other = set();
        for &width in widths {
            other.layout(&mut ctx, 0.0, width).expect("lays out");
        }
    }
    let mut moved = set();
    let mut cut = Vec::new();
    for width in [600.0, 400.0, 300.0, 230.0, 120.0, 300.0, 230.0, 100.0] {
        moved.layout(&mut ctx, 0.0, width).expect("lays out");
        let mut fresh = set();
        fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
        assert_eq!(
            everything(&moved, &mut ctx, PROSE.len()),
            everything(&fresh, &mut fresh_ctx, PROSE.len()),
            "at {width}"
        );
        cut.push(moved.did_exceed_max_lines());
    }
    assert_eq!(cut, [false, false, false, false, true, false, false, true]);
}

/// A box narrower than the ellipsis breaks the lines above the last as any box does, a letter to a
/// line, and its last line shows the ellipsis alone.
#[test]
pub(crate) fn an_ellipsis_alone_on_a_line_is_a_line() {
    let mut ctx = TextContext::new(&fonts());
    let mut cut = painter(TextSpan::new(PROSE))
        .with_max_lines(Some(3))
        .with_overflow(TextOverflow::Ellipsis);
    cut.layout(&mut ctx, 0.0, 1.0).expect("lays out");
    assert_eq!(painted(&cut).line_count(), 3);
    let hidden: Vec<_> = cut.hidden_text().collect();
    assert_eq!(
        hidden,
        std::slice::from_ref(&(3..PROSE.len())),
        "the third line shows none of its text"
    );
}

/// A wrapped line whose words no sum tells is as wide as its box where a rounding decides whether
/// it fits: moved to a box a hair wider or narrower, it is as wide as that one.
///
/// Fails against a painter that answers with the box the line was broken in at every width
/// that breaks the same lines.
#[test]
pub(crate) fn a_line_that_fits_by_a_rounding_is_as_wide_as_each_box() {
    // A family the fonts have no glyph for moves the pen once for each of its members.
    let set = || {
        let style = TextStyle::new().with_font_size(24.0);
        painter(TextSpan::new("👨\u{200d}👩 👨\u{200d}👩 👨\u{200d}👩").with_style(style))
    };
    let fonts = fonts();
    let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
    let mut width_in = |painter: &mut TextPainter, width: f64| {
        painter.layout(&mut ctx, 0.0, width).expect("lays out");
        painter.width().to_bits()
    };
    let whole = f64::from_bits(width_in(&mut set(), WIDE));
    // One to a line.
    let own = f64::from_bits(width_in(&mut set(), whole / 2.0));
    assert!(own < whole / 2.0);
    let hair = |part: u32| own * (1.0 - f64::from(part) / 100_000.0);
    let mut as_the_box = 0;
    for first in [1, 3, 6] {
        let mut moved = set();
        for part in [first, 6, 5, 3, 1, 4, 2] {
            let width = hair(part);
            let kept = width_in(&mut moved, width);
            let mut fresh = set();
            fresh.layout(&mut fresh_ctx, 0.0, width).expect("lays out");
            assert_eq!(
                kept,
                fresh.width().to_bits(),
                "{part} parts from the box {first} parts below {own}"
            );
            as_the_box += u32::from(kept == f64::from(width as f32).to_bits());
        }
    }
    assert!(as_the_box > 0, "the line is as wide as its box in none");
}

fn drawn(paint: impl FnOnce(&mut Canvas)) -> DisplayList {
    let mut canvas = Canvas::new();
    paint(&mut canvas);
    canvas.finish()
}

/// Whether two texts draw the same: which glyphs, where, and what beside them.
fn same(one: &DisplayList, other: &DisplayList) -> bool {
    one.draws_as(other, &mut CommandValues::default())
}

/// The span backgrounds, underlines and shadows of a text drawn at each width of a drag
/// lie by its lines there, not by the lines of the width before; those of a text in
/// blocks do too.
#[test]
pub(crate) fn what_is_drawn_beside_the_glyphs_moves_with_the_lines() {
    let mut marked = TextStyle::new();
    marked = marked.with_background_color(Color::rgb(255, 255, 0));
    let cast = TextStyle::new().with_shadow(Shadow::new(Color::BLACK, Offset::new(1.0, 1.0), 2.0));
    let underlined = TextStyle::new().with_decoration(TextDecoration::UNDERLINE);
    let paragraphs = [PROSE; 24].join("\n");
    for (name, style) in [
        ("marked", marked),
        ("cast", cast),
        ("underlined", underlined),
    ] {
        let set = || {
            painter(
                TextSpan::new("A paragraph ")
                    .with_child(TextSpan::new(PROSE).with_style(style.clone()))
                    .with_child(TextSpan::new(" and what comes after it.")),
            )
        };
        let set_blocks =
            || LongTextPainter::new(paragraphs.as_str(), style.clone(), TextDirection::Ltr);
        let fonts = fonts();
        let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
        let of_one = |text: &mut TextPainter, ctx: &mut TextContext, width: f64| {
            text.layout(ctx, 0.0, width).expect("lays out");
            drawn(|canvas| text.paint(canvas, Offset::ZERO))
        };
        let of_blocks = |text: &mut LongTextPainter, ctx: &mut TextContext, width: f64| {
            text.layout(
                &mut TextMeasurement::new(ctx, &TextSizing::fixed()),
                0.0,
                width,
            )
            .expect("lays out");
            assert!(text.line_layouts().count() > 1, "in blocks");
            let everywhere = f64::NEG_INFINITY..f64::INFINITY;
            drawn(|canvas| text.paint(canvas, Offset::ZERO, everywhere, &[]))
        };
        let (mut moved, mut moved_blocks) = (set(), set_blocks());
        let mut places = Vec::new();
        for width in dragged(7.0) {
            let now = of_one(&mut moved, &mut ctx, width);
            assert!(
                same(&now, &of_one(&mut set(), &mut fresh_ctx, width)),
                "{name}, at {width}"
            );
            places.push(now.fingerprint());
        }
        places.dedup();
        assert!(places.len() > 8, "{name}: the drag moves its lines");
        for width in dragged(40.0) {
            let now = of_blocks(&mut moved_blocks, &mut ctx, width);
            assert!(
                same(&now, &of_blocks(&mut set_blocks(), &mut fresh_ctx, width)),
                "{name}, in blocks, at {width}"
            );
        }
    }
}

/// The bytes `step`, which lays a text out at a width and reads its lines, asks the heap
/// for: the most of what it takes to get the text into the layout it holds, and then at
/// each width of a drag.
fn bytes_of_a_drag(mut step: impl FnMut(f64)) -> (u64, Vec<(f64, u64)>) {
    let mut spent = |width| {
        let (spent, ()) = HeapCounts::during(|| step(width));
        spent.allocated_bytes
    };
    let held = [WIDE, NARROW, WIDE].map(&mut spent).into_iter().max();
    let drag = dragged(20.0).map(|width| (width, spent(width))).collect();
    (held.expect("three widths"), drag)
}

/// A paragraph read at every width of a drag has its lines placed in the layout it
/// holds: a width that moves them asks the heap for far less than that layout holds. So
/// has each block of a long text, and one whose box follows its widest line and aligns
/// the others in it is placed once at a width like the rest.
#[test]
pub(crate) fn lines_read_at_every_width_are_placed_in_one_layout() {
    assert!(CountingAllocator::is_installed());
    let mut ctx = TextContext::new(&fonts());
    let mut paragraph = painter(TextSpan::new(PROSE.repeat(20)));
    let (held, drag) = bytes_of_a_drag(|width| {
        paragraph.layout(&mut ctx, 0.0, width).expect("lays out");
        assert!(!paragraph.line_metrics().is_empty());
    });
    for (width, spent) in drag {
        assert!(
            spent * 4 < held,
            "{spent} bytes at {width}, and shaping it took {held}"
        );
    }

    let text = [PROSE; 40].join("\n");
    let [(held, from_the_start), (_, centred)] =
        [TextAlign::Start, TextAlign::Center].map(|align| {
            let mut blocks =
                LongTextPainter::new(text.as_str(), TextStyle::new(), TextDirection::Ltr);
            let _ = blocks.set_text_align(align);
            bytes_of_a_drag(|width| {
                blocks
                    .layout(
                        &mut TextMeasurement::new(&mut ctx, &TextSizing::fixed()),
                        0.0,
                        width,
                    )
                    .expect("lays out");
                for at in (0..text.len()).step_by(PROSE.len()) {
                    let caret = blocks.offset_for_caret(TextPosition::downstream(at));
                    assert!(caret.is_finite());
                }
            })
        });
    // Reading the carets takes the most of it: a table of its lines for each block.
    for &(width, spent) in &from_the_start {
        assert!(
            spent * 5 < held * 3,
            "blocks: {spent} bytes at {width}, and shaping them took {held}"
        );
    }
    assert_eq!(centred, from_the_start, "centred lines are placed once");
}

/// Text its box places keeps its lines where a fresh layout has them, in a box wider
/// than they are too.
#[test]
pub(crate) fn placed_lines_stand_where_a_fresh_layout_has_them() {
    for (align, direction) in [
        (TextAlign::Center, TextDirection::Ltr),
        (TextAlign::End, TextDirection::Ltr),
        (TextAlign::Start, TextDirection::Rtl),
        (TextAlign::Left, TextDirection::Rtl),
    ] {
        let set = || {
            painter(TextSpan::new(
                "two  words   \n\u{b}and\u{c}one more \u{2029}line",
            ))
            .with_text_align(align)
            .with_text_direction(direction)
        };
        let fonts = fonts();
        let (mut ctx, mut fresh_ctx) = (TextContext::new(&fonts), keeping_nothing(&fonts));
        let mut moved = set();
        for width in dragged(13.0) {
            moved.layout(&mut ctx, width, width).expect("lays out");
            let mut fresh = set();
            fresh
                .layout(&mut fresh_ctx, width, width)
                .expect("lays out");
            let [now, afresh] =
                [&moved, &fresh].map(|text| drawn(|canvas| text.paint(canvas, Offset::ZERO)));
            assert!(same(&now, &afresh), "{align:?} {direction:?}, at {width}");
        }
    }
}
