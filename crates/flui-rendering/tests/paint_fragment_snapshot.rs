//! Headless paint-fragment snapshot tests — no GPU, no window.
//!
//! The sans-IO paint model makes the frame's output an inspectable
//! value: `run_paint` produces a `LayerTree` whose pictures are
//! `DisplayList`s with record-time bounds. These tests pin the
//! composition contract:
//!
//! 1. a picture holds one render object's output with origin-baked
//!    coordinates: the open run is sealed whenever the painting render
//!    object changes (ADR-0304 §2);
//! 2. inline draws keep their z-order across those pictures;
//! 3. a repaint-boundary child splits into its own `OffsetLayer`
//!    with coordinates rebased to zero;
//! 4. a clip render object produces a real clip layer bracketing the
//!    child's picture;
//! 5. children a parent paints first to last at their laid-out offsets
//!    share one splice marker in its fragment.
//!
//! Refs:
//!   * crates/flui-rendering/src/context/paint.rs (recording side)

use flui_foundation::Variable;
use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Rect, Size};
use flui_layer::{Layer, LayerTree};
use flui_objects::{RenderClipRect, RenderColoredBox, RenderPadding, RenderRepaintBoundary};
use flui_painting::{
    paint::{Clip, Paint},
    styling::Color,
};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, FragmentOp, FragmentRecorder, PaintContext},
    parent_data::BoxParentData,
    pipeline::PipelineOwner,
    testing::{SceneHost, inspect},
    traits::RenderBox,
};

use crate::common::BoxedRenderObject;

/// Runs layout → paint and returns the produced layer
/// tree.
fn paint_frame(mut owner: PipelineOwner) -> (LayerTree, flui_rendering::pipeline::PipelineOwner) {
    owner.layout_pass().run_layout().expect("layout succeeds");
    let mut scene = SceneHost::new();
    let (painted, tree) = scene.drive(&mut owner, |owner, writer| {
        owner.layout_pass().into_paint().run_paint(writer)
    });
    painted.expect("paint succeeds");
    let tree = tree.expect("run_paint must produce a layer tree");
    (tree, owner)
}

/// Collects `(depth, variant-name)` pairs in DFS order — the structural
/// snapshot. Delegates to the shared inspection surface.
fn structure(tree: &LayerTree) -> Vec<(usize, &'static str)> {
    inspect::layer_structure_with_depth(tree)
}

/// First picture's display list in DFS order.
fn first_picture(tree: &LayerTree) -> &flui_painting::DisplayList {
    fn find(tree: &LayerTree, id: flui_foundation::LayerId) -> Option<&flui_painting::DisplayList> {
        let node = tree.get(id)?;
        if let Layer::Picture(p) = node.layer() {
            return Some(p.picture());
        }
        node.children().iter().find_map(|&c| find(tree, c))
    }
    find(tree, tree.root()).expect("tree contains a picture layer")
}

// ============================================================================
// 1+2. A picture holds one render object's output, z-ordered, origin-baked
// ============================================================================

/// Variable-arity container: lays out children loose and positions
/// child `i` at `(i*50, 0)`. Paints a backdrop under its children and a
/// frame over them, so its own output comes before and after theirs.
#[derive(Debug)]
struct FramedRow;

impl flui_foundation::inspect::Inspect for FramedRow {
    fn kind(&self) -> &'static str {
        "FramedRow"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for FramedRow {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let constraints = *ctx.constraints();
            for i in 0..ctx.child_count() {
                let _ = ctx.layout_child(i, constraints)?;
                #[expect(clippy::cast_precision_loss, reason = "test fixture with i < 3")]
                ctx.position_child(i, Offset::new(i as f64 * 50.0, 0.0));
            }
            constraints.constrain(Size::new(150.0, 50.0))
        })
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let rect = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas()
            .draw_rect(rect, &Paint::fill(Color::rgb(0, 255, 0)));
        ctx.paint_children();
        ctx.canvas()
            .draw_rect(rect, &Paint::stroke(Color::BLACK, 1.0));
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        false
    }
}

/// Every picture under `tree`'s root, in paint order.
fn pictures(tree: &LayerTree) -> Vec<&flui_painting::DisplayList> {
    fn walk<'t>(
        tree: &'t LayerTree,
        id: flui_foundation::LayerId,
        out: &mut Vec<&'t flui_painting::DisplayList>,
    ) {
        let node = tree
            .get(id)
            .expect("every id in this walk came from the tree");
        if let Layer::Picture(picture) = node.layer() {
            out.push(picture.picture());
        }
        for &child in node.children() {
            walk(tree, child, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, tree.root(), &mut out);
    out
}

/// The open run is sealed whenever the painting render object changes
/// (ADR-0304 §2): a parent that paints before and after two inline
/// children yields four pictures, each holding one render object's
/// draws, in paint order and at the origins the layout committed.
#[test]
pub(crate) fn a_picture_run_holds_one_render_objects_output() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let row_id = owner.insert(Box::new(FramedRow) as BoxedRenderObject);
    owner
        .insert_child_render_object(row_id, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child 0");
    owner
        .insert_child_render_object(row_id, Box::new(RenderColoredBox::blue(40.0, 40.0)))
        .expect("child 1");

    owner.set_root_id(Some(row_id));
    owner.set_root_constraints(Some(BoxConstraints::new(0.0, 300.0, 0.0, 300.0)));

    let (tree, _owner) = paint_frame(owner);

    assert_eq!(
        structure(&tree),
        vec![
            (0, "Offset"),
            (1, "Picture"),
            (1, "Picture"),
            (1, "Picture"),
            (1, "Picture"),
        ],
        "the row's backdrop, each child and the row's frame are four pictures \
         under the root, not one merged run",
    );

    let rects = |picture: &flui_painting::DisplayList| -> Vec<Rect> {
        picture
            .iter()
            .filter_map(|command| match command.op {
                flui_painting::DrawOp::Rect { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect()
    };
    let pictures = pictures(&tree);
    let row = Rect::from_ltrb(0.0, 0.0, 150.0, 50.0);
    assert_eq!(
        pictures
            .iter()
            .map(|picture| rects(picture))
            .collect::<Vec<_>>(),
        vec![
            vec![row],
            vec![Rect::from_ltrb(0.0, 0.0, 40.0, 40.0)],
            vec![Rect::from_ltrb(0.0, 0.0, 40.0, 40.0)],
            vec![row],
        ],
        "one render object's rect per picture, in paint order",
    );
    assert_eq!(
        pictures
            .iter()
            .map(|picture| picture.bounds())
            .collect::<Vec<_>>(),
        vec![
            Some(row),
            Some(Rect::from_ltrb(0.0, 0.0, 40.0, 40.0)),
            Some(Rect::from_ltrb(50.0, 0.0, 90.0, 40.0)),
            // The frame's stroke reaches half its width past the rect.
            Some(Rect::from_ltrb(-0.5, -0.5, 150.5, 50.5)),
        ],
        "record-time bounds bake each child's committed offset: child 0 at \
         (0,0)-(40,40), child 1 at (50,0)-(90,40)",
    );
}

// ============================================================================
// 3. Repaint-boundary child splits into a rebased OffsetLayer
// ============================================================================

#[test]
pub(crate) fn repaint_boundary_child_splits_into_rebased_offset_layer() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let padding_id =
        owner.insert(Box::new(Mounted::new(RenderPadding::all(5.0))) as BoxedRenderObject);
    let boundary_id = owner
        .insert_child_render_object::<BoxProtocol>(
            padding_id,
            Box::new(Mounted::new(RenderRepaintBoundary)),
        )
        .expect("boundary insert");
    owner
        .insert_child_render_object(boundary_id, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("colored insert");

    owner.set_root_id(Some(padding_id));
    owner.set_root_constraints(Some(BoxConstraints::new(0.0, 200.0, 0.0, 200.0)));

    let (tree, _owner) = paint_frame(owner);

    assert_eq!(
        structure(&tree),
        vec![(0, "Offset"), (1, "Offset"), (2, "Picture")],
        "the boundary subtree must live under its own OffsetLayer",
    );

    // The boundary's OffsetLayer carries the accumulated offset (5,5);
    // the picture inside is REBASED to zero so an offset-only move can
    // later become a layer-property update instead of a repaint.
    let picture = first_picture(&tree);
    assert_eq!(
        picture.bounds(),
        Some(Rect::from_origin_size(Point::ZERO, Size::new(40.0, 40.0))),
        "boundary-subtree coordinates must be rebased to Offset::ZERO",
    );
}

// ============================================================================
// 4. Clip render object produces a real clip layer over the child
// ============================================================================

#[test]
pub(crate) fn clip_rect_object_brackets_child_in_clip_layer() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let clip_id = owner
        .insert(Box::new(Mounted::new(RenderClipRect::new(Clip::HardEdge))) as BoxedRenderObject);
    owner
        .insert_child_render_object(clip_id, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("colored insert");

    owner.set_root_id(Some(clip_id));
    owner.set_root_constraints(Some(BoxConstraints::new(0.0, 200.0, 0.0, 200.0)));

    let (tree, _owner) = paint_frame(owner);

    assert_eq!(
        structure(&tree),
        vec![(0, "Offset"), (1, "ClipRect"), (2, "Picture")],
        "RenderClipRect must produce a ClipRect LAYER covering the \
         child's picture — canvas clips are run-local and would never \
         reach the child",
    );
}

// ============================================================================
// 5. Box host paints a sliver subtree
// ============================================================================

// ============================================================================
// 6. Children painted in order share one splice marker
// ============================================================================

/// What a parent's fragment holds, one entry per operation: a run, a marker
/// for children painted at their laid-out offsets, or one for a child painted
/// somewhere else.
fn markers(paint: impl FnOnce(&mut PaintContext<'_, Variable>), children: usize) -> Vec<String> {
    let text = flui_rendering::TextContextHandle::standalone();
    let mut recorder = FragmentRecorder::new(Offset::ZERO, DevicePixelRatio::ONE);
    paint(&mut PaintContext::new(
        &mut recorder,
        text.source(),
        children,
        Size::new(100.0, 100.0),
    ));
    recorder
        .finish()
        .ops()
        .iter()
        .map(|op| match op {
            FragmentOp::Run(_) => "run".to_owned(),
            FragmentOp::Children(slots) => format!("children {slots:?}"),
            FragmentOp::ChildAt { index, .. } => format!("child {index} moved"),
            other => format!("{other:?}"),
        })
        .collect()
}

/// A parent that paints its children first to last records one marker for
/// them all, whatever their number: a column of 3 000 rows repainted for a
/// change beside it records one operation, not 3 000. A draw between two
/// children, a child painted elsewhere, out of order or twice starts a new
/// marker, so the children still paint in the order and at the place the
/// parent asked.
#[test]
pub(crate) fn children_painted_in_order_record_one_marker() {
    type Paints = fn(&mut PaintContext<'_, Variable>);
    let cases: [(&str, usize, Paints, &[&str]); 8] = [
        (
            "in order",
            3_000,
            |ctx| ctx.paint_children_in_order(),
            &["children 0..3000"],
        ),
        (
            "one by one",
            3,
            |ctx| (0..3).for_each(|index| ctx.paint_child(index)),
            &["children 0..3"],
        ),
        ("all", 5, |ctx| ctx.paint_children(), &["children 0..5"]),
        (
            "a draw between",
            2,
            |ctx| {
                ctx.paint_child(0);
                ctx.canvas().draw_rect(
                    Rect::from_origin_size(Point::ZERO, Size::new(5.0, 5.0)),
                    &Paint::fill(Color::RED),
                );
                ctx.paint_child(1);
            },
            &["children 0..1", "run", "children 1..2"],
        ),
        (
            "moved",
            3,
            |ctx| {
                ctx.paint_child(0);
                ctx.paint_child_at(1, Offset::new(4.0, 4.0));
                ctx.paint_child(2);
            },
            &["children 0..1", "child 1 moved", "children 2..3"],
        ),
        (
            "out of order",
            3,
            |ctx| {
                ctx.paint_child(1);
                ctx.paint_child(0);
                ctx.paint_child(2);
            },
            &["children 1..2", "children 0..1", "children 2..3"],
        ),
        (
            "twice",
            2,
            |ctx| {
                ctx.paint_child(0);
                ctx.paint_child(0);
                ctx.paint_child(1);
            },
            &["children 0..1", "children 0..2"],
        ),
        (
            "reversed",
            3,
            |ctx| ctx.paint_children_reverse(),
            &["children 2..3", "children 1..2", "children 0..1"],
        ),
    ];
    for (name, children, paint, expected) in cases {
        assert_eq!(markers(paint, children), expected, "{name}");
    }
}
