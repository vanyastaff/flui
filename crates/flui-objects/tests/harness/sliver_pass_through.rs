//! Rows of the slivers that pass layout through to one child
//! (`crates/flui-objects/src/sliver/pass_through.rs`): `RenderSliverSemanticsAnnotations`,
//! `RenderSliverIgnorePointer`, `RenderSliverOpacity`, `RenderSliverOffstage`,
//! `RenderSliverAnimatedOpacity` and `RenderSliverConstrainedCrossAxis`. Their rows with a
//! child stay in the root's families; the rows here hold what they share.

use std::rc::Rc;

use flui_animation::{ConstantAnimation, ProxyAnimation};
use flui_foundation::geometry::Size;
use flui_objects::{
    RenderSliverAnimatedOpacity, RenderSliverConstrainedCrossAxis, RenderSliverIgnorePointer,
    RenderSliverOffstage, RenderSliverOpacity, RenderSliverSemanticsAnnotations,
};
use flui_rendering::constraints::SliverGeometry;
use flui_rendering::testing::{Probe, RenderTester, TreeNode, sliver_node};

use super::viewport;

/// Each pass-through sliver without a child, built fresh for one mount.
fn childless_proxies() -> [(&'static str, TreeNode); 7] {
    [
        (
            "RenderSliverSemanticsAnnotations",
            sliver_node(RenderSliverSemanticsAnnotations::default()),
        ),
        (
            "RenderSliverIgnorePointer",
            sliver_node(RenderSliverIgnorePointer::new(false)),
        ),
        (
            "RenderSliverOpacity",
            sliver_node(RenderSliverOpacity::new(0.5)),
        ),
        (
            "RenderSliverOffstage onstage",
            sliver_node(RenderSliverOffstage::visible()),
        ),
        (
            "RenderSliverOffstage hidden",
            sliver_node(RenderSliverOffstage::hidden()),
        ),
        (
            "RenderSliverAnimatedOpacity",
            sliver_node(RenderSliverAnimatedOpacity::new(
                ProxyAnimation::new(Rc::new(ConstantAnimation::new(0.5))),
                false,
            )),
        ),
        (
            "RenderSliverConstrainedCrossAxis",
            sliver_node(
                RenderSliverConstrainedCrossAxis::try_new(40.0)
                    .expect("a finite nonnegative limit is valid"),
            ),
        ),
    ]
}

/// A pass-through sliver without a child takes no extent and claims no cross axis: its whole
/// geometry is [`SliverGeometry::ZERO`], through a full frame.
pub(super) fn harness_a_childless_sliver_proxy_has_zero_geometry() {
    for (name, proxy) in childless_proxies() {
        let run = RenderTester::mount(viewport(proxy.label("proxy")))
            .with_size(Size::new(100.0, 100.0))
            .run_frame();
        assert_eq!(
            run.sliver_geometry(run.id("proxy")),
            SliverGeometry::ZERO,
            "{name}"
        );
    }
}
