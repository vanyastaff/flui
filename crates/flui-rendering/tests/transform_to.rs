//! ADR-0021: `PipelineOwner::{transform_to, local_to_global, global_to_local}`.
//!
//! The render objects here are local fixtures: `flui-rendering` cannot depend on
//! `flui-objects`, where the real transforming objects live. Those get their own
//! coverage in `flui-objects/tests/render_object_harness.rs`.

#![cfg(feature = "testing")]

use flui_foundation::geometry::{Offset, Point, Size};
use flui_foundation::{Leaf, Single};
use flui_rendering::testing::{Probe, RenderTester, box_node};
use flui_rendering::{
    BoxLayoutContext, PaintContext, constraints::BoxConstraints, parent_data::BoxParentData,
    traits::RenderBox,
};

/// A leaf of fixed size.
#[derive(Debug, Default)]
struct FixedBox;
impl flui_foundation::inspect::Inspect for FixedBox {
    fn kind(&self) -> &'static str {
        "FixedBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}
impl RenderBox for FixedBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;
    fn perform_layout(
        &mut self,
        _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Size::new(20.0, 20.0))
    }
    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
}

/// A single-child box that positions its child at a fixed offset — the plain
/// case, where `apply_paint_transform`'s default (translate by the child's
/// committed offset) is the whole story.
#[derive(Debug)]
struct OffsetBox(Offset);
impl flui_foundation::inspect::Inspect for OffsetBox {
    fn kind(&self) -> &'static str {
        "OffsetBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}
impl RenderBox for OffsetBox {
    type Arity = Single;
    type ParentData = BoxParentData;
    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let constraints = *ctx.constraints();
            ctx.layout_child(0, constraints.loosen())?;
            ctx.position_child(0, self.0);
            constraints.biggest()
        })
    }
    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }
}

fn tight(w: f64, h: f64) -> BoxConstraints {
    BoxConstraints::tight(Size::new(w, h))
}

fn point(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn assert_point_eq(actual: Point, expected: Point) {
    assert!(
        (actual.x - expected.x).abs() < 1e-4 && (actual.y - expected.y).abs() < 1e-4,
        "expected {expected:?}, got {actual:?}"
    );
}

/// A box's paint transform translates by the child's committed offset, and
/// `transform_to` composes one step per level. Two nested offsets must add.
#[test]
pub(crate) fn transform_to_accumulates_offsets_through_a_plain_chain() {
    let run = RenderTester::mount(
        box_node(OffsetBox(Offset::new(10.0, 5.0)))
            .label("outer")
            .child(
                box_node(OffsetBox(Offset::new(3.0, 7.0)))
                    .label("inner")
                    .child(box_node(FixedBox).label("leaf")),
            ),
    )
    .with_constraints(tight(200.0, 200.0))
    .run_layout();

    let owner = run.owner();
    let (outer, leaf) = (run.id("outer"), run.id("leaf"));

    let transform = owner
        .transform_to(leaf, outer)
        .expect("leaf is a descendant of outer");

    // The leaf's local origin sits at (10+3, 5+7) in `outer`'s space.
    let (x, y) = transform.transform_point(0.0, 0.0);
    assert_point_eq(Point::new(x, y), point(13.0, 12.0));

    // And a point inside the leaf shifts by the same amount.
    let (x, y) = transform.transform_point(2.0, 1.0);
    assert_point_eq(Point::new(x, y), point(15.0, 13.0));
}
