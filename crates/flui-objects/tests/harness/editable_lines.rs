//! Rows of a `RenderEditable` of many lines
//! (`crates/flui-objects/src/text/editable/lines.rs`): how tall it is between
//! its least and most lines, how it scrolls to its caret and with a position
//! someone else writes, and how a caret steps through it by line.
//!
//! A field is its tree's root under a loose width, so its coordinates are
//! the root's.

use std::ops::Bound;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{FieldLines, LineStep, RenderEditable, RenderRepaintBoundary};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_painting::typography::{TextAffinity, TextPosition, TextSpan, TextStyle};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, Probe, RenderReads as _, RenderTester, box_node, check_predictions,
    update_render_object,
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
    let large = || TextSpan::styled("x", TextStyle::new().with_font_size(40.0));
    let height_of = |run: &mut FrameRun, text: TextSpan, scale: f64| {
        update_render_object::<RenderEditable>(run.owner_mut(), root, |editable| {
            editable.set_text(text) | editable.set_text_scale_factor(scale)
        });
        run.pump();
        height(run)
    };
    let one = |text: TextSpan, scale: f64| {
        let field = RenderEditable::new(text, TextDirection::Ltr).with_text_scale_factor(scale);
        height(&laid_out(field, loose(f64::INFINITY)))
    };
    for (scale, taller) in [(1.0, line_height()), (2.0, one(large(), 1.0))] {
        let line = one(large(), scale);
        assert!(line > 1.5 * taller, "{line} against {taller}");
        assert!((height_of(&mut run, large(), scale) - 3.0 * line).abs() < EPS);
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
            | editable.set_text(TextSpan::styled(
                text.clone(),
                TextStyle::new().with_color(HIGHLIGHT),
            ))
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
        box_node(RenderRepaintBoundary::new()).child(box_node(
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
            RenderEditable::new(TextSpan::new(text), direction)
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
        |editable| editable.set_text(TextSpan::new(numbered(10).split_off(1))),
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
/// wide as its characters, as tall as its line, one below the other.
pub(super) fn harness_editable_lines_publish_each_line_where_it_is_painted() {
    let text = "one\ntwo\nthree\nfour";
    let line = line_height();
    let scrolled = 1.5 * line;
    let run = RenderTester::mount(box_node(field(text, FieldLines::ONE).with_lines(
        FieldLines::many(2..=2),
        Some(ScrollPosition::fixed(scrolled)),
    )))
    .with_constraints(loose(f64::INFINITY))
    .with_semantics_enabled()
    .run_to_semantics();
    let widths = laid_out(field(text, FieldLines::many(..)), loose(f64::INFINITY));
    let owner = run.semantics_owner().expect("semantics enabled");
    let content = owner
        .tree()
        .iter()
        .find_map(|(_, node)| node.config().text_content())
        .expect("the field publishes its text");
    let lines: Vec<&str> = text.split('\n').collect();
    assert_eq!(content.runs().len(), lines.len());
    let mut start = 0;
    for (index, (published, words)) in content.runs().iter().zip(&lines).enumerate() {
        let end = start + words.len();
        let painted = read(&widths, |editable| {
            editable.local_rect_for_range(start..end)
        })
        .expect("laid out");
        let rect = published.rect();
        for (told, expected) in [
            (rect.left(), painted.left()),
            (rect.right(), painted.right()),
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
