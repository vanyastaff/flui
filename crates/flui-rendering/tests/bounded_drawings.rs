//! A painter that bounds a drawing (`draw_within`) is measured by the bound: the drawing is not
//! run for a row a clip hides, and the scene is the same whichever walk learned of the row
//! (ADR-0490 §4).
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::{RenderId, TextDirection, Variable};
use flui_objects::RenderCustomPaint;
use flui_painting::paint::{BlendMode, Clip, Paint};
use flui_painting::styling::Color;
use flui_painting::typography::TextSpan;
use flui_painting::{Canvas, DrawOp, TextConstraints, TextPainter};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::context::PaintContext;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{TreeNode, box_node, update_render_object};

use crate::measured_children::drawn;
use crate::paint_reach::{ROW_LABELS, STRIPS, Stage, Strip, Window, strip_at};

/// The box of a row, in its own space.
const ROW: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 100.0, 20.0);

fn fill() -> Paint {
    Paint::fill(Color::rgb(255, 0, 0))
}

fn row(stage: &Stage, i: usize) -> RenderId {
    let labelled = stage.labels.get(ROW_LABELS[i]);
    labelled.expect("the row is labelled")
}

/// A stage every row of which paints with `paint`, given its number.
fn rows(paint: impl Fn(usize, &mut PaintContext<'_, Variable>) + 'static) -> Stage {
    let paint = Rc::new(paint);
    Stage::of_rows(Window::new(), move |i| {
        let paint = Rc::clone(&paint);
        drawn(move |ctx| paint(i, ctx))
    })
}

fn counters() -> Rc<[Cell<usize>; STRIPS]> {
    Rc::new(std::array::from_fn(|_| Cell::new(0)))
}

/// The drawing of a row out of view is not run, and its bound alone decides whether the row is:
/// one that reaches into the window has it painted, though its ink stays out of it, and one that
/// does not has it left out, though its ink shows. The same holds of the row once it was in view.
///
/// Fails against a paint that counts what the drawing recorded: the row whose ink leaves its
/// bound stays in the scene after it was in view, and is not in it before.
#[test]
pub(crate) fn a_measure_takes_the_bound_of_a_drawing_and_does_not_run_it() {
    // How far above the row its bound and its ink reach, and whether it is in the scene while
    // its box is below the window.
    for (stated, risen, kept) in [(0.0, 0.0, false), (40.0, 0.0, true), (0.0, 40.0, false)] {
        let runs = counters();
        let run = Rc::clone(&runs);
        let mut stage = rows(move |i, ctx| {
            let rise = |by: f64| if i == 4 { by } else { 0.0 };
            let ink = Rect::from_ltrb(0.0, -rise(risen), 100.0, 20.0);
            ctx.draw_within(Rect::from_ltrb(0.0, -rise(stated), 100.0, 20.0), |canvas| {
                run[i].set(run[i].get() + 1);
                // A debug build judges no ink in this mode, so that a wrong bound stands.
                canvas.draw_rect(ink, &fill().with_blend_mode(BlendMode::Src));
            });
        });
        let last = Rect::from_ltrb(0.0, 80.0 - risen, 100.0, 100.0);
        let mut shown: Vec<_> = (0..3).map(|i| strip_at(i, 0.0)).collect();
        shown.extend(kept.then_some(last));
        let why = format!("bound {stated} px up, ink {risen} px up");
        let counted = |runs: &[Cell<usize>; STRIPS]| [3, 4].map(|i| runs[i].get());

        assert_eq!(stage.frame(), shown, "{why}, never in view");
        assert_eq!(counted(&runs), [0, usize::from(kept)], "{why}: runs");

        stage.update_window(|window| window.scroll = 45.0);
        assert_eq!(stage.frame().len(), 3, "{why}, in view");
        let before = counted(&runs);
        stage.update_window(|window| window.scroll = 0.0);
        for marked in [false, true] {
            if marked {
                stage.owner.mark_needs_paint(row(&stage, 4));
            }
            assert_eq!(
                stage.frame(),
                shown,
                "{why}, once in view, marked: {marked}"
            );
        }
        if !kept {
            assert_eq!(counted(&runs), before, "{why}: not run out of view again");
        }
    }
}

/// What a bounded drawing reads of its canvas makes the row no harder to bound: it moves with its
/// row, and a measure answers for it. The row that reads the same outside a bound is painted
/// wherever it is.
///
/// Fails against a scope that leaves what was read behind.
#[test]
pub(crate) fn what_a_bounded_drawing_reads_does_not_unbound_its_row() {
    fn reads(canvas: &mut Canvas) {
        let _ = (canvas.len(), canvas.bounds(), canvas.transform_matrix());
        let _ = canvas.display_list();
        canvas.draw_rect(ROW, &fill());
    }
    for bounded in [true, false] {
        let mut stage = rows(move |_, ctx| {
            if bounded {
                ctx.draw_within(ROW, reads);
            } else {
                reads(ctx.canvas());
            }
        });
        // In view first, so what a paint tells of the row is what the next frame goes by.
        stage.update_window(|window| window.scroll = 45.0);
        let _ = stage.tree();
        stage.update_window(|window| window.scroll = 0.0);
        let mut painted = Vec::new();
        for marked in [false, true] {
            if marked {
                stage.owner.mark_needs_paint(row(&stage, 4));
            }
            let before = stage.owner.counters();
            let _ = stage.tree();
            painted.push(stage.owner.counters().since(before).nodes_painted);
        }
        let (window, shown, hidden) = (1, 3, 2);
        // The scroll moves every row, and the frame after it finds them where they were.
        let expected = if bounded {
            [window + shown, window]
        } else {
            // The marked row is painted where it lies, without the window.
            [window + shown + hidden, 1]
        };
        assert_eq!(painted, expected, "bounded: {bounded}");
    }
}

/// A painter that counts what is on its canvas after a bounded drawing gets no answer from a
/// measure, which counts no command of the drawing: its row is painted, and draws the same as in
/// view.
///
/// Fails against a measure that hands such a painter an empty canvas and takes its word.
#[test]
pub(crate) fn a_canvas_opened_after_a_bounded_drawing_counts_in_doubt() {
    let mut stage = rows(|_, ctx| {
        ctx.draw_within(ROW, |canvas| canvas.draw_rect(ROW, &fill()));
        if !ctx.canvas().is_empty() {
            // A line of its own, 60 px above the row: for row 4 it is in the window.
            let line = Rect::from_ltrb(0.0, -60.0, 100.0, -59.0);
            ctx.canvas().draw_rect(line, &fill());
        }
    });
    let lines = |shown: &[Rect<f64>]| {
        let lines = shown.iter().filter(|rect| rect.height() == 1.0);
        lines.map(|rect| rect.min.y).collect::<Vec<_>>()
    };
    let shown = stage.frame();
    assert_eq!(lines(&shown), [-60.0, -40.0, -20.0, 0.0, 20.0]);

    // Each of the two rows below the window was lent one, though it asked for it twice.
    let work = stage.owner.counters();
    assert_eq!(work.canvases_measured, 2);
    assert_eq!((work + work).canvases_measured, 4);
}

/// A bounded drawing that panics is told of when its row first shows, once: it is not run while
/// the row is out of view, and the row it poisoned is not reported again wherever it is marked.
///
/// Fails against a measure that calls a poisoned node and lifts its poison without running what
/// panicked: every scroll out and back reports it again.
#[test]
pub(crate) fn a_bounded_drawing_that_panics_is_reported_once_however_often_it_hides() {
    let mut stage = rows(|i, ctx| {
        ctx.draw_within(ROW, |canvas| {
            assert!(i != 4, "this drawing cannot be made");
            canvas.draw_rect(ROW, &fill());
        });
    });
    let panics = |stage: &mut Stage| stage.owner.take_paint_panics().panics.len();
    let out_of_view = [0, 1, 2].map(|i| strip_at(i, 0.0));
    assert_eq!(stage.frame(), out_of_view);
    assert_eq!(panics(&mut stage), 0, "it was not run");

    let filled = [2, 3, 4].map(|i| strip_at(i, 45.0));
    for reports in [1, 0, 0] {
        stage.update_window(|window| window.scroll = 45.0);
        stage.owner.mark_needs_paint(row(&stage, 4));
        assert_eq!(stage.frame(), filled, "its box is filled");
        assert_eq!(panics(&mut stage), reports);
        stage.update_window(|window| window.scroll = 0.0);
        stage.owner.mark_needs_paint(row(&stage, 4));
        let _ = stage.tree();
        assert_eq!(panics(&mut stage), 0, "out of view, marked");
    }
}

/// A bound stated by a row that then panics goes with the row: the one measured after it reaches
/// no farther for it.
///
/// Fails against a recorder that keeps the bound: the last row is painted by the reach of the one
/// before.
#[test]
pub(crate) fn a_bound_of_a_row_that_panics_is_not_the_next_ones() {
    let runs = counters();
    let run = Rc::clone(&runs);
    let mut stage = rows(move |i, ctx| {
        let into_view = Rect::from_ltrb(0.0, -60.0, 100.0, 20.0);
        ctx.draw_within(if i == 3 { into_view } else { ROW }, |canvas| {
            run[i].set(run[i].get() + 1);
            canvas.draw_rect(ROW, &fill());
        });
        assert!(i != 3, "no more of this row can be made");
    });
    let shown = [0, 1, 2].map(|i| strip_at(i, 0.0));
    assert_eq!(stage.frame(), shown);
    let reports = stage.owner.take_paint_panics().panics;
    let failed: Vec<_> = reports.iter().map(|panic| panic.render_id).collect();
    assert_eq!(failed, [row(&stage, 3)]);
    assert_eq!(runs[4].get(), 0, "it was measured, by its own bound");
}

/// A painter whose drawing surely leaves the bound it stated fails as a painter that panics does,
/// and the report does not call it a defect of FLUI. A clip its canvas does not know of is no
/// excuse: the bound is the painter's word whatever is around it, and the clip belongs in the
/// drawing.
#[cfg(debug_assertions)]
#[test]
pub(crate) fn a_bound_its_ink_leaves_fails_the_paint_of_its_row() {
    fn flood(canvas: &mut Canvas) {
        canvas.draw_color(Color::rgb(255, 0, 0), BlendMode::SrcOver);
    }
    let mut stage = rows(|i, ctx| match i {
        0 => ctx.with_clip_rect(ROW, Clip::HardEdge, |ctx| ctx.draw_within(ROW, flood)),
        1 => ctx.draw_within(ROW, |canvas| {
            canvas.clip_rect(ROW);
            flood(canvas);
        }),
        _ => {}
    });
    let _ = stage.tree();
    let reports = stage.owner.take_paint_panics().panics;
    let [report] = &reports[..] else {
        panic!("the first row alone fails: {reports:?}");
    };
    assert_eq!(report.render_id, row(&stage, 0));
    assert!(!report.internal_invariant, "{report:?}");
}

/// A strip that panicked is painted again for the mark that says it was mended, though the frame
/// that would have done it measured its row first and lost the row to a panic of its own.
///
/// Fails against a measure that takes the marks of a poisoned node: the row paints again and the
/// strip stays filled, or the strip leaves the table unpainted and its next panic is news.
#[test]
pub(crate) fn a_mended_strip_under_a_row_that_panics_is_painted_once_the_row_is() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut stage = Stage::mount(
        Window {
            clip: Clip::None,
            ..Window::new()
        },
        move |i, strip| {
            let fails = Rc::clone(&failing);
            drawn(move |ctx| {
                ctx.draw_within(ROW, |_| assert!(i != 4 || !fails.get(), "the row panics"));
                ctx.paint_child(0);
            })
            .label(ROW_LABELS[i])
            .child(strip)
        },
    );
    let (row, strip) = (row(&stage, 4), stage.strips[4]);
    let strip_fails = |stage: &mut Stage, fails: bool| {
        update_render_object::<Strip>(&mut stage.owner, strip, |strip| {
            strip.fails = fails;
            RenderUpdateImpact::PAINT
        });
    };
    let panics = |stage: &mut Stage| stage.owner.take_paint_panics().panics.len();

    strip_fails(&mut stage, true);
    let _ = stage.tree();
    assert_eq!(panics(&mut stage), 1, "the strip's");
    let painted = stage.paints()[4];

    strip_fails(&mut stage, false);
    fails.set(true);
    stage.owner.mark_needs_paint(row);
    stage.update_window(|window| window.clip = Clip::HardEdge);
    let _ = stage.tree();
    assert_eq!(panics(&mut stage), 1, "the row's");
    assert_eq!(stage.paints()[4], painted, "the row did not come to it");
    assert!(stage.owner.is_paint_poisoned(strip));

    fails.set(false);
    stage.owner.mark_needs_paint(row);
    let _ = stage.tree();
    assert_eq!(panics(&mut stage), 0);
    assert_eq!(stage.paints()[4], painted + 1, "for the mark of before");
    assert!(!stage.owner.is_paint_poisoned(strip));
}

/// Draws "Ag" in a bound of the whole box.
#[derive(Debug)]
struct BoundedLabel;

impl CustomPainter for BoundedLabel {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        ctx.draw_within(ROW, |ctx| {
            let mut label = TextPainter::new()
                .with_text(TextSpan::new("Ag"))
                .with_text_direction(TextDirection::Ltr);
            let width = ctx.size().width;
            ctx.text()
                .expect("a bounded drawing has the painter's loan")
                .measurement()
                .layout(&mut label, TextConstraints::of_width(0.0, width))
                .expect("the label lays out");
            label.paint(ctx.canvas(), Offset::ZERO);
        });
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
}

/// Moves its canvas, clips it and leaves both.
#[derive(Debug)]
struct Untidy;

impl CustomPainter for Untidy {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        ctx.canvas().translate(7.0, 0.0);
        ctx.canvas().clip_rect(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        ctx.draw_within(ROW, |ctx| ctx.canvas().draw_rect(ROW, &fill()));
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
}

fn painted_by(painter: impl CustomPainter, foreground: Option<Rc<dyn CustomPainter>>) -> TreeNode {
    let size = Size::new(100.0, 20.0);
    box_node(Mounted::new(RenderCustomPaint::new(
        Some(Rc::new(painter)),
        foreground,
        size,
    )))
}

/// A painter that shapes text inside a bounded drawing shapes it for the rows that show, and only
/// those are recorded as ones a font change repaints. Its canvas is saved for it once it uses the
/// canvas: what one painter leaves is not the next one's, and one that bounds all it draws adds no
/// command of its own.
#[test]
pub(crate) fn a_bounded_painter_shapes_its_text_where_it_shows() {
    let mut stage = Stage::of_rows(Window::new(), |_| painted_by(BoundedLabel, None));
    let _ = stage.tree();
    assert_eq!(stage.owner.text_measurer_count(), 3);
    let ops: Vec<_> = stage
        .draw_list()
        .iter()
        .map(|command| command.op.clone())
        .collect();
    assert!(
        matches!(
            ops[..],
            [
                DrawOp::Paragraph { .. },
                DrawOp::Paragraph { .. },
                DrawOp::Paragraph { .. }
            ]
        ),
        "{ops:?}"
    );
    stage.update_window(|window| window.scroll = 45.0);
    let _ = stage.tree();
    assert_eq!(
        stage.owner.text_measurer_count(),
        5,
        "and the two that came up"
    );

    let mut stage = Stage::of_rows(Window::new(), |_| {
        painted_by(Untidy, Some(Rc::new(BoundedLabel)))
    });
    let _ = stage.tree();
    let list = stage.draw_list();
    let moved: Vec<f64> = list
        .iter()
        .filter(|command| matches!(command.op, DrawOp::Paragraph { .. }))
        .map(|command| command.transform.translation_component().0)
        .collect();
    assert_eq!(moved, [0.0; 3], "the foreground stands where the box does");
    let (mut clips, mut around) = (0, Vec::new());
    for command in &list {
        match command.op {
            DrawOp::Save => around.push(clips),
            DrawOp::Restore => clips = around.pop().expect("a save to close"),
            DrawOp::ClipRect { .. } => clips += 1,
            DrawOp::Paragraph { .. } => assert_eq!(clips, 0, "no clip of the background's"),
            _ => {}
        }
    }
}
