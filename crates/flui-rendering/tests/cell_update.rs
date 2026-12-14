//! `PipelineCell::update_render_object` lends a render object only when it is
//! of the update's type and in its slot.

use std::cell::Cell;

use flui_objects::{RenderSizedBox, RenderSliverToBoxAdapter};
use flui_rendering::{
    RenderUpdateImpact, TextContextHandle,
    pipeline::{PipelineCell, PipelineOwner},
    protocol::{BoxProtocol, SliverProtocol},
    traits::RenderObject,
};

#[test]
fn an_update_lends_only_a_render_object_of_its_type_that_is_in_its_slot() {
    let pipeline = PipelineCell::new(PipelineOwner::new(TextContextHandle::standalone()));
    let (sized, sliver) = pipeline.with_mut(|owner| {
        let sized =
            owner
                .insert(Box::new(RenderSizedBox::fixed(10.0, 20.0))
                    as Box<dyn RenderObject<BoxProtocol>>);
        let sliver = owner
            .insert(Box::new(RenderSliverToBoxAdapter) as Box<dyn RenderObject<SliverProtocol>>);
        (sized, sliver)
    });
    let lent = Cell::new(0);
    let lend = || {
        lent.set(lent.get() + 1);
        RenderUpdateImpact::NONE
    };

    // Another type is not lent, on a box node or a sliver node.
    assert_eq!(
        pipeline.update_render_object::<RenderSliverToBoxAdapter>(sized, |_| lend()),
        None
    );
    assert_eq!(
        pipeline.update_render_object::<RenderSizedBox>(sliver, |_| lend()),
        None
    );
    assert_eq!(
        lent.get(),
        0,
        "no update ran on a render object of another type"
    );

    // Its own type is lent once, and while it is lent it is not in its slot to lend again.
    let impact = pipeline.update_render_object::<RenderSizedBox>(sized, |_| {
        assert_eq!(
            pipeline.update_render_object::<RenderSizedBox>(sized, |_| lend()),
            None,
            "a lent box is not lent again"
        );
        lend()
    });
    assert_eq!(impact, Some(RenderUpdateImpact::NONE));
    let impact = pipeline.update_render_object::<RenderSliverToBoxAdapter>(sliver, |_| {
        assert_eq!(
            pipeline.update_render_object::<RenderSliverToBoxAdapter>(sliver, |_| lend()),
            None,
            "a lent sliver is not lent again"
        );
        lend()
    });
    assert_eq!(impact, Some(RenderUpdateImpact::NONE));
    assert_eq!(
        lent.get(),
        2,
        "each update ran once, on its own render object"
    );

    // Restored, each is lent again.
    assert!(
        pipeline
            .update_render_object::<RenderSizedBox>(sized, |_| lend())
            .is_some()
    );
    assert!(
        pipeline
            .update_render_object::<RenderSliverToBoxAdapter>(sliver, |_| lend())
            .is_some()
    );
}
