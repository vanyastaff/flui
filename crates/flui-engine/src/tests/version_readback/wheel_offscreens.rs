//! What a wheel's frame opens an offscreen for (ADR-0544 §2.6): the fade the author asked for and
//! nothing else, whatever place on the cylinder an item stands in.

use flui_foundation::geometry::{EdgeInsets, Size};
use flui_objects::{
    RenderColoredBox, RenderPadding, RenderSliverWheel, RenderStack, RenderViewport, StackFit,
    WheelConfig, WheelItemExtent, WheelOpacity,
};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{ParentDataSeed, SceneHost, box_node, sliver_node, tree};
use flui_rendering::view::ScrollPosition;

use super::*;

const ITEM: f64 = 16.0;

/// The frame and its render passes of a wheel of 20 items turned to `offset`, with the items off its
/// centre at `opacity`. An item is two boxes, one over the other, so a group around it shows.
fn drawn(
    renderer: &crate::headless::HeadlessRenderer,
    opacity: f64,
    offset: f64,
) -> (Vec<u8>, u64) {
    let extent = WheelItemExtent::try_new(ITEM).expect("an extent in range");
    let mut config = WheelConfig::new(extent);
    config.off_center_opacity = WheelOpacity::try_new(opacity).expect("in range");
    let items = (0..20).map(|index| {
        let under = box_node(RenderColoredBox::new([1.0, 0.0, 0.0, 1.0], Size::ZERO));
        let over = box_node(Mounted::new(RenderPadding::new(EdgeInsets::all(4.0)))).child(
            box_node(RenderColoredBox::new([0.0, 0.0, 1.0, 1.0], Size::ZERO)),
        );
        box_node(RenderStack::new().with_fit(StackFit::Expand))
            .child(under)
            .child(over)
            .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                SliverMultiBoxAdaptorParentData::new(index),
            ))
    });
    let mut pipeline = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let viewport = RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(offset),
    );
    let wheel = sliver_node(RenderSliverWheel::new(config, 20)).children(items);
    let (root, _) = tree::mount(&mut pipeline, box_node(viewport).child(wheel));
    pipeline.set_root_id(Some(root));
    let side = f64::from(SIDE);
    pipeline.set_root_constraints(Some(BoxConstraints::tight(Size::new(side, side))));
    let mut scene = SceneHost::new();
    scene.run_frame(&mut pipeline).expect("the frame paints");
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    let frame = full_frame(
        &mut capture,
        scene.version(),
        flui_layer::FullReason::FirstFrame,
    );
    (frame.pixels, frame.counters.gpu.render_passes)
}

/// A wheel without a fade is one pass whatever the turn: no pose costs an offscreen. With one, the
/// items off the centre share a group, drawn into an offscreen of its own, and at most two more on
/// the way to it share a second. At rest the pass that clears the page draws the group and the opaque
/// item over it. On the way the page is cleared first, and as the group is as large as the page, which
/// is as much as one segment may hold, it is composited alone and the rest in one more pass.
#[test]
fn a_wheel_frame_opens_an_offscreen_for_its_fade_alone() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for eighths in 0..8 {
        let offset = (10.0 + f64::from(eighths) / 8.0) * ITEM;
        let (opaque, passes) = drawn(&renderer, 1.0, offset);
        assert_eq!(passes, 1, "{eighths}/8 of the way, no fade");
        let (faded, passes) = drawn(&renderer, 0.5, offset);
        let offscreens = if eighths == 0 { 1 } else { 2 };
        let on_the_page = if eighths == 0 { 1 } else { 3 };
        assert_eq!(passes, offscreens + on_the_page, "{eighths}/8 of the way");
        // An item above the centre lets the white page through.
        assert_ne!(px(&opaque, 64, 30), WHITE, "precondition: an item is there");
        assert_ne!(
            px(&faded, 64, 30),
            px(&opaque, 64, 30),
            "{eighths}/8: faded"
        );
    }
}
