//! `CustomMultiChildLayout` mounted in a window over `RenderCustomMultiChildLayoutBox`, with
//! `LayoutId` parent-data delivery.

use std::any::Any;

use crate::common::boxes_under_fixture;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::RenderCustomMultiChildLayoutBox;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::{MultiChildLayoutContext, MultiChildLayoutDelegate};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_widgets::{CustomMultiChildLayout, LayoutId, SizedBox};

#[derive(Debug)]
struct TwoSlotDelegate {
    size: Size,
}

impl MultiChildLayoutDelegate for TwoSlotDelegate {
    fn size(&self, _constraints: BoxConstraints) -> Size {
        self.size
    }

    fn perform_layout(
        &self,
        context: &mut dyn MultiChildLayoutContext,
        parent_size: Size,
    ) -> flui_rendering::RenderResult<()> {
        if context.has_child("header") {
            context.layout_child(
                "header",
                BoxConstraints::tight(Size::new(parent_size.width, 20.0)),
            )?;
            context.position_child("header", Offset::ZERO);
        }
        if context.has_child("body") {
            context.layout_child("body", BoxConstraints::tight(Size::new(70.0, 30.0)))?;
            context.position_child("body", Offset::new(10.0, 25.0));
        }
        Ok(())
    }

    fn should_relayout(&self, old_delegate: &dyn MultiChildLayoutDelegate) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| self.size != old.size)
    }
}

fn two_slot_delegate() -> TwoSlotDelegate {
    TwoSlotDelegate {
        size: Size::new(120.0, 90.0),
    }
}

#[test]
pub(crate) fn custom_multi_child_layout_mounts_render_object_and_positions_layout_id_children() {
    let space = Size::new(200.0, 200.0);
    let mut t = Tester::mount(Constrain::loose(space).child(CustomMultiChildLayout::new(
        two_slot_delegate(),
        (
            LayoutId::new("header", SizedBox::new(10.0, 10.0)),
            LayoutId::new("body", SizedBox::new(10.0, 10.0)),
        ),
    )));
    // The fixture alone forms what the window holds besides the view: the view forms the
    // layout box and its two children, and a `LayoutId` forms no render object.
    let mut fixture = Tester::mount(Constrain::loose(space));
    let fixture_objects = fixture.frame().render_object_count();
    fixture.finish();
    assert_eq!(t.frame().render_object_count() - fixture_objects, 3);

    let layout = t
        .frame()
        .only::<RenderCustomMultiChildLayoutBox>()
        .expect("one layout box");
    assert_eq!(layout.size, Some(Size::new(120.0, 90.0)));
    let children: Vec<(Option<Size>, Offset)> = boxes_under_fixture(&mut t)
        .into_iter()
        .map(|child| (child.size, child.offset))
        .collect();
    assert_eq!(
        children,
        [
            (Some(Size::new(120.0, 20.0)), Offset::new(0.0, 0.0)),
            (Some(Size::new(70.0, 30.0)), Offset::new(10.0, 25.0)),
        ],
        "the header, then the body"
    );
    t.finish();
}
