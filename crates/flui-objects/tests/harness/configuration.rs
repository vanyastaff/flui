//! Rows of the configuration a render object describes itself by: what its `inspect` writes
//! is set by the element that configured it, and a layout changes none of it. What a layout
//! computes beyond the geometry is a fact of the node, written by `inspect_layout`, so a
//! record of the frame's `Configuration` does not blame a layout change on the configuration
//! (ADR-0406 §1).
//!
//! Each row's tree is mounted, laid out, and laid out again under constraints that differ in
//! every bound, and the `Configuration` records of the three states are compared. A row's tree
//! holds the row's type and what it needs to lay out: a sliver stands in a viewport, a list
//! holds more children than the smaller viewport shows, a viewport's offset stands past the
//! end of its content, a parent-data view stands over a parent that reads it. A second table
//! names what each type's layout computes, which the `Layout` record prints.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_animation::{MotionSpec, ProxyAnimation, SharedCurve, curves};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, EdgeInsets, Matrix4, Offset, RelativeRect, Size};
use flui_interaction::pointer::{HitMetadata, HitTestBehavior};
use flui_layer::LayerLink;
use flui_objects::*;
use flui_painting::paint::{
    BlendMode, Clip, ColorFilter, FilterLength, FilterQuality, ImageFilter, Shader, TextureId,
};
use flui_painting::styling::{BoxDecoration, Color, MeshGradient};
use flui_painting::typography::{
    PlaceholderAlignment, PlaceholderSpan, TextPosition, TextSpan, TextStyle,
};
use flui_painting::{Alignment, BoxFit, ImagePlacement, PaintRecord, PaintValue};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_rendering::input_regions::InputRegionKind;
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{SliverMultiBoxAdaptorParentData, StackParentData};
use flui_rendering::testing::seam;
use flui_rendering::testing::{ParentDataSeed, RenderTester, TreeNode, box_node, sliver_node};
use flui_rendering::traits::TextBaseline;
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};
use flui_semantics::{SemanticsActionHandler, SemanticsConfiguration};

use super::RENDER_OBJECT_TYPES;
use crate::live_paint::{ELEVATION, FILL, SHADOW, SurfacePaint};

/// The two constraints a row's tree is laid out under: a loose window and a small tight one,
/// so a size, a count of children shown and an overflow can each come out otherwise.
pub(super) fn constraints() -> [BoxConstraints; 2] {
    [
        BoxConstraints::loose(Size::new(400.0, 300.0)),
        BoxConstraints::tight(Size::new(60.0, 45.0)),
    ]
}

/// A box of a fixed size, for a row that needs a child.
fn leaf() -> TreeNode {
    box_node(RenderColoredBox::red(50.0, 40.0))
}

/// `sliver` as the only sliver of a viewport.
fn in_viewport(sliver: TreeNode) -> TreeNode {
    box_node(RenderViewport::new(AxisDirection::TopToBottom)).child(sliver)
}

/// An offset past the end of every row's content.
fn past_the_end() -> ScrollPosition {
    ScrollPosition::fixed(500.0)
}

/// A sliver that adapts one box, for a row whose sliver needs a sliver child.
fn adapter() -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new()).child(leaf())
}

/// `node` holding twelve boxes seeded with their index, more than the smaller window shows.
fn with_items(mut node: TreeNode) -> TreeNode {
    for index in 0..12 {
        node = node.child(
            leaf().with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                SliverMultiBoxAdaptorParentData::new(index),
            )),
        );
    }
    in_viewport(node)
}

/// A header sliver over one tall box, in a viewport.
fn header(sliver: impl flui_rendering::traits::RenderSliver + 'static) -> TreeNode {
    in_viewport(sliver_node(sliver).child(box_node(RenderColoredBox::red(300.0, 1000.0))))
}

/// An animation that stays at `value`.
fn held<T: Clone + 'static>(value: T) -> ProxyAnimation<T> {
    super::held(value)
}

fn inset_clip() -> InsetClip {
    InsetClip {
        insets: EdgeInsets::new(1.0, 2.0, 3.0, 4.0),
        ..InsetClip::ZERO
    }
}

/// A motion whose owner is gone.
fn size_motion() -> SizeMotionHandle {
    SizeMotion::new(None).handle()
}

fn linear_run() -> MotionSpec {
    MotionSpec::Curve {
        duration: Duration::from_millis(100),
        curve: SharedCurve::new(curves::LINEAR),
    }
}

/// A stack holding a leader and a follower of one link.
fn leader_and_follower() -> TreeNode {
    let link = LayerLink::new();
    box_node(Mounted::new(RenderStack::new()))
        .child(
            box_node(Mounted::new(RenderLeaderLayer::new(link)))
                .with_stack_parent_data(StackParentData::new().with_top(5.0).with_left(5.0))
                .child(leaf()),
        )
        .child(super::follower_overlay(RenderFollowerLayer::new(link)))
}

/// What builds a row's tree, each time the row mounts it.
pub(super) type BuildTree = fn() -> TreeNode;

/// Each type of `RENDER_OBJECT_TYPES`, with the tree that holds it.
pub(super) const ROWS: &[(&str, BuildTree)] = &[
    ("RenderAlign", || {
        box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(leaf())
    }),
    ("RenderSizedBox", || {
        box_node(RenderSizedBox::new(Some(50.0), Some(40.0)))
    }),
    ("RenderColoredBox", leaf),
    ("RenderErrorBox", || {
        box_node(RenderErrorBox::new("boom", None))
    }),
    ("RenderCustomPaint", || {
        box_node(super::custom_paint(
            Some(super::custom_painter(Color::RED)),
            Some(super::custom_painter(Color::GREEN)),
            Size::new(20.0, 20.0),
        ))
    }),
    ("RenderImage", || {
        box_node(RenderImage::new(
            Size::new(50.0, 50.0),
            ImagePlacement::fitted(BoxFit::Cover, Alignment::CENTER),
        ))
    }),
    ("RenderTexture", || {
        box_node(Mounted::new(RenderTexture::new(
            TextureId::new(7),
            FilterQuality::Low,
        )))
    }),
    ("RenderScene3dView", || {
        box_node(RenderScene3dView::new(super::cube_scene()))
    }),
    ("RenderParagraph", || {
        let text = TextSpan::new("a paragraph of text with ")
            .with_child(PlaceholderSpan::measured(PlaceholderAlignment::Baseline))
            .with_child(TextSpan::new(" in it"));
        box_node(RenderParagraph::new(text, TextDirection::Ltr))
            .child(box_node(RenderColoredBox::red(20.0, 10.0)))
    }),
    ("RenderIcon", || {
        box_node(RenderIcon::new(20.0, Some('A'), TextStyle::default()))
    }),
    ("RenderEditable", || {
        box_node(
            RenderEditable::new("edit me", TextStyle::default(), TextDirection::Ltr)
                .with_caret_byte_offset(3)
                .with_show_caret(true)
                .with_caret_width(2.0)
                .with_caret_height(18.0),
        )
    }),
    ("RenderPadding", || {
        box_node(Mounted::new(RenderPadding::new(EdgeInsets::all(4.0)))).child(leaf())
    }),
    ("RenderCustomSingleChildLayoutBox", || {
        box_node(RenderCustomSingleChildLayoutBox::new(
            super::custom_single_child_delegate(
                Size::new(80.0, 60.0),
                BoxConstraints::loose(Size::new(30.0, 30.0)),
                Offset::new(5.0, 5.0),
            ),
        ))
        .child(leaf())
    }),
    ("RenderCustomMultiChildLayoutBox", || {
        box_node(RenderCustomMultiChildLayoutBox::new(
            super::custom_multi_child_delegate(Size::new(120.0, 90.0)),
        ))
        .child(
            leaf().with_multi_child_layout_parent_data(super::multi_child_layout_parent_data(
                "header",
            )),
        )
        .child(
            leaf()
                .with_multi_child_layout_parent_data(super::multi_child_layout_parent_data("body")),
        )
    }),
    ("RenderAspectRatio", || {
        box_node(Mounted::new(RenderAspectRatio::new(
            AspectRatioFactor::new_unchecked(2.0),
        )))
        .child(leaf())
    }),
    ("RenderBaseline", || {
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            10.0,
        )))
        .child(leaf())
    }),
    ("RenderConstrainedBox", || {
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::loose(Size::new(30.0, 30.0)),
        )))
        .child(leaf())
    }),
    ("RenderContainer", || {
        box_node(Mounted::new(
            RenderContainer::new()
                .with_margin(EdgeInsets::all(2.0))
                .with_padding(EdgeInsets::all(3.0)),
        ))
        .child(leaf())
    }),
    ("RenderLayoutBuilder", || {
        box_node(RenderLayoutBuilder::new(Rc::new(
            LayoutConstraintsCell::new(),
        )))
        .child(leaf())
    }),
    ("RenderLimitedBox", || {
        box_node(Mounted::new(RenderLimitedBox::width(60.0))).child(leaf())
    }),
    ("RenderOffstage", || {
        let hidden = || Mounted::new(RenderOffstage::hidden());
        in_viewport(sliver_node(hidden()).child(
            sliver_node(RenderSliverToBoxAdapter::new()).child(box_node(hidden()).child(leaf())),
        ))
    }),
    // One type serves both trees, so its row holds one node in each.
    ("RenderOpacity", || {
        let half = || Mounted::new(RenderOpacity::new(0.5));
        in_viewport(sliver_node(half()).child(
            sliver_node(RenderSliverToBoxAdapter::new()).child(box_node(half()).child(leaf())),
        ))
    }),
    ("RenderVisibility", || {
        box_node(Mounted::new(RenderVisibility::new(true))).child(leaf())
    }),
    ("RenderAnimatedOpacity", || {
        box_node(super::fading(held(0.5), false)).child(leaf())
    }),
    ("RenderAnimatedBackdropBlur", || {
        box_node(Mounted::new(RenderAnimatedBackdropBlur::new(Rc::new(
            held(2.0),
        ))))
        .child(leaf())
    }),
    ("RenderAnimatedBlur", || {
        box_node(Mounted::new(RenderAnimatedBlur::new(Rc::new(held(2.0))))).child(leaf())
    }),
    ("RenderAnimatedMeshGradient", || {
        let mesh = MeshGradient::try_even(2, [Color::WHITE; 4]).expect("a grid of 2 by 2");
        let source = Rc::new(held(mesh.clone()));
        box_node(Mounted::new(RenderAnimatedMeshGradient::new(source, mesh))).child(leaf())
    }),
    ("RenderAnimatedClipRRect", || {
        box_node(Mounted::new(RenderAnimatedClipRRect::new(
            Rc::new(held(inset_clip())),
            Clip::AntiAlias,
        )))
        .child(leaf())
    }),
    ("RenderAnimatedClipRSuperellipse", || {
        box_node(Mounted::new(RenderAnimatedClipRSuperellipse::new(
            Rc::new(held(inset_clip())),
            Clip::AntiAlias,
        )))
        .child(leaf())
    }),
    ("RenderAnimatedMatrix", || {
        box_node(Mounted::new(RenderAnimatedMatrix::new(Rc::new(held(
            Matrix4::scaling(1.5, 1.5, 1.0),
        )))))
        .child(leaf())
    }),
    ("RenderAnimatedTransform", || {
        box_node(Mounted::new(RenderAnimatedTransform::<Scaling>::new(
            Rc::new(held(1.5)),
        )))
        .child(leaf())
    }),
    ("RenderAnimatedAlign", || {
        box_node(Mounted::new(RenderAnimatedAlign::new(Rc::new(held(
            Alignment::BOTTOM_RIGHT,
        )))))
        .child(leaf())
    }),
    ("RenderAnimatedSizeFactor", || {
        box_node(Mounted::new(RenderAnimatedSizeFactor::new(
            Axis::Horizontal,
            Rc::new(held(0.5)),
            Alignment::TOP_LEFT,
        )))
        .child(leaf())
    }),
    ("RenderAnimatedInset", || {
        let rect = RelativeRect::from_ltrb(1.0, 2.0, 3.0, 4.0);
        box_node(Mounted::new(RenderAnimatedInset::new(
            Rc::new(held(rect)),
            Clip::HardEdge,
        )))
        .child(leaf())
    }),
    ("RenderAnimatedDecoratedBox", || {
        box_node(Mounted::new(RenderAnimatedDecoratedBox::new(Rc::new(
            held(BoxDecoration::with_color(Color::RED)),
        ))))
    }),
    ("RenderPaintAnchor", || {
        box_node(Mounted::new(RenderPaintAnchor)).child(leaf())
    }),
    ("RenderNativeView", || {
        let view = flui_foundation::IdMint::new().next().ok();
        let place = RenderNativeView::new(SubtreeAnchor::new()).showing(view);
        box_node(Mounted::new(place)).child(leaf())
    }),
    ("RenderVideo", || {
        let view = flui_foundation::IdMint::new().next().ok();
        let (fit, middle) = (BoxFit::Contain, Alignment::CENTER);
        let video = RenderVideo::new(SubtreeAnchor::new(), fit, middle).showing(view);
        box_node(Mounted::new(video)).child(leaf())
    }),
    ("RenderOverPopups", || {
        box_node(Mounted::new(RenderOverPopups)).child(leaf())
    }),
    ("RenderPopup", || {
        let id = flui_foundation::IdMint::new()
            .next()
            .expect("a fresh mint issues");
        box_node(Mounted::new(RenderPopup::new(id))).child(leaf())
    }),
    ("RenderSkeleton", || {
        box_node(Mounted::new(RenderSkeleton::new(
            Color::rgb(200, 200, 200),
            Some(ShimmerBand::new(Color::rgb(250, 250, 250))),
            Rc::new(held(0.5)),
        )))
    }),
    ("RenderShimmerMask", || {
        box_node(Mounted::new(RenderShimmerMask::new(Rc::new(held(Some(
            ShimmerSweep {
                band: ShimmerBand::new(Color::rgb(250, 250, 250)),
                progress: 0.5,
            },
        ))))))
        .child(leaf())
    }),
    ("RenderTransform", || {
        box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
            5.0, 5.0, 0.0,
        ))))
        .child(leaf())
    }),
    ("RenderFittedBox", || {
        box_node(Mounted::new(RenderFittedBox::new(
            BoxFit::Contain,
            Alignment::CENTER,
            Clip::None,
        )))
        .child(leaf())
    }),
    ("RenderFractionallySizedBox", || {
        box_node(Mounted::new(
            RenderFractionallySizedBox::new().with_width_factor(FractionFactor::HALF),
        ))
        .child(leaf())
    }),
    ("RenderFractionalTranslation", || {
        box_node(Mounted::new(RenderFractionalTranslation::translated(
            TranslationFraction::new(1.0, 0.0),
        )))
        .child(leaf())
    }),
    ("RenderDecoratedBox", || {
        box_node(Mounted::new(RenderDecoratedBox::new(
            BoxDecoration::with_color(Color::RED),
        )))
        .child(leaf())
    }),
    ("RenderClipRect", || {
        box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge))).child(leaf())
    }),
    ("RenderClipRRect", || {
        box_node(Mounted::new(RenderClipRRect::new(Clip::AntiAlias))).child(leaf())
    }),
    ("RenderClipRSuperellipse", || {
        box_node(Mounted::new(RenderClipRSuperellipse::new(Clip::AntiAlias))).child(leaf())
    }),
    ("RenderClipOval", || {
        box_node(Mounted::new(RenderClipOval::new(Clip::AntiAlias))).child(leaf())
    }),
    ("RenderClipPath", || {
        box_node(Mounted::new(RenderClipPath::new(Clip::AntiAlias))).child(leaf())
    }),
    ("RenderShaderMask", || {
        box_node(Mounted::new(RenderShaderMask::new(Shader::solid(
            Color::WHITE,
        ))))
        .child(leaf())
    }),
    ("RenderBackdropFilter", || {
        box_node(Mounted::new(RenderBackdropFilter::new(ImageFilter::blur(
            FilterLength::new(5.0),
        ))))
        .child(leaf())
    }),
    ("RenderBlendGroup", || {
        box_node(Mounted::new(RenderBlendGroup::new(BlendMode::Multiply))).child(leaf())
    }),
    ("RenderMask", || {
        box_node(Mounted::new(RenderMask))
            .child(leaf())
            .child(leaf())
    }),
    ("RenderMeshGradient", || {
        let mesh = MeshGradient::try_even(2, [Color::WHITE; 4]).expect("a grid of 2 by 2");
        box_node(Mounted::new(RenderMeshGradient::new(mesh))).child(leaf())
    }),
    ("RenderColorFiltered", || {
        box_node(Mounted::new(RenderColorFiltered::new(ColorFilter::sepia()))).child(leaf())
    }),
    ("RenderImageFiltered", || {
        box_node(Mounted::new(
            RenderImageFiltered::new(ImageFilter::blur(FilterLength::new(5.0)))
                .with_alignment(Alignment::CENTER)
                .with_enabled(false),
        ))
        .child(leaf())
    }),
    ("RenderAnnotatedRegion", || {
        box_node(Mounted::new(RenderAnnotatedRegion::new(Arc::new(
            "toolbar",
        ))))
        .child(leaf())
    }),
    ("RenderLeaderLayer", || {
        box_node(Mounted::new(RenderLeaderLayer::new(LayerLink::new()))).child(leaf())
    }),
    ("RenderFollowerLayer", leader_and_follower),
    ("RenderPhysicalModel", || {
        box_node(Mounted::new(
            RenderPhysicalModel::new(Color::WHITE).with_elevation(4.0),
        ))
        .child(leaf())
    }),
    // Live values of one source: the configuration reads each value from it,
    // and attaching subscribes it once (ADR-0423 §3).
    ("RenderPhysicalShape", || {
        let surface = PaintRecord::source(
            SurfacePaint {
                fill: Color::WHITE,
                shadow: Color::BLACK,
                elevation: 2.0,
            }
            .record(),
            (),
        );
        box_node(Mounted::new(
            RenderPhysicalShape::new(PaintValue::live(Rc::clone(&surface), FILL))
                .with_shadow_color(PaintValue::live(Rc::clone(&surface), SHADOW))
                .with_elevation(PaintValue::live(surface, ELEVATION)),
        ))
        .child(leaf())
    }),
    ("RenderRepaintBoundary", || {
        box_node(Mounted::new(RenderRepaintBoundary)).child(leaf())
    }),
    ("RenderSubtreeAnchor", || {
        box_node(Mounted::new(RenderSubtreeAnchor::new(SubtreeAnchor::new()))).child(leaf())
    }),
    ("RenderSemanticsAnnotations", || {
        super::annotated(
            RenderSemanticsAnnotations::from_configuration(super::labelled("label"))
                .with_container(true),
        )
        .child(leaf())
    }),
    ("RenderSliverSemanticsAnnotations", || {
        in_viewport(
            sliver_node(Mounted::new(
                RenderSliverSemanticsAnnotations::from_configuration(super::labelled("label")),
            ))
            .child(adapter()),
        )
    }),
    ("RenderSliverConstrainedCrossAxis", || {
        in_viewport(
            sliver_node(
                RenderSliverConstrainedCrossAxis::try_new(40.0)
                    .expect("a finite nonnegative limit is valid"),
            )
            .child(adapter()),
        )
    }),
    ("RenderSliverClipRect", || {
        in_viewport(sliver_node(Mounted::new(RenderSliverClipRect::new())).child(adapter()))
    }),
    ("RenderSliverClipRRect", || {
        in_viewport(sliver_node(Mounted::new(RenderSliverClipRRect::new())).child(adapter()))
    }),
    ("RenderDecoratedSliver", || {
        in_viewport(
            sliver_node(Mounted::new(RenderDecoratedSliver::new(
                BoxDecoration::with_color(Color::BLUE),
            )))
            .child(adapter()),
        )
    }),
    ("RenderIndexedSemantics", || {
        box_node(Mounted::new(RenderIndexedSemantics::new(11))).child(leaf())
    }),
    ("RenderMergeSemantics", || {
        box_node(Mounted::new(RenderMergeSemantics::default())).child(leaf())
    }),
    ("RenderExcludeSemantics", || {
        box_node(Mounted::new(RenderExcludeSemantics::new(true))).child(leaf())
    }),
    ("RenderMetadata", || {
        box_node(Mounted::new(RenderMetadata::new(
            Some(HitMetadata::new(42u32)),
            HitTestBehavior::DeferToChild,
        )))
        .child(leaf())
    }),
    ("RenderFlex", || {
        box_node(Mounted::new(RenderFlex::row()))
            .child(leaf())
            .child(leaf())
            .child(leaf())
    }),
    ("RenderStack", || {
        box_node(Mounted::new(RenderStack::new()))
            .child(leaf())
            .child(
                leaf().with_stack_parent_data(StackParentData::new().with_top(8.0).with_left(16.0)),
            )
    }),
    ("RenderIndexedStack", || {
        box_node(Mounted::new(RenderIndexedStack::new().with_index(Some(1))))
            .child(leaf())
            .child(leaf())
    }),
    ("RenderFlow", || {
        box_node(RenderFlow::new(Rc::new(super::StepFlowDelegate {
            step: 10.0,
            opacity: flui_rendering::traits::PaintOpacity::new(0.5),
        })))
        .child(leaf())
        .child(leaf())
    }),
    ("RenderSpace3d", || {
        let places = [BackFace::Mirrored, BackFace::Hidden]
            .map(|back| Placement3d::new(Matrix4::rotation_y(0.4), back));
        box_node(RenderSpace3d::new(places.to_vec()).with_perspective(Some(600.0)))
            .child(leaf())
            .child(leaf())
    }),
    ("RenderTable", || {
        box_node(Mounted::new(RenderTable::new(vec![
            TrackSize::Flex(1.0);
            2
        ])))
        .child(leaf())
        .child(leaf())
        .child(leaf())
        .child(leaf())
    }),
    ("RenderGrid", || {
        // Two content columns of 50: the grid fits the larger window and overflows the smaller.
        box_node(Mounted::new(
            RenderGrid::new()
                .with_columns(vec![TrackSize::Intrinsic { flex: None }; 2])
                .with_column_gap(4.0),
        ))
        .child(leaf())
        .child(leaf())
        .child(leaf())
    }),
    ("RenderTheater", || {
        box_node(RenderTheater::new().with_skip_count(1))
            .child(leaf())
            .child(leaf())
    }),
    ("RenderOverflowBar", || {
        // Three children wider than the small window, so the row overflows into a column there.
        box_node(Mounted::new(RenderOverflowBar::new().with_spacing(4.0)))
            .child(leaf())
            .child(leaf())
            .child(leaf())
    }),
    ("RenderFirstThatFits", || {
        // The first alternative is wider than the larger window, so the second is shown in both.
        box_node(RenderFirstThatFits::new().with_axes(FitAxes::Horizontal))
            .child(box_node(RenderColoredBox::red(500.0, 40.0)))
            .child(leaf())
            .child(leaf())
    }),
    ("RenderToolbarItems", || {
        box_node(RenderToolbarItems::new(ToolbarItemsSplit::new()).with_expanded(true))
            .child(leaf())
            .child(leaf())
            .child(leaf())
    }),
    ("RenderToolbarPages", || {
        box_node(RenderToolbarPages::new(ToolbarPagesReport::new()))
            .child(leaf())
            .child(leaf())
            .child(leaf())
            .child(leaf())
    }),
    ("RenderAbsorbPointer", || {
        box_node(Mounted::new(RenderAbsorbPointer::new(true))).child(leaf())
    }),
    ("RenderContentShape", || {
        box_node(Mounted::new(RenderContentShape::new(HitShape::Oval))).child(leaf())
    }),
    ("RenderHitSlop", || {
        box_node(Mounted::new(RenderHitSlop::new(
            EdgeInsets::all(10.0),
            44.0,
        )))
        .child(leaf())
    }),
    ("RenderInputRegion", || {
        box_node(Mounted::new(RenderInputRegion::new(
            InputRegionKind::WindowMove,
        )))
        .child(leaf())
    }),
    ("RenderPressPassThrough", || {
        box_node(Mounted::new(RenderPressPassThrough::new(true))).child(leaf())
    }),
    ("RenderTapRegion", || {
        let registry = flui_interaction::pointer::TapRegionRegistry::new();
        let region = flui_interaction::testing::ScriptedTapRegion::register(&registry);
        box_node(Mounted::new(RenderTapRegion::new(
            region.id(),
            SubtreeAnchor::new(),
        )))
        .child(leaf())
    }),
    ("RenderTapRegionScope", || {
        box_node(Mounted::new(RenderTapRegionScope)).child(leaf())
    }),
    ("RenderIgnorePointer", || {
        let ignored = || Mounted::new(RenderIgnorePointer::new(true));
        in_viewport(sliver_node(ignored()).child(
            sliver_node(RenderSliverToBoxAdapter::new()).child(box_node(ignored()).child(leaf())),
        ))
    }),
    ("RenderIgnoreBaseline", || {
        box_node(Mounted::new(RenderIgnoreBaseline)).child(leaf())
    }),
    ("RenderListener", || {
        box_node(Mounted::new(RenderListener::new(HitTestBehavior::Opaque))).child(leaf())
    }),
    ("RenderInteractive", || {
        box_node(Mounted::new(RenderInteractive::new(RenderListener::new(
            HitTestBehavior::Opaque,
        ))))
        .child(leaf())
    }),
    ("RenderMouseRegion", || {
        box_node(Mounted::new(RenderMouseRegion::new())).child(leaf())
    }),
    ("RenderSliverCarousel", || {
        let layout = CarouselLayout::uncontained(100.0).expect("a positive extent");
        with_items(sliver_node(RenderSliverCarousel::new(
            CarouselConfig::new(layout, 0.0),
            12,
            CarouselItemFrames::new(),
        )))
    }),
    ("RenderSliverWheel", || {
        let extent = WheelItemExtent::try_new(50.0).expect("an extent in range");
        with_items(sliver_node(RenderSliverWheel::new(
            WheelConfig::new(extent),
            12,
        )))
    }),
    ("RenderSliverFixedExtentList", || {
        with_items(sliver_node(RenderSliverFixedExtentList::new(50.0, 12)))
    }),
    ("RenderSliverGrid", || {
        with_items(sliver_node(RenderSliverGrid::new(
            SliverGridDelegateWithFixedCrossAxisCount::new(2),
            12,
        )))
    }),
    ("RenderSliverPadding", || {
        in_viewport(sliver_node(RenderSliverPadding::symmetric(10.0, 4.0)).child(adapter()))
    }),
    ("RenderSliverMainAxisGroup", || {
        in_viewport(
            sliver_node(RenderSliverMainAxisGroup::new())
                .child(adapter())
                .child(adapter()),
        )
    }),
    ("RenderSliverCrossAxisGroup", || {
        in_viewport(
            sliver_node(RenderSliverCrossAxisGroup::new())
                .child(adapter())
                .child(adapter()),
        )
    }),
    ("RenderSliverToBoxAdapter", || in_viewport(adapter())),
    ("RenderSliverFillViewport", || {
        in_viewport(sliver_node(RenderSliverFillViewport::new(0.5)).child(leaf()))
    }),
    ("RenderSliverFillRemaining", || {
        in_viewport(sliver_node(RenderSliverFillRemaining::new()).child(leaf()))
    }),
    ("RenderSliverFillRemainingAndOverscroll", || {
        in_viewport(sliver_node(RenderSliverFillRemainingAndOverscroll::new()).child(leaf()))
    }),
    ("RenderSliverFillRemainingWithScrollable", || {
        in_viewport(sliver_node(RenderSliverFillRemainingWithScrollable::new()).child(leaf()))
    }),
    ("RenderSliverLayoutBuilder", || {
        in_viewport(
            sliver_node(RenderSliverLayoutBuilder::new(Rc::new(
                SliverConstraintsCell::new(SliverBuildInput::Dimensions),
            )))
            .child(adapter()),
        )
    }),
    ("RenderSliverFractionalPadding", || {
        in_viewport(
            sliver_node(
                RenderSliverFractionalPadding::try_new(0.1)
                    .expect("a finite nonnegative fraction is valid"),
            )
            .child(adapter()),
        )
    }),
    ("RenderSliverList", || {
        with_items(sliver_node(RenderSliverList::new(12, 50.0)))
    }),
    ("RenderSliverVariedExtentList", || {
        with_items(sliver_node(RenderSliverVariedExtentList::new(
            Rc::new(super::varied_extent::Extents::fixed(40.0)),
            12,
        )))
    }),
    ("RenderTreeSliver", || {
        with_items(sliver_node(RenderTreeSliver::new(
            super::tree_sliver::Tree::flat(12, 40.0).revision(),
            TreeIndentation::STANDARD,
        )))
    }),
    ("RenderViewport", || {
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            past_the_end(),
        ))
        .child(adapter())
    }),
    ("RenderShrinkWrappingViewport", || {
        box_node(RenderShrinkWrappingViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            past_the_end(),
        ))
        .child(adapter())
    }),
    ("RenderSingleChildViewport", || {
        box_node(RenderSingleChildViewport::with_offset(
            AxisDirection::TopToBottom,
            past_the_end(),
        ))
        .child(leaf())
    }),
    ("RenderWrap", || {
        box_node(Mounted::new(RenderWrap::new().with_run_spacing(10.0)))
            .child(leaf())
            .child(leaf())
            .child(leaf())
    }),
    ("RenderIntrinsicWidth", || {
        box_node(Mounted::new(RenderIntrinsicWidth::unconstrained())).child(leaf())
    }),
    ("RenderIntrinsicHeight", || {
        box_node(Mounted::new(RenderIntrinsicHeight::new())).child(leaf())
    }),
    ("RenderConstrainedOverflowBox", || {
        box_node(Mounted::new(RenderConstrainedOverflowBox::centered())).child(leaf())
    }),
    ("RenderSizedOverflowBox", || {
        box_node(Mounted::new(RenderSizedOverflowBox::centered(80.0, 60.0))).child(leaf())
    }),
    ("RenderConstraintsTransformBox", || {
        box_node(Mounted::new(RenderConstraintsTransformBox::new(
            Alignment::CENTER,
            None,
            Clip::None,
        )))
        .child(leaf())
    }),
    ("RenderRotatedBox", || {
        box_node(Mounted::new(RenderRotatedBox::new(1))).child(leaf())
    }),
    ("RenderAnimatedSize", || {
        box_node(Mounted::new(RenderAnimatedSize::new(
            size_motion(),
            linear_run(),
        )))
        .child(leaf())
    }),
    ("RenderSliverScrollingPersistentHeader", || {
        header(RenderSliverScrollingPersistentHeader::new(40.0, 120.0))
    }),
    ("RenderSliverPinnedPersistentHeader", || {
        header(RenderSliverPinnedPersistentHeader::new(40.0, 120.0))
    }),
    ("RenderSliverFloatingPersistentHeader", || {
        header(RenderSliverFloatingPersistentHeader::new(40.0, 120.0, None))
    }),
    ("RenderSliverFloatingPinnedPersistentHeader", || {
        header(RenderSliverFloatingPinnedPersistentHeader::new(
            40.0, 120.0, None,
        ))
    }),
    ("RenderPinnedHeaderSliver", || {
        header(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
    }),
    ("RenderSliverFloatingHeader", || {
        header(RenderSliverFloatingHeader::new(
            HeaderFrameRecord::new(),
            None,
        ))
    }),
    ("RenderSliverResizingHeader", || {
        in_viewport(
            sliver_node(RenderSliverResizingHeader::new(
                HeaderFrameRecord::new(),
                HeaderPrototypes {
                    min_extent: true,
                    max_extent: false,
                },
            ))
            .child(box_node(RenderColoredBox::red(300.0, 1000.0)))
            .child(leaf()),
        )
    }),
];

/// The `Configuration` records of `tree` mounted and not laid out, laid out under the first
/// constraints, then laid out again under the second.
fn configurations(tree: BuildTree) -> [String; 3] {
    let [first, second] = constraints();
    let mut run = RenderTester::mount(tree())
        .with_constraints(first)
        .run_mount();
    let mounted = seam::configuration(run.owner());
    run.relayout();
    let laid_out = seam::configuration(run.owner());
    run.owner_mut().set_root_constraints(Some(second));
    run.relayout();
    [mounted, laid_out, seam::configuration(run.owner())]
}

/// Every render object prints one `Configuration` record before its first layout, after it,
/// and after a layout under other constraints: a value its layout writes is a fact of the node,
/// not a field of its description.
///
/// Fails if a type's `inspect` writes a value its layout computed (a count of children laid
/// out, an overflow, a pending correction), or if a type has no row.
#[test]
fn a_layout_leaves_the_configuration_as_it_was() {
    let mut types = RENDER_OBJECT_TYPES.to_vec();
    types.sort_unstable();
    let mut rows = ROWS.iter().map(|(name, _)| *name).collect::<Vec<&str>>();
    rows.sort_unstable();
    let differing = ROWS
        .iter()
        .filter_map(|(name, tree)| {
            let [mounted, laid_out, relaid] = configurations(*tree);
            assert!(
                line_of(&mounted, name).is_some(),
                "the row of {name} holds a node of that type:\n{mounted}"
            );
            (mounted != laid_out || laid_out != relaid)
                .then(|| format!("{name}:\n{mounted}---\n{laid_out}---\n{relaid}"))
        })
        .collect::<Vec<String>>();
    assert!(
        differing.is_empty(),
        "a layout changed what these types describe themselves by:\n{}",
        differing.join("\n")
    );
    assert_eq!(
        rows, types,
        "a row for each render object type, and one only"
    );
}

/// What each type's layout computes beyond its geometry, as the `Layout` record prints it after
/// a layout of the type's row under the first constraints: the type, the fact's name and its
/// value.
const LAYOUT_FACTS: &[(&str, &str, &str)] = &[
    ("RenderLayoutBuilder", "published_min_width", "0"),
    ("RenderLayoutBuilder", "published_min_height", "0"),
    ("RenderLayoutBuilder", "published_max_width", "400"),
    ("RenderLayoutBuilder", "published_max_height", "300"),
    (
        "RenderSliverLayoutBuilder",
        "published_cross_axis_extent",
        "400",
    ),
    (
        "RenderSliverLayoutBuilder",
        "published_viewport_main_axis_extent",
        "300",
    ),
    ("RenderToolbarItems", "row_len", "2"),
    ("RenderToolbarPages", "page_count", "1"),
    ("RenderFirstThatFits", "shown", "1"),
    ("RenderGrid", "has_visual_overflow", "false"),
    ("RenderSliverClipRect", "clip", "0,0 400x40"),
    ("RenderSliverClipRRect", "clip", "0,0 400x40"),
    ("RenderDecoratedSliver", "decoration_rect", "0,0 400x40"),
    ("RenderSliverCarousel", "shown", "5"),
    ("RenderSliverWheel", "shown", "5"),
    ("RenderSliverFixedExtentList", "shown", "11"),
    ("RenderSliverGrid", "shown", "6"),
    ("RenderSliverList", "shown", "12"),
    ("RenderSliverList", "pending_correction", "0"),
    ("RenderSliverVariedExtentList", "shown", "12"),
    ("RenderSliverVariedExtentList", "exact", "true"),
    ("RenderSliverVariedExtentList", "pending_correction", "0"),
    ("RenderTreeSliver", "shown", "12"),
    ("RenderTreeSliver", "exact", "true"),
    ("RenderTreeSliver", "pending_correction", "0"),
    ("RenderPinnedHeaderSliver", "measured", "true"),
    ("RenderPinnedHeaderSliver", "max_extent", "1000"),
    ("RenderSliverResizingHeader", "shown", "1"),
    ("RenderSliverResizingHeader", "measured", "true"),
    ("RenderSliverResizingHeader", "min_extent", "40"),
    ("RenderSliverFloatingHeader", "measured", "true"),
    ("RenderSliverFloatingHeader", "max_extent", "1000"),
    ("RenderSliverFloatingHeader", "effective_scroll_offset", "0"),
    ("RenderSliverMainAxisGroup", "laid_out_children", "2"),
    ("RenderViewport", "scroll_offset", "0"),
    ("RenderShrinkWrappingViewport", "scroll_offset", "0"),
    ("RenderShrinkWrappingViewport", "shrink_wrap_extent", "40"),
    ("RenderSingleChildViewport", "scroll_offset", "0"),
    ("RenderWrap", "has_visual_overflow", "false"),
    ("RenderAnimatedSize", "state", "Start"),
    (
        "RenderSliverFloatingPersistentHeader",
        "effective_scroll_offset",
        "0",
    ),
    (
        "RenderSliverFloatingPinnedPersistentHeader",
        "effective_scroll_offset",
        "0",
    ),
];

/// The line of the first node of `kind` in `record`, its indent cut.
fn line_of<'r>(record: &'r str, kind: &str) -> Option<&'r str> {
    record.lines().map(str::trim_start).find(|line| {
        line.strip_prefix(kind)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '<']))
    })
}

/// What a type's layout computes is printed in the `Layout` record and not in the
/// `Configuration` record, for each value a type writes in `inspect_layout`; and a layout
/// builder's `needs_build`, which says what its children owe, is a fact of the node that
/// neither record prints.
///
/// Fails if a type stops reporting a value its layout computed, writes it in `inspect` again,
/// or if `needs_build` leaves the facts a record leaves out.
#[test]
fn what_a_layout_computes_is_a_fact_of_the_node() {
    let [first, _] = constraints();
    let mut missing = Vec::new();
    for (kind, name, value) in LAYOUT_FACTS {
        let (_, tree) = ROWS
            .iter()
            .find(|(row, _)| row == kind)
            .expect("each type in the table has a row");
        let mut run = RenderTester::mount(tree())
            .with_constraints(first)
            .run_mount();
        run.relayout();
        let layout = seam::layout(run.owner());
        let configuration = seam::configuration(run.owner());
        let printed = format!("{name}={value}");
        let in_layout = line_of(&layout, kind)
            .is_some_and(|line| line.split("  ").any(|field| field == printed));
        let in_configuration =
            line_of(&configuration, kind).is_some_and(|line| line.contains(&format!("  {name}=")));
        if !in_layout || in_configuration {
            missing.push(format!(
                "{kind} {name}={value}:\n{}\n{}",
                line_of(&layout, kind).unwrap_or("no layout line"),
                line_of(&configuration, kind).unwrap_or("no configuration line"),
            ));
        }
    }
    assert!(
        missing.is_empty(),
        "these layout facts are not where they belong:\n{}",
        missing.join("\n")
    );

    let (_, tree) = ROWS
        .iter()
        .find(|(row, _)| *row == "RenderLayoutBuilder")
        .expect("the layout builder has a row");
    let mut run = RenderTester::mount(tree())
        .with_constraints(first)
        .run_mount();
    run.relayout();
    let builder = flui_rendering::testing::inspect::render_snapshot(run.owner());
    let builder = builder
        .find_by_kind("RenderLayoutBuilder")
        .unique()
        .expect("one layout builder");
    assert!(
        builder.fact("needs_build").is_some(),
        "the builder reports what its children owe"
    );
    for record in [seam::layout(run.owner()), seam::configuration(run.owner())] {
        assert!(!record.contains("needs_build"), "{record}");
    }
}

/// A sliver layout builder describes what it is built from, its dimensions or its whole
/// constraints, and reports what its child owes as a fact of the node: its first layout asks
/// for a build, and a commit of what it published settles it.
///
/// Fails if `input` names the other form, or if `needs_build` does not follow the cell.
#[test]
fn a_sliver_layout_builder_describes_what_it_is_built_from() {
    let [first, _] = constraints();
    for (input, label) in [
        (SliverBuildInput::Dimensions, "dimensions"),
        (SliverBuildInput::Constraints, "constraints"),
    ] {
        let cell = Rc::new(SliverConstraintsCell::new(input));
        let mut run = RenderTester::mount(in_viewport(
            sliver_node(RenderSliverLayoutBuilder::new(Rc::clone(&cell))).child(adapter()),
        ))
        .with_constraints(first)
        .run_mount();
        run.relayout();
        let needs_build = |run: &flui_rendering::testing::LayoutRun| {
            let snapshot = flui_rendering::testing::inspect::render_snapshot(run.owner());
            let builder = snapshot
                .find_by_kind("RenderSliverLayoutBuilder")
                .unique()
                .expect("one sliver layout builder");
            assert_eq!(builder.get::<&str>("input").ok(), Some(label));
            builder.fact_as::<bool>("needs_build").ok()
        };
        assert_eq!(needs_build(&run), Some(true), "{label}: the first layout");
        cell.commit();
        assert_eq!(needs_build(&run), Some(false), "{label}: committed");
    }
}

/// A column of a paragraph and an editable field, each publishing two carets on links of its own.
fn led() -> TreeNode {
    let ends = || {
        [0, 4].map(|at| {
            let caret = AnchoredText::Caret(TextPosition::downstream(at));
            TextLeader::new(LayerLink::new(), caret)
        })
    };
    let mut paragraph = RenderParagraph::new(TextSpan::new("selected"), TextDirection::Ltr);
    let _ = paragraph.set_leaders(&ends());
    let mut editable = RenderEditable::new("edit me", TextStyle::default(), TextDirection::Ltr);
    let _ = editable.set_leaders(&ends());
    box_node(Mounted::new(RenderFlex::column()))
        .child(box_node(paragraph))
        .child(box_node(editable))
}

/// A place in a text names its link by the order the record met it in, as a leader's link
/// does: the process minted the link, so two mounts print one record.
///
/// Fails if a text prints the id the process minted, or prints nothing for a link it holds.
#[test]
fn a_text_names_the_links_of_its_leaders_by_where_they_were_met() {
    let [first, _] = constraints();
    let records = [led(), led()].map(|tree| {
        let run = RenderTester::mount(tree)
            .with_constraints(first)
            .run_mount();
        seam::configuration(run.owner())
    });
    assert_eq!(records[0], records[1]);
    let leaders = |kind: &str| {
        line_of(&records[0], kind).map(|line| {
            line.split("  ")
                .filter(|field| field.starts_with("leaders="))
                .collect::<Vec<&str>>()
        })
    };
    assert_eq!(
        leaders("RenderParagraph"),
        Some(vec!["leaders=[LayerLink#1, LayerLink#2]"]),
        "{}",
        records[0]
    );
    assert_eq!(
        leaders("RenderEditable"),
        Some(vec!["leaders=[LayerLink#3, LayerLink#4]"]),
        "{}",
        records[0]
    );
}

/// A viewport's scroll offset is a fact of its layout: the position owns the offset and moves it
/// between layouts, so the viewport reports the offset its last layout laid the slivers out at,
/// the offset each sliver's constraints carry, and an offset written since reads as the old one
/// until the next layout uses it. The configuration describes no offset, and a node no layout
/// reached reports no layout result.
///
/// Fails if a viewport describes the offset as it stands, reports it as configuration, stops
/// reporting what its layout used, or if a node reports what its layout computed before a
/// layout ran.
#[test]
fn a_scroll_offset_is_read_from_what_the_layout_laid_out() {
    let [first, _] = constraints();
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut list = sliver_node(RenderSliverFixedExtentList::new(50.0, 12));
    for index in 0..12 {
        list = list.child(
            leaf().with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                SliverMultiBoxAdaptorParentData::new(index),
            )),
        );
    }
    let viewport = box_node(RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        position,
    ))
    .child(list);
    let mut run = RenderTester::mount(viewport)
        .with_constraints(first)
        .run_mount();
    // The offset the list's constraints carry, the children it shows, and the offset the
    // viewport's line reports.
    let read = |run: &flui_rendering::testing::LayoutRun| {
        let layout = seam::layout(run.owner());
        let line = line_of(&layout, "RenderSliverFixedExtentList")
            .expect("the list has a line")
            .to_owned();
        let offset = line
            .split("scroll_offset: ")
            .nth(1)
            .and_then(|rest| rest.split(',').next())
            .map(str::to_owned);
        let shown = line
            .split("  ")
            .find_map(|field| field.strip_prefix("shown="))
            .map(str::to_owned);
        let viewport = line_of(&layout, "RenderViewport").and_then(|line| {
            line.split("  ")
                .find_map(|field| field.strip_prefix("scroll_offset="))
                .map(str::to_owned)
        });
        (offset, shown, viewport, layout)
    };
    let (offset, shown, viewport, _) = read(&run);
    assert_eq!(
        (offset, shown, viewport),
        (None, None, None),
        "no layout has run, so nothing was computed"
    );
    run.relayout();
    let (offset, _, viewport, layout) = read(&run);
    assert_eq!(offset.as_deref(), Some("0.0"), "{layout}");
    assert_eq!(viewport.as_deref(), Some("0"), "{layout}");

    writer.set_pixels(30.0, OffsetWriteCause::Programmatic);
    let (offset, _, viewport, layout) = read(&run);
    assert_eq!(
        (offset.as_deref(), viewport.as_deref()),
        (Some("0.0"), Some("0")),
        "an offset written since the layout is not its result:\n{layout}"
    );
    let configuration = seam::configuration(run.owner());
    assert!(
        line_of(&configuration, "RenderViewport")
            .is_some_and(|line| !line.contains("scroll_offset")),
        "a viewport's configuration describes no offset:\n{configuration}"
    );
    // The write queues the viewport's layout for the next frame; the harness marks it here.
    let root = run.root();
    run.owner_mut().mark_needs_layout(root);
    run.relayout();
    let (offset, _, viewport, layout) = read(&run);
    assert_eq!(
        (offset.as_deref(), viewport.as_deref()),
        (Some("30.0"), Some("30")),
        "{layout}"
    );
}

/// A row of [`an_annotation_describes_what_it_annotates`]: a tree holding a node of `kind`, and
/// a field its `Configuration` line writes.
struct Annotated {
    kind: &'static str,
    tree: fn() -> TreeNode,
    field: &'static str,
}

impl Annotated {
    fn new(kind: &'static str, tree: fn() -> TreeNode, field: &'static str) -> Self {
        Self { kind, tree, field }
    }
}

/// Each render object that hands the semantics phase a configuration describes it, so a
/// `Configuration` record moves when what it annotates changes, and the `Semantics` seam is not
/// blamed for an annotation the element left behind (ADR-0406 §1).
///
/// Fails if a row's object leaves out of its description the value its row sets.
#[test]
fn an_annotation_describes_what_it_annotates() {
    let rows = [
        Annotated::new(
            "RenderSemanticsAnnotations",
            || {
                super::annotated(RenderSemanticsAnnotations::from_configuration(
                    super::labelled("Save"),
                ))
                .child(leaf())
            },
            "label=\"Save\"",
        ),
        Annotated::new(
            "RenderSemanticsAnnotations",
            || {
                let mut route = SemanticsConfiguration::new();
                route.set_scopes_route(true);
                super::annotated(RenderSemanticsAnnotations::from_configuration(route))
                    .child(leaf())
            },
            "scopes_route=true",
        ),
        Annotated::new(
            "RenderSemanticsAnnotations",
            || {
                let annotations = RenderSemanticsAnnotations::default().with_custom_actions(
                    0,
                    vec![GatedCustomAction::new(
                        "Archive",
                        SemanticsActionHandler::new(|_| {}),
                        None,
                    )],
                );
                super::annotated(annotations).child(leaf())
            },
            "gated_custom_actions=[\"Archive\"]",
        ),
        Annotated::new(
            "RenderSliverSemanticsAnnotations",
            || {
                in_viewport(
                    sliver_node(Mounted::new(
                        RenderSliverSemanticsAnnotations::from_configuration(super::labelled(
                            "List",
                        )),
                    ))
                    .child(adapter()),
                )
            },
            "label=\"List\"",
        ),
        Annotated::new(
            "RenderSliverSemanticsAnnotations",
            || {
                let annotations = Mounted::new(
                    RenderSliverSemanticsAnnotations::default().with_exclude_descendants(true),
                );
                in_viewport(sliver_node(annotations).child(adapter()))
            },
            "exclude_descendants=true",
        ),
        Annotated::new(
            "RenderMergeSemantics",
            || {
                let merge = Mounted::new(
                    RenderMergeSemantics::default().with_identifier(Some(Arc::from("merged"))),
                );
                box_node(merge).child(leaf())
            },
            "identifier=\"merged\"",
        ),
        Annotated::new(
            "RenderInteractive",
            || {
                let interactive =
                    RenderInteractive::new(RenderListener::new(HitTestBehavior::Opaque))
                        .with_semantics(Some(RenderSemanticsAnnotations::from_configuration(
                            super::labelled("Tap"),
                        )));
                box_node(Mounted::new(interactive)).child(leaf())
            },
            "label=\"Tap\"",
        ),
    ];
    let [first, _] = constraints();
    for Annotated { kind, tree, field } in rows {
        let run = RenderTester::mount(tree())
            .with_constraints(first)
            .run_mount();
        let record = seam::configuration(run.owner());
        let line = line_of(&record, kind)
            .unwrap_or_else(|| panic!("the row of {kind} holds a node of that type:\n{record}"));
        assert!(
            line.split("  ").any(|written| written == field),
            "{kind} writes {field}: {line}"
        );
    }
}
