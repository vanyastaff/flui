//! Rows of a `RenderEditable` of many lines
//! (`crates/flui-objects/src/text/editable/lines.rs`): how tall it is between
//! its least and most lines, how it scrolls to its caret and with a position
//! someone else writes, and how a caret steps through it by line.
//!
//! Every field is its tree's root under a loose width, so its coordinates are
//! the root's.

use std::ops::Bound;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{FieldLines, LineStep, RenderEditable};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_painting::typography::{TextPosition, TextSpan};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, box_node, check_predictions, update_render_object,
};
use flui_rendering::view::{OffsetWriteCause, ScrollPosition, ViewportOffset};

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
    RenderEditable::new(TextSpan::new(text), TextDirection::Ltr)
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
    let least_above_most = (Bound::Included(4), Bound::Included(2));
    for (lines, text_lines, offered, expected) in [
        (FieldLines::many(..), 1, unbounded, 1.0),
        (FieldLines::many(..), 9, unbounded, 9.0),
        (FieldLines::many(2..=4), 1, unbounded, 2.0),
        (FieldLines::many(2..=4), 3, unbounded, 3.0),
        (FieldLines::many(2..=4), 9, unbounded, 4.0),
        (FieldLines::many(2..5), 9, unbounded, 4.0),
        (FieldLines::many(3..), 1, unbounded, 3.0),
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
    });
    run.pump();
    assert!((position.pixels() - 4.0 * line).abs() < EPS);

    put_caret(&mut run, 1);
    assert!(in_view(&run) && position.pixels() == 0.0);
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

    update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
        editable.set_lines(FieldLines::ONE, None)
    });
    run.pump();
    assert!((height(&run) - line).abs() < EPS);
    writer.set_pixels(0.0, OffsetWriteCause::Programmatic);
    run.pump_idle_frames(1);
}

/// Steps by line keep the x they set out from through a shorter line, treat a
/// soft wrap as a line, stop at the first and the last one, and a page moves
/// by what the field shows less a line.
pub(super) fn harness_editable_lines_step_keeps_its_x() {
    let text = "a long first line\nab\na long third line";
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
    assert_eq!(tops(&all), [0, 1, 2], "{all:?}");
    let middle = highlights(20.0 * line, 0..text.len());
    assert_eq!(tops(&middle), [0, 1, 2], "{middle:?}");
    let word = highlights(0.0, 0..5);
    assert_eq!((tops(&word), word.len()), (vec![0], 1), "{word:?}");
}
