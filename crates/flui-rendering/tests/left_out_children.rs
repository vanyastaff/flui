//! A child a clip hides leaves nothing of itself in the content its parent is painted into, and
//! what decides that it is hidden does not depend on the frames before (ADR-0490 §3, §6).
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::AnnotationValue;
use flui_objects::{RenderRepaintBoundary, RenderTransform};
use flui_painting::glyphs::FontBytes;
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_painting::testing::paragraph_with_font_bytes;
use flui_painting::typography::TextSpan;
use flui_painting::{DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    context::PaintContext,
    pipeline::{PipelineCell, WeakPipelineCell},
    testing::{SceneHost, TreeNode, box_node, inspect},
    traits::{PaintOpacity, PaintTransform},
};

use crate::measured_children::{draw_line, drawn};
use crate::paint_reach::{Shape, Stage, Strips, Window, far, strip_at};

/// A box that draws a rect at `rect`, wherever its own box is.
fn block(rect: Rect<f64>) -> TreeNode {
    drawn(move |ctx| {
        ctx.canvas()
            .draw_rect(rect, &Paint::fill(Color::rgb(0, 255, 0)));
    })
}

/// A child that owes nothing is left out by the reach learned of it, whatever the transform above it
/// has become since: shrunk, a device pixel is wide enough to share with the clip what the child
/// draws, and the clip still hides it, as in the first frame of the same tree (ADR-0539).
///
/// Fails against an edge as wide as a device pixel is under the transform: the child comes back.
#[test]
pub(crate) fn a_transform_that_shrinks_leaves_out_the_same_clean_child() {
    let mount = |scale: &Rc<Cell<f64>>| {
        let scale = Rc::clone(scale);
        let mut strips = Strips::default();
        // Its clip leaves what starts 6 units below the clip around it, which a device pixel
        // under a scale of a quarter is wide enough to share.
        let cut = drawn(|ctx| {
            let below = Rect::from_ltrb(0.0, 16.0, 100.0, 20.0);
            ctx.with_clip_rect(below, Clip::HardEdge, |ctx| {
                let tall = Rect::from_ltrb(0.0, 0.0, 40.0, 20.0);
                ctx.canvas()
                    .draw_rect(tall, &Paint::fill(Color::rgb(0, 255, 0)));
            });
        });
        let shrunk = drawn(move |ctx| {
            let matrix = Matrix4::scaling(scale.get(), scale.get(), 1.0);
            ctx.with_transform(PaintTransform::at_rest(matrix), |ctx| {
                let above = Rect::from_ltrb(0.0, 0.0, 100.0, 10.0);
                ctx.with_clip_rect(above, Clip::HardEdge, PaintContext::paint_children);
            });
        })
        .label("shrunk")
        .child(cut)
        .child(strips.next());
        Stage::of(
            box_node(Window::new()).label("window").child(shrunk),
            strips,
        )
    };
    let scale = Rc::new(Cell::new(1.0));
    let mut stage = mount(&scale);
    assert_eq!(stage.frame(), [strip_at(0, 0.0)]);
    scale.set(0.25);
    let shrunk = stage.labels.get("shrunk").expect("it is labelled");
    stage.owner.mark_needs_paint(shrunk);
    let shown = [Rect::from_ltrb(0.0, 0.0, 25.0, 5.0)];
    let before = stage.owner.counters();
    assert_eq!(stage.frame(), shown);
    let done = stage.owner.counters().since(before);
    assert_eq!(
        (done.nodes_painted, done.nodes_measured),
        (2, 0),
        "the window and the node that shrinks: the strip it shows is clean, and the other is left out by its reach"
    );
    assert_eq!(mount(&scale).frame(), shown, "as a first paint has it");
}

/// Between clips that share no point nothing shows, under a transform as beside one: a child
/// that draws under a transform there is left out by its measure and by the paint that takes
/// its place in the next frame.
///
/// Fails against a transform that opens the clips around it: the first frame leaves the child
/// out and the second holds it.
#[test]
pub(crate) fn between_clips_that_share_no_point_a_transform_shows_nothing() {
    let mut strips = Strips::default();
    let turned = drawn(|ctx| {
        let matrix = Matrix4::translation(5.0, 0.0, 0.0);
        ctx.with_transform(PaintTransform::at_rest(matrix), |ctx| ctx.paint_child(0));
    })
    .label("turned")
    .child(strips.next());
    let scaled = box_node(Mounted::new(RenderTransform::scale(0.5, 0.5)))
        .label("scaled")
        .child(strips.next());
    let between = drawn(|ctx| {
        let half = |left| Rect::from_ltrb(left, 0.0, left + 40.0, 50.0);
        ctx.with_clip_rect(half(0.0), Clip::HardEdge, |ctx| {
            ctx.with_clip_rect(half(60.0), Clip::HardEdge, PaintContext::paint_children);
        });
    })
    .child(turned)
    .child(scaled);
    let root = box_node(Window::new())
        .label("window")
        .child(strips.next())
        .child(between);
    let mut stage = Stage::of(root, strips);
    let first = inspect::layer_structure_with_depth(&stage.tree());
    assert_eq!(stage.drawn(), [strip_at(0, 0.0)]);
    for _ in 0..2 {
        for label in ["turned", "scaled"] {
            let id = stage.labels.get(label).expect("the child is labelled");
            stage.owner.mark_needs_paint(id);
        }
        let again = inspect::layer_structure_with_depth(&stage.tree());
        assert_eq!(again, first);
        assert_eq!(stage.drawn(), [strip_at(0, 0.0)]);
    }
}

/// A child in view that holds nothing but a layer of its own stays while the clips would show
/// what it holds, though it draws nothing: a boundary that draws nothing, slotted below a
/// transform.
///
/// Fails against a paint that keeps the child's reach, which is nothing: the next one leaves the
/// child out.
#[test]
pub(crate) fn a_child_that_holds_an_empty_boundary_below_a_transform_stays() {
    let mut strips = Strips::default();
    let empty = box_node(Mounted::new(RenderRepaintBoundary)).child(drawn(|_| {}));
    let holder = drawn(|ctx| {
        let matrix = Matrix4::translation(5.0, 0.0, 0.0);
        ctx.with_transform(PaintTransform::at_rest(matrix), |ctx| ctx.paint_child(0));
    })
    .child(empty);
    let root = box_node(Window::new())
        .label("window")
        .child(strips.next())
        .child(holder);
    let mut stage = Stage::of(root, strips);
    let first = inspect::layer_structure_with_depth(&stage.tree());
    let boundaries = first.iter().filter(|(_, kind)| *kind == "Offset").count();
    assert_eq!(boundaries, 1 + 1, "the root and the boundary: {first:?}");
    for _ in 0..2 {
        stage.owner.mark_needs_paint(stage.window);
        let again = inspect::layer_structure_with_depth(&stage.tree());
        assert_eq!(again, first);
    }
}

/// A child painted twice in a content and left out at the first of the two places is recorded
/// at the second as it is once a lookup leaves it out at the first: its chunks and effects are
/// told from the last frame's by where they stand among their painter's.
///
/// Fails against a paint that is taken out and leaves its count behind: the next frame records
/// every chunk of the child again.
#[test]
pub(crate) fn a_child_taken_out_at_one_place_leaves_no_count_behind() {
    let mut stage = Stage::mount(Window::shaped(Shape::LastTwice), |i, strip| {
        if i < 4 {
            return strip;
        }
        // It holds a repaint boundary, so no measure answers for it: it is painted to learn
        // its reach.
        drawn(|ctx| {
            draw_line(ctx, 0.0);
            ctx.with_opacity(PaintOpacity::new(0.5), |ctx| {
                ctx.paint_child(0);
            });
            draw_line(ctx, 19.0);
            ctx.paint_child(1);
        })
        .child(strip)
        .child(box_node(Mounted::new(RenderRepaintBoundary)).child(drawn(|_| {})))
    });
    let mut frame = || {
        let before = stage.owner.counters();
        let _ = stage.frame();
        let done = stage.owner.counters().since(before);
        stage.owner.mark_needs_paint(stage.window);
        (stage.entries(), done.layers_reused)
    };
    let (first, reused) = frame();
    assert_eq!(reused, 0);
    let chunks = first.iter().filter(|(_, _, effect)| !effect).count();
    assert_eq!(
        chunks,
        3 + 3,
        "three strips, and the child's lines and strip"
    );
    let (next, reused) = frame();
    assert_eq!(next, first);
    assert_eq!(reused, chunks as u64, "every chunk is the last frame's");
}

/// A boundary is as far as what shows of it: what its own clip hides, though it is painted or
/// measured there and lies around what shows, neither keeps the boundary near a clip above nor
/// tells one frame from another.
///
/// Fails against a boundary whose reach is that of all it holds: the box around the two parts
/// its clip hides and the one it shows is near the window, and nothing that shows is.
#[test]
pub(crate) fn a_boundary_reaches_as_far_as_what_shows_of_it() {
    // The window shows 0..50, and a boundary keeps its layer up to 250 px from there.
    for (top, placed) in [(150.0, false), (50.0, true)] {
        let mut strips = Strips::default();
        let cut = drawn(|ctx| {
            let shows = Rect::from_ltrb(0.0, 0.0, 100.0, 200.0);
            ctx.with_clip_rect(shows, Clip::HardEdge, PaintContext::paint_children);
        })
        .child(block(Rect::from_ltrb(-150.0, 0.0, -110.0, 10.0)))
        .child(block(Rect::from_ltrb(210.0, 0.0, 250.0, 10.0)))
        .child(block(Rect::from_ltrb(0.0, top, 40.0, top + 10.0)));
        let window = Window {
            pitch: 200.0,
            ..Window::new()
        };
        let root = box_node(window)
            .label("window")
            .child(strips.next())
            .child(box_node(Mounted::new(RenderRepaintBoundary)).child(cut));
        let mut stage = Stage::of(root, strips);
        let mut shown = vec![strip_at(0, 0.0)];
        if placed {
            shown.push(Rect::from_ltrb(0.0, 250.0, 40.0, 260.0));
        }
        for _ in 0..2 {
            assert_eq!(stage.frame(), shown, "it draws {top} px down");
            stage.owner.mark_needs_paint(stage.window);
        }
    }
}

thread_local! {
    /// The pipeline of the test that runs on this thread, for a value a scene holds to find:
    /// such a value is `Send`, and the pipeline is not.
    static PIPELINE: RefCell<Option<WeakPipelineCell>> = const { RefCell::new(None) };
}

/// Bytes a caller lends a scene, whose drop reaches the pipeline that drew them.
#[derive(Debug)]
struct Lent {
    /// How often one was dropped, and how often the pipeline was free then.
    drops: Arc<[AtomicUsize; 2]>,
}

impl AsRef<[u8]> for Lent {
    fn as_ref(&self) -> &[u8] {
        b""
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        self.drops[0].fetch_add(1, Ordering::Relaxed);
        let free = PIPELINE.with_borrow(|pipeline| {
            pipeline
                .as_ref()
                .and_then(WeakPipelineCell::upgrade)
                .is_some_and(|cell| cell.is_free())
        });
        self.drops[1].fetch_add(usize::from(free), Ordering::Relaxed);
    }
}

/// The paragraph a painter of "Ag" records.
fn shaped_paragraph() -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(TextSpan::new("Ag"))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, 200.0)
        .expect("the text lays out");
    flui_painting::testing::record(|canvas| text.paint(canvas, Offset::ZERO))
        .iter()
        .find_map(|command| match command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("a laid-out painter records its paragraph")
}

/// Annotates the row's box with a value of a caller's.
fn annotate(ctx: &mut PaintContext<'_, Variable>, drops: &Arc<[AtomicUsize; 2]>) {
    let value = AnnotationValue::new(Arc::new(Lent {
        drops: Arc::clone(drops),
    }));
    ctx.with_annotated_region(value, |_| {});
}

/// Draws a paragraph over font bytes of a caller's.
fn write(ctx: &mut PaintContext<'_, Variable>, drops: &Arc<[AtomicUsize; 2]>) {
    let bytes: FontBytes = Arc::new(Lent {
        drops: Arc::clone(drops),
    });
    let paragraph = Arc::new(paragraph_with_font_bytes(&shaped_paragraph(), &bytes));
    ctx.canvas()
        .draw_paragraph(&paragraph, Offset::ZERO, Color::BLACK);
}

/// A row that records a caller's values, over a strip and a strip in a repaint boundary.
struct Lending {
    name: &'static str,
    record: fn(&mut PaintContext<'_, Variable>, &Arc<[AtomicUsize; 2]>),
    /// How many values the first frame drops, and the one after a mark of `marked`.
    drops: [usize; 2],
    marked: &'static str,
    /// Whether the row is in the window, or far below it.
    in_view: bool,
    in_a_boundary: bool,
}

impl Lending {
    const OUT_OF_VIEW: Self = Self {
        name: "",
        record: |_, _| {},
        drops: [0; 2],
        marked: "row",
        in_view: false,
        in_a_boundary: false,
    };
}

/// The values of a caller that a row recorded and the scene does not keep drop once the frame is
/// applied and the pipeline free, whatever the walk that read them did: what a measure took of a
/// hidden row, what it left unread where it stopped, what a paint that was taken out again or
/// that panicked left, and what a row in view recorded again where the scene keeps what it had.
///
/// Fails against a walk that drops one itself: the destructor finds the pipeline borrowed, so
/// one that asks it anything panics, and one that panics fails the paint of a row nobody sees.
#[test]
pub(crate) fn what_a_row_recorded_for_no_scene_drops_with_the_pipeline_free() {
    let rows = [
        Lending {
            name: "annotations, the first read and the second not, then painted into the scene",
            record: |ctx, drops| {
                annotate(ctx, drops);
                ctx.paint_child(0);
                annotate(ctx, drops);
            },
            drops: [2, 2],
            ..Lending::OUT_OF_VIEW
        },
        Lending {
            name: "a paragraph that is only measured",
            record: write,
            drops: [1, 1],
            ..Lending::OUT_OF_VIEW
        },
        Lending {
            name: "a paragraph measured up to a boundary, then painted and taken out",
            record: |ctx, drops| {
                write(ctx, drops);
                ctx.paint_child(1);
            },
            drops: [2, 1],
            ..Lending::OUT_OF_VIEW
        },
        Lending {
            name: "a paragraph a measure did not come to, then the last thing painted",
            record: |ctx, drops| {
                ctx.paint_child(1);
                write(ctx, drops);
            },
            drops: [2, 1],
            ..Lending::OUT_OF_VIEW
        },
        Lending {
            name: "a paragraph of a boundary that is taken back",
            record: write,
            drops: [1, 1],
            in_a_boundary: true,
            ..Lending::OUT_OF_VIEW
        },
        Lending {
            name: "a paragraph drawn again by a row above a strip that changed",
            record: |ctx, drops| {
                write(ctx, drops);
                ctx.paint_child(0);
            },
            drops: [0, 1],
            marked: "strip0",
            in_view: true,
            ..Lending::OUT_OF_VIEW
        },
        Lending {
            name: "an annotation and a paragraph, then a panic: of a measure, then of a paint",
            record: |ctx, drops| {
                annotate(ctx, drops);
                write(ctx, drops);
                panic!("this row cannot paint");
            },
            drops: [2, 2],
            ..Lending::OUT_OF_VIEW
        },
    ];
    for row in rows {
        let name = row.name;
        let drops: Arc<[AtomicUsize; 2]> = Arc::default();
        let (record, counted) = (row.record, Arc::clone(&drops));
        let mut strips = Strips::default();
        let mut lending = drawn(move |ctx| record(ctx, &counted))
            .label("row")
            .child(strips.next())
            .child(box_node(Mounted::new(RenderRepaintBoundary)).child(strips.next()));
        if row.in_a_boundary {
            lending = box_node(Mounted::new(RenderRepaintBoundary)).child(lending);
        }
        let window = box_node(far()).label("window");
        let root = if row.in_view {
            window.child(lending).child(strips.next())
        } else {
            window.child(strips.next()).child(lending)
        };
        let Stage { owner, labels, .. } = Stage::of(root, strips);
        let cell = PipelineCell::new(owner);
        PIPELINE.set(Some(cell.downgrade()));
        let mut scene = SceneHost::new();
        let marked = labels.get(row.marked).expect("it is labelled");
        let window = labels.get("window").expect("it is labelled");
        for expected in row.drops {
            let before = [0, 1].map(|i| drops[i].load(Ordering::Relaxed));
            cell.with_mut(|owner| {
                owner.mark_needs_paint(marked);
                // Else what changed is painted alone, and not the row over it.
                owner.mark_needs_paint(window);
            });
            let (painted, _) = scene.drive_cell(&cell, |writer| cell.run_frame(writer));
            assert!(painted.expect("the frame succeeds"), "{name}");
            scene.shown();
            let since = [0, 1].map(|i| drops[i].load(Ordering::Relaxed) - before[i]);
            assert_eq!(
                since, [expected; 2],
                "{name}: the values dropped, and the ones dropped with the pipeline free"
            );
        }
    }
}
