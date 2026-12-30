//! Rows of the shown answer (`crates/flui-objects/src/shown.rs`): what a layout
//! decided to show of its children is one record. For an overflow box, paint
//! and the reported clip read it and through it semantics and the input
//! regions; its hit testing reads none of it, since a box hit test is bounded
//! by the box's size, clipped or not. For a lazy sliver, paint, hit testing,
//! the semantics visit and the reported clip all read it.
//!
//! The overflow boxes (`RenderWrap`,
//! `RenderGrid`, and the configurations `RenderStack`, `RenderIndexedStack`,
//! `RenderAnimatedSize`, `RenderAnimatedInset`,
//! `RenderFittedBox` and `RenderConstraintsTransformBox`) are each built by an
//! [`OverflowBox`] over the same content: a 200×200
//! unclipped stack holding `target`, which lies partly outside the 100×100
//! box, and `wholly`, which lies wholly outside it. Each child is a labelled
//! semantics container over a system-gesture-exclusion input region over a
//! colored leaf, so one child is seen by paint, hits, semantics and regions.
//! The hosts put the box at the root's origin, alone or as the first sliver
//! of an unscrolled viewport, so the box's coordinates are the root's.
//!
//! The lazy slivers (`RenderSliverList`, `RenderSliverVariedExtentList`,
//! `RenderSliverFixedExtentList`, `RenderSliverGrid`, `RenderSliverCarousel`,
//! `RenderTreeSliver`, `RenderSliverWheel`) are
//! each a [`LazySliverKeeper`], mounted by the same hosts in a 300×300 viewport
//! whose item at index 0 is such a child. The resizing header
//! (`RenderSliverResizingHeader`) is a [`ResizingHeaderKeeper`] whose one
//! child is such a child, in the same viewport.
//!
//! `RenderFirstThatFits` keeps the shown answer of a box that shows one of its
//! children: its paint, hit testing, semantics visit and actual baseline read
//! it. Its shared row is driven by a [`FirstThatFitsKeeper`] over three such
//! children, `target` in the one it shows.
//!
//! `RenderParagraph` and `RenderEditable` keep the shown answer of a text that places the children
//! it embeds.
//! Its shared row is driven by a [`ParagraphKeeper`] whose first child is `target`.
//!
//! `RenderSingleChildViewport` is an overflow box with no clip to set and a semantics clip of its
//! own, so its shared row is driven by a [`SingleChildViewportKeeper`], and what it adds to an
//! overflow box is in `single_child_viewport.rs`.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::__runtime::VsyncDriver;
use flui_animation::{ConstantAnimation, MotionSpec, SharedCurve, SpringDescription, curves};
use flui_foundation::geometry::{Axis, Offset, Point, RRect, Rect, RelativeRect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, RenderId, TextDirection};
use flui_objects::{
    CarouselConfig, CarouselGeometry, CarouselItemFrames, CarouselLayout, HeaderFrameRecord,
    HeaderPrototypes, RenderAlign, RenderAnimatedInset, RenderAnimatedSize, RenderBaseline,
    RenderClipRect, RenderColoredBox, RenderConstrainedBox, RenderConstraintsTransformBox,
    RenderEditable, RenderFirstThatFits, RenderFittedBox, RenderGrid, RenderIgnorePointer,
    RenderIndexedStack, RenderInputRegion, RenderParagraph, RenderPinnedHeaderSliver,
    RenderSemanticsAnnotations, RenderSingleChildViewport, RenderSizedBox, RenderSliverCarousel,
    RenderSliverClip, RenderSliverClipRRect, RenderSliverFixedExtentList, RenderSliverGrid,
    RenderSliverList, RenderSliverResizingHeader, RenderSliverToBoxAdapter,
    RenderSliverVariedExtentList, RenderSliverWheel, RenderStack, RenderToolbarItems,
    RenderToolbarPages, RenderTreeSliver, RenderViewport, RenderWrap, SizeMotion, SizeMotionHandle,
    ToolbarItemsSplit, ToolbarPagesReport, TrackSize, TreeIndentation, WheelConfig,
    WheelItemExtent,
};
use flui_painting::paint::Clip;
use flui_painting::styling::{BorderRadius, BorderRadiusExt, Color};
use flui_painting::typography::{
    PlaceholderAlignment, PlaceholderSpan, TextOverflow, TextSpan, TextStyle,
};
use flui_painting::{Alignment, BoxFit};
use flui_rendering::constraints::{AxisDirection, BoxConstraints, SliverConstraints};
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::delegates::{
    SliverGridDelegate, SliverGridDelegateWithFixedCrossAxisCount, SliverGridLayout,
};
use flui_rendering::input_regions::{InputRegion, InputRegionKind};
use flui_rendering::layout::{BoxLayout, Mounted};
use flui_rendering::parent_data::{
    BoxParentData, SliverMultiBoxAdaptorParentData, StackParentData,
};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, inspect, sliver_node,
};
use flui_rendering::traits::{RenderBox, RenderSliver, TextBaseline};
use flui_rendering::view::ScrollPosition;
use flui_rendering::{RenderError, RenderResult};
use flui_semantics::{SemanticsAction, SemanticsActionHandler, SemanticsConfiguration};

use super::{
    LazySliver, annotated, announced_labels, code_of, labelled, names_whole_identifier,
    records_a_clip, tree_sliver, varied_extent, viewport_with_scroll,
};

// ============================================================================
// The content every overflow box lays out
// ============================================================================

/// The box every [`OverflowBox`] lays out to, at the root's origin.
const BOX: Rect = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);
/// Where `target` lies in the box's coordinates: partly outside, below.
const TARGET: Rect = Rect::from_ltrb(30.0, 80.0, 70.0, 120.0);
/// The part of `target` inside the box.
const TARGET_INSIDE: Rect = Rect::from_ltrb(30.0, 80.0, 70.0, 100.0);
/// Where `wholly` lies in the box's coordinates: wholly outside, below.
const WHOLLY: Rect = Rect::from_ltrb(30.0, 150.0, 70.0, 190.0);
/// The region every content child reports.
const EXCLUSION: InputRegionKind = InputRegionKind::SystemGestureExclusion;

/// A semantics container labelled `label` over an input region over `leaf`,
/// the leaf labelled `label` for hit testing: one child seen by paint, hits,
/// semantics and regions.
pub(super) fn seen_child(label: &'static str, leaf: TreeNode) -> TreeNode {
    annotated(RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true))
        .child(box_node(Mounted::new(RenderInputRegion::new(EXCLUSION))).child(leaf.label(label)))
}

/// A [`seen_child`] of the content stack, positioned at `at`'s top left.
fn content_child(label: &'static str, leaf: TreeNode, at: Rect) -> TreeNode {
    seen_child(label, leaf).with_stack_parent_data(
        StackParentData::new()
            .with_left(at.left())
            .with_top(at.top()),
    )
}

/// A colored leaf of `rect`'s size.
fn leaf_of(rect: Rect) -> TreeNode {
    box_node(RenderColoredBox::red(rect.width(), rect.height()))
}

/// A 200×200 unclipped stack holding `target` over `target_leaf` and
/// `wholly`; a box's child constraints may narrow it (a horizontal wrap gives
/// it the box's width), which keeps both children where they are.
fn content(target_leaf: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderConstrainedBox::new(
        BoxConstraints::tight(Size::new(200.0, 200.0)),
    )))
    .label("content")
    .child(
        box_node(Mounted::new(
            RenderStack::new().with_clip_behavior(Clip::None),
        ))
        .child(content_child("target", target_leaf, TARGET))
        .child(content_child("wholly", leaf_of(WHOLLY), WHOLLY)),
    )
}

/// A child that lies inside every box: a 50×50 leaf labelled `leaf` at the
/// box's top left.
fn inside_child(leaf: TreeNode) -> TreeNode {
    leaf.label("leaf")
}

/// One overflow box under test.
#[derive(Clone, Copy)]
struct OverflowBox {
    name: &'static str,
    /// The box over `child`, clipping by `clip`, labelled `box` and wrapped
    /// in the constraints that size it to [`BOX`]: `child` at the box's top
    /// left, laid out at its own size where the box lets it.
    over: fn(Clip, TreeNode) -> TreeNode,
    /// The box over a `child` that lies inside it, sized as `over` sizes it.
    /// It is `over` for each box but the animated inset, whose child's
    /// rectangle the insets set alone: `over` sets insets that put any child
    /// partly outside, this one sets none.
    inside: fn(Clip, TreeNode) -> TreeNode,
    /// The box's `has_visual_overflow()`.
    overflows: fn(&PipelineOwner, RenderId) -> bool,
    /// The box's `describe_approximate_paint_clip` for its first child.
    clip_of: fn(&PipelineOwner, RenderId, Size) -> Option<Rect>,
    /// Takes the box's early exit from a mounted `over` (no child, a hidden
    /// index).
    empty: fn(&mut FrameRun),
    /// Changes the clip behaviour of the box labelled `box` through its
    /// setter, applying the impact the setter reports.
    set_clip: fn(&mut FrameRun, Clip),
}

/// The [`OverflowBox`] of the render type `$ty`, which `$over` builds.
macro_rules! overflow_box {
    ($name:literal, $ty:ty, $over:expr, $empty:expr) => {
        OverflowBox {
            name: $name,
            over: $over,
            inside: $over,
            overflows: |owner: &PipelineOwner, id: RenderId| {
                owner
                    .render_object::<$ty>(id)
                    .expect("the box is the type under test")
                    .has_visual_overflow()
            },
            clip_of: |owner: &PipelineOwner, id: RenderId, size: Size| {
                RenderBox::describe_approximate_paint_clip(
                    owner
                        .render_object::<$ty>(id)
                        .expect("the box is the type under test"),
                    0,
                    size,
                )
            },
            empty: $empty,
            set_clip: |run: &mut FrameRun, clip: Clip| {
                let id = run.id("box");
                flui_rendering::testing::update_render_object::<$ty>(
                    run.owner_mut(),
                    id,
                    |object| object.set_clip_behavior(clip),
                );
            },
        }
    };
}

/// The [`OverflowBox`] of a configuration `$ty`, which keeps no answer apart from its clip:
/// it overflows where it cuts, so not under `Clip::None`. `$with_clip` is the configuration
/// with another clip.
macro_rules! configured_overflow_box {
    ($name:literal, $ty:ty, $over:expr, $with_clip:expr) => {
        OverflowBox {
            name: $name,
            over: $over,
            inside: $over,
            overflows: |owner: &PipelineOwner, id: RenderId| {
                let size = owner
                    .render_tree()
                    .get(id)
                    .and_then(|node| node.as_box()?.state().geometry())
                    .unwrap_or(BOX.size());
                clip_of_configured::<$ty>(owner, id, size).is_some()
            },
            clip_of: clip_of_configured::<$ty>,
            empty: remove_the_child,
            set_clip: |run: &mut FrameRun, clip: Clip| {
                let id = run.id("box");
                let with_clip: fn(&$ty, Clip) -> $ty = $with_clip;
                flui_rendering::testing::update_render_object::<Mounted<$ty>>(
                    run.owner_mut(),
                    id,
                    |object| {
                        let mut next = with_clip(object.configuration(), clip);
                        object.update(&mut next)
                    },
                );
            },
        }
    };
}

/// The clip the box tells of the children it shows, or would of one where it has none.
fn clip_of_configured<T: BoxLayout>(
    owner: &PipelineOwner,
    id: RenderId,
    size: Size,
) -> Option<Rect> {
    let object = owner
        .render_object::<Mounted<T>>(id)
        .expect("the box is the type under test");
    (0..owner.render_tree().children(id).len().max(1)).find_map(|slot| {
        flui_rendering::traits::RenderObject::<BoxProtocol>::describe_approximate_paint_clip(
            object, slot, size,
        )
    })
}

/// The constraints that size every box but the animated one to [`BOX`].
fn tight_box(object: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderConstrainedBox::new(
        BoxConstraints::tight(BOX.size()),
    )))
    .child(object.label("box"))
}

/// Takes away the box's only child.
fn remove_the_child(run: &mut FrameRun) {
    let child = run
        .try_id("content")
        .or_else(|| run.try_id("leaf"))
        .expect("the box has a child to take away");
    assert!(run.owner_mut().remove_render_object(child) > 0);
}

fn stack(clip: Clip, child: TreeNode) -> TreeNode {
    tight_box(
        box_node(Mounted::new(RenderStack::new().with_clip_behavior(clip))).child(
            child.with_stack_parent_data(StackParentData::new().with_left(0.0).with_top(0.0)),
        ),
    )
}

fn indexed_stack(clip: Clip, child: TreeNode) -> TreeNode {
    tight_box(
        box_node(Mounted::new(RenderIndexedStack::of(
            RenderStack::new().with_clip_behavior(clip),
        )))
        .child(child.with_stack_parent_data(StackParentData::new().with_left(0.0).with_top(0.0))),
    )
}

fn hide_the_index(run: &mut FrameRun) {
    let id = run.id("box");
    flui_rendering::testing::update_render_object::<Mounted<RenderIndexedStack>>(
        run.owner_mut(),
        id,
        |stack| stack.update(&mut stack.configuration().clone().with_index(None)),
    );
}

fn wrap(clip: Clip, child: TreeNode) -> TreeNode {
    tight_box(box_node(Mounted::new(RenderWrap::new().with_clip_behavior(clip))).child(child))
}

/// A wrap that stops after two runs and has an indicator, over `child`,
/// which fills the first run, then a 60×20 leaf `spare` it shows beside its
/// indicator in the second run, a 60×20 leaf `second` it hides, and the
/// 30×20 indicator `more`.
fn wrap_that_stops(clip: Clip, child: TreeNode) -> TreeNode {
    tight_box(
        box_node(Mounted::new(
            RenderWrap::new()
                .with_clip_behavior(clip)
                .with_max_runs(NonZeroUsize::new(2))
                .with_indicator(true),
        ))
        .child(child)
        .child(leaf_of(Rect::from_ltrb(0.0, 0.0, 60.0, 20.0)).label("spare"))
        .child(leaf_of(Rect::from_ltrb(0.0, 0.0, 60.0, 20.0)).label("second"))
        .child(leaf_of(Rect::from_ltrb(0.0, 0.0, 30.0, 20.0)).label("more")),
    )
}

/// Takes away every child of a [`wrap_that_stops`].
fn remove_every_child(run: &mut FrameRun) {
    for label in ["content", "spare", "second", "more"] {
        let child = run.id(label);
        assert!(run.owner_mut().remove_render_object(child) > 0);
    }
}

fn fitted_box(clip: Clip, child: TreeNode) -> TreeNode {
    tight_box(
        box_node(Mounted::new(RenderFittedBox::new(
            BoxFit::None,
            Alignment::TOP_LEFT,
            clip,
        )))
        .child(child),
    )
}

/// A size motion whose owner is gone: its value stays at zero and it refuses
/// every resize.
fn released_motion() -> SizeMotionHandle {
    SizeMotion::new(None).handle()
}

fn linear_run() -> MotionSpec {
    MotionSpec::Curve {
        duration: Duration::from_millis(100),
        curve: SharedCurve::new(curves::LINEAR),
    }
}

/// A motion whose run cannot be represented, so that a ticked size refuses every resize by it: a
/// spring of ω = 1e154 is admitted (ω² is finite), but a displacement times ω² is not.
fn refused_run() -> MotionSpec {
    let stiff = SpringDescription::with_damping_ratio(1e-300, 1e8, 1.0)
        .expect("ω = 1e154 and ω² are finite");
    MotionSpec::Spring(stiff)
}

/// A box whose shown size stays at zero, its owner gone, so it keeps the
/// least size its constraints allow (100×100) while its child is larger.
fn animated_size(clip: Clip, child: TreeNode) -> TreeNode {
    animated_size_over(clip, Alignment::TOP_LEFT, child)
}

/// [`animated_size`] clipping by `Clip::HardEdge`, its child aligned by
/// `alignment`.
fn animated_size_aligned(alignment: Alignment, child: TreeNode) -> TreeNode {
    animated_size_over(Clip::HardEdge, alignment, child)
}

fn animated_size_over(clip: Clip, alignment: Alignment, child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderConstrainedBox::new(
        BoxConstraints::new(100.0, 200.0, 100.0, 200.0),
    )))
    .child(
        box_node(Mounted::new(
            RenderAnimatedSize::new(released_motion(), linear_run())
                .with_alignment(alignment)
                .with_clip_behavior(clip),
        ))
        .label("box")
        .child(child),
    )
}

fn constraints_transform_box(clip: Clip, child: TreeNode) -> TreeNode {
    tight_box(
        box_node(Mounted::new(RenderConstraintsTransformBox::new(
            Alignment::TOP_LEFT,
            None,
            clip,
        )))
        .child(child),
    )
}

/// An animated inset at the constant `rect` over `child`, clipping by
/// `clip`, sized to [`BOX`].
fn animated_inset_at(rect: RelativeRect, clip: Clip, child: TreeNode) -> TreeNode {
    let rect = Rc::new(ConstantAnimation::new(rect));
    tight_box(box_node(Mounted::new(RenderAnimatedInset::new(rect, clip))).child(child))
}

/// An animated inset whose right and bottom insets are -100: its child is
/// laid out at 200×200 at the box's top left, partly outside the box
/// whatever it holds.
fn animated_inset(clip: Clip, child: TreeNode) -> TreeNode {
    animated_inset_at(
        RelativeRect::from_ltrb(0.0, 0.0, -100.0, -100.0),
        clip,
        child,
    )
}

/// An animated inset with no insets: its child fills the box.
fn animated_inset_filled(clip: Clip, child: TreeNode) -> TreeNode {
    animated_inset_at(RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0), clip, child)
}

/// A grid of one flex column and one content row over `child`: the column is the box's width,
/// and the row is as tall as the child at that width, which the box cannot shrink.
fn grid(clip: Clip, child: TreeNode) -> TreeNode {
    tight_box(
        box_node(
            RenderGrid::new()
                .with_columns(vec![TrackSize::Flex(1.0)])
                .with_clip_behavior(clip),
        )
        .child(child),
    )
}

const STACK: OverflowBox = configured_overflow_box!("stack", RenderStack, stack, |shown, clip| {
    shown.clone().with_clip_behavior(clip)
});
const INDEXED_STACK: OverflowBox = OverflowBox {
    empty: hide_the_index,
    ..configured_overflow_box!(
        "indexed_stack",
        RenderIndexedStack,
        indexed_stack,
        |shown, clip| {
            RenderIndexedStack::of(shown.stack().clone().with_clip_behavior(clip))
                .with_index(shown.index())
        }
    )
};
const WRAP: OverflowBox = configured_overflow_box!("wrap", RenderWrap, wrap, |shown, clip| {
    shown.clone().with_clip_behavior(clip)
});
const GRID: OverflowBox = overflow_box!("grid", RenderGrid, grid, remove_the_child);
/// Not among [`OVERFLOW_BOXES`]: it runs the shared row, and the other rows
/// of the overflow boxes are the plain wrap's.
const WRAP_THAT_STOPS: OverflowBox = OverflowBox {
    empty: remove_every_child,
    ..configured_overflow_box!(
        "wrap_that_stops",
        RenderWrap,
        wrap_that_stops,
        |shown, clip| shown.clone().with_clip_behavior(clip)
    )
};
const FITTED_BOX: OverflowBox =
    configured_overflow_box!("fitted_box", RenderFittedBox, fitted_box, |shown, clip| {
        shown.clone().with_clip_behavior(clip)
    });
const ANIMATED_SIZE: OverflowBox = configured_overflow_box!(
    "animated_size",
    RenderAnimatedSize,
    animated_size,
    |shown, clip| RenderAnimatedSize::new(released_motion(), linear_run())
        .with_alignment(shown.alignment())
        .with_clip_behavior(clip)
);
const CONSTRAINTS_TRANSFORM_BOX: OverflowBox = configured_overflow_box!(
    "constraints_transform_box",
    RenderConstraintsTransformBox,
    constraints_transform_box,
    |shown, clip| RenderConstraintsTransformBox::new(
        shown.alignment(),
        shown.constrained_axis(),
        clip
    )
);

const ANIMATED_INSET: OverflowBox = OverflowBox {
    inside: animated_inset_filled,
    ..configured_overflow_box!(
        "animated_inset",
        RenderAnimatedInset,
        animated_inset,
        |shown, clip| RenderAnimatedInset::new(Rc::new(ConstantAnimation::new(shown.rect())), clip)
    )
};

/// The overflow boxes.
const OVERFLOW_BOXES: [OverflowBox; 8] = [
    STACK,
    INDEXED_STACK,
    WRAP,
    GRID,
    FITTED_BOX,
    ANIMATED_SIZE,
    CONSTRAINTS_TRANSFORM_BOX,
    ANIMATED_INSET,
];

// ============================================================================
// Hosts and readers
// ============================================================================

/// Where a box is mounted: alone, or under a scrollable.
#[derive(Clone, Copy, Debug)]
enum Host {
    Alone,
    Scrollable,
}

const HOSTS: [Host; 2] = [Host::Alone, Host::Scrollable];

/// Mounts `subject` at the root's origin in a 300×300 window and runs a
/// frame with semantics on.
fn mount(host: Host, subject: TreeNode) -> FrameRun {
    let aligned = box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(subject);
    let root = match host {
        Host::Alone => aligned,
        Host::Scrollable => box_node(RenderViewport::new(AxisDirection::TopToBottom))
            .label("viewport")
            .child(sliver_node(RenderSliverToBoxAdapter::new()).child(aligned)),
    };
    RenderTester::mount(root)
        .with_size(Size::new(300.0, 300.0))
        .with_semantics_enabled()
        .run_frame()
}

/// One published semantics node: its label, its rectangle in the root's
/// coordinates, and whether it is hidden.
type Published = (String, Rect, bool);

/// The labelled semantics nodes of the last frame, in tree order.
fn published(run: &FrameRun) -> Vec<Published> {
    fn walk(
        owner: &flui_semantics::SemanticsOwner,
        id: flui_foundation::SemanticsId,
        out: &mut Vec<Published>,
    ) {
        let node = owner.get(id).expect("rooted semantics node");
        if let Some(label) = node.label() {
            out.push((
                label.to_owned(),
                owner
                    .tree()
                    .window_rect(id)
                    .expect("a live node has a rect"),
                node.config().is_hidden(),
            ));
        }
        for &child in node.children() {
            walk(owner, child, out);
        }
    }
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let mut out = Vec::new();
    if let Some(root) = owner.root() {
        walk(owner, root, &mut out);
    }
    out
}

/// The published node labelled `label`, if any.
pub(super) fn published_as(run: &FrameRun, label: &str) -> Option<(Rect, bool)> {
    published(run)
        .into_iter()
        .find(|(published, _, _)| published == label)
        .map(|(_, rect, hidden)| (rect, hidden))
}

/// The part of `rect` the last frame painted: `rect` cut by every clip layer, a rounded one
/// only with square corners.
/// The hosts keep every offset at zero, so a clip layer's rectangle is in the
/// root's coordinates.
fn painted_part(run: &FrameRun, rect: Rect) -> Option<Rect> {
    assert!(
        run.draw_list().clips() == 0,
        "the boxes clip by a layer, whose rectangle this reads"
    );
    let rounded = run.layer_tree().map_or_default(inspect::clip_rrects);
    assert!(
        rounded.iter().all(RRect::is_rect),
        "a rounded clip layer cuts as its rectangle only with square corners: {rounded:?}"
    );
    let clips = run.layer_tree().map_or_default(inspect::clip_rects);
    clips
        .into_iter()
        .chain(rounded.iter().map(RRect::bounding_rect))
        .try_fold(rect, |painted, clip| painted.intersect(&clip))
}

/// Sample points over `rect` grown by 10 on each side, none on an edge of
/// the rectangles these rows use.
fn samples_around(rect: Rect) -> Vec<Point> {
    let mut points = Vec::new();
    let mut y = rect.top() - 7.5;
    while y < rect.bottom() + 10.0 {
        let mut x = rect.left() - 7.5;
        while x < rect.right() + 10.0 {
            points.push(Point::new(x, y));
            x += 5.0;
        }
        y += 5.0;
    }
    points
}

fn hits(run: &FrameRun, label: &str, point: Point) -> bool {
    run.try_id(label)
        .is_some_and(|id| run.hit(point.x, point.y).contains(&id))
}

// ============================================================================
// The shared row
// ============================================================================

/// A keeper of a shown record as the shared row drives it: an overflow box or
/// a lazy sliver, over content that holds `target`.
trait Keeper: Copy {
    /// The keeper's name in messages.
    fn name(self) -> &'static str;
    /// The label of the keeper's node.
    fn label(self) -> &'static str;
    /// Mounts `subject` under `host` and runs a frame with semantics on.
    fn mount(self, host: Host, subject: TreeNode) -> FrameRun;
    /// The clip the keeper reports for the child that holds `target`, read
    /// from its `describe_approximate_paint_clip`.
    fn reported_clip(self, run: &FrameRun) -> Option<Rect>;
    /// The clip, in the root's coordinates, that the layout of the shared
    /// row's `shows` must paint and report for `target`, which lies at
    /// `target`.
    fn shown_clip(self, run: &FrameRun, target: Rect) -> Option<Rect>;
    /// The clip the keeper paints and reports after [`empty`](Self::empty): none, but for one
    /// that clips something of its own too.
    fn empty_clip(self) -> Option<Rect> {
        None
    }
    /// Takes the keeper's early exit from a mounted `shows`.
    fn empty(self, run: &mut FrameRun);
}

impl Keeper for OverflowBox {
    fn name(self) -> &'static str {
        self.name
    }

    fn label(self) -> &'static str {
        "box"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        let run = mount(host, subject);
        let size = run.box_geometry(run.id("box"));
        assert_eq!(size, BOX.size(), "{} {host:?}: the box's size", self.name);
        run
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("box");
        (self.clip_of)(run.owner(), id, run.box_geometry(id))
    }

    fn shown_clip(self, _run: &FrameRun, target: Rect) -> Option<Rect> {
        assert_eq!(
            target, TARGET,
            "{}: target lies where the content puts it",
            self.name
        );
        Some(BOX)
    }

    fn empty(self, run: &mut FrameRun) {
        (self.empty)(run);
    }
}

/// Where the node labelled `label` lies in the root's coordinates: its
/// offset in its parent plus its parent's, up to the root.
fn rect_in_root(run: &FrameRun, label: &str) -> Rect {
    let id = run.id(label);
    let size = run.box_geometry(id);
    let mut origin = Point::ZERO;
    let mut at = Some(id);
    while let Some(node) = at {
        let offset = run.offset(node);
        origin = Point::new(origin.x + offset.dx, origin.y + offset.dy);
        at = run.owner().render_tree().parent(node);
    }
    Rect::from_origin_size(origin, size)
}

/// The shared row: a child is hit, published and reports its input region
/// exactly where it is painted, for `shows`, a layout that cuts `target` by
/// the keeper's clip or shows it whole, and for the early exit the keeper
/// takes from it, alone and under a scrollable. The early exit is reached from
/// `shows`, so its check is also the check that nothing of the first layout
/// is left: no clip reported or pushed, nothing of `target` hit, published or
/// reported. `T` is the type the keeper is, which the keeper guard reads from
/// the call.
fn hits_and_publishes_a_child_only_where_it_paints<T: 'static>(
    keeper: impl Keeper,
    shows: fn() -> TreeNode,
) {
    let name = keeper.name();
    for host in HOSTS {
        let mut run = keeper.mount(host, shows());
        let id = run.id(keeper.label());
        assert!(
            run.owner().render_object::<T>(id).is_some(),
            "{name}: the keeper is a {}",
            std::any::type_name::<T>()
        );

        let target = rect_in_root(&run, "target");
        let clip = keeper.shown_clip(&run, target);
        let painted = painted_part(&run, target).expect("target is partly painted");
        assert_eq!(
            Some(painted),
            clip.map_or(Some(target), |clip| target.intersect(&clip)),
            "{name} {host:?}: paint cuts target by the keeper's clip, and only by it"
        );
        assert_eq!(
            keeper.reported_clip(&run),
            clip,
            "{name} {host:?}: the keeper reports the clip it paints"
        );
        for point in samples_around(target) {
            assert_eq!(
                hits(&run, "target", point),
                painted.contains(point),
                "{name} {host:?}: target is hit at {point:?} only where it is painted"
            );
        }
        let (rect, hidden) = published_as(&run, "target").expect("target is published");
        assert_eq!(
            (rect, hidden),
            (painted, false),
            "{name} {host:?}: target is published where it is painted"
        );
        assert_eq!(
            run.owner().input_regions(),
            vec![InputRegion::new(EXCLUSION, painted)],
            "{name} {host:?}: only the painted part of target reports its region"
        );

        keeper.empty(&mut run);
        run.pump();
        assert_eq!(
            keeper.reported_clip(&run),
            keeper.empty_clip(),
            "{name} {host:?}: the early exit reports no other clip"
        );
        assert_eq!(
            records_a_clip(&run),
            keeper.empty_clip().is_some(),
            "{name} {host:?}: the early exit pushes no other clip"
        );
        for point in samples_around(target) {
            assert!(
                !hits(&run, "target", point),
                "{name} {host:?}: nothing hits target at {point:?} after the early exit"
            );
        }
        assert_eq!(
            published(&run),
            Vec::new(),
            "{name} {host:?}: nothing is published after the early exit"
        );
        assert_eq!(
            run.owner().input_regions(),
            Vec::new(),
            "{name} {host:?}: no region is reported after the early exit"
        );
    }
}

pub(super) fn harness_stack_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderStack>>(STACK, || {
        stack(Clip::HardEdge, content(leaf_of(TARGET)))
    });
}

pub(super) fn harness_indexed_stack_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderIndexedStack>>(
        INDEXED_STACK,
        || indexed_stack(Clip::HardEdge, content(leaf_of(TARGET))),
    );
}

pub(super) fn harness_wrap_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderWrap>>(WRAP, || {
        wrap(Clip::HardEdge, content(leaf_of(TARGET)))
    });
}

pub(super) fn harness_grid_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderGrid>(GRID, || {
        grid(Clip::HardEdge, content(leaf_of(TARGET)))
    });
}

/// The wrap that stops shows `target` in its first run, and the early exit
/// takes every child away, its indicator too.
pub(super) fn harness_wrap_that_stops_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderWrap>>(WRAP_THAT_STOPS, || {
        wrap_that_stops(Clip::HardEdge, content(leaf_of(TARGET)))
    });
}

pub(super) fn harness_fitted_box_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderFittedBox>>(FITTED_BOX, || {
        fitted_box(Clip::HardEdge, content(leaf_of(TARGET)))
    });
}

pub(super) fn harness_animated_size_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderAnimatedSize>>(
        ANIMATED_SIZE,
        || animated_size(Clip::HardEdge, content(leaf_of(TARGET))),
    );
}

pub(super) fn harness_constraints_transform_box_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderConstraintsTransformBox>>(
        CONSTRAINTS_TRANSFORM_BOX,
        || constraints_transform_box(Clip::HardEdge, content(leaf_of(TARGET))),
    );
}

pub(super) fn harness_animated_inset_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderAnimatedInset>>(
        ANIMATED_INSET,
        || animated_inset(Clip::HardEdge, content(leaf_of(TARGET))),
    );
}

// ============================================================================
// The first-that-fits layout
// ============================================================================

/// The labels of the first-that-fits layout's three alternatives, in order: one wider than
/// either host, which its probe finds, the one holding `target`, which fits and is shown, and
/// one after it, which is not laid out.
const ALTERNATIVES: [&str; 3] = ["too wide", "fitting", "after"];

/// `RenderFirstThatFits` as the shared row drives it. It does not clip, so `target` is shown
/// whole; its early exit is a layout with no alternative left.
#[derive(Clone, Copy)]
struct FirstThatFitsKeeper;

impl Keeper for FirstThatFitsKeeper {
    fn name(self) -> &'static str {
        "first_that_fits"
    }

    fn label(self) -> &'static str {
        "box"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        mount(host, subject)
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("box");
        run.owner()
            .render_object::<RenderFirstThatFits>(id)
            .expect("the keeper is a first-that-fits layout")
            .describe_approximate_paint_clip(1, run.box_geometry(id))
    }

    fn shown_clip(self, _run: &FrameRun, _target: Rect) -> Option<Rect> {
        None
    }

    fn empty(self, run: &mut FrameRun) {
        for label in ALTERNATIVES {
            let id = run.id(label);
            assert!(run.owner_mut().remove_render_object(id) > 0);
        }
    }
}

/// The layout over its three alternatives, `target` a 40×40 leaf in the second.
fn first_that_fits() -> TreeNode {
    let [too_wide, fitting, after] = ALTERNATIVES;
    box_node(RenderFirstThatFits::new())
        .label("box")
        .child(seen_child("wide", leaf_of(Rect::from_ltrb(0.0, 0.0, 400.0, 40.0))).label(too_wide))
        .child(seen_child("target", leaf_of(Rect::from_ltrb(0.0, 0.0, 40.0, 40.0))).label(fitting))
        .child(seen_child("last", leaf_of(Rect::from_ltrb(0.0, 0.0, 20.0, 20.0))).label(after))
}

pub(super) fn harness_first_that_fits_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderFirstThatFits>(
        FirstThatFitsKeeper,
        first_that_fits,
    );
}

// ============================================================================
// The paragraph with inline children
// ============================================================================

/// `RenderParagraph` as the shared row drives it, over text that speaks nothing, so the row reads
/// the nodes of its children alone. `target`, higher than the box, is its first child and is cut
/// by the box as the text is; its early exit is a layout that hides both children behind an
/// ellipsis.
#[derive(Clone, Copy)]
struct ParagraphKeeper;

/// The box of the paragraph.
const PARAGRAPH: Rect = Rect::from_ltrb(0.0, 0.0, 100.0, 25.0);

/// `words`, spoken as nothing, before the placeholders of the paragraph's two children.
fn silent_text(words: &str) -> TextSpan {
    TextSpan::new(words)
        .with_semantics_label("")
        .with_child(PlaceholderSpan::measured(PlaceholderAlignment::Baseline))
        .with_child(PlaceholderSpan::measured(PlaceholderAlignment::Baseline))
}

fn paragraph_over_children() -> TreeNode {
    let paragraph = RenderParagraph::new(silent_text(""), TextDirection::Ltr)
        .with_max_lines(Some(1))
        .with_overflow(TextOverflow::Ellipsis);
    let of = |width, height| leaf_of(Rect::from_ltrb(0.0, 0.0, width, height));
    box_node(Mounted::new(RenderConstrainedBox::new(
        BoxConstraints::tight(PARAGRAPH.size()),
    )))
    .child(
        box_node(paragraph)
            .label("box")
            .child(seen_child("target", of(40.0, 40.0)))
            .child(seen_child("beside", of(20.0, 10.0))),
    )
}

impl Keeper for ParagraphKeeper {
    fn name(self) -> &'static str {
        "paragraph"
    }

    fn label(self) -> &'static str {
        "box"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        mount(host, subject)
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("box");
        run.owner()
            .render_object::<RenderParagraph>(id)
            .expect("the keeper is a paragraph")
            .describe_approximate_paint_clip(0, run.box_geometry(id))
    }

    fn shown_clip(self, _run: &FrameRun, _target: Rect) -> Option<Rect> {
        Some(PARAGRAPH)
    }

    fn empty(self, run: &mut FrameRun) {
        let id = run.id("box");
        flui_rendering::testing::update_render_object::<RenderParagraph>(
            run.owner_mut(),
            id,
            |paragraph| paragraph.set_text(silent_text("words that fill the line on their own")),
        );
    }
}

pub(super) fn harness_paragraph_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderParagraph>(
        ParagraphKeeper,
        paragraph_over_children,
    );
}

// ============================================================================
// The field with inline children
// ============================================================================

/// `RenderEditable` as the shared row drives it: [`ParagraphKeeper`]'s children in a field, which
/// clips its text with them or without. Its early exit is a line break before both children, past
/// which a field of one line shows nothing.
#[derive(Clone, Copy)]
struct FieldKeeper;

/// A text of two placeholders after `words`, with where they stand.
fn field_text(words: &str) -> (String, [usize; 2]) {
    let mark = PlaceholderSpan::TEXT;
    let text = format!("{words}{mark}{mark}");
    (text, [words.len(), words.len() + mark.len()])
}

fn field_over_children() -> TreeNode {
    let (text, placeholders) = field_text("");
    let field = RenderEditable::new(text, TextStyle::default(), TextDirection::Ltr)
        .with_placeholders(&placeholders);
    let of = |width, height| leaf_of(Rect::from_ltrb(0.0, 0.0, width, height));
    box_node(Mounted::new(RenderConstrainedBox::new(
        BoxConstraints::tight(PARAGRAPH.size()),
    )))
    .child(
        box_node(field)
            .label("box")
            .child(seen_child("target", of(40.0, 40.0)))
            .child(seen_child("beside", of(20.0, 10.0))),
    )
}

impl Keeper for FieldKeeper {
    fn name(self) -> &'static str {
        "field"
    }

    fn label(self) -> &'static str {
        "box"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        mount(host, subject)
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("box");
        run.owner()
            .render_object::<RenderEditable>(id)
            .expect("the keeper is a field")
            .describe_approximate_paint_clip(0, run.box_geometry(id))
    }

    fn shown_clip(self, _run: &FrameRun, _target: Rect) -> Option<Rect> {
        Some(PARAGRAPH)
    }

    fn empty_clip(self) -> Option<Rect> {
        Some(PARAGRAPH)
    }

    fn empty(self, run: &mut FrameRun) {
        let id = run.id("box");
        let (text, placeholders) = field_text("\n");
        flui_rendering::testing::update_render_object::<RenderEditable>(
            run.owner_mut(),
            id,
            |field| field.set_text(&text, &placeholders, &TextStyle::default()),
        );
    }
}

pub(super) fn harness_editable_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderEditable>(
        FieldKeeper,
        field_over_children,
    );
}

// ============================================================================
// The viewport over one box
// ============================================================================

/// `RenderSingleChildViewport` as the shared row drives it: an overflow box whose clip is no
/// property of it, unscrolled over the content the overflow boxes hold.
#[derive(Clone, Copy)]
struct SingleChildViewportKeeper;

impl Keeper for SingleChildViewportKeeper {
    fn name(self) -> &'static str {
        "single_child_viewport"
    }

    fn label(self) -> &'static str {
        "box"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        mount(host, subject)
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("box");
        run.owner()
            .render_object::<RenderSingleChildViewport>(id)
            .expect("the keeper is a viewport over one box")
            .describe_approximate_paint_clip(0, run.box_geometry(id))
    }

    fn shown_clip(self, _run: &FrameRun, target: Rect) -> Option<Rect> {
        assert_eq!(target, TARGET, "target lies where the content puts it");
        Some(BOX)
    }

    fn empty(self, run: &mut FrameRun) {
        remove_the_child(run);
    }
}

pub(super) fn harness_single_child_viewport_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSingleChildViewport>(
        SingleChildViewportKeeper,
        || {
            tight_box(
                box_node(RenderSingleChildViewport::new(AxisDirection::TopToBottom))
                    .child(content(leaf_of(TARGET))),
            )
        },
    );
}

// ============================================================================
// The toolbar items layout
// ============================================================================

/// The labels of the toolbar's children removed on the early exit.
const TOOLBAR_CHILDREN: [&str; 3] = ["toolbar_item0", "toolbar_target", "toolbar_button"];

/// `RenderToolbarItems` as the shared row drives it: expanded inside a
/// 100x100 tight box, its overflow button (60x80) and overflow item
/// `target` (60x40) wrap into two runs whose total height (120) exceeds the
/// box, so `target` lies at `(0, 80)..(60, 120)` and is clipped to `BOX`.
#[derive(Clone, Copy)]
struct ToolbarItemsKeeper;

impl Keeper for ToolbarItemsKeeper {
    fn name(self) -> &'static str {
        "toolbar_items"
    }

    fn label(self) -> &'static str {
        "box"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        let run = mount(host, subject);
        let size = run.box_geometry(run.id("box"));
        assert_eq!(size, BOX.size(), "toolbar_items {host:?}: the box's size");
        run
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("box");
        run.owner()
            .render_object::<RenderToolbarItems>(id)
            .expect("the keeper is a toolbar items layout")
            .describe_approximate_paint_clip(1, run.box_geometry(id))
    }

    fn shown_clip(self, _run: &FrameRun, _target: Rect) -> Option<Rect> {
        Some(BOX)
    }

    fn empty(self, run: &mut FrameRun) {
        for label in TOOLBAR_CHILDREN {
            let id = run.id(label);
            assert!(run.owner_mut().remove_render_object(id) > 0);
        }
    }
}

fn toolbar_items() -> TreeNode {
    let [item0, target_wrap, button] = TOOLBAR_CHILDREN;
    tight_box(
        box_node(RenderToolbarItems::new(ToolbarItemsSplit::new()).with_expanded(true))
            .child(leaf_of(Rect::from_ltrb(0.0, 0.0, 60.0, 20.0)).label(item0))
            .child(
                seen_child("target", leaf_of(Rect::from_ltrb(0.0, 0.0, 60.0, 40.0)))
                    .label(target_wrap),
            )
            .child(leaf_of(Rect::from_ltrb(0.0, 0.0, 60.0, 80.0)).label(button)),
    )
}

pub(super) fn harness_toolbar_items_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderToolbarItems>(
        ToolbarItemsKeeper,
        toolbar_items,
    );
}

/// `RenderToolbarPages` as the shared row drives it: a middle page in a 100x100 tight box, whose
/// back button (60 wide) and next button `target` (60 wide) alone pass the width, so `target`
/// lies at `(60, 0)..(120, 100)` and is clipped to `BOX`.
#[derive(Clone, Copy)]
struct ToolbarPagesKeeper;

const PAGES_CHILDREN: [&str; 6] = ["back", "item0", "item1", "item2", "item3", "next"];

impl Keeper for ToolbarPagesKeeper {
    fn name(self) -> &'static str {
        "toolbar_pages"
    }

    fn label(self) -> &'static str {
        "box"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        let run = mount(host, subject);
        let size = run.box_geometry(run.id("box"));
        assert_eq!(size, BOX.size(), "toolbar_pages {host:?}: the box's size");
        run
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("box");
        run.owner()
            .render_object::<RenderToolbarPages>(id)
            .expect("the keeper is a toolbar pages layout")
            .describe_approximate_paint_clip(5, run.box_geometry(id))
    }

    fn shown_clip(self, _run: &FrameRun, _target: Rect) -> Option<Rect> {
        Some(BOX)
    }

    fn empty(self, run: &mut FrameRun) {
        for label in PAGES_CHILDREN {
            let id = run.id(label);
            assert!(run.owner_mut().remove_render_object(id) > 0);
        }
    }
}

fn toolbar_pages() -> TreeNode {
    let wide = |width: f64| leaf_of(Rect::from_ltrb(0.0, 0.0, width, 20.0));
    let [back, item0, item1, item2, item3, next] = PAGES_CHILDREN;
    let mut toolbar = box_node(RenderToolbarPages::new(ToolbarPagesReport::new()).with_page(1))
        .child(wide(60.0).label(back));
    for item in [item0, item1, item2, item3] {
        toolbar = toolbar.child(wide(50.0).label(item));
    }
    tight_box(toolbar.child(seen_child("target", wide(60.0)).label(next)))
}

pub(super) fn harness_toolbar_pages_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderToolbarPages>(
        ToolbarPagesKeeper,
        toolbar_pages,
    );
}

// ============================================================================
// The lazy slivers
// ============================================================================

/// The rectangle an item's leaf asks for; the slivers' child constraints size
/// it to their items.
const ITEM: Rect = Rect::from_ltrb(0.0, 0.0, 300.0, 50.0);

/// One lazy sliver under test, labelled `sliver` and built with no children.
#[derive(Clone, Copy)]
struct LazySliverKeeper {
    name: &'static str,
    /// The sliver over `count` items.
    sliver: fn(usize) -> TreeNode,
    /// The item count of the shared row's layout: the carousel's keylines
    /// place an item for each weight.
    count: usize,
    /// Whether the shared row's layout masks the item at index 0.
    masks: bool,
    /// Changes the item count of the sliver labelled `sliver` through its
    /// setter.
    set_item_count: fn(&mut FrameRun, usize),
    /// The sliver's `describe_approximate_paint_clip` for the child in a slot.
    clip_of: fn(&PipelineOwner, RenderId, usize) -> Option<Rect>,
    /// The sliver's `visits_child_for_semantics` for the child in a slot.
    publishes: fn(&PipelineOwner, RenderId, usize) -> bool,
}

/// The [`LazySliverKeeper`] of the render type `$ty`, which `$sliver` builds.
macro_rules! lazy_sliver {
    ($name:literal, $ty:ty, $sliver:expr, $count:expr, $masks:expr) => {
        LazySliverKeeper {
            name: $name,
            sliver: $sliver,
            count: $count,
            masks: $masks,
            set_item_count: |run: &mut FrameRun, count: usize| {
                let id = run.id("sliver");
                run.update::<$ty>(id, |sliver| {
                    let _impact = sliver.set_item_count(count);
                });
            },
            clip_of: |owner: &PipelineOwner, id: RenderId, slot: usize| {
                RenderSliver::describe_approximate_paint_clip(
                    owner
                        .render_object::<$ty>(id)
                        .expect("the sliver is the type under test"),
                    slot,
                    Size::ZERO,
                )
            },
            publishes: |owner: &PipelineOwner, id: RenderId, slot: usize| {
                RenderSliver::visits_child_for_semantics(
                    owner
                        .render_object::<$ty>(id)
                        .expect("the sliver is the type under test"),
                    slot,
                    Size::ZERO,
                )
            },
        }
    };
}

fn sliver_list(count: usize) -> TreeNode {
    sliver_node(RenderSliverList::new(count, 50.0)).label("sliver")
}

/// Every item 50 px, as the delegate answers.
fn varied_extent_list(count: usize) -> TreeNode {
    sliver_node(RenderSliverVariedExtentList::new(
        Rc::new(varied_extent::Extents::fixed(50.0)),
        count,
    ))
    .label("sliver")
}

fn sliver_fixed_extent_list(count: usize) -> TreeNode {
    sliver_node(RenderSliverFixedExtentList::new(50.0, count)).label("sliver")
}

/// Six 50 px columns across the 300 px viewport.
fn sliver_grid(count: usize) -> TreeNode {
    sliver_node(RenderSliverGrid::new(
        SliverGridDelegateWithFixedCrossAxisCount::new(6),
        count,
    ))
    .label("sliver")
}

/// How far the carousel's viewport is scrolled for a masked item: at rest its
/// first item sits whole on the large keyline, and scrolled it shrinks
/// towards the leading edge, cut by its mask.
const CAROUSEL_SCROLL: f64 = 60.0;

/// Items weighted 1, 2 and 1: each is laid out at the large item's extent and
/// masked to the extent its keyline has at the scroll offset.
fn sliver_carousel(count: usize) -> TreeNode {
    let layout = CarouselLayout::weighted([1.0, 2.0, 1.0]).expect("positive weights");
    sliver_node(RenderSliverCarousel::new(
        CarouselConfig::new(layout, 0.0),
        count,
        CarouselItemFrames::new(),
    ))
    .label("sliver")
}

const SLIVER_LIST: LazySliverKeeper =
    lazy_sliver!("sliver_list", RenderSliverList, sliver_list, 1, false);
const VARIED_EXTENT_LIST: LazySliverKeeper = lazy_sliver!(
    "varied_extent_list",
    RenderSliverVariedExtentList,
    varied_extent_list,
    1,
    false
);
const SLIVER_FIXED_EXTENT_LIST: LazySliverKeeper = lazy_sliver!(
    "sliver_fixed_extent_list",
    RenderSliverFixedExtentList,
    sliver_fixed_extent_list,
    1,
    false
);
const SLIVER_GRID: LazySliverKeeper =
    lazy_sliver!("sliver_grid", RenderSliverGrid, sliver_grid, 1, false);
const SLIVER_CAROUSEL: LazySliverKeeper = lazy_sliver!(
    "sliver_carousel",
    RenderSliverCarousel,
    sliver_carousel,
    3,
    true
);

/// Whether the wheel at `id` publishes the child in `slot`.
pub(super) fn wheel_publishes(run: &FrameRun, id: RenderId, slot: usize) -> bool {
    (SLIVER_WHEEL.publishes)(run.owner(), id, slot)
}

/// Items 50 px long, the first at the viewport's centre.
fn sliver_wheel(count: usize) -> TreeNode {
    let extent = WheelItemExtent::try_new(50.0).expect("an extent in range");
    sliver_node(RenderSliverWheel::new(WheelConfig::new(extent), count)).label("sliver")
}

const SLIVER_WHEEL: LazySliverKeeper =
    lazy_sliver!("sliver_wheel", RenderSliverWheel, sliver_wheel, 1, false);

/// Every row a 50 px root, as the roster answers.
fn tree_rows(count: usize) -> TreeNode {
    sliver_node(RenderTreeSliver::new(
        tree_sliver::Tree::flat(count, 50.0).revision(),
        TreeIndentation::STANDARD,
    ))
    .label("sliver")
}

/// The tree's rows have one source, its roster's revision, so its item count is changed by
/// handing over a roster of that many rows.
const TREE_SLIVER: LazySliverKeeper = LazySliverKeeper {
    set_item_count: |run: &mut FrameRun, count: usize| {
        let id = run.id("sliver");
        run.update::<RenderTreeSliver>(id, |tree| {
            let _impact = tree.set_rows(tree_sliver::Tree::flat(count, 50.0).revision());
        });
    },
    ..lazy_sliver!("tree_sliver", RenderTreeSliver, tree_rows, 1, false)
};

/// The lazy slivers.
const LAZY_SLIVERS: [LazySliverKeeper; 7] = [
    SLIVER_LIST,
    VARIED_EXTENT_LIST,
    SLIVER_FIXED_EXTENT_LIST,
    SLIVER_GRID,
    SLIVER_CAROUSEL,
    TREE_SLIVER,
    SLIVER_WHEEL,
];

/// `sliver` over `items`, each seeded with the logical index of its position.
fn with_items(sliver: TreeNode, items: Vec<TreeNode>) -> TreeNode {
    items
        .into_iter()
        .enumerate()
        .fold(sliver, |node, (index, item)| {
            node.child(item_at(index, item))
        })
}

/// `item` seeded with the logical index `index`, as the element tree stamps it.
fn item_at(index: usize, item: TreeNode) -> TreeNode {
    item.with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
        SliverMultiBoxAdaptorParentData::new(index),
    ))
}

/// `viewport` over `slivers`, sized 300×300 for the hosts to put at the
/// root's origin.
fn in_viewport(
    viewport: RenderViewport<ScrollPosition>,
    slivers: impl IntoIterator<Item = TreeNode>,
) -> TreeNode {
    let viewport = slivers
        .into_iter()
        .fold(box_node(viewport), TreeNode::child);
    box_node(Mounted::new(RenderConstrainedBox::new(
        BoxConstraints::tight(Size::new(300.0, 300.0)),
    )))
    .child(viewport)
}

impl LazySliverKeeper {
    /// The shared row's layout: the sliver in a viewport that scrolls down,
    /// its item at index 0 `target`, scrolled by [`CAROUSEL_SCROLL`] where the
    /// sliver masks it.
    fn shows(self) -> TreeNode {
        let scroll = if self.masks { CAROUSEL_SCROLL } else { 0.0 };
        in_viewport(
            scrolled_viewport(AxisDirection::TopToBottom, scroll),
            [with_items(
                (self.sliver)(self.count),
                vec![seen_child("target", leaf_of(ITEM))],
            )],
        )
    }
}

/// A viewport along `axis_direction` scrolled to `pixels`, its cross axis
/// running right or down.
fn scrolled_viewport(axis_direction: AxisDirection, pixels: f64) -> RenderViewport<ScrollPosition> {
    let cross = match axis_direction.axis() {
        Axis::Vertical => AxisDirection::LeftToRight,
        Axis::Horizontal => AxisDirection::TopToBottom,
    };
    RenderViewport::with_offset(axis_direction, cross, ScrollPosition::fixed(pixels))
}

impl Keeper for LazySliverKeeper {
    fn name(self) -> &'static str {
        self.name
    }

    fn label(self) -> &'static str {
        "sliver"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        mount(host, subject)
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        (self.clip_of)(run.owner(), run.id("sliver"), 0)
    }

    /// The carousel's mask, which must cut `target`; a list or a grid shows
    /// its item whole. The sliver lies at the root's origin, so its paint
    /// coordinates are the root's.
    fn shown_clip(self, run: &FrameRun, target: Rect) -> Option<Rect> {
        if !self.masks {
            return None;
        }
        let mask = self
            .reported_clip(run)
            .unwrap_or_else(|| panic!("{}: the item at index 0 is masked", self.name));
        assert!(
            target
                .intersect(&mask)
                .is_some_and(|inside| inside != target),
            "{}: precondition: the mask {mask:?} cuts target {target:?}",
            self.name
        );
        Some(mask)
    }

    fn empty(self, run: &mut FrameRun) {
        (self.set_item_count)(run, 0);
    }
}

pub(super) fn harness_sliver_list_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSliverList>(SLIVER_LIST, || {
        SLIVER_LIST.shows()
    });
}

pub(super) fn harness_varied_extent_list_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSliverVariedExtentList>(
        VARIED_EXTENT_LIST,
        || VARIED_EXTENT_LIST.shows(),
    );
}

pub(super) fn harness_tree_sliver_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderTreeSliver>(TREE_SLIVER, || {
        TREE_SLIVER.shows()
    });
}

pub(super) fn harness_sliver_fixed_extent_list_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSliverFixedExtentList>(
        SLIVER_FIXED_EXTENT_LIST,
        || SLIVER_FIXED_EXTENT_LIST.shows(),
    );
}

pub(super) fn harness_sliver_wheel_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSliverWheel>(SLIVER_WHEEL, || {
        SLIVER_WHEEL.shows()
    });
}

pub(super) fn harness_sliver_grid_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSliverGrid>(SLIVER_GRID, || {
        SLIVER_GRID.shows()
    });
}

pub(super) fn harness_sliver_carousel_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSliverCarousel>(
        SLIVER_CAROUSEL,
        || SLIVER_CAROUSEL.shows(),
    );
}

// ============================================================================
// The resizing header
// ============================================================================

/// The resizing header as the shared row drives it: its child `target`, with
/// no prototypes, so its extents come from `target` itself. Its early exit is
/// a refused layout: flags that name a prototype it does not have.
#[derive(Clone, Copy)]
struct ResizingHeaderKeeper;

impl ResizingHeaderKeeper {
    /// The shared row's layout: the header first in an unscrolled viewport,
    /// its child `target`.
    fn shows() -> TreeNode {
        let header = sliver_node(RenderSliverResizingHeader::new(
            HeaderFrameRecord::new(),
            HeaderPrototypes::default(),
        ))
        .label("header")
        .child(seen_child("target", leaf_of(ITEM)));
        in_viewport(scrolled_viewport(AxisDirection::TopToBottom, 0.0), [header])
    }
}

impl Keeper for ResizingHeaderKeeper {
    fn name(self) -> &'static str {
        "resizing_header"
    }

    fn label(self) -> &'static str {
        "header"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        mount(host, subject)
    }

    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        RenderSliver::describe_approximate_paint_clip(
            run.owner()
                .render_object::<RenderSliverResizingHeader>(run.id("header"))
                .expect("the header is the type under test"),
            0,
            Size::ZERO,
        )
    }

    /// The header shows its child whole at the viewport's origin.
    fn shown_clip(self, _run: &FrameRun, target: Rect) -> Option<Rect> {
        assert_eq!(target, ITEM, "resizing_header: target fills the header");
        None
    }

    fn empty(self, run: &mut FrameRun) {
        let id = run.id("header");
        run.update::<RenderSliverResizingHeader>(id, |header| {
            let _impact = header.set_prototypes(HeaderPrototypes {
                min_extent: true,
                max_extent: false,
            });
        });
    }
}

pub(super) fn harness_resizing_header_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<RenderSliverResizingHeader>(
        ResizingHeaderKeeper,
        ResizingHeaderKeeper::shows,
    );
}

// ============================================================================
// The sliver clip
// ============================================================================

/// The extent of the pinned header over the sliver clip.
const PINNED_HEADER: f64 = 40.0;

/// The box the sliver clip holds, longer than the header so that part of it shows below.
const CLIPPED_ITEM: Rect = Rect::from_ltrb(0.0, 0.0, 300.0, 100.0);

/// How far the sliver clip's viewport is scrolled: past the header's own extent, so the header
/// pins over the clip, whose leading edge moves to the header's end, and by 15 more, so the
/// clip's content starts above the viewport.
const CLIP_SCROLL: f64 = 55.0;

/// The rounded sliver clip, with square corners, as the shared row drives it: under a pinned
/// header in a viewport that clips nothing itself, so the cut the row reads is the sliver
/// clip's. Its early exit is a corner radius that is not finite, which leaves it no shape.
#[derive(Clone, Copy)]
struct SliverClipKeeper;

impl SliverClipKeeper {
    /// The shared row's layout: a pinned header that takes no hit and publishes nothing, the
    /// clip around `target`, and a filler, scrolled by [`CLIP_SCROLL`].
    fn shows() -> TreeNode {
        let header = sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new())).child(
            box_node(Mounted::new(RenderIgnorePointer::new(true))).child(box_node(
                RenderSizedBox::new(Some(CLIPPED_ITEM.width()), Some(PINNED_HEADER)),
            )),
        );
        let clip = sliver_node(Mounted::new(RenderSliverClipRRect::new()))
            .label("clip")
            .child(
                sliver_node(RenderSliverToBoxAdapter::new())
                    .child(seen_child("target", leaf_of(CLIPPED_ITEM))),
            );
        let mut viewport = scrolled_viewport(AxisDirection::TopToBottom, CLIP_SCROLL);
        let _ = viewport.set_clip_behavior(Clip::None);
        // A filler after the clip gives the viewport room to scroll: it clamps a scroll past its
        // content.
        let filler = sliver_node(RenderSliverToBoxAdapter::new())
            .child(leaf_of(Rect::from_ltrb(0.0, 0.0, 300.0, 400.0)));
        in_viewport(viewport, [header, clip, filler])
    }
}

impl Keeper for SliverClipKeeper {
    fn name(self) -> &'static str {
        "sliver_clip_rrect"
    }

    fn label(self) -> &'static str {
        "clip"
    }

    fn mount(self, host: Host, subject: TreeNode) -> FrameRun {
        mount(host, subject)
    }

    /// The clip lies at the root's origin, so its paint coordinates are the root's.
    fn reported_clip(self, run: &FrameRun) -> Option<Rect> {
        let id = run.id("clip");
        assert_eq!(
            run.offset(id),
            Offset::ZERO,
            "sliver_clip_rrect: the clip lies at the viewport's origin"
        );
        flui_rendering::traits::RenderObject::<flui_rendering::protocol::SliverProtocol>::describe_approximate_paint_clip(
            run.owner()
                .render_object::<Mounted<RenderSliverClip<RRect>>>(id)
                .expect("the clip is the type under test"),
            0,
            Size::ZERO,
        )
    }

    /// From the header's end to the end of `target`, which the scroll puts 15 above the
    /// viewport.
    fn shown_clip(self, _run: &FrameRun, target: Rect) -> Option<Rect> {
        let scrolled_into_clip = CLIP_SCROLL - PINNED_HEADER;
        assert_eq!(
            target,
            CLIPPED_ITEM.translate_offset(Offset::new(0.0, -scrolled_into_clip)),
            "sliver_clip_rrect: target lies where the scroll puts it"
        );
        Some(Rect::from_ltrb(
            0.0,
            PINNED_HEADER,
            target.right(),
            target.bottom(),
        ))
    }

    fn empty(self, run: &mut FrameRun) {
        let id = run.id("clip");
        run.update::<Mounted<RenderSliverClip<RRect>>>(id, |clip| {
            let endless = BorderRadius::circular(f64::NAN);
            let _impact =
                clip.update(&mut RenderSliverClipRRect::new().with_border_radius(endless));
        });
    }
}

pub(super) fn harness_sliver_clip_hits_and_publishes_a_child_only_where_it_paints() {
    hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderSliverClip<RRect>>>(
        SliverClipKeeper,
        SliverClipKeeper::shows,
    );
}

/// A sliver hits a part where it paints it, in the four axis directions and
/// both growth directions: the carousel's masked item, at rest at one end of
/// the viewport, is hit exactly inside its mask. A reversed growth comes from
/// a center sliver after the carousel and an anchor at the viewport's far
/// edge, which puts the carousel's item at the other end.
pub(super) fn harness_a_sliver_part_is_hit_where_it_is_painted() {
    for axis in [
        AxisDirection::TopToBottom,
        AxisDirection::BottomToTop,
        AxisDirection::LeftToRight,
        AxisDirection::RightToLeft,
    ] {
        let mut forward = None;
        for reversed in [false, true] {
            let case = format!("{axis:?}, growth reversed {reversed}");
            // Before a center sliver the carousel grows backwards, and a
            // negative offset scrolls it as a positive one scrolls a
            // forward sliver.
            let pixels = if reversed {
                -CAROUSEL_SCROLL
            } else {
                CAROUSEL_SCROLL
            };
            let mut viewport = scrolled_viewport(axis, pixels);
            let mut slivers = vec![with_items(
                sliver_carousel(3),
                vec![seen_child("target", leaf_of(ITEM))],
            )];
            if reversed {
                let _impact = viewport.set_center(Some(1));
                let _impact = viewport.set_anchor(1.0);
                slivers.push(sliver_node(RenderSliverList::new(0, 50.0)));
            }
            let run = mount(Host::Alone, in_viewport(viewport, slivers));
            let id = run.id("sliver");
            assert_eq!(
                run.offset(id),
                Offset::ZERO,
                "{case}: precondition: the carousel paints from the root's origin"
            );

            let target = rect_in_root(&run, "target");
            let painted = painted_part(&run, target).expect("target is partly painted");
            assert_ne!(
                painted, target,
                "{case}: precondition: the mask cuts target"
            );
            assert_eq!(
                (SLIVER_CAROUSEL.clip_of)(run.owner(), id, 0)
                    .and_then(|clip| target.intersect(&clip)),
                Some(painted),
                "{case}: the carousel paints target under the clip it reports"
            );
            for point in samples_around(target) {
                assert_eq!(
                    hits(&run, "target", point),
                    painted.contains(point),
                    "{case}: target is hit at {point:?} only where it is painted ({painted:?})"
                );
            }
            // The clip is half-open in paint coordinates whatever the direction: a hit on its
            // left or top edge lands and one on its right or bottom edge does not. An edge is
            // read where it lies inside target and the viewport, so neither decides it; the
            // forward axes reach the trailing edge, the reversed ones the leading edge.
            let clip = (SLIVER_CAROUSEL.clip_of)(run.owner(), id, 0).expect("target is masked");
            let middle = painted.center();
            let horizontal = axis.axis() == Axis::Horizontal;
            let on_edge = |main: f64| {
                if horizontal {
                    Point::new(main, middle.y)
                } else {
                    Point::new(middle.x, main)
                }
            };
            let (start, end, inside) = if horizontal {
                (clip.left(), clip.right(), target.left()..target.right())
            } else {
                (clip.top(), clip.bottom(), target.top()..target.bottom())
            };
            let mut edges_read = 0;
            for (main, lands) in [(start, true), (end, false)] {
                if main > inside.start && main < inside.end && main > 0.0 && main < 300.0 {
                    assert_eq!(
                        hits(&run, "target", on_edge(main)),
                        lands,
                        "{case}: a hit on the clip's edge at {main} lands only on its leading \
                         edge ({clip:?})"
                    );
                    edges_read += 1;
                }
            }
            assert!(
                edges_read > 0,
                "{case}: precondition: an edge of {clip:?} is read"
            );
            match forward {
                None => forward = Some(target),
                Some(forward) => assert_ne!(
                    target, forward,
                    "{case}: precondition: the reversed growth puts target at the other end"
                ),
            }
        }
    }
}

/// A carousel paints its items smallest mask first, so the largest is painted
/// last, over any smaller one, and hit first. At rest, six items weighted 1,
/// 2 and 1 put item 0 on the large keyline, items 1 and 2 on the small ones
/// and items 3 and 4 on the end anchor: slot order would paint the largest
/// first.
pub(super) fn harness_a_carousel_paints_its_largest_mask_last() {
    const LABELS: [&str; 6] = ["item0", "item1", "item2", "item3", "item4", "item5"];
    let items: Vec<TreeNode> = LABELS
        .iter()
        .map(|&label| seen_child(label, leaf_of(ITEM)))
        .collect();
    let run = mount(
        Host::Alone,
        in_viewport(
            scrolled_viewport(AxisDirection::TopToBottom, 0.0),
            [with_items(sliver_carousel(LABELS.len()), items)],
        ),
    );
    let id = run.id("sliver");
    let mask = |slot: usize| {
        (SLIVER_CAROUSEL.clip_of)(run.owner(), id, slot)
            .unwrap_or_else(|| panic!("precondition: item {slot} is shown under a mask"))
    };
    let masks: Vec<Rect> = (0..5).map(mask).collect();
    assert!(
        masks[0].height() > masks[1].height() && masks[1].height() > masks[3].height(),
        "precondition: item 0's mask is the largest and item 3's the smallest: {masks:?}"
    );
    // The clip layers in paint order, the viewport's own first.
    let clips = run.layer_tree().map_or_default(inspect::clip_rects);
    let painted: Vec<Rect> = clips
        .into_iter()
        .filter(|clip| masks.contains(clip))
        .collect();
    assert_eq!(
        painted.len(),
        masks.len(),
        "every mask is a clip layer: {painted:?}"
    );
    assert!(
        painted
            .windows(2)
            .all(|pair| pair[0].height() <= pair[1].height()),
        "the items paint smallest mask first: {painted:?}"
    );
    assert_eq!(
        painted.last(),
        Some(&masks[0]),
        "the largest mask paints last"
    );
}

/// A grid delegate that panics, so the grid's own layout does.
#[derive(Debug)]
struct PanickingDelegate;

impl SliverGridDelegate for PanickingDelegate {
    fn layout(&self, _constraints: SliverConstraints) -> SliverGridLayout {
        panic!("deliberate test failure in the grid delegate")
    }

    fn should_relayout(&self, _old_delegate: &dyn SliverGridDelegate) -> bool {
        true
    }
}

/// After a layout that fails, by a returned error or a panic, a lazy sliver
/// shows nothing: its record hits no child and publishes none until a layout
/// succeeds, and the frame that contains a panic publishes nothing. The
/// failing child is laid out after `target`, which the last good layout
/// showed and the failed one laid out again. Only the grid's own layout can
/// panic through its public API, by a delegate that panics; a child whose
/// layout panics is contained by the walk, which hands the sliver a stand-in.
/// A later pass that skips the poisoned grid serves the viewport the grid's
/// last committed geometry: the sliver after it keeps its place, and the band
/// the grid keeps shows nothing until the grid lays out again.
pub(super) fn harness_a_lazy_sliver_shows_nothing_after_a_layout_that_fails() {
    for sliver in LAZY_SLIVERS {
        let name = sliver.name;
        let armed = Rc::new(Cell::new(None));
        let failing = box_node(FailsWhenArmed {
            failure: Rc::clone(&armed),
            label: None,
        })
        .label("failing");
        let after = sliver_node(RenderSliverToBoxAdapter::new()).child(
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(300.0, 50.0)),
            )))
            .label("after"),
        );
        let mut run = mount(
            Host::Alone,
            in_viewport(
                RenderViewport::new(AxisDirection::TopToBottom),
                [
                    with_items(
                        (sliver.sliver)(sliver.count.max(2)),
                        vec![seen_child("target", leaf_of(ITEM)), failing],
                    ),
                    after,
                ],
            ),
        );
        let id = run.id("sliver");
        let failing = run.id("failing");
        let target = rect_in_root(&run, "target");
        // The carousel masks the failing item too, so the clip layers do not
        // give target's part: it is target cut by its own clip.
        let painted = (sliver.clip_of)(run.owner(), id, 0)
            .map_or(Some(target), |clip| target.intersect(&clip))
            .expect("target is partly painted");
        let shows = |run: &FrameRun, when: &str| {
            assert!(
                hits(run, "target", painted.center()),
                "{name} {when}: target is hit where it is painted"
            );
            assert!(
                (sliver.publishes)(run.owner(), id, 0),
                "{name} {when}: target is published"
            );
            assert!(
                published_as(run, "target").is_some(),
                "{name} {when}: target is in the semantics tree"
            );
        };
        let shows_nothing = |run: &FrameRun, when: &str| {
            for point in samples_around(target) {
                assert!(
                    !hits(run, "target", point) && !hits(run, "failing", point),
                    "{name} {when}: no child is hit at {point:?}"
                );
            }
            for slot in [0, 1] {
                assert!(
                    !(sliver.publishes)(run.owner(), id, slot),
                    "{name} {when}: the child in slot {slot} is not published"
                );
                assert_eq!(
                    (sliver.clip_of)(run.owner(), id, slot),
                    None,
                    "{name} {when}: no clip is reported for slot {slot}"
                );
            }
        };
        shows(&run, "mounted");

        armed.set(Some(Failure::Refuses));
        run.owner_mut().mark_needs_layout(failing);
        run.owner_mut().mark_needs_layout(id);
        assert!(
            run.try_pump().is_err(),
            "{name}: the refusal reaches the frame"
        );
        // A refusal ends the frame before semantics, so the tree stays the
        // last frame's, as the picture does; the record publishes nothing.
        shows_nothing(&run, "after a refused layout");

        armed.set(None);
        run.owner_mut().mark_needs_layout(failing);
        run.owner_mut().mark_needs_layout(id);
        run.pump();
        shows(&run, "after the next good layout");

        if name == SLIVER_GRID.name {
            assert!(
                paints_target(&run),
                "{name}: precondition: the good layout paints target"
            );
            let after = run.id("after");
            let after_at = rect_in_root(&run, "after");
            run.update::<RenderSliverGrid>(id, |grid| {
                let _impact = grid.set_grid_delegate(Rc::new(PanickingDelegate));
            });
            let _frame = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.try_pump()));
            shows_nothing(&run, "after a layout that panics");
            // The panic poisons the grid: the walk hands the viewport a zero stand-in, clears
            // the grid's need for layout and paints it, and the empty record draws no child.
            assert!(
                !paints_target(&run),
                "{name}: the poisoned grid draws no child at its zero stand-in"
            );
            assert_eq!(
                published(&run),
                Vec::new(),
                "{name}: the frame that contains the panic publishes nothing"
            );

            // The sliver after the grid asks the viewport for a later pass, which marks
            // neither the grid nor a child of it: the walk skips the poisoned grid and
            // serves its last committed geometry, so the grid keeps a blank band.
            run.owner_mut().mark_needs_layout(after);
            run.pump();
            assert_eq!(
                rect_in_root(&run, "after"),
                after_at,
                "{name}: a later pass places the sliver after the poisoned grid where the good \
                 layout put it"
            );
            shows_nothing(&run, "in a later pass that skips the poisoned grid");
            assert!(
                !paints_target(&run),
                "{name}: the poisoned grid draws no child in a later pass"
            );

            run.update::<RenderSliverGrid>(id, |grid| {
                let _impact = grid
                    .set_grid_delegate(Rc::new(SliverGridDelegateWithFixedCrossAxisCount::new(6)));
            });
            run.pump();
            shows(&run, "after the layout that follows the panic");
        }
    }
}

/// A child whose own layout fails with a retriable error leaves the sliver
/// unsettled (`NEEDS_LAYOUT` and `LAYOUT_UNSETTLED` set), so paint, hit testing
/// and semantics all skip the sliver until the child poisons or recovers. Once
/// the child poisons (immediately on a panic, or after the retry budget on a
/// retriable failure), the pass that poisons it and any later pass serving its
/// stand-in lay the sliver out and paint it, keeping its other children shown:
/// `target` is painted, hit where it is painted and published.
pub(super) fn harness_a_lazy_sliver_keeps_showing_past_a_poisoned_child() {
    for sliver in LAZY_SLIVERS {
        let name = sliver.name;
        let armed = Rc::new(Cell::new(None));
        let failing = box_node(FailsWhenArmed {
            failure: Rc::clone(&armed),
            label: None,
        })
        .label("failing");
        let mut run = mount(
            Host::Alone,
            in_viewport(
                RenderViewport::new(AxisDirection::TopToBottom),
                [with_items(
                    (sliver.sliver)(sliver.count.max(2)),
                    vec![seen_child("target", leaf_of(ITEM)), failing],
                )],
            ),
        );
        let id = run.id("sliver");
        let failing = run.id("failing");
        let target = rect_in_root(&run, "target");
        let painted = (sliver.clip_of)(run.owner(), id, 0)
            .map_or(Some(target), |clip| target.intersect(&clip))
            .expect("target is partly painted");

        // Open retriable failure (attempts 1 and 2 of 3) triggered by a viewport
        // cross-axis resize so `sliver` lays `failing` out under new constraints
        // without queueing `failing` as its own relayout root: the sliver stays
        // unsettled, so paint, hit testing and semantics all skip it.
        let viewport_box = run
            .owner()
            .render_tree()
            .get(run.root())
            .expect("root")
            .children()[0];
        armed.set(Some(Failure::Retriable));
        run.owner_mut()
            .set_root_constraints(Some(BoxConstraints::tight(Size::new(301.0, 300.0))));
        run.update::<Mounted<RenderConstrainedBox>>(viewport_box, |root| {
            let _impact = root.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
                Size::new(301.0, 300.0),
            )));
        });
        for attempt in [1, 2] {
            if attempt == 2 {
                run.owner_mut().mark_needs_layout(id);
            }
            run.pump();
            assert!(
                !paints_target(&run),
                "{name} attempt {attempt}: paint skips the unsettled sliver"
            );
            assert!(
                !hits(&run, "target", painted.center()),
                "{name} attempt {attempt}: hit testing skips the unsettled sliver"
            );
            assert!(
                published_as(&run, "target").is_none(),
                "{name} attempt {attempt}: semantics skips the unsettled sliver"
            );
        }

        // Attempt 3 poisons the retriable child: the sliver settles and shows `target`.
        run.owner_mut().mark_needs_layout(id);
        run.pump();
        assert!(
            paints_target(&run)
                && hits(&run, "target", painted.center())
                && published_as(&run, "target").is_some(),
            "{name}: once the retriable child poisons, target is painted, hit and published"
        );

        // Recover `failing` back to 300x300, then verify immediate structural poison from a panic.
        armed.set(None);
        run.owner_mut()
            .set_root_constraints(Some(BoxConstraints::tight(Size::new(300.0, 300.0))));
        run.update::<Mounted<RenderConstrainedBox>>(viewport_box, |root| {
            let _impact = root.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
                Size::new(300.0, 300.0),
            )));
        });
        run.owner_mut().mark_needs_layout(failing);
        run.owner_mut().mark_needs_layout(id);
        run.pump();

        armed.set(Some(Failure::PanicsInLayout));
        run.owner_mut().mark_needs_layout(failing);
        run.owner_mut().mark_needs_layout(id);
        run.pump();
        assert_eq!(
            armed.get(),
            None,
            "{name}: precondition: the child's layout ran and panicked"
        );
        // A later pass: the poisoned child is served its stand-in.
        run.owner_mut().mark_needs_layout(id);
        run.pump();

        assert!(
            paints_target(&run),
            "{name}: the sliver paints target past its poisoned child"
        );
        assert!(
            hits(&run, "target", painted.center()),
            "{name}: target is hit where it is painted"
        );
        assert!(
            (sliver.publishes)(run.owner(), id, 0) && published_as(&run, "target").is_some(),
            "{name}: target is published"
        );
    }
}

/// While a `RenderFirstThatFits` probe fails with an open retriable error, the
/// pipeline keeps the box unsettled: paint skips it, and hit testing, `shows`
/// and semantics reach neither the failed probe nor the committed fallback
/// alternative until the probe poisons or recovers.
pub(super) fn harness_first_that_fits_hides_an_unsettled_probe_until_it_settles() {
    let armed = Rc::new(Cell::new(None));
    let first = box_node(FailsWhenArmed {
        failure: Rc::clone(&armed),
        label: Some("first"),
    })
    .label("first");
    let last = seen_child("last", box_node(RenderColoredBox::blue(40.0, 40.0)));
    let mut run = mount(
        Host::Alone,
        tight_box(
            box_node(RenderFirstThatFits::new())
                .child(first)
                .child(last),
        ),
    );
    let box_id = run.id("box");
    let first_id = run.id("first");
    let last_id = run.id("last");
    let sample = Point::new(20.0, 20.0);

    assert!(
        run.owner().shows(first_id)
            && hits(&run, "first", sample)
            && published_as(&run, "first").is_some()
            && !run.owner().shows(last_id),
        "mounted: first fits and is shown"
    );

    armed.set(Some(Failure::Retriable));
    run.owner_mut().mark_needs_layout(first_id);
    run.owner_mut().mark_needs_layout(box_id);
    for attempt in [1, 2] {
        if attempt == 2 {
            run.owner_mut().mark_needs_layout(box_id);
        }
        run.pump();
        assert!(
            !run.draw_list().colors().contains(&Color::BLUE),
            "attempt {attempt}: paint skips the unsettled RenderFirstThatFits"
        );
        assert!(
            !run.owner().shows(first_id)
                && !run.owner().shows(last_id)
                && !hits(&run, "first", sample)
                && !hits(&run, "last", sample)
                && published_as(&run, "first").is_none()
                && published_as(&run, "last").is_none(),
            "attempt {attempt}: neither alternative is hit or published while unsettled"
        );
    }

    // Attempt 3 poisons `first`: `box` settles and shows `last`.
    run.owner_mut().mark_needs_layout(box_id);
    run.pump();
    assert!(
        run.draw_list().colors().contains(&Color::BLUE)
            && run.owner().shows(last_id)
            && hits(&run, "last", sample)
            && published_as(&run, "last").is_some(),
        "once the failing probe poisons, the fallback alternative is painted, hit and published"
    );

    // Recovery restores `first`.
    armed.set(None);
    run.owner_mut().mark_needs_layout(first_id);
    run.owner_mut().mark_needs_layout(box_id);
    run.pump();
    assert!(
        run.owner().shows(first_id)
            && hits(&run, "first", sample)
            && published_as(&run, "first").is_some()
            && !run.owner().shows(last_id),
        "once the probe recovers, first is shown again"
    );
}

/// A carousel item whose mask is empty is laid out and not shown: a centred
/// hero layout whose spacing leaves its large keyline no room (a 140 px
/// viewport, 24 px between items) gives the item on it no extent. The item is
/// not published, no clip is reported for it, and the `shown` fact does not
/// count it.
pub(super) fn harness_a_carousel_item_with_an_empty_mask_is_not_shown() {
    const LABELS: [&str; 5] = ["item0", "item1", "item2", "item3", "item4"];
    let frames = CarouselItemFrames::new();
    let layout = CarouselLayout::hero(Alignment::CENTER).expect("a valid alignment");
    let carousel = sliver_node(RenderSliverCarousel::new(
        CarouselConfig::new(layout.clone(), 24.0),
        LABELS.len(),
        frames.clone(),
    ))
    .label("sliver");
    let items: Vec<TreeNode> = LABELS
        .iter()
        .map(|&label| seen_child(label, leaf_of(ITEM)))
        .collect();
    // At the rest of item 1, item 2 lies on the large keyline.
    let rest = CarouselGeometry::try_new(&layout, 140.0, 24.0, LABELS.len())
        .expect("the layout fits the viewport")
        .rest_offset(1);
    let viewport = box_node(scrolled_viewport(AxisDirection::TopToBottom, rest))
        .child(with_items(carousel, items));
    let run = mount(
        Host::Alone,
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(300.0, 140.0)),
        )))
        .child(viewport),
    );
    let id = run.id("sliver");
    let masks: Vec<Option<Rect>> = (0..LABELS.len()).map(|index| frames.mask(index)).collect();
    let empty: Vec<usize> = (0..LABELS.len())
        .filter(|&index| masks[index].is_some_and(|mask| mask.height() <= 0.0))
        .collect();
    let seen = masks
        .iter()
        .filter(|mask| mask.is_some_and(|mask| mask.height() > 0.0))
        .count();
    assert!(
        !empty.is_empty() && seen > 0,
        "precondition: one item's mask is empty and another's is not: {masks:?}"
    );
    for slot in empty {
        assert!(
            !(SLIVER_CAROUSEL.publishes)(run.owner(), id, slot),
            "the item in slot {slot}, whose mask is empty, is not published"
        );
        assert_eq!(
            (SLIVER_CAROUSEL.clip_of)(run.owner(), id, slot),
            None,
            "no clip is reported for the item in slot {slot}"
        );
    }
    let layout = flui_rendering::testing::seam::layout(run.owner());
    let line = layout
        .lines()
        .find(|line| line.contains("RenderSliverCarousel"))
        .expect("the carousel has a layout line");
    assert!(
        line.ends_with(&format!("shown={seen}")),
        "the `shown` fact counts the {seen} items with a mask: {line}"
    );
}

/// Whether the last frame painted `target`'s red leaf: no other leaf of these
/// rows is red.
fn paints_target(run: &FrameRun) -> bool {
    run.draw_list().colors().contains(&Color::RED)
}

/// Two tiles of a grid that overlap: each 100×100, their columns 50 apart.
#[derive(Debug)]
struct OverlappingTiles;

impl SliverGridDelegate for OverlappingTiles {
    fn layout(&self, _constraints: SliverConstraints) -> SliverGridLayout {
        SliverGridLayout::new(2, 100.0, 100.0).with_cross_axis_spacing(-50.0)
    }

    fn should_relayout(&self, _old_delegate: &dyn SliverGridDelegate) -> bool {
        false
    }
}

/// Where two parts overlap, the one painted later takes the hit: the parts
/// are hit in reverse paint order. A lazy sliver paints in slot order, and the
/// element tree attaches children in any order, so the tiles are attached in
/// both orders of their logical indices; a list and a fixed-extent list,
/// whose items do not overlap, are attached out of order to show their paint
/// order alone.
pub(super) fn harness_overlapping_parts_are_hit_in_reverse_paint_order() {
    for attached in [[0_usize, 1], [1, 0]] {
        let tile = |index: usize| {
            let leaf = if index == 0 {
                box_node(RenderColoredBox::red(100.0, 100.0)).label("tile0")
            } else {
                box_node(RenderColoredBox::blue(100.0, 100.0)).label("tile1")
            };
            item_at(index, leaf)
        };
        let grid = attached.iter().fold(
            sliver_node(RenderSliverGrid::new(OverlappingTiles, 2)).label("sliver"),
            |grid, &index| grid.child(tile(index)),
        );
        let run = mount(
            Host::Alone,
            in_viewport(RenderViewport::new(AxisDirection::TopToBottom), [grid]),
        );
        let label = |index: usize| if index == 0 { "tile0" } else { "tile1" };
        let painted: Vec<&str> = run
            .draw_list()
            .colors()
            .into_iter()
            .filter_map(|color| {
                if color == Color::RED {
                    Some("tile0")
                } else if color == Color::BLUE {
                    Some("tile1")
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            painted,
            attached.map(label).to_vec(),
            "attached {attached:?}: the tiles paint in slot order"
        );
        let [below, above] = attached.map(label);
        let hit_at = |x: f64| -> Vec<&str> {
            ["tile0", "tile1"]
                .into_iter()
                .filter(|tile| hits(&run, tile, Point::new(x, 50.0)))
                .collect()
        };
        assert_eq!(
            hit_at(75.0),
            vec![above],
            "attached {attached:?}: the tile painted last takes the hit where both lie"
        );
        assert_eq!(hit_at(25.0), vec!["tile0"], "attached {attached:?}");
        assert_eq!(hit_at(125.0), vec!["tile1"], "attached {attached:?}");
        assert_ne!(below, above);
    }

    // The lists position their children in the order of their logical
    // indices; they paint them in slot order too. The list shows the children
    // its band walk placed, in the order the walk placed them, and sorts
    // nothing; the fixed-extent list sorts its parts by slot.
    let lists: [(&str, TreeNode); 2] = [
        ("a list", sliver_node(RenderSliverList::new(2, 50.0))),
        (
            "a fixed-extent list",
            sliver_node(RenderSliverFixedExtentList::new(50.0, 2)),
        ),
    ];
    for (name, list) in lists {
        let list = [1_usize, 0]
            .into_iter()
            .fold(list.label("sliver"), |list, index| {
                let leaf = if index == 0 {
                    RenderColoredBox::red(300.0, 50.0)
                } else {
                    RenderColoredBox::blue(300.0, 50.0)
                };
                list.child(item_at(index, box_node(leaf)))
            });
        let run = mount(
            Host::Alone,
            in_viewport(RenderViewport::new(AxisDirection::TopToBottom), [list]),
        );
        let painted: Vec<&str> = run
            .draw_list()
            .colors()
            .into_iter()
            .filter_map(|color| {
                [(Color::RED, "item0"), (Color::BLUE, "item1")]
                    .into_iter()
                    .find(|(painted, _)| *painted == color)
                    .map(|(_, item)| item)
            })
            .collect();
        assert_eq!(
            painted,
            vec!["item1", "item0"],
            "{name} attached out of order paints in slot order"
        );
    }
}

/// The keeper of a [`LazySliver`].
fn keeper_of(sliver: LazySliver) -> LazySliverKeeper {
    match sliver {
        LazySliver::List => SLIVER_LIST,
        LazySliver::FixedExtentList => SLIVER_FIXED_EXTENT_LIST,
        LazySliver::Grid => SLIVER_GRID,
        LazySliver::Carousel => SLIVER_CAROUSEL,
        LazySliver::VariedExtentList => VARIED_EXTENT_LIST,
        LazySliver::Tree => TREE_SLIVER,
        LazySliver::Wheel => SLIVER_WHEEL,
    }
}

/// A pinned child the band has left is announced: laid out at its own place,
/// published, not painted and drawn under no clip, and it adds nothing to the
/// sliver's geometry. Unpinned, the band leaves it absent.
fn publishes_its_pinned_child_without_painting_it(sliver: LazySliver) {
    // Rows of 50 px; the band at a 1000 px scroll offset starts well past
    // row 0 (the cache extent reaches back 250 px).
    const SCROLLED: f64 = 1000.0;
    let keeper = keeper_of(sliver);
    let name = keeper.name;
    // The grid fits six tiles a row; give it as many rows as a list.
    let count = match sliver {
        LazySliver::Grid => 240,
        _ => 40,
    };
    let frame = |pins: &[usize]| {
        // A scrollable answers `ScrollIntoView` above its viewport, which
        // keeps a laid-out row past the cache addressable.
        let mut revealing = SemanticsConfiguration::new();
        revealing.add_action(
            SemanticsAction::ScrollIntoView,
            SemanticsActionHandler::new(|_| {}),
        );
        let scrollable = annotated(RenderSemanticsAnnotations::from_configuration(revealing))
            .child(viewport_with_scroll(0.0, sliver.mount(count, pins)));
        let mut run = RenderTester::mount(scrollable)
            .with_size(Size::new(300.0, 100.0))
            .with_semantics_enabled()
            .run_frame();
        let viewport = run.id("viewport");
        run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
            let _impact = viewport.set_offset(ScrollPosition::fixed(SCROLLED));
        });
        run.pump();
        run
    };
    let unpinned = frame(&[]);
    let run = frame(&[0]);
    let id = run.id("sliver");
    let row = run.id("item0");
    assert_eq!(
        run.owner().render_tree().parent(row),
        Some(id),
        "{name}: precondition: row 0 is a child of the sliver"
    );

    assert!(
        !(keeper.publishes)(unpinned.owner(), unpinned.id("sliver"), 0),
        "{name}: an unpinned row the band left is absent"
    );
    assert!(
        announced_labels(&unpinned)
            .iter()
            .all(|label| label != "row0"),
        "{name}: an unpinned row the band left is not in the semantics tree"
    );
    assert_eq!(
        run.offset(row).dy,
        sliver.first_item_at(100.0) - SCROLLED,
        "{name}: the pinned row is laid out at its own place, scrolled away"
    );
    assert!(
        (keeper.publishes)(run.owner(), id, 0),
        "{name}: the pinned row is published"
    );
    assert!(
        announced_labels(&run).iter().any(|label| label == "row0"),
        "{name}: the pinned row is in the semantics tree"
    );
    assert_eq!(
        (keeper.clip_of)(run.owner(), id, 0),
        None,
        "{name}: the pinned row is drawn under no clip"
    );
    assert!(
        !run.draw_list().colors().contains(&Color::BLUE),
        "{name}: the pinned row is not painted"
    );
    assert_eq!(
        run.sliver_geometry(id),
        unpinned.sliver_geometry(unpinned.id("sliver")),
        "{name}: a pinned row adds nothing to the geometry"
    );
}

/// An announced child is not hit where it lies under the point. A list's
/// pinned row 0 that grows once the band has left it is laid out at its own
/// place, across the whole window; the rows the band shows take a hit only on
/// a small leaf at their top left, so at the point only the record keeps the
/// pinned row from the hit. Only the list sizes a child by the child's own
/// extent, so only its pinned child can grow over the window.
pub(super) fn harness_a_pinned_child_under_the_point_is_not_hit() {
    const SCROLLED: f64 = 1000.0;
    const COUNT: usize = 40;
    let row = |height: f64| {
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(300.0, height)),
        )))
    };
    let mut list = RenderSliverList::new(COUNT, 50.0);
    let _impact = list.set_pinned(&[0]);
    let list = (0..COUNT).fold(sliver_node(list).label("sliver"), |list, index| {
        let child = if index == 0 {
            row(50.0)
                .label("item0")
                .child(box_node(RenderColoredBox::blue(300.0, 50.0)))
        } else {
            let leaf = box_node(RenderColoredBox::red(10.0, 10.0));
            let leaf = if index == 20 {
                leaf.label("leaf20")
            } else {
                leaf
            };
            row(50.0)
                .child(box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(leaf))
        };
        list.child(item_at(index, child))
    });
    let mut run = RenderTester::mount(viewport_with_scroll(0.0, list))
        .with_size(Size::new(300.0, 100.0))
        .run_frame();
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _impact = viewport.set_offset(ScrollPosition::fixed(SCROLLED));
    });
    run.pump();
    let item0 = run.id("item0");
    run.update::<Mounted<RenderConstrainedBox>>(item0, |row| {
        let _impact = row.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
            Size::new(300.0, 2000.0),
        )));
    });
    run.pump();

    let id = run.id("sliver");
    let point = Point::new(150.0, 50.0);
    assert!(
        rect_in_root(&run, "item0").contains(point),
        "precondition: the pinned row lies under {point:?}"
    );
    assert!(
        (SLIVER_LIST.publishes)(run.owner(), id, 0),
        "precondition: the pinned row is announced"
    );
    assert!(
        hits(&run, "leaf20", Point::new(5.0, 5.0)),
        "precondition: the hit reaches the rows the band shows"
    );
    assert!(
        !run.draw_list().colors().contains(&Color::BLUE),
        "the pinned row is not painted"
    );
    assert!(
        !hits(&run, "item0", point),
        "the pinned row is not hit under {point:?}"
    );
}

pub(super) fn harness_sliver_wheel_publishes_its_pinned_child_without_painting_it() {
    publishes_its_pinned_child_without_painting_it(LazySliver::Wheel);
}

pub(super) fn harness_sliver_list_publishes_its_pinned_child_without_painting_it() {
    publishes_its_pinned_child_without_painting_it(LazySliver::List);
}

pub(super) fn harness_varied_extent_list_publishes_its_pinned_child_without_painting_it() {
    publishes_its_pinned_child_without_painting_it(LazySliver::VariedExtentList);
}

pub(super) fn harness_tree_sliver_publishes_its_pinned_child_without_painting_it() {
    publishes_its_pinned_child_without_painting_it(LazySliver::Tree);
}

pub(super) fn harness_sliver_fixed_extent_list_publishes_its_pinned_child_without_painting_it() {
    publishes_its_pinned_child_without_painting_it(LazySliver::FixedExtentList);
}

pub(super) fn harness_sliver_grid_publishes_its_pinned_child_without_painting_it() {
    publishes_its_pinned_child_without_painting_it(LazySliver::Grid);
}

pub(super) fn harness_sliver_carousel_publishes_its_pinned_child_without_painting_it() {
    publishes_its_pinned_child_without_painting_it(LazySliver::Carousel);
}

// ============================================================================
// The overflow record
// ============================================================================

/// A child partly outside the box publishes a semantics rectangle and an
/// input region cut to the box, and one wholly outside publishes neither,
/// since nothing above the box can reveal it; without a clip both publish
/// their whole rectangles.
fn cuts_semantics_and_regions_at_the_overflow_clip(object: OverflowBox) {
    let name = object.name;
    let cut = |run: &FrameRun, when: &str| {
        assert_eq!(
            published(run),
            vec![("target".to_owned(), TARGET_INSIDE, false)],
            "{name} {when}: target is cut to the box and wholly is dropped"
        );
        assert_eq!(
            run.owner().input_regions(),
            vec![InputRegion::new(EXCLUSION, TARGET_INSIDE)],
            "{name} {when}: target's region is cut to the box and wholly reports none"
        );
    };
    let mut run = mount(
        Host::Alone,
        (object.over)(Clip::HardEdge, content(leaf_of(TARGET))),
    );
    cut(&run, "mounted clipping");

    // A clip change alone reaches semantics: the setter's impact carries it.
    (object.set_clip)(&mut run, Clip::None);
    run.pump();
    assert_eq!(
        published(&run),
        vec![
            ("target".to_owned(), TARGET, false),
            ("wholly".to_owned(), WHOLLY, false),
        ],
        "{name}: turning the clip off publishes the children whole"
    );
    (object.set_clip)(&mut run, Clip::HardEdge);
    run.pump();
    cut(&run, "after the clip is turned back on");

    let run = mount(
        Host::Alone,
        (object.over)(Clip::None, content(leaf_of(TARGET))),
    );
    assert_eq!(
        published(&run),
        vec![
            ("target".to_owned(), TARGET, false),
            ("wholly".to_owned(), WHOLLY, false),
        ],
        "{name}: an unclipped box publishes its children whole"
    );
    assert_eq!(
        run.owner().input_regions(),
        vec![
            InputRegion::new(EXCLUSION, TARGET),
            InputRegion::new(EXCLUSION, WHOLLY),
        ],
        "{name}: an unclipped box reports its children's whole regions"
    );
}

pub(super) fn harness_stack_cuts_semantics_and_regions_at_its_overflow_clip() {
    cuts_semantics_and_regions_at_the_overflow_clip(STACK);
}

pub(super) fn harness_indexed_stack_cuts_semantics_and_regions_at_its_overflow_clip() {
    cuts_semantics_and_regions_at_the_overflow_clip(INDEXED_STACK);
}

pub(super) fn harness_wrap_cuts_semantics_and_regions_at_its_overflow_clip() {
    cuts_semantics_and_regions_at_the_overflow_clip(WRAP);
}

pub(super) fn harness_fitted_box_cuts_semantics_and_regions_at_its_overflow_clip() {
    cuts_semantics_and_regions_at_the_overflow_clip(FITTED_BOX);
}

pub(super) fn harness_animated_size_cuts_semantics_and_regions_at_its_overflow_clip() {
    cuts_semantics_and_regions_at_the_overflow_clip(ANIMATED_SIZE);
}

pub(super) fn harness_constraints_transform_box_cuts_semantics_and_regions_at_its_overflow_clip() {
    cuts_semantics_and_regions_at_the_overflow_clip(CONSTRAINTS_TRANSFORM_BOX);
}

pub(super) fn harness_animated_inset_cuts_semantics_and_regions_at_its_overflow_clip() {
    cuts_semantics_and_regions_at_the_overflow_clip(ANIMATED_INSET);
}

/// An overflow clip is an authored clip like any other: each box clipping by
/// its overflow publishes, alone and under a scrollable, the semantics and
/// regions the same box publishes unclipped under a `RenderClipRect` of its
/// size, with one child partly outside and one wholly outside.
pub(super) fn harness_overflow_clip_publishes_what_a_clip_rect_publishes() {
    for object in OVERFLOW_BOXES {
        let name = object.name;
        for host in HOSTS {
            let clipped = mount(
                host,
                (object.over)(Clip::HardEdge, content(leaf_of(TARGET))),
            );
            let reference = mount(
                host,
                box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge)))
                    .child((object.over)(Clip::None, content(leaf_of(TARGET)))),
            );
            assert_eq!(
                published_as(&reference, "target"),
                Some((TARGET_INSIDE, false)),
                "{name} {host:?}: the clip rect cuts target"
            );
            assert_eq!(
                published(&clipped),
                published(&reference),
                "{name} {host:?}: the overflow clip publishes what a clip rect publishes"
            );
            assert_eq!(
                clipped.owner().input_regions(),
                reference.owner().input_regions(),
                "{name} {host:?}: the overflow clip cuts the regions a clip rect cuts"
            );
        }
    }
}

/// How a [`FailsWhenArmed`] fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    /// Its layout returns an error its parent hands up.
    Refuses,
    /// Its layout returns an unpoisoned retriable error that the walk swaps
    /// for a stand-in while keeping its parent unsettled until the retry
    /// budget is spent.
    Retriable,
    /// Its baseline, which the box reads during its own layout, panics.
    Panics,
    /// Its own layout panics: the walk contains the panic, poisons the leaf
    /// and hands the box a stand-in size, so the box's layout returns `Ok`
    /// from a degraded pass.
    PanicsInLayout,
}

/// A 50×50 leaf that fails on demand: its layout returns an error that
/// propagates up through its parent or panics, or its baseline query panics
/// inside the parent's layout. A panic disarms it first, so the test can tell
/// that the failing call ran.
#[derive(Debug)]
struct FailsWhenArmed {
    failure: Rc<Cell<Option<Failure>>>,
    label: Option<&'static str>,
}

impl Inspect for FailsWhenArmed {
    fn kind(&self) -> &'static str {
        "FailsWhenArmed"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for FailsWhenArmed {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        match self.failure.get() {
            Some(Failure::Refuses) => return Err(RenderError::TextContextBusy),
            Some(Failure::Retriable) => {
                return Err(RenderError::InvalidConstraints {
                    render_object: "FailsWhenArmed",
                    reason: "deliberate retriable failure",
                });
            }
            Some(Failure::PanicsInLayout) => {
                self.failure.set(None);
                panic!("deliberate test failure in a child's layout");
            }
            Some(Failure::Panics) | None => {}
        }
        Ok(ctx.constraints().constrain(Size::new(50.0, 50.0)))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        // Disarmed before it panics, so the test can tell that the query ran:
        // a pipeline that contains the box's panic still finishes the frame.
        if self.failure.get() == Some(Failure::Panics) {
            self.failure.set(None);
            panic!("deliberate test failure in a baseline query");
        }
        Ok(Some(40.0))
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        if let Some(label) = self.label {
            config.set_semantics_boundary(true);
            config.set_label(label);
        }
    }
}

/// After a layout that fails, by a returned error or a panic, a box clips to
/// the size it keeps, though its last good layout had nothing outside it: the
/// failed pass moved children, so no earlier answer is true of them. A child
/// whose own layout panics hands the box a stand-in size, which says nothing
/// of where the child is drawn, so that pass counts as failed too.
/// The configurations read no baseline in their layout, so that panic
/// does not reach them.
pub(super) fn harness_an_overflow_box_clips_after_a_layout_that_fails() {
    for object in OVERFLOW_BOXES {
        let name = object.name;
        let reads_no_line = [
            STACK.name,
            INDEXED_STACK.name,
            FITTED_BOX.name,
            ANIMATED_SIZE.name,
            CONSTRAINTS_TRANSFORM_BOX.name,
            ANIMATED_INSET.name,
            WRAP.name,
            WRAP_THAT_STOPS.name,
        ];
        let failures: &[Failure] = if reads_no_line.contains(&object.name) {
            &[Failure::Refuses, Failure::PanicsInLayout]
        } else {
            &[Failure::Refuses, Failure::Panics, Failure::PanicsInLayout]
        };
        for &failure in failures {
            let armed = Rc::new(Cell::new(None));
            let leaf = box_node(FailsWhenArmed {
                failure: Rc::clone(&armed),
                label: None,
            });
            let mut run = mount(
                Host::Alone,
                (object.inside)(Clip::HardEdge, inside_child(leaf)),
            );
            let id = run.id("box");
            let kept = run.box_geometry(id);
            assert!(
                !(object.overflows)(run.owner(), id),
                "{name}: precondition: the healthy layout has nothing outside the box"
            );
            assert_eq!((object.clip_of)(run.owner(), id, kept), None, "{name}");

            armed.set(Some(failure));
            let leaf = run.id("leaf");
            run.owner_mut().mark_needs_layout(leaf);
            run.owner_mut().mark_needs_layout(id);
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.try_pump()));
            match failure {
                Failure::Refuses => assert!(
                    matches!(failed, Ok(Err(_))),
                    "{name}: the refusal reaches the frame: {failed:?}"
                ),
                Failure::Retriable => assert!(
                    matches!(failed, Ok(Ok(_))),
                    "{name}: the walk turns the retriable failure into a stand-in: {failed:?}"
                ),
                Failure::Panics | Failure::PanicsInLayout => assert_eq!(
                    armed.get(),
                    None,
                    "{name} {failure:?}: the box's layout reached the panicking call"
                ),
            }
            assert!(
                (object.overflows)(run.owner(), id),
                "{name} {failure:?}: a failed layout leaves the box clipping"
            );
            assert_eq!(
                (object.clip_of)(run.owner(), id, run.box_geometry(id)),
                Some(Rect::from_origin_size(Point::ZERO, run.box_geometry(id))),
                "{name} {failure:?}: the box clips to the size it keeps"
            );
            assert_eq!(run.box_geometry(id), kept, "{name} {failure:?}");

            armed.set(None);
            run.owner_mut().mark_needs_layout(leaf);
            run.owner_mut().mark_needs_layout(id);
            run.pump();
            assert!(
                !(object.overflows)(run.owner(), id),
                "{name} {failure:?}: the next good layout answers again"
            );
        }
    }
}

/// A hidden child whose layout fails does not make an indexed stack clip the
/// child it shows: the stack reads the walk's report of a stand-in right after
/// it lays out the displayed child, before the hidden ones it does not wait
/// on. The failing child comes first, so laid out in index order it would be
/// reported before the displayed one. It panics in the first pass and stays
/// poisoned in the next, which serves its stand-in again. With the failing
/// child displayed instead, the same passes keep the box clipping, which
/// shows that the walk did report them.
pub(super) fn harness_an_indexed_stack_answers_through_a_hidden_child_that_fails() {
    let inside = || StackParentData::new().with_left(20.0).with_top(20.0);
    for positioned in [false, true] {
        for shown in [1, 0] {
            let case = format!("positioned {positioned}, showing child {shown}");
            let armed = Rc::new(Cell::new(None));
            let failing = box_node(FailsWhenArmed {
                failure: Rc::clone(&armed),
                label: None,
            })
            .label("failing");
            let fitting = leaf_of(Rect::from_ltrb(0.0, 0.0, 50.0, 50.0));
            let (failing, fitting) = if positioned {
                (
                    failing.with_stack_parent_data(inside()),
                    fitting.with_stack_parent_data(inside()),
                )
            } else {
                (failing, fitting)
            };
            let mut run = mount(
                Host::Alone,
                tight_box(
                    box_node(Mounted::new(
                        RenderIndexedStack::of(
                            RenderStack::new().with_clip_behavior(Clip::HardEdge),
                        )
                        .with_index(Some(shown)),
                    ))
                    .child(failing)
                    .child(fitting),
                ),
            );
            let id = run.id("box");
            let failing = run.id("failing");
            assert!(
                !(INDEXED_STACK.overflows)(run.owner(), id),
                "{case}: precondition: the healthy layout has nothing outside the box"
            );

            armed.set(Some(Failure::PanicsInLayout));
            run.owner_mut().mark_needs_layout(failing);
            run.owner_mut().mark_needs_layout(id);
            let _contained =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.try_pump()));
            assert_eq!(armed.get(), None, "{case}: the failing child's layout ran");
            let failed_pass = (INDEXED_STACK.overflows)(run.owner(), id);

            run.owner_mut().mark_needs_layout(id);
            let _contained =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.try_pump()));
            let poisoned_pass = (INDEXED_STACK.overflows)(run.owner(), id);

            let displayed_fails = shown == 0;
            assert_eq!(
                (failed_pass, poisoned_pass),
                (displayed_fails, displayed_fails),
                "{case}: only the displayed child's stand-in keeps the box clipping"
            );
            if !displayed_fails {
                assert!(!records_a_clip(&run), "{case}: and no clip is pushed");
            }
        }
    }
}

/// A layout that returns early answers like one that runs to the end: an
/// overflowing box that loses its child, and an indexed stack whose index
/// becomes none, no longer clip.
pub(super) fn harness_an_overflow_answer_is_cleared_by_a_layout_that_returns_early() {
    for object in OVERFLOW_BOXES {
        let name = object.name;
        let mut run = mount(
            Host::Alone,
            (object.over)(Clip::HardEdge, content(leaf_of(TARGET))),
        );
        let id = run.id("box");
        assert!(
            (object.overflows)(run.owner(), id),
            "{name}: precondition: the content overflows"
        );
        (object.empty)(&mut run);
        run.pump();
        assert!(
            !(object.overflows)(run.owner(), id),
            "{name}: the early exit clears the answer"
        );
        assert!(!records_a_clip(&run), "{name}: and pushes no clip");
    }
}

/// Asserts the box labelled `box` neither answers an overflow nor clips.
fn assert_fits(run: &FrameRun, object: OverflowBox, case: &str) {
    let id = run.id("box");
    assert!(!(object.overflows)(run.owner(), id), "{case}: no overflow");
    assert_eq!(
        (object.clip_of)(run.owner(), id, run.box_geometry(id)),
        None,
        "{case}: reports no clip"
    );
    assert!(!records_a_clip(run), "{case}: pushes no clip");
}

/// A child that fits exactly is no overflow, though the arithmetic that
/// places it rounds past the box. A child against the far edge sits at
/// `size - child`, and adding the child back rounds past the box
/// (101.11 − 16.9 + 16.9 > 101.11 in `f64`): a stack's positioned child, a
/// constraints transform box's aligned child, an inset with no room on its far
/// sides, and an animated size whose refused resize leaves a smaller child
/// aligned in the size it keeps. A wrap's runs can sum the same error past
/// its extent, and a covering fit of a child with the box's own aspect ratio
/// computes a source a rounding error short of the child. A child placed from
/// the far edge can also land a rounding error before the near edge, which
/// reaches the left and top operands.
pub(super) fn harness_a_child_that_fits_exactly_does_not_clip() {
    let edge: f64 = 101.11;
    let child_extent: f64 = 16.9;
    assert!(
        (edge - child_extent) + child_extent > edge,
        "precondition: placing the child at the far edge rounds past the box"
    );
    let sized = |object: TreeNode| {
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(edge, edge)),
        )))
        .child(object.label("box"))
    };
    let leaf = || leaf_of(Rect::from_ltrb(0.0, 0.0, child_extent, child_extent));
    let far = || StackParentData::new().with_right(0.0).with_bottom(0.0);

    let run = mount(
        Host::Alone,
        sized(
            box_node(Mounted::new(
                RenderStack::new().with_clip_behavior(Clip::HardEdge),
            ))
            .child(leaf().with_stack_parent_data(far())),
        ),
    );
    assert_fits(&run, STACK, "stack positioned at the far edge");

    let run = mount(
        Host::Alone,
        sized(
            box_node(Mounted::new(RenderIndexedStack::of(
                RenderStack::new().with_clip_behavior(Clip::HardEdge),
            )))
            .child(leaf().with_stack_parent_data(far())),
        ),
    );
    assert_fits(
        &run,
        INDEXED_STACK,
        "indexed_stack positioned at the far edge",
    );

    let run = mount(
        Host::Alone,
        sized(
            box_node(Mounted::new(RenderConstraintsTransformBox::new(
                Alignment::BOTTOM_RIGHT,
                None,
                Clip::HardEdge,
            )))
            .child(leaf()),
        ),
    );
    assert_fits(
        &run,
        CONSTRAINTS_TRANSFORM_BOX,
        "constraints_transform_box aligned to the far edge",
    );

    let child = Size::new(1.1, 1.2);
    let size = Size::new(child.width * 3.0, child.height * 3.0);
    assert!(
        BoxFit::Cover.apply(child, size).source.height < child.height,
        "precondition: the covering source rounds short of the child"
    );
    let run = mount(
        Host::Alone,
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(size),
        )))
        .child(
            box_node(Mounted::new(RenderFittedBox::new(
                BoxFit::Cover,
                Alignment::TOP_LEFT,
                Clip::HardEdge,
            )))
            .label("box")
            .child(leaf_of(Rect::from_origin_size(Point::ZERO, child))),
        ),
    );
    assert_fits(
        &run,
        FITTED_BOX,
        "fitted_box covering with the child's aspect",
    );

    // An inset that leaves no room on the right and bottom lays its child out
    // at `edge - left` and places it at `left`.
    let run = mount(
        Host::Alone,
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(edge, edge)),
        )))
        .child(
            box_node(Mounted::new(RenderAnimatedInset::new(
                Rc::new(ConstantAnimation::new(RelativeRect::from_ltrb(
                    child_extent,
                    child_extent,
                    0.0,
                    0.0,
                ))),
                Clip::HardEdge,
            )))
            .label("box")
            .child(leaf()),
        ),
    );
    assert_fits(
        &run,
        ANIMATED_INSET,
        "animated_inset with no room on the far sides",
    );

    // A wrap compares its content with its own extent: two runs, one per
    // full-width child, whose heights sum a rounding error past the box.
    let run = mount(
        Host::Alone,
        sized(
            box_node(Mounted::new(
                RenderWrap::new().with_clip_behavior(Clip::HardEdge),
            ))
            .child(leaf_of(Rect::from_ltrb(0.0, 0.0, edge, child_extent)))
            .child(leaf_of(Rect::from_ltrb(
                0.0,
                0.0,
                edge,
                edge - child_extent,
            ))),
        ),
    );
    assert_fits(&run, WRAP, "wrap whose runs fill the box");

    // An animated size whose motion refuses the resize keeps showing the first
    // child's size while the child shrinks; aligned bottom-right, the child
    // then sits at `edge - child`.
    let driver = VsyncDriver::new();
    let refusing = SizeMotion::new(Some(driver.vsync()));
    let mut run = mount(
        Host::Alone,
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::new(0.0, 200.0, 0.0, 200.0),
        )))
        .child(
            box_node(Mounted::new(
                RenderAnimatedSize::new(refusing.handle(), refused_run())
                    .with_alignment(Alignment::BOTTOM_RIGHT),
            ))
            .label("box")
            .child(
                box_node(Mounted::new(RenderConstrainedBox::new(
                    BoxConstraints::tight(Size::new(edge, edge)),
                )))
                .label("shrinks")
                .child(leaf()),
            ),
        ),
    );
    let shrinks = run.id("shrinks");
    flui_rendering::testing::update_render_object::<Mounted<RenderConstrainedBox>>(
        run.owner_mut(),
        shrinks,
        |shrinks| {
            shrinks.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
                Size::new(child_extent, child_extent),
            )))
        },
    );
    run.pump();
    let id = run.id("box");
    assert_eq!(
        (run.box_geometry(id), run.box_geometry(shrinks)),
        (Size::new(edge, edge), Size::new(child_extent, child_extent)),
        "precondition: the resize is refused, so the box keeps the first size"
    );
    assert_fits(
        &run,
        ANIMATED_SIZE,
        "animated_size aligning a smaller child to the far edge",
    );
    drop(refusing);

    // A child placed from the far edge can land a rounding error before the
    // near edge: `width - right - child` is negative here.
    let width: f64 = 50.91;
    let (gap, extent) = (1.49, 49.42);
    assert!(
        width - gap - extent < 0.0,
        "precondition: the near offset rounds below zero"
    );
    for (along, from_far) in [
        (
            "left",
            StackParentData::new()
                .with_right(gap)
                .with_width(extent)
                .with_top(0.0)
                .with_height(10.0),
        ),
        (
            "top",
            StackParentData::new()
                .with_bottom(gap)
                .with_height(extent)
                .with_left(0.0)
                .with_width(10.0),
        ),
    ] {
        let run = mount(
            Host::Alone,
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(width, width)),
            )))
            .child(
                box_node(Mounted::new(
                    RenderStack::new().with_clip_behavior(Clip::HardEdge),
                ))
                .label("box")
                .child(leaf().with_stack_parent_data(from_far)),
            ),
        );
        assert_fits(
            &run,
            STACK,
            &format!("stack child placed from the far edge, {along}"),
        );
    }
}

/// When nothing overflows, a box reports no clip and pushes none. Under
/// `Clip::None` a box that overflows reports no clip either, and a fitted box
/// over an empty child, which paints nothing, does not overflow.
pub(super) fn harness_no_overflow_reports_no_clip() {
    for object in OVERFLOW_BOXES {
        let name = object.name;
        let run = mount(
            Host::Alone,
            (object.inside)(
                Clip::HardEdge,
                inside_child(leaf_of(Rect::from_ltrb(0.0, 0.0, 50.0, 50.0))),
            ),
        );
        let id = run.id("box");
        assert!(!(object.overflows)(run.owner(), id), "{name}");
        assert_eq!(
            (object.clip_of)(run.owner(), id, run.box_geometry(id)),
            None,
            "{name}: nothing overflows, so no clip is reported"
        );
        assert!(!records_a_clip(&run), "{name}: and none is pushed");

        let mut run = mount(
            Host::Alone,
            (object.over)(Clip::HardEdge, content(leaf_of(TARGET))),
        );
        let id = run.id("box");
        assert!((object.overflows)(run.owner(), id), "{name}");
        (object.set_clip)(&mut run, Clip::None);
        run.pump();
        assert_eq!(
            (object.clip_of)(run.owner(), id, run.box_geometry(id)),
            None,
            "{name}: Clip::None reports no clip though the content overflows"
        );
        assert!(!records_a_clip(&run), "{name}: and pushes none");
    }

    let run = mount(
        Host::Alone,
        fitted_box(
            Clip::HardEdge,
            inside_child(box_node(RenderColoredBox::red(0.0, 0.0))),
        ),
    );
    assert!(
        !(FITTED_BOX.overflows)(run.owner(), run.id("box")),
        "a fitted box over an empty child does not overflow"
    );

    // The crop is decided in layout alone, so a fit change relayouts: a fit
    // that scales the content into the box clears the clip.
    let mut run = mount(
        Host::Alone,
        fitted_box(Clip::HardEdge, content(leaf_of(TARGET))),
    );
    let id = run.id("box");
    assert!(
        (FITTED_BOX.overflows)(run.owner(), id),
        "precondition: an unscaled fit crops the content"
    );
    flui_rendering::testing::update_render_object::<Mounted<RenderFittedBox>>(
        run.owner_mut(),
        id,
        |fitted| {
            let mut next = fitted.configuration().clone().with_fit(BoxFit::Contain);
            fitted.update(&mut next)
        },
    );
    run.pump();
    assert!(
        !(FITTED_BOX.overflows)(run.owner(), id),
        "a fit that scales the content into the box crops nothing"
    );
    assert!(!records_a_clip(&run), "and pushes no clip");
}

/// A box no layout has reached clips: its record starts where a layout
/// that failed leaves it.
pub(super) fn harness_an_overflow_box_clips_before_its_first_layout() {
    let size = BOX.size();
    let clip = Some(BOX);
    let stack = Mounted::new(RenderStack::new().with_clip_behavior(Clip::HardEdge));
    assert_eq!(
        flui_rendering::traits::RenderObject::<BoxProtocol>::describe_approximate_paint_clip(
            &stack, 0, size
        ),
        clip,
        "stack"
    );

    let indexed = Mounted::new(RenderIndexedStack::of(
        RenderStack::new().with_clip_behavior(Clip::HardEdge),
    ));
    assert_eq!(
        flui_rendering::traits::RenderObject::<BoxProtocol>::describe_approximate_paint_clip(
            &indexed, 0, size
        ),
        clip,
        "indexed_stack"
    );

    let fitted = Mounted::new(RenderFittedBox::new(
        BoxFit::None,
        Alignment::TOP_LEFT,
        Clip::HardEdge,
    ));
    assert_eq!(
        flui_rendering::traits::RenderObject::<BoxProtocol>::describe_approximate_paint_clip(
            &fitted, 0, size
        ),
        clip,
        "fitted_box"
    );

    let animated = Mounted::new(
        RenderAnimatedSize::new(released_motion(), linear_run())
            .with_alignment(Alignment::TOP_LEFT),
    );
    assert_eq!(
        flui_rendering::traits::RenderObject::<BoxProtocol>::describe_approximate_paint_clip(
            &animated, 0, size
        ),
        clip,
        "animated_size"
    );

    let transform = Mounted::new(RenderConstraintsTransformBox::new(
        Alignment::TOP_LEFT,
        None,
        Clip::HardEdge,
    ));
    assert_eq!(
        flui_rendering::traits::RenderObject::<BoxProtocol>::describe_approximate_paint_clip(
            &transform, 0, size
        ),
        clip,
        "constraints_transform_box"
    );

    let inset = Mounted::new(RenderAnimatedInset::new(
        Rc::new(ConstantAnimation::new(RelativeRect::default())),
        Clip::HardEdge,
    ));
    assert_eq!(
        flui_rendering::traits::RenderObject::<BoxProtocol>::describe_approximate_paint_clip(
            &inset, 0, size
        ),
        clip,
        "animated_inset"
    );
}

/// The four sides a child can leave a box by, each alone.
#[derive(Clone, Copy, Debug)]
enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

const SIDES: [Side; 4] = [Side::Left, Side::Top, Side::Right, Side::Bottom];

impl Side {
    /// An alignment outside the unit square that pushes a 50×50 child out of
    /// a 100×100 box by this side alone.
    fn pushing_alignment(self) -> Alignment {
        match self {
            Self::Left => Alignment::new(-3.0, 0.0),
            Self::Top => Alignment::new(0.0, -3.0),
            Self::Right => Alignment::new(3.0, 0.0),
            Self::Bottom => Alignment::new(0.0, 3.0),
        }
    }

    /// Where a 50×50 positioned child leaves a 100×100 stack by this side
    /// alone.
    fn positioned_at(self) -> StackParentData {
        let (left, top) = match self {
            Self::Left => (-20.0, 20.0),
            Self::Top => (20.0, -20.0),
            Self::Right => (70.0, 20.0),
            Self::Bottom => (20.0, 70.0),
        };
        StackParentData::new().with_left(left).with_top(top)
    }

    /// Where a 50×50 positioned child leaves a 100×100 stack by `by` past
    /// this side alone.
    fn positioned_past(self, by: f64) -> StackParentData {
        let (left, top) = match self {
            Self::Left => (-by, 20.0),
            Self::Top => (20.0, -by),
            Self::Right => (50.0 + by, 20.0),
            Self::Bottom => (20.0, 50.0 + by),
        };
        StackParentData::new().with_left(left).with_top(top)
    }

    /// Insets that put the child of a 100×100 animated inset 20 past this
    /// side alone: the child grows by 20 on this side's axis and starts at
    /// the box's top left unless this side is the left or the top.
    fn negative_inset(self) -> RelativeRect {
        match self {
            Self::Left => RelativeRect::from_ltrb(-20.0, 0.0, 0.0, 0.0),
            Self::Top => RelativeRect::from_ltrb(0.0, -20.0, 0.0, 0.0),
            Self::Right => RelativeRect::from_ltrb(0.0, 0.0, -20.0, 0.0),
            Self::Bottom => RelativeRect::from_ltrb(0.0, 0.0, 0.0, -20.0),
        }
    }

    /// A child larger than a 100×100 box on this side's axis, and the
    /// alignment that puts its excess on this side alone.
    fn larger_child(self) -> (Size, Alignment) {
        match self {
            Self::Left => (Size::new(200.0, 100.0), Alignment::TOP_RIGHT),
            Self::Top => (Size::new(100.0, 200.0), Alignment::BOTTOM_LEFT),
            Self::Right => (Size::new(200.0, 100.0), Alignment::TOP_LEFT),
            Self::Bottom => (Size::new(100.0, 200.0), Alignment::TOP_LEFT),
        }
    }
}

/// Asserts the box labelled `box` answers that it overflows and clips.
fn assert_clips(run: &FrameRun, object: OverflowBox, case: &str) {
    let id = run.id("box");
    assert!((object.overflows)(run.owner(), id), "{case}: overflows");
    assert_eq!(
        (object.clip_of)(run.owner(), id, run.box_geometry(id)),
        Some(BOX),
        "{case}: reports the clip"
    );
    assert!(records_a_clip(run), "{case}: pushes the clip");
}

/// One side or one axis alone is enough to clip: a child leaving a stack
/// (positioned, or not positioned under an alignment beyond -1..=1), a
/// constraints transform box, an animated size or an animated inset by one
/// side only, a fit that crops one axis only, and an indexed stack whose
/// displayed child overflows while the hidden one does not. A stack child or
/// a crop a hundredth of a pixel past the box clips too: the tolerance absorbs
/// rounding only. A hidden child
/// that overflows does not make the box clip. A wrap's cross-axis operand is
/// reached by the table rows, whose content is taller than the box; its
/// main-axis operand is reached by no layout (`RenderWrap::lay_out` says
/// why), so no row holds it.
pub(super) fn harness_an_overflow_by_one_operand_alone_clips() {
    let leaf = || leaf_of(Rect::from_ltrb(0.0, 0.0, 50.0, 50.0));
    for side in SIDES {
        let run = mount(
            Host::Alone,
            tight_box(
                box_node(Mounted::new(
                    RenderStack::new().with_clip_behavior(Clip::HardEdge),
                ))
                .child(leaf().with_stack_parent_data(side.positioned_at())),
            ),
        );
        assert_clips(&run, STACK, &format!("stack {side:?}"));

        // The tolerance absorbs rounding, not a visible fraction of a pixel.
        let run = mount(
            Host::Alone,
            tight_box(
                box_node(Mounted::new(
                    RenderStack::new().with_clip_behavior(Clip::HardEdge),
                ))
                .child(leaf().with_stack_parent_data(side.positioned_past(0.01))),
            ),
        );
        assert_clips(&run, STACK, &format!("stack {side:?} by 0.01"));

        // A child that is not positioned leaves a stack under an alignment
        // beyond -1..=1, and the stacks test it as they test a positioned one.
        let run = mount(
            Host::Alone,
            tight_box(
                box_node(Mounted::new(
                    RenderStack::new()
                        .with_alignment(side.pushing_alignment())
                        .with_clip_behavior(Clip::HardEdge),
                ))
                .child(leaf()),
            ),
        );
        assert_clips(&run, STACK, &format!("stack aligned {side:?}"));
        let run = mount(
            Host::Alone,
            tight_box(
                box_node(Mounted::new(RenderIndexedStack::of(
                    RenderStack::new()
                        .with_alignment(side.pushing_alignment())
                        .with_clip_behavior(Clip::HardEdge),
                )))
                .child(leaf()),
            ),
        );
        assert_clips(
            &run,
            INDEXED_STACK,
            &format!("indexed_stack aligned {side:?}"),
        );

        let run = mount(
            Host::Alone,
            tight_box(
                box_node(Mounted::new(RenderConstraintsTransformBox::new(
                    side.pushing_alignment(),
                    None,
                    Clip::HardEdge,
                )))
                .child(leaf()),
            ),
        );
        assert_clips(
            &run,
            CONSTRAINTS_TRANSFORM_BOX,
            &format!("constraints_transform_box {side:?}"),
        );

        let (child, alignment) = side.larger_child();
        let run = mount(
            Host::Alone,
            animated_size_aligned(
                alignment,
                leaf_of(Rect::from_origin_size(Point::ZERO, child)),
            ),
        );
        assert_clips(&run, ANIMATED_SIZE, &format!("animated_size {side:?}"));

        let run = mount(
            Host::Alone,
            animated_inset_at(side.negative_inset(), Clip::HardEdge, leaf()),
        );
        assert_clips(&run, ANIMATED_INSET, &format!("animated_inset {side:?}"));
    }

    // A child a hundredth of a pixel wider than the box is cropped.
    let run = mount(
        Host::Alone,
        tight_box(
            box_node(Mounted::new(RenderFittedBox::new(
                BoxFit::None,
                Alignment::TOP_LEFT,
                Clip::HardEdge,
            )))
            .child(leaf_of(Rect::from_ltrb(0.0, 0.0, 100.01, 50.0))),
        ),
    );
    assert_clips(&run, FITTED_BOX, "fitted_box cropping 0.01");

    // A covering fit crops the axis the child is longer on, and only it; the
    // clip cuts the scaled child's semantics to the box.
    for child in [Size::new(200.0, 100.0), Size::new(100.0, 200.0)] {
        let rect = Rect::from_origin_size(Point::ZERO, child);
        let run = mount(
            Host::Alone,
            tight_box(
                box_node(Mounted::new(RenderFittedBox::new(
                    BoxFit::Cover,
                    Alignment::CENTER,
                    Clip::HardEdge,
                )))
                .child(seen_child("leaf", leaf_of(rect))),
            ),
        );
        assert_clips(&run, FITTED_BOX, &format!("fitted_box Cover {child:?}"));
        assert_eq!(
            published(&run),
            vec![("leaf".to_owned(), BOX, false)],
            "fitted_box Cover {child:?}: the scaled child is published cut to the box"
        );
    }

    // Child 0 lies inside the box and child 1 leaves it by the right.
    let indexed = |index: usize| {
        mount(
            Host::Alone,
            tight_box(
                box_node(Mounted::new(
                    RenderIndexedStack::of(RenderStack::new().with_clip_behavior(Clip::HardEdge))
                        .with_index(Some(index)),
                ))
                .child(
                    leaf().with_stack_parent_data(
                        StackParentData::new().with_left(20.0).with_top(20.0),
                    ),
                )
                .child(leaf().with_stack_parent_data(Side::Right.positioned_at())),
            ),
        )
    };
    assert_clips(
        &indexed(1),
        INDEXED_STACK,
        "indexed_stack showing the overflowing child",
    );
    let run = indexed(0);
    let id = run.id("box");
    assert!(
        !(INDEXED_STACK.overflows)(run.owner(), id),
        "indexed_stack: a hidden child that overflows does not make the box clip"
    );
    assert!(!records_a_clip(&run), "indexed_stack: and pushes no clip");
}

/// An animated size answers from where its child lies, not from the size it
/// aims for: a resize its motion refuses leaves the target behind the grown
/// child, and a tight parent snaps the box while the child, laid out at the
/// box's size, is aligned in it rather than left at an offset kept from a
/// larger child.
pub(super) fn harness_an_animated_size_answers_from_where_its_child_lies() {
    // A motion that refuses every resize: the shown size stays at the first child's 100×100 while
    // the child grows.
    let driver = VsyncDriver::new();
    let refusing = SizeMotion::new(Some(driver.vsync()));
    let mut run = mount(
        Host::Alone,
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::new(100.0, 200.0, 100.0, 200.0),
        )))
        .child(
            box_node(Mounted::new(
                RenderAnimatedSize::new(refusing.handle(), refused_run())
                    .with_alignment(Alignment::TOP_LEFT),
            ))
            .label("box")
            .child(
                box_node(Mounted::new(RenderConstrainedBox::new(
                    BoxConstraints::tight(BOX.size()),
                )))
                .label("grows")
                .child(leaf_of(BOX)),
            ),
        ),
    );
    let id = run.id("box");
    assert!(
        !(ANIMATED_SIZE.overflows)(run.owner(), id),
        "precondition: the first child fits"
    );
    let grows = run.id("grows");
    flui_rendering::testing::update_render_object::<Mounted<RenderConstrainedBox>>(
        run.owner_mut(),
        grows,
        |grows| {
            grows.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
                Size::new(200.0, 200.0),
            )))
        },
    );
    run.pump();
    assert_eq!(
        (driver.vsync().has_running(), run.box_geometry(id)),
        (false, BOX.size()),
        "precondition: the resize is refused, so no run starts and the size stays"
    );
    assert_clips(&run, ANIMATED_SIZE, "a refused resize");
    drop(refusing);

    // A 200×200 child aligned bottom-right in the 100×100 shown size lies at
    // (-100, -100); a tight 100×100 parent then lays it out at 100×100.
    let mut run = mount(
        Host::Alone,
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::new(100.0, 200.0, 100.0, 200.0),
        )))
        .label("parent")
        .child(
            box_node(Mounted::new(
                RenderAnimatedSize::new(released_motion(), linear_run())
                    .with_alignment(Alignment::BOTTOM_RIGHT),
            ))
            .label("box")
            .child(seen_child(
                "leaf",
                leaf_of(Rect::from_ltrb(0.0, 0.0, 200.0, 200.0)),
            )),
        ),
    );
    assert_clips(
        &run,
        ANIMATED_SIZE,
        "precondition: the larger child is clipped",
    );
    let parent = run.id("parent");
    flui_rendering::testing::update_render_object::<Mounted<RenderConstrainedBox>>(
        run.owner_mut(),
        parent,
        |parent| {
            parent.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
                BOX.size(),
            )))
        },
    );
    run.pump();
    let id = run.id("box");
    assert!(
        !(ANIMATED_SIZE.overflows)(run.owner(), id),
        "the child laid out at the box's size fits it"
    );
    assert_eq!(
        published(&run),
        vec![("leaf".to_owned(), BOX, false)],
        "the child is published where the box is, not at its old offset"
    );
    assert!(
        hits(&run, "leaf", Point::new(50.0, 50.0)),
        "and is hit inside the box"
    );
}

/// A leaf whose alphabetic baseline lies 10 above its bottom, so the
/// baseline moves with the size it is laid out at.
#[derive(Debug, Default)]
struct BaselineAboveBottom {
    height: Cell<f64>,
}

impl Inspect for BaselineAboveBottom {
    fn kind(&self) -> &'static str {
        "BaselineAboveBottom"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for BaselineAboveBottom {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        let size = ctx.constraints().constrain(Size::new(50.0, 50.0));
        self.height.set(size.height);
        Ok(size)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok(Some(self.height.get() - 10.0))
    }
}

/// The alphabetic baseline the box labelled `parent` serves, under a baseline of 300, where a box
/// that serves none counts as its height.
fn served_baseline(run: &FrameRun) -> f64 {
    300.0 - run.offset(run.id("parent")).dy
}

/// An animated size serves the baseline of the child its last layout laid
/// out: the tight path records the child it lays out at the box's size, and
/// a box whose child is gone serves none.
pub(super) fn harness_an_animated_size_serves_the_baseline_of_the_child_it_laid_out() {
    // A 200×200 child at the top left of the 100×100 shown size: its
    // baseline is 190.
    let mut run = mount(
        Host::Alone,
        box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            300.0,
        )))
        .child(
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::new(100.0, 200.0, 100.0, 200.0),
            )))
            .label("parent")
            .child(
                box_node(Mounted::new(
                    RenderAnimatedSize::new(released_motion(), linear_run())
                        .with_alignment(Alignment::TOP_LEFT),
                ))
                .label("box")
                .child(
                    box_node(Mounted::new(RenderConstrainedBox::new(
                        BoxConstraints::tight(Size::new(200.0, 200.0)),
                    )))
                    .label("child")
                    .child(box_node(BaselineAboveBottom::default())),
                ),
            ),
        ),
    );
    assert_eq!(served_baseline(&run), 190.0, "precondition: the full path");

    // A tight 100×100 parent lays the child out at 100×100: baseline 90.
    let parent = run.id("parent");
    flui_rendering::testing::update_render_object::<Mounted<RenderConstrainedBox>>(
        run.owner_mut(),
        parent,
        |parent| {
            parent.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
                BOX.size(),
            )))
        },
    );
    run.pump();
    assert_eq!(
        served_baseline(&run),
        90.0,
        "the tight path serves the baseline of the child it laid out"
    );

    let child = run.id("child");
    assert!(run.owner_mut().remove_render_object(child) > 0);
    run.pump();
    assert_eq!(
        served_baseline(&run),
        100.0,
        "a box whose child is gone serves no baseline"
    );
}

/// A size the walk refuses after `perform_layout` returned fails the pass
/// like an error does: a box that answered "no clip" from it keeps clipping.
/// An expanding parent in a scrollable hands the box a tight infinite height,
/// and the box, whose size is its constraints applied to its content, returns
/// a size that is not finite. That is the only refusal the boxes can meet: each
/// one's size comes from `constrain`, `smallest` or `biggest` of its
/// constraints, so it never passes constraints the walk has normalized.
/// The animated size and the animated inset are built without a child: with
/// one, each would hand it the infinite height, and the child's own size would
/// fail first, degrading the pass before the box's refusal is reached.
pub(super) fn harness_an_overflow_box_clips_after_a_size_the_walk_refuses() {
    fn fitting() -> TreeNode {
        leaf_of(Rect::from_ltrb(0.0, 0.0, 50.0, 50.0)).label("leaf")
    }
    /// The box clipping with a hard edge, over a child that fits it where it
    /// has one, with no constraints around it.
    type Bare = fn() -> TreeNode;
    let boxes: [(Bare, OverflowBox); 7] =
        [
            (
                || {
                    box_node(Mounted::new(
                        RenderStack::new().with_clip_behavior(Clip::HardEdge),
                    ))
                    .child(fitting().with_stack_parent_data(
                        StackParentData::new().with_left(0.0).with_top(0.0),
                    ))
                },
                STACK,
            ),
            (
                || {
                    box_node(Mounted::new(RenderIndexedStack::of(
                        RenderStack::new().with_clip_behavior(Clip::HardEdge),
                    )))
                    .child(fitting().with_stack_parent_data(
                        StackParentData::new().with_left(0.0).with_top(0.0),
                    ))
                },
                INDEXED_STACK,
            ),
            (
                || {
                    box_node(Mounted::new(
                        RenderWrap::new().with_clip_behavior(Clip::HardEdge),
                    ))
                    .child(fitting())
                },
                WRAP,
            ),
            (
                || {
                    box_node(Mounted::new(RenderFittedBox::new(
                        BoxFit::None,
                        Alignment::TOP_LEFT,
                        Clip::HardEdge,
                    )))
                    .child(fitting())
                },
                FITTED_BOX,
            ),
            (
                || {
                    box_node(Mounted::new(
                        RenderAnimatedSize::new(released_motion(), linear_run())
                            .with_alignment(Alignment::TOP_LEFT),
                    ))
                },
                ANIMATED_SIZE,
            ),
            (
                || {
                    box_node(Mounted::new(RenderConstraintsTransformBox::new(
                        Alignment::TOP_LEFT,
                        None,
                        Clip::HardEdge,
                    )))
                    .child(fitting())
                },
                CONSTRAINTS_TRANSFORM_BOX,
            ),
            (
                || {
                    box_node(Mounted::new(RenderAnimatedInset::new(
                        Rc::new(ConstantAnimation::new(RelativeRect::from_ltrb(
                            0.0, 0.0, 0.0, 0.0,
                        ))),
                        Clip::HardEdge,
                    )))
                },
                ANIMATED_INSET,
            ),
        ];
    for (build, object) in boxes {
        let name = object.name;
        let mut run = mount(
            Host::Scrollable,
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(BOX.size()),
            )))
            .label("parent")
            .child(build().label("box")),
        );
        let id = run.id("box");
        assert!(
            !(object.overflows)(run.owner(), id),
            "{name}: precondition: the child fits"
        );
        let parent = run.id("parent");
        flui_rendering::testing::update_render_object::<Mounted<RenderConstrainedBox>>(
            run.owner_mut(),
            parent,
            |parent| parent.update(&mut RenderConstrainedBox::new(BoxConstraints::expand())),
        );
        // The walk contains the refusal, so the frame itself may finish.
        let _frame = run.try_pump();
        assert_eq!(
            run.box_geometry(id),
            BOX.size(),
            "{name}: precondition: the walk refused the new size and kept the old one"
        );
        if let Some(leaf) = run.try_id("leaf") {
            assert_eq!(
                run.box_geometry(leaf),
                Size::new(50.0, 50.0),
                "{name}: precondition: the child laid out at its own size, so the refusal is the box's"
            );
        }
        assert!(
            (object.overflows)(run.owner(), id),
            "{name}: a refused size leaves the box clipping"
        );
    }
}

/// An unclipped overflow is painted, published and reports its region in
/// full, but a pointer reaches it only inside the box: a hit test is bounded
/// by each ancestor's box, clipped or not. A parent sized to hold what must
/// be hit is the remedy.
pub(super) fn harness_an_unclipped_overflow_is_painted_and_published_but_hit_only_inside_the_box() {
    for object in OVERFLOW_BOXES {
        let name = object.name;
        let run = mount(
            Host::Alone,
            (object.over)(Clip::None, content(leaf_of(TARGET))),
        );
        assert_eq!(
            painted_part(&run, TARGET),
            Some(TARGET),
            "{name}: target is painted in full"
        );
        assert_eq!(
            published_as(&run, "target"),
            Some((TARGET, false)),
            "{name}: target is published in full"
        );
        assert_eq!(
            run.owner().input_regions().first(),
            Some(&InputRegion::new(EXCLUSION, TARGET)),
            "{name}: target reports its whole region"
        );
        for point in samples_around(TARGET) {
            assert_eq!(
                hits(&run, "target", point),
                TARGET.contains(point) && BOX.contains(point),
                "{name}: target is hit at {point:?} only inside the box"
            );
        }
    }
}

// ============================================================================
// The keeper guard
// ============================================================================

/// The record types whose keepers must run the shared row.
const RECORD_TYPES: [&str; 3] = ["OverflowClip", "SliverParts", "InlineParts"];

/// The shared row's generic function; a call names the keeper it runs as its
/// type argument.
const SHARED_ROW: &str = "hits_and_publishes_a_child_only_where_it_paints";

/// Each struct `source` declares, with the code of its body. A struct starts
/// at a line whose code (`code_of`) opens `struct ` under any visibility; its
/// body is read from the code that follows the name, across as many lines as
/// it takes (`declaration_body`), so a where-clause or a body that opens on a
/// later line is read like a one-line declaration.
fn struct_fields(source: &str) -> Vec<(String, String)> {
    let code: Vec<String> = source.lines().map(code_of).collect();
    let mut structs = Vec::new();
    for (at, line) in code.iter().enumerate() {
        let declaration = line
            .strip_prefix("pub ")
            .or_else(|| {
                line.strip_prefix("pub(")
                    .and_then(|rest| rest.split_once(") ").map(|(_, rest)| rest))
            })
            .unwrap_or(line);
        let Some(rest) = declaration.strip_prefix("struct ") else {
            continue;
        };
        let name: String = rest
            .chars()
            .take_while(|&c| c.is_alphanumeric() || c == '_')
            .collect();
        let following = std::iter::once(&rest[name.len()..])
            .chain(code[at + 1..].iter().map(String::as_str))
            .collect::<Vec<&str>>()
            .join("\n");
        structs.push((name, declaration_body(&following)));
    }
    structs
}

/// The body of a struct declaration, given the code that follows its name:
/// the text inside the first `{` or `(` that opens outside the generic
/// parameters, up to the bracket that closes it. Inside a where-clause only a
/// `{` opens the body, so a bound such as `Fn(u8)` is not read as a tuple
/// body; a `;` first means a unit struct, which has none. Brackets inside a
/// string literal are not counted.
fn declaration_body(following: &str) -> String {
    let mut angle = 0_usize;
    let mut in_where = false;
    let mut previous = ' ';
    let mut open = None;
    for (index, c) in following.char_indices() {
        match c {
            '<' => angle += 1,
            '>' if previous != '-' => angle = angle.saturating_sub(1),
            ';' if angle == 0 => return String::new(),
            '{' if angle == 0 => {
                open = Some(index);
                break;
            }
            '(' if angle == 0 && !in_where => {
                open = Some(index);
                break;
            }
            _ => {}
        }
        if angle == 0
            && following[index..].starts_with("where")
            && !previous.is_alphanumeric()
            && previous != '_'
        {
            in_where = true;
        }
        previous = c;
    }
    let Some(open) = open else {
        return String::new();
    };
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, c) in following[open..].char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return following[open + 1..open + offset].to_owned();
                }
            }
            _ => {}
        }
    }
    String::new()
}

/// The structs of `sources` that keep a shown record: a field whose type
/// names a record type, or a struct that keeps one, as a whole identifier.
fn keepers<'a>(sources: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let structs: Vec<(String, String)> = sources.into_iter().flat_map(struct_fields).collect();
    let mut kept: BTreeSet<String> = RECORD_TYPES.iter().map(|&name| name.to_owned()).collect();
    let mut keepers = BTreeSet::new();
    loop {
        let found: Vec<String> = structs
            .iter()
            .filter(|(name, fields)| {
                !keepers.contains(name)
                    && kept
                        .iter()
                        .any(|record| names_whole_identifier(fields, record))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if found.is_empty() {
            return keepers;
        }
        kept.extend(found.iter().cloned());
        keepers.extend(found);
    }
}

/// The type arguments of the calls of the shared row in `source`'s code:
/// `hits_and_publishes_a_child_only_where_it_paints::<Mounted<RenderWrap>>` names
/// `RenderWrap`. A call in a comment names nothing.
fn shared_row_calls(source: &str) -> BTreeSet<String> {
    let call = format!("{SHARED_ROW}::<");
    source
        .lines()
        .flat_map(|line| {
            let code = code_of(line);
            code.match_indices(&call)
                .map(|(start, _)| {
                    code[start + call.len()..]
                        .chars()
                        .take_while(|&c| c.is_alphanumeric() || c == '_')
                        .collect::<String>()
                })
                .collect::<Vec<String>>()
        })
        .collect()
}

/// The `.rs` files under the crate's `src/`, read from the run's
/// `CARGO_MANIFEST_DIR` first, as `family_directory` does.
fn crate_sources() -> Vec<(std::path::PathBuf, String)> {
    fn read(directory: &std::path::Path, out: &mut Vec<(std::path::PathBuf, String)>) {
        let entries = std::fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("{}: {error}", directory.display()));
        for entry in entries {
            let path = entry
                .expect("the source directory lists its entries")
                .path();
            if path.is_dir() {
                read(&path, out);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let source = std::fs::read_to_string(&path)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                out.push((path, source));
            }
        }
    }
    let root = std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(
            || std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            std::path::PathBuf::from,
        )
        .join("src");
    let mut out = Vec::new();
    read(&root, &mut out);
    out
}

#[test]
fn every_keeper_of_a_shown_record_runs_the_shared_row() {
    let sources = crate_sources();
    let keepers = keepers(sources.iter().map(|(_, source)| source.as_str()));
    assert!(
        keepers.contains("RenderGrid") && keepers.contains("RenderToolbarItems"),
        "precondition: the guard finds the keepers it knows, directly and through a field: \
         {keepers:?}"
    );
    let called = shared_row_calls(include_str!("shown.rs"));
    let missing: Vec<&String> = keepers.difference(&called).collect();
    assert!(
        missing.is_empty(),
        "these types keep an {RECORD_TYPES:?} field but no row calls \
         `{SHARED_ROW}::<Type>` for them: {missing:?}"
    );
}

#[test]
fn the_keeper_guard_finds_a_record_field_in_literal_source() {
    let source = r#"pub struct RenderA {
    overflow: OverflowClip,
}

pub(crate) struct RenderB {
    // shown: OverflowClip,
    inner: RenderA,
}

struct RenderC(OverflowClip);

struct RenderD {
    clip: OverflowClipLike,
}

mod tests {
    struct Nested {
        shown: OverflowClip,
    }
}

struct RenderE {
    count: usize,
}

pub struct RenderF<D>
where
    D: Fn(u8) -> OverflowClipLike,
{
    #[expect(dead_code, reason = "a reason with a stray ) in it")]
    clip: OverflowClip,
}

struct RenderG(
    u8,
    OverflowClip,
);

struct RenderH<T>(T)
where
    T: Copy;

struct RenderJ;

pub struct RenderK<
    D,
> {
    inner: RenderG,
}
"#;
    assert_eq!(
        keepers([source]),
        [
            "Nested", "RenderA", "RenderB", "RenderC", "RenderF", "RenderG", "RenderK"
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<String>>(),
        "a record field, a keeper field and a tuple field count, also behind a where-clause, \
         in a tuple body over several lines and after generics over several lines; a commented \
         field, a longer name, a plain field, a where-clause bound and a unit struct do not"
    );
    let calls = format!(
        "    {SHARED_ROW}::<RenderA>(A, || a());\n    // {SHARED_ROW}::<RenderB>(B, || b());\n    {SHARED_ROW}::<RenderC>(\n"
    );
    assert_eq!(
        shared_row_calls(&calls),
        ["RenderA", "RenderC"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<String>>(),
        "a call names its type argument; a call in a comment names nothing"
    );
}

/// A leaf whose layout can be switched to fail with a contract violation.
#[derive(Debug)]
struct FallibleSizeLeaf {
    size: Size,
    fail: bool,
}

impl Inspect for FallibleSizeLeaf {
    fn kind(&self) -> &'static str {
        "FallibleSizeLeaf"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for FallibleSizeLeaf {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        if self.fail {
            return Err(flui_rendering::RenderError::contract_violation(
                "FallibleSizeLeaf",
                "induced layout failure",
            ));
        }
        Ok(ctx.constraints().constrain(self.size))
    }

    fn paint(&self, _ctx: &mut flui_rendering::PaintContext<'_, Leaf>) {}
}

/// A degraded child layout pass leaves `RenderAnimatedSize`'s motion state
/// machine untouched: it neither starts animating toward the zero stand-in size
/// from `Stable` nor locks `Start` onto zero on the first frame.
#[test]
fn harness_animated_size_does_not_move_toward_a_failed_child_stand_in() {
    // 1. Settled at (80, 60), then child fails: must stay at (80, 60) with no motion.
    let (size_motion, driver, mut clock) = super::animated_size_motion();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(
            size_motion.handle(),
            linear_run(),
        )))
        .label("box")
        .child(
            box_node(FallibleSizeLeaf {
                size: Size::new(80.0, 60.0),
                fail: false,
            })
            .label("child"),
        ),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();

    let box_id = run.id("box");
    let child_id = run.id("child");
    assert_eq!(run.box_geometry(box_id), Size::new(80.0, 60.0));

    flui_rendering::testing::update_render_object::<FallibleSizeLeaf>(
        run.owner_mut(),
        child_id,
        |leaf| {
            leaf.fail = true;
            flui_rendering::RenderUpdateImpact::LAYOUT
        },
    );
    let _ = run.try_pump();
    super::tick_size(&driver, &mut clock, 0);
    super::tick_size(&driver, &mut clock, 50);
    let _ = run.try_pump();

    assert!(
        !driver.vsync().has_running(),
        "a failed child layout must not retarget the state machine"
    );
    assert_eq!(
        run.box_geometry(box_id),
        Size::new(80.0, 60.0),
        "a failed child layout must not shrink the shown size toward the stand-in"
    );

    // Recovery to (120, 60) animates from (80, 60) toward (120, 60).
    flui_rendering::testing::update_render_object::<FallibleSizeLeaf>(
        run.owner_mut(),
        child_id,
        |leaf| {
            leaf.fail = false;
            leaf.size = Size::new(120.0, 60.0);
            flui_rendering::RenderUpdateImpact::LAYOUT
        },
    );
    run.pump();
    super::tick_size(&driver, &mut clock, 100);
    super::tick_size(&driver, &mut clock, 150);
    run.pump();
    let recovered = run.box_geometry(box_id);
    assert!(
        recovered.width > 80.0 && recovered.width < 120.0,
        "recovery from failure should animate from 80 toward 120, got {recovered:?}"
    );
    drop(size_motion);

    // 2. First layout fails in Start: stays in Start and snaps when child recovers.
    let (size_motion, _driver, _clock) = super::animated_size_motion();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderAnimatedSize::new(
            size_motion.handle(),
            linear_run(),
        )))
        .label("box")
        .child(
            box_node(FallibleSizeLeaf {
                size: Size::new(80.0, 60.0),
                fail: true,
            })
            .label("child"),
        ),
    )
    .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
    .run_frame();
    let box_id = run.id("box");
    let child_id = run.id("child");
    flui_rendering::testing::update_render_object::<FallibleSizeLeaf>(
        run.owner_mut(),
        child_id,
        |leaf| {
            leaf.fail = false;
            flui_rendering::RenderUpdateImpact::LAYOUT
        },
    );
    run.pump();
    assert_eq!(
        run.box_geometry(box_id),
        Size::new(80.0, 60.0),
        "first valid layout after initial failure should snap to the child's size"
    );
    drop(size_motion);
}
