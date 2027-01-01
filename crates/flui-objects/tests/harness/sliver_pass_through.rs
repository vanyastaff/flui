//! Rows of the slivers that pass layout through to one child
//! (`crates/flui-objects/src/sliver/pass_through.rs`): `RenderSliverSemanticsAnnotations`,
//! `RenderIgnorePointer`, a sliver `RenderOpacity`, `RenderOffstage`,
//! `RenderAnimatedOpacity`, `RenderSliverConstrainedCrossAxis`, `RenderSliverClipRect`,
//! `RenderSliverClipRRect`, `RenderDecoratedSliver`, `RenderSliverLayoutBuilder` and
//! `RenderSubtreeAnchor`. The rows of what each adds stay in the root's families; the rows
//! here hold what they share: a childless one takes no extent, and one that does not gate its
//! child reports the child's geometry, a scroll-offset correction included, and finds hits where
//! the child was laid out.
//! A hidden `RenderOffstage` is the one that drops its child's correction.

use std::cell::Cell;
use std::rc::Rc;

use flui_animation::ConstantAnimation;
use flui_foundation::geometry::Size;
use flui_objects::{
    RenderAnimatedOpacity, RenderColoredBox, RenderDecoratedSliver, RenderIgnorePointer,
    RenderOffstage, RenderOpacity, RenderSliverClipRRect, RenderSliverClipRect,
    RenderSliverConstrainedCrossAxis, RenderSliverLayoutBuilder, RenderSliverSemanticsAnnotations,
    RenderSliverToBoxAdapter, RenderSubtreeAnchor, RenderViewport, SliverBuildInput,
    SliverConstraintsCell, SubtreeAnchor,
};
use flui_painting::styling::{BoxDecoration, Color};
use flui_rendering::constraints::{AxisDirection, MovesAlong, SliverGeometry};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{Probe, RenderTester, TreeNode, box_node, sliver_node};
use flui_rendering::view::{ScrollPosition, ViewportOffset};

use super::{CorrectingTrack, viewport};

/// The viewport's side, in both axes.
const VIEWPORT: f64 = 100.0;
/// The main-axis extent of the box the child sliver adapts.
const CONTENT_EXTENT: f64 = 40.0;

/// Each pass-through sliver in a state that neither hides nor gates its child, built fresh for
/// one mount, with whether it claims a cross-axis extent of its own.
fn passing_proxies() -> [(&'static str, TreeNode, bool); 13] {
    [
        (
            "RenderSliverSemanticsAnnotations",
            sliver_node(Mounted::new(RenderSliverSemanticsAnnotations::default())),
            false,
        ),
        (
            "RenderIgnorePointer",
            sliver_node(Mounted::new(RenderIgnorePointer::new(false))),
            false,
        ),
        (
            "RenderOpacity at 0.5",
            sliver_node(Mounted::new(RenderOpacity::new(0.5))),
            false,
        ),
        (
            "RenderOpacity at 0",
            sliver_node(Mounted::new(RenderOpacity::new(0.0))),
            false,
        ),
        (
            "RenderOffstage onstage",
            sliver_node(Mounted::new(RenderOffstage::visible())),
            false,
        ),
        (
            "RenderAnimatedOpacity at 0.5",
            sliver_node(animated_opacity(0.5)),
            false,
        ),
        (
            "RenderAnimatedOpacity at 0",
            sliver_node(animated_opacity(0.0)),
            false,
        ),
        (
            "RenderSliverConstrainedCrossAxis wider than the viewport",
            sliver_node(
                RenderSliverConstrainedCrossAxis::try_new(2.0 * VIEWPORT)
                    .expect("a finite nonnegative limit is valid"),
            ),
            true,
        ),
        (
            "RenderSubtreeAnchor",
            sliver_node(Mounted::new(RenderSubtreeAnchor::new(SubtreeAnchor::new()))),
            false,
        ),
        (
            "RenderSliverLayoutBuilder",
            sliver_node(layout_builder()),
            false,
        ),
        (
            "RenderSliverClipRect",
            sliver_node(Mounted::new(RenderSliverClipRect::new())),
            false,
        ),
        (
            "RenderSliverClipRRect",
            sliver_node(Mounted::new(RenderSliverClipRRect::new())),
            false,
        ),
        (
            "RenderDecoratedSliver",
            sliver_node(Mounted::new(RenderDecoratedSliver::new(
                BoxDecoration::with_color(Color::BLUE),
            ))),
            false,
        ),
    ]
}

/// Each pass-through sliver without a child, built fresh for one mount.
fn childless_proxies() -> [(&'static str, TreeNode); 12] {
    [
        (
            "RenderSliverSemanticsAnnotations",
            sliver_node(Mounted::new(RenderSliverSemanticsAnnotations::default())),
        ),
        (
            "RenderIgnorePointer",
            sliver_node(Mounted::new(RenderIgnorePointer::new(false))),
        ),
        (
            "RenderOpacity",
            sliver_node(Mounted::new(RenderOpacity::new(0.5))),
        ),
        (
            "RenderOffstage onstage",
            sliver_node(Mounted::new(RenderOffstage::visible())),
        ),
        (
            "RenderOffstage hidden",
            sliver_node(Mounted::new(RenderOffstage::hidden())),
        ),
        ("RenderAnimatedOpacity", sliver_node(animated_opacity(0.5))),
        (
            "RenderSliverConstrainedCrossAxis",
            sliver_node(
                RenderSliverConstrainedCrossAxis::try_new(40.0)
                    .expect("a finite nonnegative limit is valid"),
            ),
        ),
        (
            "RenderSubtreeAnchor",
            sliver_node(Mounted::new(RenderSubtreeAnchor::new(SubtreeAnchor::new()))),
        ),
        ("RenderSliverLayoutBuilder", sliver_node(layout_builder())),
        (
            "RenderSliverClipRect",
            sliver_node(Mounted::new(RenderSliverClipRect::new())),
        ),
        (
            "RenderSliverClipRRect",
            sliver_node(Mounted::new(RenderSliverClipRRect::new())),
        ),
        (
            "RenderDecoratedSliver",
            sliver_node(Mounted::new(RenderDecoratedSliver::new(
                BoxDecoration::with_color(Color::BLUE),
            ))),
        ),
    ]
}

fn animated_opacity(alpha: f64) -> Mounted<RenderAnimatedOpacity> {
    Mounted::new(RenderAnimatedOpacity::new(Rc::new(ConstantAnimation::new(
        alpha,
    ))))
}

/// A sliver layout builder publishing into a cell of its own; nothing reads the cell here.
fn layout_builder() -> RenderSliverLayoutBuilder {
    RenderSliverLayoutBuilder::new(Rc::new(SliverConstraintsCell::new(
        SliverBuildInput::Dimensions,
    )))
}

/// A point inside the laid-out content, which starts at the viewport's leading edge, in root
/// coordinates.
fn inside_the_content(axis: AxisDirection) -> (f64, f64) {
    let near = CONTENT_EXTENT / 8.0;
    let far = VIEWPORT - near;
    match axis {
        AxisDirection::TopToBottom | AxisDirection::LeftToRight => (near, near),
        AxisDirection::BottomToTop => (near, far),
        AxisDirection::RightToLeft => (far, near),
    }
}

/// A pass-through sliver that does not gate its child reports the child's geometry as its own
/// (a cross-axis limit adds only its claim) and passes a hit inside the child to it, in each
/// axis direction. Opacity does not gate hits: a fully transparent sliver still passes them.
#[test]
fn harness_a_sliver_proxy_reports_its_child_geometry_and_passes_hits_to_it() {
    for axis in [
        AxisDirection::TopToBottom,
        AxisDirection::BottomToTop,
        AxisDirection::LeftToRight,
        AxisDirection::RightToLeft,
    ] {
        for (name, proxy, claims_cross_axis) in passing_proxies() {
            let run = RenderTester::mount(
                box_node(RenderViewport::new(axis)).child(
                    proxy.label("proxy").child(
                        sliver_node(RenderSliverToBoxAdapter::new())
                            .label("child")
                            .child(
                                box_node(RenderColoredBox::red(CONTENT_EXTENT, CONTENT_EXTENT))
                                    .label("content"),
                            ),
                    ),
                ),
            )
            .with_size(Size::new(VIEWPORT, VIEWPORT))
            .run_frame();
            let child = run.sliver_geometry(run.id("child"));
            assert_eq!(child.scroll_extent, CONTENT_EXTENT, "{name}, {axis:?}");
            let mut expected = child;
            // Scrolled on, the edge of a clip stays at the one of the viewport.
            if name.starts_with("RenderSliverClip") {
                expected.moves_along = MovesAlong::outside(0.0, f64::INFINITY);
            }
            if claims_cross_axis {
                expected.cross_axis_extent = Some(VIEWPORT);
            }
            assert_eq!(
                run.sliver_geometry(run.id("proxy")),
                expected,
                "{name}, {axis:?}"
            );
            let (x, y) = inside_the_content(axis);
            assert_eq!(
                run.hit_first(x, y),
                Some(run.id("content")),
                "{name}, {axis:?}"
            );
        }
    }
}

/// A pass-through sliver forwards its child's scroll-offset correction to the viewport, which
/// corrects its position and lays the sliver out again; a hidden `RenderOffstage` lays
/// its child out but drops the correction, so the position stays and its geometry is zero.
#[test]
fn harness_a_sliver_proxy_forwards_its_child_correction_unless_hidden() {
    const CORRECTION: f64 = 10.0;
    let hidden = (
        "RenderOffstage hidden",
        sliver_node(Mounted::new(RenderOffstage::hidden())),
        false,
        false,
    );
    let cases = passing_proxies()
        .into_iter()
        .map(|(name, proxy, claims_cross_axis)| (name, proxy, claims_cross_axis, true))
        .chain([hidden]);
    for (name, proxy, claims_cross_axis, forwards) in cases {
        let position = ScrollPosition::fixed(0.0);
        let layouts = Rc::new(Cell::new(0));
        let run = RenderTester::mount(
            box_node(RenderViewport::with_offset(
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                position.clone(),
            ))
            .child(
                proxy.label("proxy").child(
                    sliver_node(CorrectingTrack {
                        corrected: false,
                        layouts: layouts.clone(),
                    })
                    .label("child"),
                ),
            ),
        )
        .with_size(Size::new(VIEWPORT, VIEWPORT))
        .run_frame();
        let proxy = run.sliver_geometry(run.id("proxy"));
        if forwards {
            assert_eq!(position.pixels(), CORRECTION, "{name}");
            assert_eq!(
                layouts.get(),
                2,
                "{name}: laid out again after the correction"
            );
            let mut expected = run.sliver_geometry(run.id("child"));
            assert_eq!(expected.scroll_offset_correction, None, "{name}");
            if claims_cross_axis {
                expected.cross_axis_extent = Some(VIEWPORT);
            }
            // The edge of a clip stays at the one of the viewport, past which its content is scrolled.
            if name.starts_with("RenderSliverClip") {
                expected.moves_along = MovesAlong::NOT;
            }
            assert_eq!(proxy, expected, "{name}");
        } else {
            assert_eq!(position.pixels(), 0.0, "{name}: the correction is dropped");
            assert_eq!(layouts.get(), 1, "{name}: the child is still laid out");
            assert_eq!(proxy, SliverGeometry::ZERO, "{name}");
        }
    }
}

/// A pass-through sliver without a child takes no extent and claims no cross axis: its whole
/// geometry is [`SliverGeometry::ZERO`], through a full frame.
#[test]
fn harness_a_childless_sliver_proxy_has_zero_geometry() {
    for (name, proxy) in childless_proxies() {
        let run = RenderTester::mount(viewport(proxy.label("proxy")))
            .with_size(Size::new(VIEWPORT, VIEWPORT))
            .run_frame();
        assert_eq!(
            run.sliver_geometry(run.id("proxy")),
            SliverGeometry::ZERO,
            "{name}"
        );
    }
}

/// A sliver under `RenderSliverPadding` that returns a scroll offset correction
/// and then panics at the corrected offset must not replay that correction on
/// later frames when the walk serves its poisoned stand-in.
#[test]
fn a_failed_sliver_under_sliver_padding_does_not_replay_its_scroll_offset_correction() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_foundation::geometry::EdgeInsets;
    use flui_foundation::inspect::Inspect;
    use flui_objects::{RenderShrinkWrappingViewport, RenderSliverPadding};
    use flui_rendering::traits::RenderSliver;
    use flui_rendering::view::{ScrollPosition, ViewportOffset};

    #[derive(Debug)]
    struct CorrectsThenPanics {
        layouts: Rc<Cell<usize>>,
    }

    impl Inspect for CorrectsThenPanics {
        fn kind(&self) -> &'static str {
            "CorrectsThenPanics"
        }

        fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderSliver for CorrectsThenPanics {
        type Arity = flui_foundation::Leaf;
        type ParentData = flui_rendering::parent_data::SliverParentData;

        fn perform_layout(
            &mut self,
            _ctx: &mut flui_rendering::context::SliverLayoutContext<
                '_,
                Self::Arity,
                Self::ParentData,
            >,
        ) -> flui_rendering::RenderResult<SliverGeometry> {
            let n = self.layouts.get() + 1;
            self.layouts.set(n);
            if n == 1 {
                Ok(SliverGeometry::ZERO.with_scroll_offset_correction(10.0))
            } else {
                panic!("deliberate test panic after correction");
            }
        }
    }

    for shrink_wrapping in [false, true] {
        let position = ScrollPosition::fixed(0.0);
        let layouts = Rc::new(Cell::new(0));
        let vp = if shrink_wrapping {
            box_node(RenderShrinkWrappingViewport::with_offset(
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                position.clone(),
            ))
        } else {
            box_node(RenderViewport::with_offset(
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                position.clone(),
            ))
        };
        let mut run = RenderTester::mount(
            vp.label("viewport").child(
                sliver_node(RenderSliverPadding::new(EdgeInsets::all(8.0)))
                    .label("padding")
                    .child(
                        sliver_node(CorrectsThenPanics {
                            layouts: Rc::clone(&layouts),
                        })
                        .label("fragile"),
                    ),
            ),
        )
        .with_size(Size::new(300.0, 400.0))
        .run_layout();
        let (fragile, vp_id) = (run.id("fragile"), run.id("viewport"));
        assert!(
            layouts.get() == 2 && run.owner().is_layout_poisoned(fragile),
            "shrink-wrapping {shrink_wrapping}: precondition failed (layouts={})",
            layouts.get()
        );
        for frame in 0..3 {
            assert_eq!(
                position.pixels(),
                10.0,
                "shrink-wrapping {shrink_wrapping}, frame {frame}: correction must not replay"
            );
            run.owner_mut().mark_needs_layout(vp_id);
            let _ = run.owner_mut().layout_pass().run_layout();
        }
    }
}
