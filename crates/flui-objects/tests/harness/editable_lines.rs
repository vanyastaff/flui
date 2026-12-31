//! Rows of a `RenderEditable` of many lines
//! (`crates/flui-objects/src/text/editable/lines.rs`): how tall it is between
//! its least and most lines, how it scrolls to its caret and with a position
//! someone else writes, and how a caret steps through it by line.
//!
//! A field is its tree's root under a loose width, so its coordinates are
//! the root's.

use std::ops::{Bound, Range};
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{FieldLines, LineStep, RenderEditable, RenderRepaintBoundary};
use flui_painting::DrawOp;
use flui_painting::TextSizing;
use flui_painting::styling::Color;
use flui_painting::typography::{TextAffinity, TextAlign, TextPosition, TextStyle};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, Probe, RenderReads as _, RenderTester, box_node, check_predictions,
    update_render_object,
};
use flui_rendering::view::{OffsetWriteCause, ScrollPosition, ViewportOffset};
use flui_semantics::{MAX_RUN_CHARACTERS, PlacedTextBlock, PlacedTextRun, TextContent};

/// How far two `f32` line boxes may stand apart.
const EPS: f64 = 1e-2;
/// Wide enough for every line of the fixtures.
const WIDE: f64 = 400.0;
const HIGHLIGHT: Color = Color::BLUE;

/// `count` numbered lines.
fn numbered(count: usize) -> String {
    (0..count)
        .map(|line| format!("line {line}"))
        .collect::<Vec<String>>()
        .join("\n")
}

fn field(text: &str, lines: FieldLines) -> RenderEditable {
    RenderEditable::new(text, TextStyle::default(), TextDirection::Ltr)
        .with_caret_height(None)
        .with_lines(lines, None)
}

fn laid_out(field: RenderEditable, constraints: BoxConstraints) -> FrameRun {
    let mut run = RenderTester::mount(box_node(field))
        .with_constraints(constraints)
        .run_frame();
    let root = run.root();
    check_predictions(run.owner_mut(), root)
        .expect("the field predicts the size and the baseline it lays out");
    run
}

fn loose(height: f64) -> BoxConstraints {
    BoxConstraints::loose(Size::new(WIDE, height))
}

fn height(run: &FrameRun) -> f64 {
    run.box_geometry(run.root()).height
}

/// The height of one line of the fixtures' text.
fn line_height() -> f64 {
    height(&laid_out(field("x", FieldLines::ONE), loose(f64::INFINITY)))
}

/// What `query` answers of the field.
fn read<T>(run: &FrameRun, query: impl FnOnce(&RenderEditable) -> T) -> T {
    query(
        run.owner()
            .render_object::<RenderEditable>(run.root())
            .expect("the root is the field"),
    )
}

fn caret(run: &FrameRun) -> Rect {
    read(run, RenderEditable::caret_local_rect)
}

fn in_view(run: &FrameRun) -> bool {
    let caret = caret(run);
    caret.top() >= -EPS && caret.bottom() <= height(run) + EPS
}

fn put_caret(run: &mut FrameRun, offset: usize) {
    let root = run.root();
    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_caret_byte_offset(offset)
    });
    run.pump();
}

/// A field is as tall as its text between its least and its most lines, room
/// for one line at least; one that fills takes the height it is offered, and
/// is as tall as its text where the offer has no end.
pub(super) fn harness_editable_lines_bound_its_height() {
    let line = line_height();
    let unbounded = f64::INFINITY;
    let above_two = (Bound::Excluded(2), Bound::Unbounded);
    let least_above_most = (Bound::Included(4), Bound::Included(2));
    for (lines, text_lines, offered, expected) in [
        (FieldLines::many(..), 1, unbounded, 1.0),
        (FieldLines::many(..), 9, unbounded, 9.0),
        (FieldLines::many(2..=4), 1, unbounded, 2.0),
        (FieldLines::many(2..=4), 3, unbounded, 3.0),
        (FieldLines::many(2..=4), 9, unbounded, 4.0),
        (FieldLines::many(2..5), 9, unbounded, 4.0),
        (FieldLines::many(3..), 1, unbounded, 3.0),
        (FieldLines::many(above_two), 1, unbounded, 3.0),
        (FieldLines::many(0..=0), 5, unbounded, 1.0),
        (FieldLines::many(least_above_most), 9, unbounded, 4.0),
        (FieldLines::many(4..=8), 9, 2.0 * line, 2.0),
        (FieldLines::FILL, 1, 6.0 * line, 6.0),
        (FieldLines::FILL, 9, 6.0 * line, 6.0),
        (FieldLines::FILL, 9, unbounded, 9.0),
    ] {
        let run = laid_out(field(&numbered(text_lines), lines), loose(offered));
        let shown = height(&run) / line;
        assert!(
            (shown - expected).abs() < EPS,
            "{lines:?} over {text_lines} lines in {offered}: {shown} lines, not {expected}"
        );
    }
}

/// The height its lines count in is the text's own: a field whose text takes
/// another size or another scale is as tall as that many of the new lines.
pub(super) fn harness_editable_lines_count_in_the_height_of_its_text() {
    let mut run = laid_out(field("x", FieldLines::many(3..=3)), loose(f64::INFINITY));
    let root = run.root();
    let large = TextStyle::new().with_font_size(40.0);
    let sizing = |scale: f64| Some(TextSizing::linear(scale).expect("a finite scale"));
    let height_of = |run: &mut FrameRun, scale: f64| {
        update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
            editable.set_text("x", &[], &large) | editable.set_text_sizing(sizing(scale))
        });
        run.pump();
        height(run)
    };
    let one = |scale: f64| {
        let field = RenderEditable::new("x", large.clone(), TextDirection::Ltr)
            .with_text_sizing(sizing(scale));
        height(&laid_out(field, loose(f64::INFINITY)))
    };
    for (scale, taller) in [(1.0, line_height()), (2.0, one(1.0))] {
        let line = one(scale);
        assert!(line > 1.5 * taller, "{line} against {taller}");
        assert!((height_of(&mut run, scale) - 3.0 * line).abs() < EPS);
    }
}

/// The text wraps at the field's width, and a caret after the spaces a
/// wrapped line ends in stays inside the field.
pub(super) fn harness_editable_lines_wrap_at_its_width() {
    let text = "wrapped words      end";
    let run = laid_out(
        field(text, FieldLines::many(..)),
        BoxConstraints::loose(Size::new(100.0, f64::INFINITY)),
    );
    let lines = height(&run) / line_height();
    assert!(lines > 1.5, "the text wraps: {lines} lines");
    let hung = read(&run, |editable| {
        editable
            .caret_rect_at(TextPosition::upstream("wrapped words      ".len()))
            .expect("laid out")
    });
    assert!(
        hung.right() <= 100.0 + EPS && hung.top() < line_height(),
        "the caret after the hanging spaces: {hung:?}"
    );
}

/// A field of many lines places its carets where a field of one line does,
/// from the left edge on. Only that one keeps a caret after the spaces its
/// text ends in, since it scrolls sideways to it.
pub(super) fn harness_editable_lines_place_a_caret_as_one_line_does() {
    let left = |text: &str, lines: FieldLines, offset: usize| {
        let run = laid_out(field(text, lines), loose(f64::INFINITY));
        read(&run, |editable| {
            editable.caret_rect_at(TextPosition::downstream(offset))
        })
        .expect("laid out")
        .left()
    };
    for offset in 0..=3 {
        let one = left("abc", FieldLines::ONE, offset);
        assert!((left("abc", FieldLines::many(..), offset) - one).abs() < EPS);
        assert_eq!(offset == 0, one == 0.0, "{offset}: {one}");
    }
    let spaces = left("ab    ", FieldLines::ONE, 6) - left("ab    ", FieldLines::ONE, 2);
    assert!(spaces > 5.0, "past the spaces: {spaces}");
}

/// The frame that moves the caret paints it in view, scrolled by the least
/// that shows its line; a caret that moves inside the view scrolls nothing.
pub(super) fn harness_editable_lines_show_a_caret_in_the_frame_that_moves_it() {
    let text = numbered(10);
    let line = line_height();
    let (position, _writer) = ScrollPosition::with_writer(0.0);
    let mut run = laid_out(
        field(&text, FieldLines::ONE)
            .with_lines(FieldLines::many(3..=3), Some(position.clone()))
            .with_reveals_caret(true),
        loose(f64::INFINITY),
    );
    assert_eq!(position.pixels(), 0.0);
    let shown = position.viewport_dimension() / line;
    let below = position.max_scroll_extent() / line;
    assert!((shown - 3.0).abs() < EPS && (below - 7.0).abs() < EPS);

    // Line 5 is two lines below the view: it comes in at the bottom.
    put_caret(&mut run, text.find("line 5").expect("a line"));
    assert!((position.pixels() - 3.0 * line).abs() < EPS);

    put_caret(&mut run, text.len());
    assert!(in_view(&run), "{:?}", caret(&run));
    assert!((position.pixels() - 7.0 * line).abs() < EPS);

    // Line 8, in view already.
    put_caret(&mut run, text.find("line 8").expect("a line"));
    assert!((position.pixels() - 7.0 * line).abs() < EPS);

    // Line 5 is two lines above the view: it comes in at the top.
    put_caret(&mut run, text.find("line 5").expect("a line"));
    assert!((position.pixels() - 5.0 * line).abs() < EPS);
    assert!(caret(&run).top().abs() < EPS);

    // A field that shrinks keeps a caret it showed in view.
    put_caret(&mut run, text.find("line 7").expect("a line"));
    let root = run.root();
    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_lines(FieldLines::many(1..=1), None)
    });
    run.pump();
    assert!((position.pixels() - 7.0 * line).abs() < EPS);

    // A field with room for less than a line shows the top of the caret's.
    let (position, _writer) = ScrollPosition::with_writer(0.0);
    let _run = laid_out(
        field(&text, FieldLines::ONE)
            .with_lines(FieldLines::many(..), Some(position.clone()))
            .with_caret_byte_offset(text.len())
            .with_reveals_caret(true),
        loose(0.5 * line),
    );
    assert!((position.pixels() - 9.0 * line).abs() < EPS);
}

/// A field that does not take input stays where it is when its text and its
/// caret change, and scrolls to the caret once it does take input.
pub(super) fn harness_editable_lines_stay_put_until_they_take_input() {
    let text = numbered(10);
    let mut run = laid_out(
        field(&text, FieldLines::many(3..=3)).with_caret_byte_offset(text.len()),
        loose(f64::INFINITY),
    );
    let top = |run: &FrameRun| {
        read(run, |editable| {
            editable.local_rect_for_range(0..0).expect("laid out").top()
        })
    };
    assert_eq!(top(&run), 0.0, "the start of the text shows");

    let root = run.root();
    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_reveals_caret(true)
    });
    run.pump();
    assert!(in_view(&run) && top(&run) < -line_height());

    let impacts = |lines: FieldLines| {
        let mut editable = field("x", lines);
        [true, false].map(|reveals| editable.set_reveals_caret(reveals))
    };
    let none = RenderUpdateImpact::NONE;
    assert_eq!(
        impacts(FieldLines::many(..)),
        [RenderUpdateImpact::LAYOUT, none]
    );
    assert_eq!(impacts(FieldLines::ONE), [none, none]);
}

/// A position someone else writes moves the text and every query with it,
/// without a layout; the caret left behind stays there through a layout that
/// did not move it and comes back when it moves.
pub(super) fn harness_editable_lines_follow_a_position_written_elsewhere() {
    let text = numbered(10);
    let line = line_height();
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = laid_out(
        field(&text, FieldLines::ONE)
            .with_lines(FieldLines::many(3..=3), Some(position.clone()))
            .with_reveals_caret(true),
        loose(f64::INFINITY),
    );

    writer.set_pixels(4.0 * line, OffsetWriteCause::Programmatic);
    assert!(run.pump().painted, "a scroll repaints the field");
    let texts: Vec<f64> = run
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph { offset, .. } => Some(offset.dy),
            _ => None,
        })
        .collect();
    assert_eq!(texts, [-4.0 * line]);
    let (hit, start) = read(&run, |editable| {
        (
            editable.position_at_local_offset(Offset::new(0.0, line / 2.0)),
            editable.local_rect_for_range(0..0),
        )
    });
    let fourth = text.find("line 4").expect("a line");
    assert_eq!(hit.map(|position| position.offset), Some(fourth));
    assert!((start.expect("laid out").top() + 4.0 * line).abs() < EPS);
    assert!(!in_view(&run), "the caret was scrolled away");

    let root = run.root();
    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_caret_size(2.0, None)
            | editable.set_text(&text, &[], &TextStyle::new().with_color(HIGHLIGHT))
    });
    run.pump();
    assert!((position.pixels() - 4.0 * line).abs() < EPS);

    put_caret(&mut run, 1);
    assert!(in_view(&run) && position.pixels() == 0.0);
}

/// A caret whose line only rounding leaves in view was scrolled out of it: a layout that moves
/// neither the caret nor the text keeps the place, above the view and below it.
/// One cut in half is in view, and comes in whole.
pub(super) fn harness_editable_lines_keep_a_place_a_line_past_the_caret() {
    let text = numbered(10);
    let line = line_height();
    let sliver = 1e-3;
    for (caret, offset, place) in [
        ("line 1", 2.0 * line - sliver, 2.0 * line - sliver),
        ("line 4", line + sliver, line + sliver),
        ("line 1", 1.5 * line, line),
    ] {
        let (position, writer) = ScrollPosition::with_writer(0.0);
        let mut run = laid_out(
            field(&text, FieldLines::ONE)
                .with_lines(FieldLines::many(3..=3), Some(position.clone()))
                .with_reveals_caret(true),
            loose(f64::INFINITY),
        );
        put_caret(&mut run, text.find(caret).expect("a line"));
        writer.set_pixels(offset, OffsetWriteCause::Programmatic);
        run.pump();
        let root = run.root();
        update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
            editable.set_caret_size(3.0, None) | RenderUpdateImpact::LAYOUT
        });
        run.pump();
        let kept = position.pixels();
        assert!(
            (kept - place).abs() < 0.1 * sliver,
            "{caret}: {kept}, not {place}"
        );
    }
}

/// A field that turns from one line to many while it is mounted follows the
/// position it is given then, and lets go of it when it turns back.
pub(super) fn harness_editable_lines_change_while_mounted() {
    let text = numbered(6);
    let line = line_height();
    let mut run = laid_out(field(&text, FieldLines::ONE), loose(f64::INFINITY));
    let root = run.root();
    assert!((height(&run) - line).abs() < EPS);

    let (position, writer) = ScrollPosition::with_writer(0.0);
    let shared = position.clone();
    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_lines(FieldLines::many(2..=2), Some(shared))
    });
    run.pump();
    assert!((height(&run) - 2.0 * line).abs() < EPS);
    assert!((position.max_scroll_extent() - 4.0 * line).abs() < EPS);
    writer.set_pixels(line, OffsetWriteCause::Programmatic);
    assert!(run.pump().painted, "the field listens to the position");

    let (other, other_writer) = ScrollPosition::with_writer(0.0);
    let shared = other.clone();
    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_lines(FieldLines::many(2..=2), Some(shared))
    });
    run.pump();
    assert!((other.max_scroll_extent() - 4.0 * line).abs() < EPS);
    other_writer.set_pixels(line, OffsetWriteCause::Programmatic);
    assert!(run.pump().painted, "and to one that takes its place");
    writer.set_pixels(2.0 * line, OffsetWriteCause::Programmatic);
    assert!(!run.pump().painted, "which leaves the first alone");
    assert!(
        !position.has_listeners(),
        "and with nothing listening to it"
    );

    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_lines(FieldLines::ONE, None)
    });
    run.pump();
    assert!((height(&run) - line).abs() < EPS);
    writer.set_pixels(0.0, OffsetWriteCause::Programmatic);
    run.pump_idle_frames(1);
    assert!(
        !other.has_listeners(),
        "a field of one line listens to none"
    );
}

/// A field moved in the tree with its state listens to its position where it
/// stands, and a field that left the tree leaves nothing on it.
pub(super) fn harness_editable_lines_listen_while_attached() {
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary)).child(box_node(
            field(&numbered(6), FieldLines::ONE)
                .with_lines(FieldLines::many(2..=2), Some(position.clone())),
        )),
    )
    .with_constraints(loose(f64::INFINITY))
    .run_frame();
    let boundary = run.root();
    let editable = run.only::<RenderEditable>().expect("one field").render;
    assert!(position.has_listeners());

    let token = run
        .owner_mut()
        .detach_render_subtrees(&[editable])
        .expect("the field detaches");
    assert!(
        !position.has_listeners(),
        "a detached field listens to none"
    );
    flui_rendering::testing::append_child(run.owner_mut(), boundary, editable);
    run.owner_mut()
        .attach_render_subtrees(token)
        .expect("the field reattaches");
    run.pump();
    writer.set_pixels(line_height(), OffsetWriteCause::Programmatic);
    assert!(run.pump().painted, "and listens again where it stands");

    let _ = run.owner_mut().remove_render_object(editable);
    assert!(
        !position.has_listeners(),
        "a field that went leaves nothing"
    );
}

/// Steps by line keep the x they set out from through a shorter line, treat a
/// soft wrap as a line, stop at the first and the last one, and a page moves
/// by what the field shows less a line.
pub(super) fn harness_editable_lines_step_keeps_its_x() {
    let text = "a long first line\nab\na long third line";
    let unlaid = field(text, FieldLines::many(..));
    let first = TextPosition::downstream(0);
    assert_eq!(unlaid.step_by_line(first, LineStep::LineDown, None), None);

    let run = laid_out(field(text, FieldLines::many(..)), loose(f64::INFINITY));
    read(&run, |editable| {
        let from = TextPosition::downstream("a long first".len());
        let short = editable
            .step_by_line(from, LineStep::LineDown, None)
            .expect("a line below");
        assert_eq!(
            short.position.offset,
            text.find("\na long").expect("a break")
        );
        let third = editable
            .step_by_line(short.position, LineStep::LineDown, Some(short.x))
            .expect("a line below");
        let column = third.position.offset - text.find("a long third").expect("a line");
        assert!(
            (11..=13).contains(&column),
            "back out near the x it went in at: column {column}"
        );
        assert_eq!(
            editable.step_by_line(third.position, LineStep::LineDown, None),
            None
        );
        assert_eq!(editable.step_by_line(from, LineStep::LineUp, None), None);
        assert_eq!(editable.step_by_line(from, LineStep::PageUp, None), None);
        assert_eq!(
            editable.line_range_at(short.position),
            Some("a long first line\n".len()..text.find("\na long").expect("a break"))
        );
    });

    let text = numbered(12);
    let run = laid_out(field(&text, FieldLines::many(4..=4)), loose(f64::INFINITY));
    read(&run, |editable| {
        let start = |line: usize| text.find(&format!("line {line}")).expect("a line");
        let mut at = TextPosition::downstream(0);
        let mut reached = Vec::new();
        while let Some(step) = editable.step_by_line(at, LineStep::PageDown, Some(0.0)) {
            at = step.position;
            reached.push(at.offset);
        }
        assert_eq!(reached, [3, 6, 9, 11].map(start));
        let up = editable
            .step_by_line(at, LineStep::PageUp, Some(0.0))
            .expect("a page above");
        assert_eq!(up.position.offset, start(8));
    });

    let wrapped = laid_out(
        field("wrapped words end", FieldLines::many(..)),
        BoxConstraints::loose(Size::new(100.0, f64::INFINITY)),
    );
    read(&wrapped, |editable| {
        let end = editable
            .line_range_at(TextPosition::downstream(0))
            .expect("laid out")
            .end;
        assert_eq!(
            editable.line_range_at(TextPosition::upstream(end)),
            Some(0..end),
            "the caret at the end of a wrapped line is on that line"
        );
        let next = editable
            .line_range_at(TextPosition::downstream(end))
            .expect("laid out");
        assert_eq!(next.start, end, "and downstream it is on the next");
    });
}

/// A selection of everything highlights only the lines in view, and marks an
/// empty line whose break it holds.
pub(super) fn harness_editable_lines_highlight_what_is_in_view() {
    let text = format!("first\n\n{}", numbered(50));
    let line = line_height();
    let highlights = |scrolled: f64, selection: std::ops::Range<usize>| -> Vec<Rect> {
        let run = laid_out(
            field(&text, FieldLines::ONE)
                .with_lines(
                    FieldLines::many(3..=3),
                    Some(ScrollPosition::fixed(scrolled)),
                )
                .with_selection(Some(selection))
                .with_selection_color(HIGHLIGHT),
            loose(f64::INFINITY),
        );
        run.draw_list().rects_of(HIGHLIGHT)
    };
    let tops = |rects: &[Rect]| {
        let mut tops: Vec<i64> = rects
            .iter()
            .map(|rect| (rect.top() / line).round() as i64)
            .collect();
        tops.sort_unstable();
        tops.dedup();
        tops
    };

    let all = highlights(0.0, 0..text.len());
    // Each line has its break marked, and all but the empty one their text.
    assert_eq!((tops(&all), all.len()), (vec![0, 1, 2], 5), "{all:?}");
    let middle = highlights(20.0 * line, 0..text.len());
    assert_eq!(
        (tops(&middle), middle.len()),
        (vec![0, 1, 2], 6),
        "{middle:?}"
    );
    let word = highlights(0.0, 0..5);
    assert_eq!((tops(&word), word.len()), (vec![0], 1), "{word:?}");
}

/// The mark of a selected break follows its line's text: right of it where
/// the text reads left to right, left of it where it reads right to left.
pub(super) fn harness_editable_lines_mark_a_break_past_the_end_of_its_line() {
    for (direction, text) in [
        (TextDirection::Ltr, "ab\ncd"),
        (TextDirection::Rtl, "\u{5d0}\u{5d1}\n\u{5d2}\u{5d3}"),
    ] {
        let end = text.find('\n').expect("a break");
        let run = laid_out(
            RenderEditable::new(text, TextStyle::default(), direction)
                .with_lines(FieldLines::many(..), None)
                .with_selection(Some(end..end + 1))
                .with_selection_color(HIGHLIGHT),
            loose(f64::INFINITY),
        );
        let marks = run.draw_list().rects_of(HIGHLIGHT);
        let [mark] = marks[..] else {
            panic!("{direction:?}: one mark for the break, not {marks:?}");
        };
        let caret = read(&run, |editable| {
            editable.caret_rect_at(TextPosition::downstream(end))
        })
        .expect("laid out");
        let at_text = match direction {
            TextDirection::Ltr => mark.left(),
            TextDirection::Rtl => mark.right(),
        };
        assert!(
            mark.width() > 1.0 && (at_text - caret.left()).abs() < 1.0,
            "{direction:?}: {mark:?} against a caret at {caret:?}"
        );
    }
}

/// A field taller than its text has nowhere to scroll.
pub(super) fn harness_editable_lines_scroll_no_text_that_fits() {
    let (position, _writer) = ScrollPosition::with_writer(0.0);
    let run = laid_out(
        field("one", FieldLines::ONE).with_lines(FieldLines::many(3..=3), Some(position.clone())),
        loose(f64::INFINITY),
    );
    assert!((height(&run) - 3.0 * line_height()).abs() < EPS);
    assert_eq!(position.max_scroll_extent(), 0.0);
}

/// The text wraps at the width the field gives it, and a layout, a dry one
/// (which `laid_out` compares) and an intrinsic height agree on it to a
/// fraction of a pixel.
pub(super) fn harness_editable_lines_wrap_at_the_same_width_in_every_measurement() {
    let text = "wrapped words";
    let natural = laid_out(
        field(text, FieldLines::many(..)).without_force_line(),
        loose(f64::INFINITY),
    );
    let fits = natural.box_geometry(natural.root()).width;
    for (width, lines) in [(fits + 0.25, 1.0), (fits - 0.25, 2.0)] {
        let mut run = laid_out(
            field(text, FieldLines::many(..)),
            BoxConstraints::loose(Size::new(width, f64::INFINITY)),
        );
        let root = run.root();
        for (measured, height) in [
            ("laid out", height(&run)),
            ("least", run.min_intrinsic_height(root, width)),
            ("most", run.max_intrinsic_height(root, width)),
        ] {
            assert!(
                (height / line_height() - lines).abs() < EPS,
                "{measured} at {width}, {lines} lines: {height}"
            );
        }
    }
}

/// An edit that leaves the caret's offset where it was, as a forward delete
/// does, and a caret that changes sides of a soft wrap bring a caret someone
/// scrolled away from back into view.
pub(super) fn harness_editable_lines_show_a_caret_whose_offset_stands() {
    let text = numbered(10);
    let line = line_height();
    let changes: [fn(&mut RenderEditable) -> RenderUpdateImpact; 2] = [
        |editable| editable.set_text(&numbered(10)[1..], &[], &TextStyle::default()),
        |editable| editable.set_caret_affinity(TextAffinity::Upstream),
    ];
    for change in changes {
        let (position, writer) = ScrollPosition::with_writer(0.0);
        let mut run = laid_out(
            field(&text, FieldLines::ONE)
                .with_lines(FieldLines::many(3..=3), Some(position.clone()))
                .with_reveals_caret(true),
            loose(f64::INFINITY),
        );
        writer.set_pixels(5.0 * line, OffsetWriteCause::Programmatic);
        run.pump();
        assert!(!in_view(&run));
        let root = run.root();
        update_render_object::<RenderEditable>(run.owner_mut(), root, change);
        run.pump();
        assert!(in_view(&run) && position.pixels() == 0.0);
    }
}

/// A screen reader is told each line where the scrolled field paints it: as
/// wide as its characters, as tall as its line, one below the other, and an empty
/// line too, however many blocks the text is laid out in.
pub(super) fn harness_editable_lines_publish_each_line_where_it_is_painted() {
    let text = format!("{0}\n\n{0}\n", numbered(20));
    let line = line_height();
    let scrolled = 1.5 * line;
    let run = RenderTester::mount(box_node(field(&text, FieldLines::ONE).with_lines(
        FieldLines::many(2..=2),
        Some(ScrollPosition::fixed(scrolled)),
    )))
    .with_constraints(loose(f64::INFINITY))
    .with_semantics_enabled()
    .run_to_semantics();
    let widths = laid_out(field(&text, FieldLines::many(..)), loose(f64::INFINITY));
    let owner = run.semantics_owner().expect("semantics enabled");
    let content = owner
        .tree()
        .iter()
        .find_map(|(_, node)| node.config().text_content())
        .expect("the field publishes its text");
    let lines: Vec<&str> = text.split('\n').collect();
    assert_eq!(content.run_count(), lines.len());
    let mut start = 0;
    for (index, (published, words)) in content.runs().zip(&lines).enumerate() {
        let end = start + words.len();
        let painted = read(&widths, |editable| {
            editable.local_rect_for_range(start..end)
        })
        .expect("laid out");
        // Its break is a line's own.
        let bytes = start..(end + 1).min(text.len());
        assert_eq!((published.line(), published.byte_range()), (index, bytes));
        let rect = published.rect();
        // An empty range is drawn as a caret, which has a width, and so has the line after
        // the last break, which holds no character.
        let right = if words.is_empty() && end < text.len() {
            painted.left()
        } else {
            painted.right()
        };
        for (told, expected) in [
            (rect.left(), painted.left()),
            (rect.right(), right),
            (rect.top(), index as f64 * line - scrolled),
            (rect.bottom(), (index + 1) as f64 * line - scrolled),
        ] {
            assert!(
                (told - expected).abs() < 0.05,
                "{words:?}: {rect:?}, {painted:?}"
            );
        }
        start = end + 1;
    }
}

/// A line of more characters than a run may hold is told in as many runs as it takes,
/// each full but the last, which holds the line's break; in a field of one line too.
pub(super) fn harness_editable_lines_cut_a_long_line_into_runs() {
    let long = "a".repeat(2 * MAX_RUN_CHARACTERS + 88);
    let cases = [
        (
            FieldLines::ONE,
            long.clone(),
            vec![(0, 0..256), (0, 256..512), (0, 512..600)],
        ),
        (
            FieldLines::many(..),
            format!("ab\n{long}\nb"),
            vec![
                (0, 0..3),
                (1, 3..259),
                (1, 259..515),
                (1, 515..604),
                (2, 604..605),
            ],
        ),
    ];
    for (lines, text, expected) in cases {
        let run = RenderTester::mount(box_node(field(&text, lines)))
            .with_constraints(BoxConstraints::UNCONSTRAINED)
            .with_semantics_enabled()
            .run_to_semantics();
        let owner = run.semantics_owner().expect("semantics enabled");
        let content = owner
            .tree()
            .iter()
            .find_map(|(_, node)| node.config().text_content())
            .expect("the field publishes its text");
        let runs: Vec<_> = content
            .runs()
            .map(|run| (run.line(), run.byte_range()))
            .collect();
        assert_eq!(runs, expected);
    }
}

/// The text the field publishes: a change that keeps lines keeps what was said of them.
fn published(run: &FrameRun) -> TextContent {
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let mut nodes = owner.tree().iter();
    nodes
        .find_map(|(_, node)| node.config().text_content().cloned())
        .expect("the field publishes its text")
}

/// The runs of a field that was changed are those of a field made as it is now, whichever of its
/// blocks kept theirs: an edit keeps all but the blocks it lays out again, and a width that wraps
/// their lines elsewhere, another caret, alignment or direction keeps none.
pub(super) fn harness_editable_lines_publish_what_a_new_field_would() {
    type Change = Box<dyn FnOnce(&mut RenderEditable) -> RenderUpdateImpact>;
    /// How many of the published blocks are not ones published before.
    #[derive(Clone, Copy, Debug)]
    enum New {
        One,
        AtMostOne,
        All,
    }
    let mounted = |field: RenderEditable, width: f64| {
        let mut run = RenderTester::mount(box_node(field))
            .with_constraints(BoxConstraints::loose(Size::new(width, f64::INFINITY)))
            .with_semantics_enabled()
            .run_frame();
        run.pump();
        run
    };
    // An empty line among the others, whose run is as large as the caret.
    let text = format!("{}\n\n{}", numbered(150), numbered(150));
    let of = |text: &str| field(text, FieldLines::many(..));
    let becomes = |text: &str| -> Change {
        let text = text.to_owned();
        Box::new(move |field| field.set_text(&text, &[], &TextStyle::default()))
    };
    let edited = text.replacen("line 140", "line forty", 1);
    let cut = text.replacen("line 20\n", "", 1);
    let mut cases: Vec<(String, Change, RenderEditable, f64, New)> = vec![
        (
            "a word typed".to_owned(),
            becomes(&edited),
            of(&edited),
            WIDE,
            New::One,
        ),
        (
            "a line cut".to_owned(),
            becomes(&cut),
            of(&cut),
            WIDE,
            New::One,
        ),
        (
            "a width that wraps every line".to_owned(),
            Box::new(|_| RenderUpdateImpact::NONE),
            of(&text),
            30.0,
            New::All,
        ),
        (
            "a wider and taller caret".to_owned(),
            Box::new(|field| field.set_caret_size(5.0, 30.0)),
            of(&text).with_caret_width(5.0).with_caret_height(30.0),
            WIDE,
            New::All,
        ),
        (
            "lines moved to the end".to_owned(),
            Box::new(|field| field.set_text_align(TextAlign::End)),
            of(&text).with_text_align(TextAlign::End),
            WIDE,
            New::All,
        ),
        (
            "the other direction".to_owned(),
            Box::new(|field| field.set_text_direction(TextDirection::Rtl)),
            RenderEditable::new(text.as_str(), TextStyle::default(), TextDirection::Rtl)
                .with_caret_height(None)
                .with_lines(FieldLines::many(..), None),
            WIDE,
            New::All,
        ),
    ];
    // Wherever the text is cut after a break, its last block has the line the break opens.
    let ends = text.match_indices('\n').map(|(at, _)| at + 1);
    for end in ends.skip(100).take(33) {
        let short = &text[..end];
        let name = format!("the text cut at byte {end}");
        cases.push((name, becomes(short), of(short), WIDE, New::AtMostOne));
    }
    for (name, change, made, width, expected) in cases {
        let mut run = mounted(of(&text), WIDE);
        let before = published(&run);
        let root = run.root();
        run.owner_mut()
            .set_root_constraints(Some(BoxConstraints::loose(Size::new(width, f64::INFINITY))));
        update_render_object::<RenderEditable>(run.owner_mut(), root, change);
        run.pump();
        let after = published(&run);
        let made = published(&mounted(made, width));
        assert_eq!(after.run_count(), made.run_count(), "{name}");
        for (told, new) in after.runs().zip(made.runs()) {
            let read = |run: &PlacedTextRun<'_>| {
                let place = (run.line(), run.byte_range(), run.direction());
                let within = (
                    run.character_positions().to_vec(),
                    run.word_starts().to_vec(),
                );
                (run.text().to_owned(), place, within)
            };
            assert_eq!(read(&told), read(&new), "{name}");
            // The blocks of the two are cut elsewhere, and a line's place in its block is an `f32`.
            let (told, new) = (told.rect(), new.rect());
            for (told, new) in [
                (told.left(), new.left()),
                (told.top(), new.top()),
                (told.right(), new.right()),
                (told.bottom(), new.bottom()),
            ] {
                assert!((told - new).abs() < EPS, "{name}: {told}, {new}");
            }
        }
        let blocks = after.blocks();
        let kept =
            |at: &&PlacedTextBlock| before.blocks().iter().any(|was| was.block().is(at.block()));
        let new = blocks.len() - blocks.iter().filter(kept).count();
        assert!(blocks.len() > 2, "{name}: {} blocks", blocks.len());
        let as_expected = match expected {
            New::One => new == 1,
            New::AtMostOne => new <= 1,
            New::All => new == blocks.len(),
        };
        assert!(
            as_expected,
            "{name}: {new} new blocks, expected {expected:?}"
        );
    }
}

/// The lines `run` painted, with how far down the field each has its baseline.
fn painted_lines(run: &FrameRun) -> Vec<(String, f64, Color)> {
    run.draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph,
                offset,
                fill,
            } => Some((paragraph, offset.dy, fill.color()?)),
            _ => None,
        })
        .flat_map(|(paragraph, dy, color)| {
            // A line of the fixtures is one run.
            let lines = paragraph.text().lines().zip(paragraph.runs());
            lines.map(move |(words, run)| (words.to_owned(), dy + f64::from(run.baseline()), color))
        })
        .collect()
}

/// A scrolled field paints the lines in view, each in its place, whichever part
/// of a long text that is, and records no line far from them.
pub(super) fn harness_editable_lines_paint_what_is_in_view() {
    let text = numbered(300);
    let line = line_height();
    for first in [0, 100, 297] {
        let run = laid_out(
            field(&text, FieldLines::ONE).with_lines(
                FieldLines::many(3..=3),
                Some(ScrollPosition::fixed(f64::from(first) * line)),
            ),
            loose(f64::INFINITY),
        );
        let painted = painted_lines(&run);
        for row in 0..3 {
            let words = format!("line {}", first + row);
            let (_, baseline, _) = painted
                .iter()
                .find(|(painted, ..)| *painted == words)
                .unwrap_or_else(|| panic!("{words} is not painted, scrolled to line {first}"));
            let row = f64::from(row) * line;
            let start = text.find(&words).expect("a line of the text");
            let rect = read(&run, |editable| {
                editable.local_rect_for_range(start..start + words.len())
            })
            .expect("laid out");
            assert!((rect.top() - row).abs() < 0.05, "{words}: {rect:?}, {row}");
            assert!(
                (row..row + line).contains(baseline),
                "{words} has its baseline at {baseline}, scrolled to line {first}"
            );
        }
        assert!(painted.len() <= 64, "{} lines painted", painted.len());
    }
}

/// The words a checker found have a wavy line each, those out of view cost nothing, and the one
/// being composed has the line of the composition alone.
pub(super) fn harness_editable_lines_underline_the_misspelled_words_in_view() {
    let text = numbered(300);
    // "line" of every line, the last word of each being its number.
    let words: Rc<[Range<usize>]> = text
        .match_indices("line")
        .map(|(at, word)| at..at + word.len())
        .collect();
    let commands = |field: RenderEditable| laid_out(field, loose(f64::INFINITY)).draw_list().len();
    let shown = |lines: FieldLines, first: u32| {
        field(&text, FieldLines::ONE).with_lines(
            lines,
            Some(ScrollPosition::fixed(f64::from(first) * line_height())),
        )
    };
    let three = FieldLines::many(3..=3);
    let marked = |mut field: RenderEditable, words: &Rc<[Range<usize>]>| {
        assert_eq!(
            field.set_misspelled(Rc::clone(words)),
            RenderUpdateImpact::PAINT
        );
        assert_eq!(
            field.set_misspelled(Rc::clone(words)),
            RenderUpdateImpact::NONE
        );
        field
    };
    for first in [0, 100, 297] {
        let plain = commands(shown(three, first));
        let lines = commands(marked(shown(three, first), &words)) - plain;
        assert!((3..=64).contains(&lines), "{lines} words underlined");
    }

    let one = field("one twox three", FieldLines::ONE);
    let plain = commands(one);
    let words: Rc<[Range<usize>]> = Rc::from([0..3, 4..8]);
    let field = || marked(field("one twox three", FieldLines::ONE), &words);
    assert_eq!(commands(field()) - plain, 2, "a line for each");
    // The second word is composed, and then with the space before it, which touches the first.
    assert_eq!(
        commands(field().with_composing_range(Some(4..8))) - plain,
        2
    );
    assert_eq!(
        commands(field().with_composing_range(Some(3..8))) - plain,
        1
    );
}

/// A shorter text takes the caret and the selection back inside it, in a field of one
/// line and of many.
pub(super) fn harness_editable_lines_keep_the_selection_inside_a_shorter_text() {
    for lines in [FieldLines::ONE, FieldLines::many(..)] {
        let mut editable = field("one\u{a0}two three", lines)
            .with_caret_byte_offset(14)
            .with_selection(Some(5..14))
            .with_composing_range(Some(9..14));
        let _ = editable.set_text("one\u{a0}tw", &[], &TextStyle::default());
        assert_eq!(
            (editable.caret_byte_offset(), editable.selection()),
            (7, Some(&(5..7))),
            "{lines:?}"
        );
    }
}

/// A field of many lines takes each setting as a field of one does, and keeps
/// them all, the alignment too, when it changes from one line to many and back.
pub(super) fn harness_editable_lines_take_the_settings_of_one_line() {
    type Change = fn(&mut RenderEditable) -> RenderUpdateImpact;
    let red = Color::rgb(200, 0, 0);
    let changes: [(&str, Change); 5] = [
        ("a colour", |editable| {
            let red = TextStyle::default().with_color(Color::rgb(200, 0, 0));
            editable.set_text("a line", &[], &red)
        }),
        ("a size", |editable| {
            editable.set_text("a line", &[], &TextStyle::default().with_font_size(31.0))
        }),
        ("a weight", |editable| {
            editable.set_font_weight_adjustment(300)
        }),
        ("a scale", |editable| {
            editable.set_text_sizing(Some(TextSizing::linear(2.0).expect("a factor")))
        }),
        ("a direction", |editable| {
            editable.set_text_direction(TextDirection::Rtl)
        }),
    ];
    let weights = |run: &FrameRun| -> Vec<f32> {
        run.draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Paragraph { paragraph, .. } => Some(paragraph.span_weights()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    let at = |run: &FrameRun| (caret(run), weights(run), painted_lines(run));
    let widths = |run: &mut FrameRun, root| {
        (
            run.min_intrinsic_width(root, f64::INFINITY),
            run.max_intrinsic_width(root, f64::INFINITY),
        )
    };
    let tight = BoxConstraints::tight(Size::new(WIDE, 80.0));
    for (name, change) in changes {
        let mut measured = Vec::new();
        for lines in [FieldLines::ONE, FieldLines::many(..)] {
            let field = field("a line", lines).with_text_align(TextAlign::End);
            let mut run = laid_out(field, tight);
            let root = run.root();
            let before = at(&run);
            update_render_object::<RenderEditable>(run.owner_mut(), root, change);
            run.pump();
            let after = at(&run);
            assert_ne!(before, after, "{name} changes nothing in {lines:?}");
            measured.push((after, widths(&mut run, root)));

            // The other number of lines, with what was set before it.
            let other = if lines == FieldLines::ONE {
                FieldLines::many(..)
            } else {
                FieldLines::ONE
            };
            update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
                editable.set_lines(other, None)
            });
            run.pump();
            let after = at(&run);
            measured.push((after, widths(&mut run, root)));
        }
        let colors: Vec<Color> = measured[0].0.2.iter().map(|line| line.2).collect();
        assert_eq!(colors == [red], name == "a colour", "{name}: {colors:?}");
        for other in &measured[1..] {
            assert_eq!(&measured[0], other, "{name}");
        }
    }
}
