//! Rows of `RenderBlendGroup` and `RenderMask` (ADR-0447 §3, §4): the group each states, what a change
//! of it paints, and which child is laid out, hit and published where.

use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_layer::{GroupComposite, Layer};
use flui_objects::{
    RenderBlendGroup, RenderColoredBox, RenderFlex, RenderFlow, RenderMask, RenderRepaintBoundary,
    RenderSemanticsAnnotations, RenderTransform,
};
use flui_painting::paint::{BlendMode, Clip};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, TreeNode, box_node, update_render_object,
};
use flui_rendering::traits::PaintOpacity;

use super::{StepFlowDelegate, annotated, announced_labels, labelled};

fn child() -> TreeNode {
    box_node(RenderColoredBox::red(40.0, 30.0)).label("child")
}

/// `node`, inside a boundary under a row.
fn mounted(node: TreeNode) -> FrameRun {
    let boundary = box_node(Mounted::new(RenderRepaintBoundary)).child(node);
    RenderTester::mount(box_node(Mounted::new(RenderFlex::row())).child(boundary))
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .with_semantics_enabled()
        .run_frame()
}

/// The clips and the composites of the groups of the last frame, in paint order.
fn effects(run: &FrameRun) -> (Vec<(Rect<f64>, Clip)>, Vec<GroupComposite>) {
    let tree = run.layer_tree().expect("a painted frame");
    let (mut clips, mut groups) = (Vec::new(), Vec::new());
    for (_, node) in tree.iter() {
        match node.layer() {
            Layer::ClipRect(clip) => clips.push((clip.clip_rect(), clip.clip_behavior())),
            Layer::Opacity(group) => groups.push(group.composite()),
            _ => {}
        }
    }
    (clips, groups)
}

fn isolated(alpha: f64, mode: BlendMode) -> GroupComposite {
    GroupComposite::new(alpha, mode).isolated()
}

/// The labels published to assistive technology.
fn published(run: &FrameRun) -> Vec<String> {
    announced_labels(run)
}

/// `node` published under `label`.
fn named(label: &'static str, node: TreeNode) -> TreeNode {
    annotated(RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true))
        .child(node)
}

/// The mode and the alpha a rebuild of the widget configures.
type Step = (BlendMode, f64);

/// The group is stated at the identity too, so a step between two values that show it, under modes that
/// keep to its content, is one layer and no paint of the child.
pub(super) fn harness_blend_group_changes_its_composite_without_a_paint_of_the_child() {
    let group = box_node(Mounted::new(RenderBlendGroup::new(BlendMode::SrcOver))).label("group");
    let mut run = mounted(group.child(child()));
    assert_eq!(effects(&run).1, [isolated(1.0, BlendMode::SrcOver)]);

    let steps: [(&str, Step, GroupComposite); 4] = [
        (
            "another mode",
            (BlendMode::Multiply, 1.0),
            isolated(1.0, BlendMode::Multiply),
        ),
        (
            "an alpha",
            (BlendMode::Multiply, 0.5),
            isolated(0.5, BlendMode::Multiply),
        ),
        (
            "both",
            (BlendMode::Screen, 0.25),
            isolated(0.25, BlendMode::Screen),
        ),
        (
            "the identity again",
            (BlendMode::SrcOver, 1.0),
            isolated(1.0, BlendMode::SrcOver),
        ),
    ];
    for (what, step, composite) in steps {
        let (asked, painted) = updated(&mut run, step);
        assert_eq!(asked, RenderUpdateImpact::COMPOSITED_LAYER_UPDATE, "{what}");
        assert_eq!(painted, 0, "{what} paints no node");
        assert_eq!(effects(&run).1, [composite], "{what}");
    }
    let same = updated(&mut run, (BlendMode::SrcOver, 1.0));
    assert_eq!(same, (RenderUpdateImpact::NONE, 0));
}

/// Updates the group as a rebuild of its widget does and runs a frame: what it asked for and how many
/// nodes the frame painted.
fn updated(run: &mut FrameRun, (blend_mode, opacity): Step) -> (RenderUpdateImpact, u64) {
    let id = run.id("group");
    let mut next = RenderBlendGroup::new(blend_mode).with_opacity(opacity);
    let mut asked = RenderUpdateImpact::NONE;
    update_render_object::<Mounted<RenderBlendGroup>>(run.owner_mut(), id, |group| {
        asked = group.update(&mut next);
        asked
    });
    let before = run.owner().counters().nodes_painted;
    run.pump();
    (asked, run.owner().counters().nodes_painted - before)
}

/// At alpha 0 the group is not painted or published and is still hit, unless its mode changes the page
/// where it is transparent: then it is composited like any other.
pub(super) fn harness_blend_group_at_alpha_zero_is_hidden_unless_its_mode_reads_it() {
    let group = box_node(Mounted::new(RenderBlendGroup::new(BlendMode::Multiply))).label("group");
    let mut run = mounted(group.child(named("inside", child())));
    assert_eq!(published(&run), ["inside"]);

    let (asked, _) = updated(&mut run, (BlendMode::Multiply, 0.0));
    assert_eq!(
        asked,
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    );
    assert_eq!(effects(&run).1, []);
    assert_eq!(published(&run), [""; 0]);
    let child = run.id("child");
    assert!(
        run.hit(20.0, 15.0).contains(&child),
        "a hidden child is hit"
    );

    let (asked, _) = updated(&mut run, (BlendMode::Screen, 0.0));
    assert_eq!(asked, RenderUpdateImpact::NONE, "hidden in both modes");

    let (asked, _) = updated(&mut run, (BlendMode::DstIn, 0.0));
    assert_eq!(
        asked,
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    );
    assert_eq!(effects(&run).1, [isolated(0.0, BlendMode::DstIn)]);
}

/// With no child there is nothing to composite: a mode that erases would take the window.
pub(super) fn harness_blend_group_with_no_child_pushes_no_layer() {
    let run = mounted(box_node(Mounted::new(RenderBlendGroup::new(
        BlendMode::Clear,
    ))));
    assert!(run.layer_tree().is_none() || effects(&run).1.is_empty());
}

fn mask() -> TreeNode {
    box_node(Mounted::new(RenderMask)).label("mask")
}

/// Over nothing there is no group and no clip either.
pub(super) fn harness_mask_with_no_child_pushes_no_layer() {
    let run = mounted(mask());
    if run.layer_tree().is_some() {
        assert_eq!(effects(&run), (vec![], vec![]));
    }
}

/// The clip, the isolated group and the mask's group stand in that order, the clip at the box.
pub(super) fn harness_mask_opens_a_clip_and_two_groups() {
    let shape = box_node(RenderColoredBox::blue(10.0, 10.0)).label("shape");
    let run = mounted(
        box_node(Mounted::new(RenderMask))
            .child(child())
            .child(shape),
    );
    assert_eq!(
        effects(&run),
        (
            vec![(Rect::from_ltrb(0.0, 0.0, 40.0, 30.0), Clip::HardEdge)],
            vec![
                isolated(1.0, BlendMode::SrcOver),
                GroupComposite::new(1.0, BlendMode::DstIn)
            ]
        )
    );
}

/// The first child is the one shown and the second the one that shows it. What the first paints past the
/// box is cut, and reported so.
pub(super) fn harness_mask_shows_its_first_child_inside_its_box() {
    let moved = box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
        30.0, 0.0, 0.0,
    ))))
    .child(child());
    let shape = box_node(RenderColoredBox::blue(40.0, 30.0)).label("shape");
    let run = mounted(mask().child(moved).child(shape));
    let presented = run.owner().presented_nodes(flui_layer::TrackTime::REST);
    let shown = |label: &str| {
        let id = run.id(label);
        let node = presented
            .iter()
            .find(|node| node.id == id)
            .expect("both children are drawn");
        (node.opacity, node.visible)
    };
    let (content, visible) = shown("child");
    assert_eq!(content, 1.0, "the first child is shown");
    assert_eq!(
        visible,
        Some(Rect::from_ltrb(30.0, 0.0, 40.0, 30.0)),
        "what lies past the box is cut"
    );
    assert_eq!(
        shown("shape").0,
        0.0,
        "the second shows no colour of its own"
    );
}

/// The mask takes the content's size whatever it asks for, and the object is the content's: its size
/// and its place.
pub(super) fn harness_mask_lays_its_mask_out_at_the_size_of_its_content() {
    for shape in [
        RenderColoredBox::blue(10.0, 10.0),
        RenderColoredBox::blue(90.0, 90.0),
    ] {
        let run = mounted(mask().child(child()).child(box_node(shape).label("shape")));
        for node in ["mask", "shape", "child"] {
            let id = run.id(node);
            assert_eq!(run.box_geometry(id), Size::new(40.0, 30.0), "{node}");
            assert_eq!(run.offset(id), Offset::ZERO, "{node}");
        }
    }
}

/// A mask hides pixels and not hits: the content is hit where it lies, outside the shape too, and
/// nothing past the box.
pub(super) fn harness_a_masked_subtree_is_hit_where_its_content_is() {
    let run = mounted(
        mask()
            .child(child())
            .child(box_node(Mounted::new(RenderRepaintBoundary))),
    );
    let content = run.id("child");
    for ((x, y), hit) in [
        ((1.0, 1.0), true),
        ((39.0, 29.0), true),
        ((41.0, 29.0), false),
        ((39.0, 31.0), false),
    ] {
        assert_eq!(run.hit(x, y).contains(&content), hit, "{x}, {y}");
    }
}

/// The mask is painted alone: it takes no hit and assistive technology does not read it.
pub(super) fn harness_a_mask_child_is_not_hit_or_published() {
    let shape = named(
        "the shape",
        box_node(RenderColoredBox::blue(40.0, 30.0)).label("shape"),
    );
    let run = mounted(mask().child(named("the content", child())).child(shape));
    assert_eq!(published(&run), ["the content"]);
    assert!(run.layer_tree().is_some_and(|_| effects(&run).1.len() == 2));
    let shape = run.id("shape");
    assert!(!run.hit(20.0, 15.0).contains(&shape));
}

/// A flow leaves out a child whose group changes nothing at alpha 0, and draws one that erases there.
pub(super) fn harness_a_flow_child_at_alpha_zero_is_drawn_under_a_mode_that_reads_it() {
    for (mode, groups) in [
        (BlendMode::Multiply, vec![]),
        (
            BlendMode::DstIn,
            vec![GroupComposite::new(0.0, BlendMode::DstIn)],
        ),
    ] {
        let flow = RenderFlow::new(Rc::new(StepFlowDelegate {
            step: 0.0,
            opacity: PaintOpacity::new(0.0).with_blend(mode),
        }));
        let run = RenderTester::mount(box_node(flow).child(child()))
            .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
            .run_frame();
        let drawn = if run.layer_tree().is_some() {
            effects(&run).1
        } else {
            Vec::new()
        };
        assert_eq!(drawn, groups, "{mode:?}");
        let id = run.id("child");
        assert_eq!(
            run.hit(5.0, 5.0).contains(&id),
            !groups.is_empty(),
            "{mode:?}"
        );
    }
}
