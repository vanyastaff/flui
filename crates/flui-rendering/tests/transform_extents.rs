//! The box a transform with a camera states of what it holds, which says how large the raster side
//! draws it (ADR-0437 §2): that of the one child it stands over, and none where it holds more.

use flui_foundation::Variable;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_layer::{Layer, StaysWithin};
use flui_objects::{RenderColoredBox, RenderRepaintBoundary, RenderTransform};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    testing::{FrameRun, Probe, RenderTester, TreeNode, box_node, update_render_object},
    traits::{PaintOpacity, PaintTransform, RenderBox},
};

const SCREEN: Size = Size::new(200.0, 150.0);

fn tilted(angle: f64) -> Matrix4 {
    Matrix4::camera_at(600.0) * Matrix4::rotation_y(angle)
}

/// Lays its children out where they are 10 px apart, and paints them by `paint` under a camera.
#[derive(Debug)]
struct Tilting {
    paint: fn(&mut PaintContext<'_, Variable>),
}

impl flui_foundation::inspect::Inspect for Tilting {
    fn kind(&self) -> &'static str {
        "Tilting"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Tilting {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        for index in 0..ctx.child_count() {
            let _ = ctx.layout_child(index, BoxConstraints::loose(SCREEN))?;
            #[expect(clippy::cast_precision_loss, reason = "a fixture of a few children")]
            ctx.position_child(index, Offset::new(10.0 * index as f64, 5.0));
        }
        Ok(ctx.constrain(SCREEN))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        ctx.with_transform(PaintTransform::at_rest(tilted(0.4)), self.paint);
    }
}

fn frame(node: TreeNode) -> FrameRun {
    RenderTester::mount(node)
        .with_constraints(BoxConstraints::loose(SCREEN))
        .run_frame()
}

/// The boxes the layers with a camera state, in the order the frame holds them.
fn extents(run: &FrameRun) -> Vec<Option<Rect>> {
    let tree = run.layer_tree().expect("a painted frame");
    let tilted = tree.iter().filter_map(|(_, node)| match node.layer() {
        Layer::Transform(layer) if layer.transform().has_perspective_row() => Some(layer.extent()),
        _ => None,
    });
    tilted.collect()
}

/// Red-check: answer the first child of the scope whatever follows it.
/// ```diff
/// src/pipeline/owner/paint/composer.rs
/// -        (slots.len() == 1 && closes).then_some((slots.start, offset))
/// +        (slots.len() == 1 || closes).then_some((slots.start, offset))
/// ```
///
/// Red-check: look past no opacity.
/// ```diff
/// src/pipeline/owner/paint/composer.rs
/// -        let groups = inside.iter().take_while(is_group).count();
/// +        let groups = inside.iter().take_while(is_group).count().min(0);
/// ```
#[test]
fn a_painters_transform_states_the_box_of_its_one_child() {
    let red = Rect::from_xywh(0.0, 5.0, 40.0, 20.0);
    type Case = (
        &'static str,
        fn(&mut PaintContext<'_, Variable>),
        Option<Rect>,
    );
    let cases: [Case; 7] = [
        ("where it is laid out", |ctx| ctx.paint_child(0), Some(red)),
        (
            "in a space of its own",
            |ctx| ctx.paint_child_in_own_space(0, StaysWithin::ALWAYS),
            Some(red),
        ),
        (
            "where it is painted",
            |ctx| ctx.paint_child_at(1, Offset::new(3.0, 4.0)),
            Some(Rect::from_xywh(3.0, 4.0, 60.0, 30.0)),
        ),
        (
            "in a group of an opacity",
            |ctx| ctx.with_opacity(PaintOpacity::new(0.5), |ctx| ctx.paint_child(0)),
            Some(red),
        ),
        (
            "two children",
            |ctx| {
                ctx.paint_child(0);
                ctx.paint_child(1);
            },
            None,
        ),
        (
            "a child and ink of the painter",
            |ctx| {
                ctx.paint_child(0);
                let all = Rect::from_xywh(0.0, 0.0, 200.0, 150.0);
                ctx.canvas().draw_rect(all, &Paint::fill(Color::BLUE));
            },
            None,
        ),
        (
            "a child in a group and one beside it",
            |ctx| {
                ctx.with_opacity(PaintOpacity::new(0.5), |ctx| ctx.paint_child(0));
                ctx.paint_child(1);
            },
            None,
        ),
    ];
    for (name, paint, expected) in cases {
        let run = frame(
            box_node(Tilting { paint })
                .child(box_node(RenderColoredBox::red(40.0, 20.0)))
                .child(box_node(RenderColoredBox::green(60.0, 30.0))),
        );
        assert_eq!(extents(&run), [expected], "{name}");
    }
}

/// A turn of a node that a frame patches into the content without a paint states its box again.
///
/// Red-check: patch the effects without the node's size.
/// ```diff
/// src/pipeline/owner/paint/layer_updates.rs
/// -                    own_effect_layers(effects, slots.origin, node.laid_out_size(), &mut fresh);
/// +                    own_effect_layers(effects, slots.origin, None, &mut fresh);
/// ```
#[test]
fn a_patched_turn_states_the_box_again() {
    let turned = RenderTransform::new(tilted(0.4));
    let node = box_node(Mounted::new(turned)).label("turned");
    let mut run = frame(
        box_node(Mounted::new(RenderRepaintBoundary))
            .child(node.child(box_node(RenderColoredBox::red(40.0, 20.0)))),
    );
    let own = Some(Rect::from_xywh(0.0, 0.0, 40.0, 20.0));
    assert_eq!(extents(&run), [own]);
    let id = run.id("turned");
    let mut asked = RenderUpdateImpact::NONE;
    update_render_object::<Mounted<RenderTransform>>(run.owner_mut(), id, |shown| {
        asked = shown.update(&mut RenderTransform::new(tilted(0.6)));
        asked
    });
    run.pump();
    assert_eq!(
        asked,
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    );
    assert_eq!(extents(&run), [own]);
}
