//! A repaint boundary that a pass leaves out, with the boundaries below it, leaves nothing of
//! itself: no node in the scene, no record that stops a later mark, and no change of what the
//! content around it recorded (ADR-0490 §6).
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{RenderConstrainedBox, RenderOpacity, RenderRepaintBoundary};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{SceneHost, TreeNode, box_node, inspect, update_render_object};

use crate::measured_children::drawn;
use crate::paint_reach::{STRIP_HEIGHT, Stage, Strips, Window, far, strip_at};

fn boundary(child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderRepaintBoundary)).child(child)
}

/// A box that paints each of its children `top` px down.
fn lowered(top: &Rc<Cell<f64>>) -> TreeNode {
    let top = Rc::clone(top);
    drawn(move |ctx| {
        for i in 0..ctx.child_count() {
            ctx.paint_child_at(i, Offset::new(0.0, top.get()));
        }
    })
}

fn labelled(stage: &Stage, label: &str) -> RenderId {
    stage.labels.get(label).expect("the node is labelled")
}

/// An opacity in view is patched in its layer beside a child that is taken out again, whatever
/// the boundaries below that child recorded of the effects in their own contents.
///
/// Fails against effect slots counted over the contents of a pass: taking the child out gives
/// back an index of the opacity in view, whose update then repaints the window.
#[test]
pub(crate) fn an_opacity_in_view_is_patched_beside_a_left_out_boundary() {
    let mut strips = Strips::default();
    let in_view = box_node(Mounted::new(RenderOpacity::new(0.5)))
        .label("opacity")
        .child(strips.next());
    let twice = drawn(|ctx| {
        ctx.paint_child(0);
        ctx.paint_child_at(0, Offset::new(0.0, STRIP_HEIGHT));
    })
    .child(box_node(Mounted::new(RenderOpacity::new(0.5))).child(strips.next()));
    // Around a boundary, so no measure answers for it: it is painted and taken out.
    let left_out = drawn(|ctx| ctx.paint_child(0)).child(boundary(twice));
    let window = box_node(far()).label("window");
    let mut stage = Stage::of(boundary(window.child(in_view).child(left_out)), strips);
    let first = stage.frame();
    assert_eq!(first.len(), 1, "the strip in view: {first:?}");

    let opacity = labelled(&stage, "opacity");
    let before = stage.owner.counters();
    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
        o.update(&mut RenderOpacity::new(0.25))
    });
    let tree = stage.tree();
    let painted = stage.owner.counters().since(before).nodes_painted;
    let alphas = inspect::opacity_alphas(&tree);
    assert_eq!(alphas.len(), 1);
    assert!((alphas[0] - 0.25).abs() < 0.01, "{alphas:?}");
    assert_eq!(painted, 0, "the update patches the layer alone");
}

/// What the pass that hides a boundary served it for first.
#[derive(Clone, Copy, Debug)]
enum Served {
    /// A paint, which moved what it slots.
    Painted,
    /// An update of a layer in it.
    Patched,
}

/// A boundary that is served alone and then hidden by the repaint of the content that slots it,
/// which a layer update that found no layer asked for in the same frame, leaves the scene with
/// the boundary it slots: a later change of that one shows.
///
/// Fails against a pass that takes what the hidden boundary's own content slots as slotted: the
/// inner boundary keeps its record and its node under no parent, and the mark stops at it.
#[test]
pub(crate) fn a_boundary_served_alone_and_then_hidden_takes_what_it_slots_along() {
    let mount = |served: Served, top: &Rc<Cell<f64>>| {
        let mut strips = Strips::default();
        let window = box_node(Window::new()).label("window").child(strips.next());
        let inner = boundary(strips.next());
        let window = window
            .child(match served {
                Served::Painted => boundary(lowered(top).label("changes").child(inner)),
                Served::Patched => lowered(top).child(boundary(
                    box_node(Mounted::new(RenderOpacity::new(0.5)))
                        .label("changes")
                        .child(inner),
                )),
            })
            .child(strips.next())
            .child(
                box_node(Mounted::new(RenderOpacity::new(0.5)))
                    .label("opacity")
                    .child(strips.next()),
            );
        Stage::of(boundary(window), strips)
    };
    for served in [Served::Painted, Served::Patched] {
        let top = Rc::new(Cell::new(0.0));
        let mut stage = mount(served, &top);
        assert_eq!(stage.frame().len(), 3, "{served:?}: the opacity is hidden");
        assert_eq!(stage.owner.boundary_record_count(), 3, "{served:?}");

        top.set(1000.0);
        let (changes, opacity) = (labelled(&stage, "changes"), labelled(&stage, "opacity"));
        match served {
            Served::Painted => stage.owner.mark_needs_paint(changes),
            // The box above the boundary is left unmarked: a mark of it would have the
            // boundary served by the window's repaint alone.
            Served::Patched => {
                update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, changes, |o| {
                    o.update(&mut RenderOpacity::new(0.25))
                });
            }
        }
        update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
            o.update(&mut RenderOpacity::new(0.25))
        });
        let left_out = stage.frame();
        assert_eq!(left_out.len(), 2, "{served:?}");
        assert_eq!(stage.owner.boundary_record_count(), 1, "{served:?}");
        let mut first = mount(served, &top);
        assert_eq!(left_out, first.frame(), "{served:?}");
        assert_eq!(stage.scene_nodes(), first.scene_nodes(), "{served:?}");

        // The strip of the inner boundary grows up to 20..40 of the window.
        for stage in [&mut stage, &mut first] {
            stage.set_rise(1, 1000.0);
        }
        let grown = stage.frame();
        assert_eq!(grown.len(), 3, "{served:?}: the strip is back: {grown:?}");
        assert_eq!(grown, first.frame(), "{served:?}");
    }
}

/// Where a boundary goes that leaves another one, which is then removed.
#[derive(Clone, Copy, Debug)]
enum Hidden {
    /// Under a box in view that places it far below the window.
    BelowTheClip,
    /// Under an opacity of nothing, which paints no child.
    Unpainted,
}

/// A boundary that moves out of another one in the frame that removes it, to a place that shows
/// nothing of it, leaves the scene with the one it left, and so does the boundary it slots.
///
/// Fails against a removal that retires the removed node alone: the scene holds the moved
/// boundary's node, under no parent, for as long as the boundary lives.
#[test]
pub(crate) fn a_boundary_moved_out_of_a_removed_one_to_where_it_is_hidden_leaves_the_scene() {
    for hidden in [Hidden::BelowTheClip, Hidden::Unpainted] {
        let top = Rc::new(Cell::new(1000.0));
        let mut strips = Strips::default();
        let moved = boundary(boundary(strips.next())).label("moved");
        let target = match hidden {
            Hidden::BelowTheClip => lowered(&top),
            Hidden::Unpainted => box_node(Mounted::new(RenderOpacity::new(0.0))),
        };
        let root = box_node(Window::new())
            .label("window")
            .child(boundary(moved).label("removed"))
            .child(target.label("target"))
            .child(strips.next());
        let mut stage = Stage::of(root, strips);
        assert_eq!(stage.frame().len(), 2, "{hidden:?}");
        assert_eq!(stage.owner.boundary_record_count(), 3, "{hidden:?}");
        let with_three = stage.scene_nodes();

        let [moved, removed, target] =
            ["moved", "removed", "target"].map(|label| labelled(&stage, label));
        stage.owner.set_render_children(target, &[moved]);
        stage.owner.remove_render_object(removed);
        assert_eq!(stage.frame().len(), 1, "{hidden:?}");
        assert_eq!(stage.owner.boundary_record_count(), 0, "{hidden:?}");
        assert_eq!(stage.scene_nodes(), with_three - 3, "{hidden:?}");

        match hidden {
            Hidden::BelowTheClip => {
                top.set(0.0);
                stage.owner.mark_needs_paint(target);
            }
            Hidden::Unpainted => {
                update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, target, |o| {
                    o.update(&mut RenderOpacity::new(1.0))
                });
            }
        }
        assert_eq!(stage.frame().len(), 2, "{hidden:?}: it shows again");
        assert_eq!(stage.owner.boundary_record_count(), 2, "{hidden:?}");
        assert_eq!(stage.scene_nodes(), with_three - 1, "{hidden:?}");
    }
}

/// A boundary removed after a pass that no longer slots what the one before it slotted there,
/// and before that pass is applied, is retired by the next frame alone: what it slotted has
/// left the scene already.
///
/// Fails against a removal that retires each boundary the removed one's last applied record
/// names: the scene refuses the patch, which names a node it no longer has.
#[test]
pub(crate) fn a_boundary_removed_between_a_pass_and_its_scene_retires_what_the_scene_holds() {
    let mut strips = Strips::default();
    let removed = boundary(
        drawn(|ctx| {
            for i in 0..ctx.child_count() {
                ctx.paint_child(i);
            }
        })
        .label("holder")
        .child(boundary(strips.next()).label("moved"))
        .child(strips.next()),
    );
    let root = box_node(Window::new())
        .label("window")
        .child(removed.label("removed"))
        .child(box_node(Mounted::new(RenderOpacity::new(0.0))).label("target"))
        .child(strips.next());
    let Stage {
        mut owner, labels, ..
    } = Stage::of(root, strips);
    let id = |label: &str| labels.get(label).expect("the node is labelled");
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("the first frame");
    let holds = |scene: &SceneHost, owner: &PipelineOwner| {
        (scene.version().len(), owner.boundary_record_count())
    };
    let (nodes, records) = holds(&scene, &owner);
    assert_eq!(records, 2);

    owner.set_render_children(id("target"), &[id("moved")]);
    let (painted, _) = scene.drive(&mut owner, |pipeline, writer| {
        let painted = pipeline.run_frame(writer);
        pipeline.remove_render_object(id("removed"));
        painted
    });
    painted.expect("the frame before the removal");
    assert_eq!(holds(&scene, &owner), (nodes - 1, 0));
    let before = owner.counters();
    scene.run_frame(&mut owner).expect("the frame after it");
    assert_eq!(holds(&scene, &owner), (nodes - 2, 0));
    let painted = owner.counters().since(before).nodes_painted;
    assert_eq!(
        painted, 2,
        "the window and its strip, not a scene from nothing"
    );
}

/// A boundary marked for paint in the frame that moves the boundary above it out of one the tree
/// loses is painted where the move put it, whether the frame's own content places it there or a
/// boundary's; and where the new place is out of view, once it comes into view.
///
/// Fails against a pass that takes the removed boundary for the end of the way to the marked one:
/// the moved boundary is slotted as it was, and the mark below it is dropped.
#[test]
pub(crate) fn a_boundary_marked_below_one_that_moves_is_painted_where_it_lands() {
    for (in_view, in_a_boundary) in [(true, false), (true, true), (false, false), (false, true)] {
        let case = format!("in view: {in_view}, in a boundary: {in_a_boundary}");
        let top = Rc::new(Cell::new(if in_view { 0.0 } else { 1000.0 }));
        let mut strips = Strips::default();
        let moved = boundary(boundary(strips.next())).label("moved");
        let removed = boundary(moved).label("removed");
        let content = drawn(|ctx| {
            for i in 0..ctx.child_count() {
                ctx.paint_child(i);
            }
        })
        .child(removed)
        .child(lowered(&top).label("target"));
        let content = if in_a_boundary {
            boundary(content)
        } else {
            content
        };
        let root = box_node(Window::new()).label("window").child(content);
        let mut stage = Stage::of(root, strips);
        assert_eq!(stage.frame(), [strip_at(0, 0.0)], "{case}");

        let [moved, removed, target] =
            ["moved", "removed", "target"].map(|label| labelled(&stage, label));
        stage.owner.set_render_children(target, &[moved]);
        stage.owner.remove_render_object(removed);
        stage.set_rise(0, 5.0);
        let landed = stage.frame();
        if !in_view {
            assert_eq!(landed, [], "{case}");
            top.set(0.0);
            stage.owner.mark_needs_paint(target);
            let _ = stage.frame();
        }
        let risen = Rect::from_ltrb(0.0, -5.0, 100.0, STRIP_HEIGHT);
        assert_eq!(stage.drawn(), [risen], "{case}");
    }
}

/// Three boundaries trade places in one frame: the middle one goes to where nothing is painted,
/// and the one that held it goes below a child of it. None of them stands in the scene then, and
/// each shows what it draws now once the place is painted.
///
/// Hangs against a pass that reads where the middle one stood in the frame before: the outer one
/// is placed below its grandchild, whose parent is still said to stand below the outer one.
#[test]
pub(crate) fn boundaries_that_trade_places_out_of_view_stand_nowhere() {
    let list = || {
        drawn(|ctx| {
            for i in 0..ctx.child_count() {
                ctx.paint_child(i);
            }
        })
    };
    let mut strips = Strips::default();
    // As large whatever it holds, so nothing above it is laid out for what changes in it.
    let fixed = BoxConstraints::tight(Size::new(100.0, STRIP_HEIGHT));
    let inner = box_node(Mounted::new(RenderConstrainedBox::new(fixed)))
        .child(boundary(list().label("in inner").child(strips.next())));
    // Deeper than `inner`, so it is served after it.
    let marked = boundary(list().child(list().child(strips.next())));
    let middle = boundary(list().child(inner).child(list().child(marked))).label("middle");
    let moved = list().label("moved").child(middle);
    let outer = boundary(list().label("in outer").child(moved)).label("outer");
    let away = box_node(Mounted::new(RenderOpacity::new(0.0)))
        .label("away")
        .child(list().label("in away"));
    let content = list().label("content").child(outer).child(away);
    let mut stage = Stage::of(
        box_node(Window::new()).label("window").child(content),
        strips,
    );
    assert_eq!(stage.frame(), [strip_at(0, 0.0), strip_at(0, 0.0)]);

    let [outer, moved, away] = ["outer", "moved", "away"].map(|label| labelled(&stage, label));
    let [in_outer, in_inner, in_away, content] =
        ["in outer", "in inner", "in away", "content"].map(|label| labelled(&stage, label));
    let inner_strip = stage.strips[0];
    stage.owner.set_render_children(in_outer, &[]);
    stage.owner.set_render_children(in_away, &[moved]);
    stage
        .owner
        .set_render_children(in_inner, &[inner_strip, outer]);
    stage.owner.set_render_children(content, &[away]);
    stage.set_rise(1, 5.0);
    assert_eq!(stage.frame(), []);
    assert_eq!(stage.owner.boundary_record_count(), 0);

    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, away, |o| {
        o.update(&mut RenderOpacity::new(1.0))
    });
    let risen = Rect::from_ltrb(0.0, -5.0, 100.0, STRIP_HEIGHT);
    assert_eq!(stage.frame(), [strip_at(0, 0.0), risen]);
}

/// A boundary marked where the tree was deep, and one marked below it once both came up, are
/// painted in the order of where they stand now.
///
/// Fails against a queue that keeps the depth of the mark: the inner boundary is served before
/// the one that slots what is above it, taken for one nothing places, and its mark is dropped.
#[test]
pub(crate) fn a_boundary_marked_before_it_came_up_is_painted_before_those_below_it() {
    let list = || {
        drawn(|ctx| {
            for i in 0..ctx.child_count() {
                ctx.paint_child(i);
            }
        })
    };
    let mut strips = Strips::default();
    let marked_deep = boundary(
        list()
            .child(strips.next())
            .child(boundary(boundary(strips.next()))),
    );
    let mut deep = list()
        .label("holder")
        .child(boundary(marked_deep).label("moved"));
    for _ in 0..8 {
        deep = list().child(deep);
    }
    let content = list().child(deep).child(list().label("target"));
    let mut stage = Stage::of(
        box_node(Window::new()).label("window").child(content),
        strips,
    );
    assert_eq!(stage.frame(), [strip_at(0, 0.0), strip_at(0, 0.0)]);

    let [holder, moved, target] =
        ["holder", "moved", "target"].map(|label| labelled(&stage, label));
    stage.set_rise(0, 3.0);
    stage.owner.set_render_children(holder, &[]);
    stage.owner.set_render_children(target, &[moved]);
    stage.set_rise(1, 5.0);
    let risen = |rise: f64| Rect::from_ltrb(0.0, -rise, 100.0, STRIP_HEIGHT);
    assert_eq!(stage.frame(), [risen(3.0), risen(5.0)]);
}
