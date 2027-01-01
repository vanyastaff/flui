//! A child a clip hides that owes a paint is measured: its fragments are recorded for how
//! far they reach, and nothing of them is drawn (ADR-0490 §4).
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_foundation::{RenderId, TextDirection, Variable};
use flui_layer::{
    FollowerLayer, LayerLink, MotionTrack, Spring, SpringTrack, TrackTime, TransformTrack,
};
use flui_objects::{RenderClipRect, RenderOpacity, RenderRepaintBoundary};
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::{Color, Shadow};
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{TextConstraints, TextPainter};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    testing::{TreeNode, box_node, update_render_object},
    traits::{PaintEffects, PaintOpacity, PaintTransform, RenderBox},
};

use crate::paint_reach::{FAR, ROW_LABELS, STRIPS, Stage, Strip, Strips, Window, far, strip_at};

/// Runs a frame and returns how many nodes it painted and how many it measured.
fn work(stage: &mut Stage) -> (u64, u64) {
    let before = stage.owner.counters();
    let _ = stage.tree();
    let done = stage.owner.counters().since(before);
    (done.nodes_painted, done.nodes_measured)
}

fn row(stage: &Stage, i: usize) -> RenderId {
    stage
        .labels
        .get(ROW_LABELS[i])
        .expect("the row is labelled")
}

/// A strip the clip hides that owes a paint records its fragment for its reach alone: no node
/// of it is drawn, on the first frame and when it is marked again.
#[test]
pub(crate) fn a_hidden_child_that_owes_a_paint_is_measured_and_not_drawn() {
    let mut stage = Stage::plain(Window::new());
    let work = |stage: &mut Stage| {
        let before = stage.owner.counters();
        let _ = stage.frame();
        let done = stage.owner.counters().since(before);
        (done.nodes_painted, done.nodes_measured)
    };
    assert_eq!(
        work(&mut stage),
        (1 + 3, 2),
        "the window and the three strips it shows are drawn, the two it hides are measured"
    );
    stage.set_rise(3, 5.0);
    assert_eq!(
        work(&mut stage),
        (1, 1),
        "what the shown strips drew is taken over, and strip 4 is clean, so its reach is read"
    );
    stage.set_rise(3, 0.0);
    stage.update_window(|window| window.scroll = 45.0);
    assert_eq!(
        work(&mut stage),
        (1 + 3, 0),
        "strip 3 owes a paint and is in view, so it is painted at once"
    );
}

/// A paint that panics while a clip hides its strip is called by the measure, caught once and not
/// called by the paint that follows, which fills its box: the strip shows as its
/// filled box when a scroll brings it in, and its paint is called again once it changes.
#[test]
pub(crate) fn a_paint_that_panics_out_of_view_is_caught_once() {
    let mut stage = Stage::plain(Window::new());
    let hidden = stage.strips[4];
    let fails = |stage: &mut Stage, fails: bool| {
        update_render_object::<Strip>(&mut stage.owner, hidden, |strip| {
            strip.fails = fails;
            RenderUpdateImpact::PAINT
        });
    };
    fails(&mut stage, true);
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    let measured = |stage: &Stage| stage.owner.counters().nodes_measured;
    assert_eq!(stage.frame(), shown);
    assert_eq!(
        measured(&stage),
        1,
        "strip 3: a paint that panics is no measure"
    );
    assert_eq!(stage.paints()[4], 1, "the measure called it");
    assert_eq!(stage.owner.take_paint_panics().panics.len(), 1);

    stage.update_window(|window| window.scroll = 45.0);
    assert_eq!(
        stage.frame(),
        vec![strip_at(2, 45.0), strip_at(3, 45.0), strip_at(4, 45.0)],
        "its box is filled where it would draw",
    );
    assert_eq!(stage.paints()[4], 1);
    assert_eq!(stage.owner.take_paint_panics().panics.len(), 0);

    stage.update_window(|window| window.scroll = 0.0);
    fails(&mut stage, false);
    for (expected, paints, why) in [
        (0, 2, "what no measure answered for is painted"),
        (1, 3, "and measured once a paint has bounded it"),
    ] {
        let before = measured(&stage);
        assert_eq!(stage.frame(), shown);
        assert_eq!(measured(&stage) - before, expected, "{why}");
        assert_eq!(stage.paints()[4], paints, "{why}");
        stage.owner.mark_needs_paint(hidden);
    }
    stage.update_window(|window| window.scroll = 45.0);
    assert_eq!(
        stage.frame(),
        vec![strip_at(2, 45.0), strip_at(3, 45.0), strip_at(4, 45.0)],
    );
    assert_eq!(stage.paints()[4], 4, "and painted once it is in view");
}

/// Lays "Ag" out and paints it at the node's origin.
pub(crate) fn draw_label(ctx: &mut PaintContext<'_, Variable>) {
    draw_text(ctx, TextSpan::new("Ag"));
}

/// Lays `text` out and paints it at the node's origin.
fn draw_text(ctx: &mut PaintContext<'_, Variable>, text: TextSpan) {
    let mut label = TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr);
    ctx.text()
        .expect("the paint pass lends the text context")
        .measurement()
        .layout(&mut label, TextConstraints::of_width(0.0, 100.0))
        .expect("the label lays out");
    label.paint(ctx.canvas(), Offset::ZERO);
}

/// A painter that takes for granted that the list of its canvas holds the text it drew panics
/// where the canvas only measures and nowhere else: nothing is reported and nothing is
/// poisoned, the row is painted, and it shows when a scroll brings it in.
///
/// Fails against a measure whose panic is the node's: the row shows its filled box until
/// something marks it again.
#[test]
pub(crate) fn a_panic_only_a_measure_meets_is_nobodys() {
    for in_a_clip in [false, true] {
        a_row_reads_back_its_drawing(in_a_clip, false);
    }
}

/// A painter in view that read back what it drew and panics in a later run is reported and
/// poisoned: the list it read lacked nothing.
///
/// Fails against a recorder that takes any run that was read back for a measure's: the row shows
/// its filled box and nobody is told why.
#[test]
pub(crate) fn a_panic_after_a_run_that_was_read_back_is_reported() {
    let mut stage = Stage::of_rows(Window::new(), |i| {
        drawn(move |ctx| {
            let _ = ctx.canvas().display_list();
            let clip = Rect::from_ltrb(0.0, 0.0, 100.0, 20.0);
            ctx.with_clip_rect(clip, Clip::HardEdge, |_| assert!(i != 1, "no paint"));
        })
    });
    let _ = stage.tree();
    let reports = stage.owner.take_paint_panics().panics;
    let row = row(&stage, 1);
    assert_eq!(
        reports
            .iter()
            .map(|panic| panic.render_id)
            .collect::<Vec<_>>(),
        [row]
    );
    assert!(stage.owner.is_paint_poisoned(row));
}

/// A row its last paint poisoned is not called by a measure: the paint that follows answers for
/// the mark that asks for a retry, and shows the row.
///
/// Fails against a measure that calls it: the row is painted twice in that frame.
#[test]
pub(crate) fn a_poisoned_row_is_painted_not_measured() {
    for in_a_clip in [false, true] {
        a_row_reads_back_its_drawing(in_a_clip, true);
    }
}

/// `in_a_clip`: whether the row panics on its missing text under a clip, which ends the run that
/// was read. `poisoned`: whether its first paint panicked.
fn a_row_reads_back_its_drawing(in_a_clip: bool, poisoned: bool) {
    let (fails, calls) = (Rc::new(Cell::new(poisoned)), Rc::new(Cell::new(0)));
    let (failing, called) = (Rc::clone(&fails), Rc::clone(&calls));
    let mut stage = Stage::mount(
        // Clips nothing at first, so nothing is learned of how far the row draws.
        Window {
            clip: Clip::None,
            ..Window::new()
        },
        move |i, strip| {
            if i < 4 {
                return strip;
            }
            let (fails, calls) = (Rc::clone(&failing), Rc::clone(&called));
            drawn(move |ctx| {
                calls.set(calls.get() + 1);
                // What it read makes no panic of a paint another's.
                let _ = ctx.canvas().display_list();
                assert!(!fails.get(), "this row cannot paint");
                draw_label(ctx);
                let holds_text = ctx.canvas().display_list().iter().next().is_some();
                let check = |_: &mut PaintContext<'_, Variable>| {
                    assert!(holds_text, "a text is drawn");
                };
                if in_a_clip {
                    ctx.with_clip_rect(
                        Rect::from_ltrb(0.0, 0.0, 100.0, 20.0),
                        Clip::HardEdge,
                        check,
                    );
                } else {
                    check(ctx);
                }
                draw_line(ctx, 19.0);
            })
            .label(ROW_LABELS[i])
            .child(strip)
        },
    );
    let row = row(&stage, 4);
    let below = Rect::from_ltrb(0.0, 99.0, 100.0, 100.0);
    let mut all = [0, 1, 2, 3, 4].map(|i| strip_at(i, 0.0));
    if !poisoned {
        all[4] = below;
    }
    assert_eq!(stage.frame(), all, "the row as its line, or its box filled");
    let reports = stage.owner.take_paint_panics().panics.len();
    assert_eq!(reports, usize::from(poisoned));

    fails.set(false);
    stage.owner.mark_needs_paint(row);
    stage.update_window(|window| window.clip = Clip::HardEdge);
    let (first, why) = if poisoned {
        (1 + 1, "painted, never measured")
    } else {
        (
            1 + 2,
            "measured and painted the first time, painted from then on",
        )
    };
    for since in [first, first + 1] {
        // What reads back its drawing may draw anywhere, so the row keeps its line in the scene.
        let shown = [strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0), below];
        assert_eq!(stage.frame(), shown);
        assert_eq!(calls.get(), since, "{why}");
        assert_eq!(stage.owner.take_paint_panics().panics.len(), 0);
        stage.owner.mark_needs_paint(row);
    }
    stage.update_window(|window| window.scroll = 45.0);
    let line = Rect::from_ltrb(0.0, 54.0, 100.0, 55.0);
    assert_eq!(stage.frame(), [strip_at(2, 45.0), strip_at(3, 45.0), line]);
    assert_eq!(stage.draw_list().texts(), ["Ag"]);
}

/// A row that holds a repaint boundary cannot be measured. That is learned once: it is
/// painted from then on while it is hidden, whether or not it was in view meanwhile.
#[test]
pub(crate) fn a_child_no_measure_answers_for_is_measured_once() {
    let framed = |i: usize, strip: TreeNode| {
        if i == 0 {
            strip
        } else {
            // The boundary lies two nodes below the row.
            let frame = box_node(Mounted::new(RenderClipRect::new(Clip::None)))
                .child(box_node(Mounted::new(RenderRepaintBoundary)).child(strip));
            box_node(Mounted::new(RenderClipRect::new(Clip::None)))
                .label(ROW_LABELS[i])
                .child(frame)
        }
    };
    let mut stage = Stage::mount(far(), framed);
    let last = STRIPS - 1;
    let row = row(&stage, last);
    assert_eq!(
        work(&mut stage).1,
        4 * 2,
        "what each hidden row holds above its boundary, once"
    );
    for _ in 0..2 {
        stage.owner.mark_needs_paint(row);
        assert_eq!(
            work(&mut stage).1,
            0,
            "the last row is known to need a paint"
        );
    }
    stage.update_window(|window| window.scroll = FAR * 4.0);
    let _ = stage.tree();
    stage.update_window(|window| window.scroll = 0.0);
    stage.owner.mark_needs_paint(row);
    assert_eq!(
        work(&mut stage).1,
        0,
        "the paint that showed it met the boundary again"
    );
}

/// A strip nothing could measure for a while, as one that draws where the window is, is painted
/// by the change that ends it and measured from then on, though it never comes into view.
///
/// Fails against a note that only a row in view clears: the strip is painted into the content
/// and taken out again by every later frame of, say, a resize.
#[test]
pub(crate) fn a_hidden_child_is_measured_again_once_a_paint_could_bound_it() {
    let mut stage = Stage::plain(Window::new());
    let last = stage.strips[STRIPS - 1];
    let places_its_ink = |stage: &mut Stage, unplaced: bool| {
        update_render_object::<Strip>(&mut stage.owner, last, |strip| {
            strip.unplaced = unplaced;
            RenderUpdateImpact::PAINT
        });
    };
    places_its_ink(&mut stage, true);
    let window = 1;
    assert_eq!(work(&mut stage), (window + 3 + 1, 2));
    places_its_ink(&mut stage, false);
    assert_eq!(
        work(&mut stage),
        (window + 1, 0),
        "no measure answered for it while it placed its ink, so it is painted"
    );
    stage.owner.mark_needs_paint(last);
    assert_eq!(work(&mut stage), (window, 1));
}

/// A child that shows nothing, as an opacity of 0 or a sliver out of view does, bounds the
/// hidden row it lies in: the row is left out by what a measure learned of it, and the change
/// that shows the child reaches it, since that change is marked.
#[test]
pub(crate) fn a_hidden_row_with_an_invisible_child_is_measured() {
    let mut strips = Strips::default();
    let row = drawn(only_children)
        .label("row")
        .child(
            box_node(Mounted::new(RenderOpacity::new(0.0)))
                .label("opacity")
                .child(strips.next()),
        )
        .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(strips.next())
        .child(row);
    let mut stage = Stage::of(root, strips);
    assert_eq!(work(&mut stage), (1 + 1, 1 + 1), "the row and its strip");
    stage.owner.mark_needs_paint(stage.window);
    assert_eq!(work(&mut stage), (1, 0), "left out by a lookup");
    stage.owner.mark_needs_paint(stage.strips[1]);
    assert_eq!(work(&mut stage), (1, 1 + 1));

    let opacity = stage.labels.get("opacity").expect("it is labelled");
    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
        o.update(&mut RenderOpacity::new(1.0))
    });
    stage.update_window(|window| window.scroll = FAR);
    assert_eq!(
        stage.frame(),
        [0, 0].map(|i| strip_at(i, 0.0)),
        "both strips"
    );
}

/// Rows inside rows, with a repaint boundary at the bottom that no measure answers for: each
/// is measured once and painted once, however deep the boundary lies.
///
/// Fails against a measure that notes only the outermost row: every row below it is measured
/// again by the paint that follows, once for each row above it.
#[test]
pub(crate) fn a_measure_no_bound_came_of_is_not_repeated_below() {
    const DEPTH: usize = 3;
    let mut strips = Strips::default();
    let mut root = box_node(far()).label("window").child(strips.next());
    let mut nested = box_node(Mounted::new(RenderRepaintBoundary)).child(strips.next());
    for _ in 0..DEPTH {
        let unclipped = Window {
            clip: Clip::None,
            ..Window::new()
        };
        nested = box_node(unclipped).child(strips.next()).child(nested);
    }
    root = root.child(nested);
    let mut stage = Stage::of(root, strips);
    let (painted, measured) = work(&mut stage);
    assert_eq!(measured, 2 * 3, "three rows and the strip beside each");
    assert_eq!(
        painted,
        2 + 3 + 2,
        "the window and strip 0, the three rows, the boundary and its strip"
    );
    assert_eq!(stage.paints(), [1; STRIPS], "no strip is recorded twice");
}

/// A strip whose box is hidden and whose ink shows is measured and then painted, and the
/// frame shows what it draws now: the measure spent the flags by which a chunk is kept
/// unread.
///
/// Fails against a paint after a measure that trusts those flags: the scene keeps the
/// strip's ink of the frame before.
#[test]
pub(crate) fn a_child_painted_after_its_measure_shows_what_it_draws_now() {
    let mut stage = Stage::plain(Window::new());
    let _ = stage.tree();
    for rise in [30.0, 25.0] {
        stage.set_rise(3, rise);
        let mut expected: Vec<Rect<f64>> = (0..3).map(|i| strip_at(i, 0.0)).collect();
        expected.push(Rect::from_ltrb(0.0, 60.0 - rise, 100.0, 80.0));
        assert_eq!(stage.frame(), expected, "risen by {rise}");
    }
}

/// Ink too far from its strip for the kept reach to hold is not mistaken for the strip's ink
/// of a frame before: a scroll to it shows it.
///
/// Fails against a measure that leaves the older reach in place when it keeps none: the
/// strip owes nothing after the measure, so the scroll reads that reach and leaves it out.
#[test]
pub(crate) fn a_reach_too_far_to_keep_leaves_no_older_one() {
    const FAR_BELOW: f64 = 5_000_000.0;
    let mut stage = Stage::plain(Window::new());
    let _ = stage.tree();
    stage.set_sunk(4, FAR_BELOW);
    assert_eq!(
        work(&mut stage),
        (1, 1),
        "the strip's box is hidden, so it is measured"
    );
    stage.update_window(|window| window.scroll = FAR_BELOW + 60.0);
    assert_eq!(stage.frame(), [Rect::from_ltrb(0.0, 20.0, 100.0, 40.0)]);
}

/// How a [`PaintedBox`] paints.
type Draw = Box<dyn Fn(&mut PaintContext<'_, Variable>)>;

/// A 100 x 20 box over its children, all at its origin, that paints with a function.
struct PaintedBox {
    draw: Draw,
    /// The first child it lays out: the ones before it are not where its layout put them.
    first: usize,
    effects: PaintEffects,
}

/// A [`PaintedBox`] that paints with `draw`.
pub(crate) fn drawn(draw: impl Fn(&mut PaintContext<'_, Variable>) + 'static) -> TreeNode {
    box_node(PaintedBox::new(draw))
}

/// A [`PaintedBox`] of its children alone whose own effects are `effects`.
pub(crate) fn stating(effects: PaintEffects) -> TreeNode {
    box_node(PaintedBox {
        effects,
        ..PaintedBox::new(only_children)
    })
}

/// Gives the [`PaintedBox`] at `node` other effects by a composited-layer update alone.
pub(crate) fn restate(stage: &mut Stage, node: RenderId, effects: PaintEffects) {
    update_render_object::<PaintedBox>(&mut stage.owner, node, |node| {
        node.effects = effects;
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    });
}

impl PaintedBox {
    fn new(draw: impl Fn(&mut PaintContext<'_, Variable>) + 'static) -> Self {
        Self {
            draw: Box::new(draw),
            first: 0,
            effects: PaintEffects::NONE,
        }
    }
}

impl std::fmt::Debug for PaintedBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaintedBox").finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for PaintedBox {
    fn kind(&self) -> &'static str {
        "PaintedBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for PaintedBox {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        for i in self.first..ctx.child_count() {
            let _ = ctx.layout_child(i, BoxConstraints::loose(Size::new(100.0, 20.0)))?;
            ctx.position_child(i, Offset::ZERO);
        }
        Ok(ctx.constrain(Size::new(100.0, 20.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        (self.draw)(ctx);
    }

    fn paint_effects(&self, _size: Size) -> Option<PaintEffects> {
        Some(self.effects.clone())
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        false
    }
}

/// A 100 px wide line whose top is `top` px below the origin of what draws it.
const fn line(top: f64) -> Rect<f64> {
    Rect::from_ltrb(0.0, top, 100.0, top + 1.0)
}

pub(crate) fn draw_line(ctx: &mut PaintContext<'_, Variable>, top: f64) {
    ctx.canvas()
        .draw_rect(line(top), &Paint::fill(Color::rgb(0, 0, 255)));
}

/// Paints a node's children and nothing of its own.
pub(crate) fn only_children(ctx: &mut PaintContext<'_, Variable>) {
    ctx.paint_children();
}

/// Paints a line at `above`, the first child, then a line at `below`.
fn ruled(above: f64, below: f64) -> TreeNode {
    drawn(move |ctx| {
        draw_line(ctx, above);
        ctx.paint_child(0);
        draw_line(ctx, below);
    })
}

/// A box keeps all it draws around a repaint boundary whose ink leaves the clip, though
/// nothing marks the box for it.
///
/// Fails against a boundary that cuts its parent's run only where it is slotted: with no slot
/// the two lines are one run, the box is clean, and the chunk of the first line alone is
/// kept in the place of both.
#[test]
pub(crate) fn a_box_around_a_boundary_that_leaves_the_scene_keeps_its_ink() {
    let mount = || {
        Stage::mount(Window::new(), |i, strip| {
            if i == 1 {
                ruled(0.0, 19.0).child(box_node(Mounted::new(RenderRepaintBoundary)).child(strip))
            } else {
                strip
            }
        })
    };
    let lines = [20.0, 39.0].map(line);
    let mut stage = mount();
    assert_eq!(
        stage.frame(),
        [
            strip_at(0, 0.0),
            lines[0],
            strip_at(1, 0.0),
            lines[1],
            strip_at(2, 0.0)
        ],
    );
    stage.set_sunk(1, FAR);
    stage.owner.mark_needs_paint(stage.window);
    let without = [strip_at(0, 0.0), lines[0], lines[1], strip_at(2, 0.0)];
    assert_eq!(stage.frame(), without);
    let mut first = mount();
    first.set_sunk(1, FAR);
    assert_eq!(first.frame(), without, "as a first paint draws it");
}

/// A row that draws above the window and below it, and nothing in it, is out of the scene
/// whether the window shows its box or not, and whether a paint or a measure told how far it
/// reaches: what a frame holds does not depend on the frames before it.
///
/// Fails against a paint that asks where the box around all of its ink lies: that box
/// spans the window.
#[test]
pub(crate) fn a_row_that_draws_only_around_the_window_is_left_out_of_it() {
    let mount = |scroll: f64| {
        Stage::mount(
            Window {
                scroll,
                ..Window::new()
            },
            |i, strip| {
                if i == 1 {
                    ruled(-200.0, 220.0).child(strip)
                } else {
                    strip
                }
            },
        )
    };
    let mut stage = mount(0.0);
    stage.set_sunk(1, FAR);
    let mut shows = |scroll: f64, expected: &[Rect<f64>]| {
        stage.update_window(|window| window.scroll = scroll);
        for _ in 0..2 {
            assert_eq!(stage.frame(), expected, "scrolled to {scroll}");
            stage.owner.mark_needs_paint(stage.strips[1]);
        }
        let mut first = mount(scroll);
        first.set_sunk(1, FAR);
        assert_eq!(first.frame(), expected, "first painted at {scroll}");
    };
    // In view, then above the window, where the second line is below it, and back.
    shows(0.0, &[strip_at(0, 0.0), strip_at(2, 0.0)]);
    shows(45.0, &[2, 3, 4].map(|i| strip_at(i, 45.0)));
    shows(0.0, &[strip_at(0, 0.0), strip_at(2, 0.0)]);
    // With its first line in the window all it draws is in the scene: the row is one paint.
    shows(
        -190.0,
        &[
            Rect::from_ltrb(0.0, 10.0, 100.0, 11.0),
            Rect::from_ltrb(0.0, 610.0, 100.0, 630.0),
            line(430.0),
        ],
    );
}

/// A row whose painter reads back what it drew, or counts a text's shadow in it, draws by what a
/// measure cannot tell it: it is painted, though its box is hidden, and shows what a row in view
/// would.
///
/// Fails against a measure that takes the extent of such a run, against one that reads on past
/// it (what it learns of the children is of an order the paint may not follow), and against a
/// paint that does not tell of the read: the row is measured again before every paint.
#[test]
pub(crate) fn a_row_that_reads_back_its_drawing_is_painted() {
    /// Draws a text and answers whether its canvas says that something is drawn.
    type Read = fn(&mut PaintContext<'_, Variable>) -> bool;
    let reads: [(&str, Read); 2] = [
        ("the list", |ctx| {
            draw_label(ctx);
            !ctx.canvas().display_list().is_empty()
        }),
        ("the count, after a shadow", |ctx| {
            let shadow = Shadow::new(Color::BLACK, Offset::ZERO, 0.0);
            let shadowed = TextStyle::new().with_shadow(shadow);
            draw_text(ctx, TextSpan::styled("Ag", shadowed));
            !ctx.canvas().is_empty()
        }),
    ];
    let rect = Rect::from_ltrb(0.0, -100.0, 100.0, 100.0);
    for (name, read) in reads {
        let mut stage = Stage::mount(Window::new(), move |i, strip| {
            if i < 4 {
                return strip;
            }
            drawn(move |ctx| {
                ctx.with_clip_rect(rect, Clip::HardEdge, |ctx| {
                    ctx.paint_child(0);
                    // 60 px above the node, where the canvas says that the text is drawn.
                    if read(ctx) {
                        draw_line(ctx, -60.0);
                    }
                });
            })
            .child(strip)
        });
        for _ in 0..2 {
            // Strip 4, the row's only child, comes with the row: a child without siblings is
            // not looked at.
            let mut shown = [0, 1, 2, 4].map(|i| strip_at(i, 0.0)).to_vec();
            // The line of the row 80 px down is in the window.
            shown.push(line(20.0));
            assert_eq!(stage.frame(), shown, "{name}");
            stage.owner.mark_needs_paint(stage.strips[4]);
        }
        assert_eq!(
            stage.owner.counters().nodes_measured,
            1 + 2,
            "{name}: strip 3 once, the row and its strip once: that no measure answers is \
             remembered"
        );
    }
}

/// A row that asks its canvas for the bounds of the text it drew is answered in a measure as in
/// a paint: under a clip of its own that is out of view, which holds what it draws by the answer,
/// it is measured each time it owes a paint and never painted.
///
/// Fails against a measure whose canvas leaves the text out of its bounds: the painter panics on
/// the missing answer, and the row is painted.
#[test]
pub(crate) fn a_row_that_asks_where_its_drawing_is_is_measured_under_its_own_clip() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i < 4 {
            return strip;
        }
        drawn(|ctx| {
            let own = Rect::from_ltrb(0.0, 0.0, 100.0, 20.0);
            ctx.with_clip_rect(own, Clip::HardEdge, |ctx| {
                draw_label(ctx);
                let text = ctx.canvas().bounds().expect("a text is drawn");
                draw_line(ctx, text.top());
                ctx.paint_child(0);
            });
        })
        .label(ROW_LABELS[i])
        .child(strip)
    });
    let row = row(&stage, 4);
    assert_eq!(
        work(&mut stage),
        (1 + 3, 1 + 2),
        "strip 3, the row, its strip"
    );
    for _ in 0..2 {
        stage.owner.mark_needs_paint(row);
        assert_eq!(work(&mut stage), (1, 2));
        assert_eq!(stage.owner.take_paint_panics().panics.len(), 0);
    }
}

/// A measure keeps the order a row paints its children in, as a paint does, and one that stops
/// keeps none: the paint after it does.
#[test]
pub(crate) fn a_hidden_row_keeps_the_order_it_paints_its_children_in() {
    let mut strips = Strips::default();
    let reversed = drawn(|ctx| {
        ctx.paint_child(1);
        ctx.paint_child(0);
    })
    .child(strips.next())
    .child(strips.next());
    let around_a_boundary = drawn(only_children)
        .child(strips.next())
        .child(box_node(Mounted::new(RenderRepaintBoundary)).child(strips.next()))
        .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(box_node(Mounted::new(RenderClipRect::new(Clip::None))))
        .child(reversed)
        .child(around_a_boundary);
    let mut stage = Stage::of(root, strips);
    let (_, measured) = work(&mut stage);
    assert_eq!(
        measured,
        1 + 3 + 2 + 1,
        "the box without an extent, the first row and its strips, the second and the strip \
         before its boundary, and the strip after it, for the paint"
    );
    let [a, b, c, _, d] = stage.strips[..] else {
        panic!("the stage has five strips");
    };
    assert!(
        stage.owner.painted_before(b, a) && !stage.owner.painted_before(a, b),
        "strip 1 is painted first"
    );
    let presented = stage.owner.presented_nodes(flui_layer::TrackTime::REST);
    for strip in [a, b, c, d] {
        assert!(
            presented.iter().any(|node| node.id == strip),
            "each strip its parent paints is presented"
        );
    }
}

/// A measure follows the scopes a painter opens as a paint does: a child of a hidden row is
/// presented at the opacity of the scopes it is painted in, as one of a row in view is, and
/// what is drawn after a scope has ended and a child placed elsewhere, after one the layout
/// left out, count: a row that shows by one of them is painted.
#[test]
pub(crate) fn a_measure_follows_the_scopes_a_row_paints_in() {
    let mut strips = Strips::default();
    let still = || PaintTransform::at_rest(Matrix4::translation(0.0, 0.0, 0.0));
    let own = Rect::from_ltrb(0.0, 0.0, 100.0, 20.0);
    // A clip of the row's own bounds what it draws under a transform.
    let mut faded = || {
        drawn(move |ctx| {
            ctx.with_clip_rect(own, Clip::HardEdge, |ctx| {
                ctx.with_opacity(PaintOpacity::new(0.5), |ctx| {
                    ctx.with_transform(still(), |ctx| ctx.paint_child(0));
                    ctx.paint_child(1);
                });
                ctx.paint_child(2);
            });
        })
        .child(strips.next())
        .child(strips.next())
        .child(strips.next())
    };
    let (shown, hidden) = (faded(), faded());
    let ending_in_view = drawn(move |ctx| {
        ctx.with_clip_rect(own, Clip::HardEdge, |ctx| draw_line(ctx, 0.0));
        draw_line(ctx, 10.0 - 2.0 * FAR);
    });
    let placing_in_view = box_node(PaintedBox {
        first: 1,
        ..PaintedBox::new(|ctx| {
            ctx.paint_child(0);
            ctx.paint_child_at(1, Offset::new(0.0, 20.0 - 3.0 * FAR));
        })
    })
    .child(strips.next())
    .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(shown)
        .child(hidden)
        .child(ending_in_view)
        .child(placing_in_view);
    let mut stage = Stage::of(root, strips);
    assert_eq!(
        work(&mut stage),
        (1 + (1 + 3) + 1 + 2, (1 + 3) + 1 + 2),
        "the window, the first row and the last two are painted"
    );
    let presented = stage.owner.presented_nodes(flui_layer::TrackTime::REST);
    let opacities = [0, 1, 2, 3, 4, 5].map(|i| {
        presented
            .iter()
            .find(|node| node.id == stage.strips[i])
            .map(|node| node.opacity)
    });
    let of_a_row = [Some(0.5), Some(0.5), Some(1.0)];
    assert_eq!(opacities, [of_a_row; 2].concat()[..]);
}

/// A row a track moves draws where the track is at a tick, with no other transform too: it is
/// painted though its box is hidden.
#[test]
pub(crate) fn a_row_a_track_moves_is_painted_wherever_it_is_laid_out() {
    let mut strips = Strips::default();
    let still = || {
        MotionTrack::from(
            SpringTrack::try_new(
                Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring"),
                TrackTime::from_nanos(0),
                0.0,
                0.0,
                0.25,
            )
            .expect("an axis"),
        )
    };
    let mut effects = PaintEffects::NONE;
    effects.track = Some(Arc::new(TransformTrack::translation(still(), still())));
    let moved = box_node(PaintedBox {
        effects,
        ..PaintedBox::new(only_children)
    })
    .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(box_node(Mounted::new(RenderClipRect::new(Clip::None))))
        .child(moved);
    let mut stage = Stage::of(root, strips);
    assert_eq!(
        work(&mut stage),
        (1 + 1 + 1, 1 + 1 + 1),
        "the row and its strip are measured, then painted"
    );
}

/// A measure stops at a scope the scene reads besides its pixels, since only a paint places it:
/// what the row draws in it is left to that paint.
///
/// Fails against a measure that reads on: it measures the strip under no clip, for a reach
/// nothing asks for, and the paint draws it all the same.
#[test]
pub(crate) fn a_measure_stops_at_what_the_scene_reads() {
    let mut strips = Strips::default();
    let led = drawn(|ctx| {
        ctx.with_follower(FollowerLayer::new(LayerLink::new()), |ctx| {
            ctx.paint_child(0);
        });
    })
    .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(box_node(Mounted::new(RenderClipRect::new(Clip::None))))
        .child(led);
    let mut stage = Stage::of(root, strips);
    assert_eq!(
        work(&mut stage),
        (1 + 1 + 1, 1 + 1),
        "the row is measured, then painted with its strip"
    );
}

/// A measure reads the reach kept of a child that owes nothing, and walks only the child that
/// changed.
#[test]
pub(crate) fn a_measure_of_a_row_walks_only_its_changed_children() {
    let mut strips = Strips::default();
    let row = drawn(only_children)
        .child(strips.next())
        .child(strips.next())
        .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(strips.next())
        .child(row);
    let mut stage = Stage::of(root, strips);
    assert_eq!(work(&mut stage).1, 1 + 3);
    stage.set_rise(1, 5.0);
    assert_eq!(work(&mut stage), (1, 1 + 1), "the row and strip 1");
    assert_eq!(
        stage.paints(),
        [1, 2, 1, 1],
        "strip 3 is in view, and clean"
    );
}

/// Ink farther than a kept reach holds leaves every row around it one that only a paint
/// bounds, and says so once: each row is measured in the first frame alone.
///
/// Fails against a row that asks for a measure of the child again in each paint.
#[test]
pub(crate) fn a_child_too_far_to_keep_is_not_measured_again() {
    const PAST: f64 = 5_000_000.0;
    let mut strips = Strips::default();
    let mut root = box_node(far()).label("window").child(strips.next());
    let mut nested = strips.next();
    for _ in 0..3 {
        nested = drawn(only_children).child(strips.next()).child(nested);
    }
    root = root.child(nested);
    let mut stage = Stage::of(root, strips);
    stage.set_sunk(1, PAST);
    assert_eq!(work(&mut stage).1, 3 * 2 + 1);
    for _ in 0..2 {
        stage.owner.mark_needs_paint(stage.strips[1]);
        assert_eq!(work(&mut stage).1, 0, "every row is known to need a paint");
    }
}

/// A row that holds a pending composited-layer update is measured once, and the paint that
/// follows, since the row's ink shows, reads what the measure learned of each child: the mark
/// of such an update stands until the frame is applied, whatever walk served it.
///
/// Fails against a paint that takes the mark for a change since the measure.
#[test]
pub(crate) fn a_pending_layer_update_is_measured_once() {
    let mut strips = Strips::default();
    let faded = box_node(Mounted::new(RenderOpacity::new(0.5)))
        .label("opacity")
        .child(strips.next());
    // Hidden with its box, and its line in the window.
    let row = drawn(|ctx| {
        draw_line(ctx, 10.0 - FAR);
        ctx.paint_children();
    })
    .child(faded)
    .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(strips.next())
        .child(row);
    let mut stage = Stage::of(root, strips);
    let shown = [strip_at(0, 0.0), line(10.0)];
    assert_eq!(stage.frame(), shown);
    let opacity = stage
        .labels
        .get("opacity")
        .expect("the opacity is labelled");
    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
        o.update(&mut RenderOpacity::new(0.25))
    });
    stage.owner.mark_needs_paint(stage.strips[1]);
    let paints = stage.paints();
    assert_eq!(
        work(&mut stage).1,
        1 + 2 + 1,
        "the row, the faded strip under its opacity, and the strip beside it"
    );
    let since: Vec<usize> = (0..2).map(|i| stage.paints()[i] - paints[i]).collect();
    assert_eq!(since, [1, 1], "neither strip is recorded twice");
    assert_eq!(stage.drawn(), shown);
}

/// A strip that places its ink itself is painted wherever that ink lies: where it goes when the
/// strip moves is not known.
///
/// Fails against a measure that takes such ink for the strip's own.
#[test]
pub(crate) fn a_strip_that_places_its_ink_is_painted_when_a_measure_finds_out() {
    let mut stage = Stage::plain(Window::new());
    let last = stage.strips[4];
    update_render_object::<Strip>(&mut stage.owner, last, |strip| {
        strip.unplaced = true;
        strip.sunk = FAR;
        RenderUpdateImpact::PAINT
    });
    let mut shown: Vec<Rect<f64>> = (0..3).map(|i| strip_at(i, 0.0)).collect();
    shown.push(Rect::from_ltrb(0.0, FAR, 100.0, FAR + 20.0));
    for paints in [2, 3] {
        assert_eq!(stage.frame(), shown);
        assert_eq!(stage.paints()[4], paints, "measured once, then painted");
        stage.owner.mark_needs_paint(last);
    }
}

/// A row that draws only where it is in the window's upper part draws nothing below it, and
/// nothing of that is what it draws elsewhere: a scroll that brings it there shows it, though
/// nothing marks it.
///
/// Fails against a recorder that tells of a painter's reading its place only with a run it drew.
#[test]
pub(crate) fn a_row_that_draws_by_where_it_is_is_painted_wherever_that_is() {
    let mut stage = Stage::mount(Window::new(), |i, strip| {
        if i == 4 {
            drawn(|ctx| {
                if ctx.canvas().transform_matrix().m[13] < 50.0 {
                    draw_line(ctx, 0.0);
                }
            })
            .child(strip)
        } else {
            strip
        }
    });
    assert_eq!(stage.frame(), [0, 1, 2].map(|i| strip_at(i, 0.0)));
    stage.update_window(|window| window.scroll = 45.0);
    assert_eq!(
        stage.frame(),
        [strip_at(2, 45.0), strip_at(3, 45.0), line(35.0)]
    );
}

/// What a measure learned of a child among siblings is not read after the child was measured
/// alone: back among siblings, it shows where it draws now.
///
/// Fails against a measure that keeps the older reach: it took the marks of the child that
/// would have said the reach is stale.
#[test]
pub(crate) fn a_reach_measured_among_siblings_is_forgotten_by_a_measure_as_an_only_child() {
    let mut strips = Strips::default();
    let row = drawn(only_children)
        .label("row")
        .child(strips.next())
        .child(strips.next());
    let root = box_node(far())
        .label("window")
        .child(strips.next())
        .child(row);
    // The strips are numbered as they are made: 0 and 1 in the row, 2 in view.
    let mut stage = Stage::of(root, strips);
    let row = stage.labels.get("row").expect("the row is labelled");
    let (first, second) = (stage.strips[0], stage.strips[1]);
    assert_eq!(work(&mut stage).1, 1 + 2);
    assert!(stage.owner.set_render_children(row, &[first]));
    stage.set_rise(0, 30.0);
    assert_eq!(work(&mut stage).1, 1 + 1, "hidden still");

    assert!(stage.owner.set_render_children(row, &[first, second]));
    stage.update_window(|window| window.scroll = FAR - 60.0);
    assert_eq!(
        stage.frame(),
        [Rect::from_ltrb(0.0, 30.0, 100.0, 80.0)],
        "its box is 10 px below the window and its ink reaches 20 px into it"
    );
}

/// A painter that leaves the canvas saved ends its own drawing and no other's: in a build that
/// refuses it the row shows its filled box, and what is drawn after it, in view or measured, lies
/// where it would without the row. So does one whose run nothing of its own ends.
///
/// Fails against a recorder that takes the run for ended before its canvas is empty: the next
/// node draws on the canvas the painter left, at its place. And against one whose last run ends
/// outside the catch of its node: the panic fails the frame, and each one after it.
#[test]
pub(crate) fn a_canvas_a_painter_left_saved_is_not_the_next_ones() {
    fn unbalance(ctx: &mut PaintContext<'_, Variable>) {
        let canvas = ctx.canvas();
        canvas.save();
        canvas.translate(0.0, -FAR);
    }
    let then_a_child: fn(&mut PaintContext<'_, Variable>) = |ctx| {
        unbalance(ctx);
        ctx.paint_child(0);
    };
    for (unbalanced, paint) in [
        (1, then_a_child),
        (3, then_a_child),
        (1, unbalance),
        (3, unbalance),
    ] {
        let mut stage = Stage::mount(Window::new(), |i, strip| {
            if i == unbalanced {
                drawn(paint).child(strip)
            } else {
                strip
            }
        });
        let shown = |i: u32| strip_at(i, 0.0);
        let frame = stage.frame();
        assert_eq!(
            [frame[0], frame[frame.len() - 1]],
            [shown(0), shown(2)],
            "strip {unbalanced} is unbalanced: {frame:?}"
        );
        assert_eq!(
            stage.owner.take_paint_panics().panics.len(),
            usize::from(cfg!(debug_assertions))
        );
        stage.update_window(|window| window.scroll = 45.0);
        let frame = stage.frame();
        assert_eq!(
            [frame[0], frame[frame.len() - 1]],
            [strip_at(2, 45.0), strip_at(4, 45.0)],
            "strip {unbalanced} is unbalanced: {frame:?}"
        );
    }
}
