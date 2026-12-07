//! Rows of the sliver clips (`sliver/sliver_clip.rs`): `RenderSliverClipRect` and
//! `RenderSliverClipRRect`, which clip their sliver child to a shape over the maximum paint
//! rectangle, moved to the end of a preceding pinned sliver's overlap.
//!
//! Every row runs in the four axis directions of a viewport `MAIN` long and `CROSS` across. A
//! position along the main axis is measured from the viewport's leading edge, and [`physical`]
//! turns a main and a cross range into the rectangle in the root's coordinates. The clip a row
//! expects is checked where each reader sees it: the clip layer paint pushes, the clip the
//! object reports to the semantics and input-region walks, the input region and the semantics
//! rectangle of the clipped content, and hits.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Matrix4, Point, RRect, Radius, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, Optional, Single};
use flui_layer::Layer;
use flui_objects::{
    ClipOverlapBehavior, HeaderFrameRecord, RenderColoredBox, RenderConstrainedBox,
    RenderConstrainedOverflowBox, RenderIgnorePointer, RenderInputRegion, RenderPinnedHeaderSliver,
    RenderSemanticsAnnotations, RenderSizedBox, RenderSliverClip, RenderSliverClipRRect,
    RenderSliverClipRect, RenderSliverConstrainedCrossAxis, RenderSliverToBoxAdapter,
    RenderViewport, SliverClipGeometry,
};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_painting::styling::BorderRadius;
use flui_rendering::constraints::{
    AxisDirection, BoxConstraints, SliverConstraints, SliverGeometry,
};
use flui_rendering::context::{
    BoxLayoutContext, PaintContext, SliverHitTestContext, SliverLayoutContext,
};
use flui_rendering::input_regions::{InputRegion, InputRegionKind};
use flui_rendering::parent_data::{BoxParentData, SliverPhysicalParentData};
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, TreeNode, box_node, inspect, seam, sliver_node,
};
use flui_rendering::traits::{RenderBox, RenderSliver};
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};
use flui_rendering::{RenderError, RenderResult, RenderUpdateImpact};

use super::labelled;

pub(super) const AXES: [AxisDirection; 4] = [
    AxisDirection::TopToBottom,
    AxisDirection::BottomToTop,
    AxisDirection::LeftToRight,
    AxisDirection::RightToLeft,
];

/// The viewport's extent along its axis, and across it.
pub(super) const MAIN: f64 = 100.0;
pub(super) const CROSS: f64 = 80.0;
/// The extent of the pinned header before the clip.
const HEADER: f64 = 30.0;
/// The region the clipped content reports.
const EXCLUSION: InputRegionKind = InputRegionKind::SystemGestureExclusion;

/// A size of `main` along `axis` and `cross` across it.
pub(super) fn sized(axis: AxisDirection, main: f64, cross: f64) -> Size {
    if axis.axis() == Axis::Vertical {
        Size::new(cross, main)
    } else {
        Size::new(main, cross)
    }
}

/// The root point `main` from the viewport's leading edge along `axis` and `cross` across it.
pub(super) fn at(axis: AxisDirection, main: f64, cross: f64) -> Point {
    match axis {
        AxisDirection::TopToBottom => Point::new(cross, main),
        AxisDirection::BottomToTop => Point::new(cross, MAIN - main),
        AxisDirection::LeftToRight => Point::new(main, cross),
        AxisDirection::RightToLeft => Point::new(MAIN - main, cross),
    }
}

/// The root rectangle that spans `main` from the viewport's leading edge along `axis` and
/// `cross` across it.
pub(super) fn physical(axis: AxisDirection, main: (f64, f64), cross: (f64, f64)) -> Rect {
    let (near, far) = main;
    let (left, right) = cross;
    match axis {
        AxisDirection::TopToBottom => Rect::from_ltrb(left, near, right, far),
        AxisDirection::BottomToTop => Rect::from_ltrb(left, MAIN - far, right, MAIN - near),
        AxisDirection::LeftToRight => Rect::from_ltrb(near, left, far, right),
        AxisDirection::RightToLeft => Rect::from_ltrb(MAIN - far, left, MAIN - near, right),
    }
}

/// A viewport along `axis` scrolled to `pixels`, around `slivers`.
pub(super) fn viewport(
    axis: AxisDirection,
    pixels: f64,
    slivers: impl IntoIterator<Item = TreeNode>,
) -> TreeNode {
    let cross = if axis.axis() == Axis::Vertical {
        AxisDirection::LeftToRight
    } else {
        AxisDirection::TopToBottom
    };
    slivers.into_iter().fold(
        box_node(RenderViewport::with_offset(
            axis,
            cross,
            ScrollPosition::fixed(pixels),
        ))
        .label("viewport"),
        TreeNode::child,
    )
}

/// Mounts `root` in a viewport-sized window along `axis` and runs a frame with semantics on.
pub(super) fn frame(axis: AxisDirection, root: TreeNode) -> FrameRun {
    RenderTester::mount(root)
        .with_size(sized(axis, MAIN, CROSS))
        .with_semantics_enabled()
        .run_frame()
}

/// A pinned header [`HEADER`] long whose child takes no hit, so a hit under it reaches the
/// slivers it overlaps.
fn header(axis: AxisDirection) -> TreeNode {
    let size = sized(axis, HEADER, CROSS);
    sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
        .label("header")
        .child(
            box_node(RenderIgnorePointer::new(true)).child(box_node(RenderSizedBox::new(
                Some(size.width),
                Some(size.height),
            ))),
        )
}

/// A semantics container labelled `content` over an input region over a colored box `main`
/// long and `cross` across, labelled `content` for hits.
fn content(axis: AxisDirection, main: f64, cross: f64) -> TreeNode {
    let size = sized(axis, main, cross);
    box_node(
        RenderSemanticsAnnotations::from_configuration(labelled("content")).with_container(true),
    )
    .child(
        box_node(RenderInputRegion::new(EXCLUSION))
            .child(box_node(RenderColoredBox::red(size.width, size.height)).label("content")),
    )
}

/// A sliver adapting [`content`] `main` long across the whole viewport.
fn adapted(axis: AxisDirection, main: f64) -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new()).child(content(axis, main, CROSS))
}

/// A sliver of a plain box `main` long, after the clip, so the viewport can scroll past it.
pub(super) fn filler(axis: AxisDirection, main: f64) -> TreeNode {
    let size = sized(axis, main, CROSS);
    sliver_node(RenderSliverToBoxAdapter::new())
        .child(box_node(RenderColoredBox::red(size.width, size.height)))
}

/// A rectangular clip labelled `clip` under `behavior`.
fn rect_clip(behavior: ClipOverlapBehavior) -> TreeNode {
    let mut clip = RenderSliverClipRect::new();
    let _ = clip.set_overlap_behavior(behavior);
    sliver_node(clip).label("clip")
}

/// A rounded clip labelled `clip` with `corners` under `behavior`.
fn rrect_clip(corners: BorderRadius, behavior: ClipOverlapBehavior) -> TreeNode {
    let mut clip = RenderSliverClipRRect::new();
    let _ = clip.set_border_radius(corners);
    let _ = clip.set_overlap_behavior(behavior);
    sliver_node(clip).label("clip")
}

/// Every corner `radius` along the main axis of `axis` and `cross_radius` across it.
fn corners(axis: AxisDirection, radius: f64, cross_radius: f64) -> BorderRadius {
    let corner = if axis.axis() == Axis::Vertical {
        Radius::elliptical(cross_radius, radius)
    } else {
        Radius::elliptical(radius, cross_radius)
    };
    BorderRadius {
        top_left: corner,
        top_right: corner,
        bottom_right: corner,
        bottom_left: corner,
    }
}

/// The clip the node labelled `clip` reports to the walks, moved to the root's coordinates.
fn reported<S: SliverClipGeometry>(run: &FrameRun) -> Option<Rect> {
    let id = run.id("clip");
    let clip = run
        .owner()
        .render_object::<RenderSliverClip<S>>(id)
        .expect("the clip is of the shape asked for");
    let offset = run.offset(id);
    clip.describe_approximate_paint_clip(0, Size::ZERO)
        .map(|rect| rect.translate_offset(offset))
}

/// The rectangle of the innermost clip layer.
fn layer_clip_rect(run: &FrameRun) -> Option<Rect> {
    run.layer_tree()
        .map_or_default(inspect::clip_rects)
        .last()
        .copied()
}

/// The rounded clip layers.
fn layer_clip_rrects(run: &FrameRun) -> Vec<RRect> {
    run.layer_tree().map_or_default(inspect::clip_rrects)
}

/// The behaviour of every rectangular and rounded clip layer, in no set order.
fn layer_clip_behaviors(run: &FrameRun) -> Vec<Clip> {
    run.layer_tree().map_or_default(|tree| {
        tree.iter()
            .filter_map(|(_, node)| match node.layer() {
                Layer::ClipRect(clip) => Some(clip.clip_behavior()),
                Layer::ClipRRect(clip) => Some(clip.clip_behavior()),
                _ => None,
            })
            .collect::<Vec<Clip>>()
    })
}

/// Whether the point hits the node labelled `label`.
pub(super) fn hits(run: &FrameRun, label: &str, point: Point) -> bool {
    run.try_id(label)
        .is_some_and(|id| run.hit(point.x, point.y).contains(&id))
}

fn map_rect(transform: &Matrix4, rect: Rect) -> Rect {
    let (left, top) = transform.transform_point(rect.left(), rect.top());
    let (right, bottom) = transform.transform_point(rect.right(), rect.bottom());
    Rect::from_ltrb(
        left.min(right),
        top.min(bottom),
        left.max(right),
        top.max(bottom),
    )
}

/// The rectangle, in the root's coordinates, of the semantics node labelled `label`, and
/// whether it is hidden; `None` when nothing publishes it.
fn published(run: &FrameRun, label: &str) -> Option<(Rect, bool)> {
    fn walk(
        owner: &flui_semantics::SemanticsOwner,
        id: flui_foundation::SemanticsId,
        to_root: Matrix4,
        label: &str,
    ) -> Option<(Rect, bool)> {
        let node = owner.get(id).expect("rooted semantics node");
        let to_root = node
            .transform()
            .map_or(to_root, |transform| to_root * *transform);
        if node.label() == Some(label) {
            return Some((map_rect(&to_root, node.rect()), node.config().is_hidden()));
        }
        node.children()
            .iter()
            .find_map(|&child| walk(owner, child, to_root, label))
    }
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    owner
        .root()
        .and_then(|root| walk(owner, root, Matrix4::IDENTITY, label))
}

/// The rectangles of the input regions the content reports.
fn regions(run: &FrameRun) -> Vec<Rect> {
    run.owner()
        .input_regions()
        .into_iter()
        .map(|region: InputRegion| region.rect())
        .collect()
}

/// The viewport's rectangle.
fn window(axis: AxisDirection) -> Rect {
    physical(axis, (0.0, MAIN), (0.0, CROSS))
}

/// A rectangular clip behind a pinned header follows the header's trailing edge: under
/// `FollowEdge` its leading edge stays at the end of the overlap as the content scrolls under
/// the header, so paint, the reported clip, the content's input region and its semantics are
/// cut there and a point under the header does not hit the content. Under `None` the clip keeps
/// the whole content, which is hit under the header. `PreserveShape` is `FollowEdge` for a
/// rectangle. A clipped sliver that pins part of itself keeps that part inside the clip, and
/// so does a rounded clip that keeps its shape around it. An obstruction longer than the scroll
/// extent, or a negative overlap, leaves the clip's leading edge at the sliver's own, and a
/// moved edge never passes the opposite one.
pub(super) fn harness_sliver_clip_rect_follows_the_pinned_edge() {
    const CONTENT: f64 = 200.0;
    for axis in AXES {
        for behavior in [
            ClipOverlapBehavior::FollowEdge,
            ClipOverlapBehavior::PreserveShape,
            ClipOverlapBehavior::None,
        ] {
            for pixels in [0.0, 10.0, 25.0, 60.0] {
                let case = format!("{axis:?} {behavior:?} at {pixels}");
                let run = frame(
                    axis,
                    viewport(
                        axis,
                        pixels,
                        [
                            header(axis),
                            rect_clip(behavior).child(adapted(axis, CONTENT)),
                            filler(axis, 200.0),
                        ],
                    ),
                );
                let start = HEADER - pixels;
                let end = start + CONTENT;
                let leading = if behavior == ClipOverlapBehavior::None {
                    start
                } else {
                    start.max(HEADER)
                };
                let clip = physical(axis, (leading, end), (0.0, CROSS));
                assert_eq!(
                    layer_clip_rect(&run),
                    Some(clip),
                    "{case}: the painted clip"
                );
                assert_eq!(
                    reported::<Rect>(&run),
                    Some(clip),
                    "{case}: the reported clip"
                );
                // The viewport cuts what the walks see of a sliver at its overlap, so the region
                // and the semantics start at the header's trailing edge under every behaviour.
                let shown = physical(axis, (start.max(HEADER), MAIN), (0.0, CROSS));
                assert_eq!(regions(&run), vec![shown], "{case}: the region is cut");
                assert_eq!(
                    published(&run, "content"),
                    Some((shown, false)),
                    "{case}: the semantics are cut"
                );
                let under = at(axis, HEADER - 5.0, 40.0);
                assert_eq!(
                    hits(&run, "content", under),
                    behavior == ClipOverlapBehavior::None && start < HEADER - 5.0,
                    "{case}: a point under the header"
                );
                assert!(
                    hits(&run, "content", at(axis, HEADER + 5.0, 40.0)),
                    "{case}: a point past the header"
                );
            }
        }

        // A clipped sliver that pins part of itself keeps that part inside its clip as it
        // scrolls past, alone and below another pinned header: its rectangle starts where the
        // obstruction does, not at minus the scroll offset, and its overlap leaves the obstruction
        // where it is painted. A rounded clip that keeps its shape around it does the same: what
        // lies between its corners is shorter than the obstruction, so nothing of it slides.
        for (rounded, preceded, pixels) in [
            (false, false, 60.0),
            (false, true, 45.0),
            (false, true, 60.0),
            (false, true, 100.0),
            (true, false, 60.0),
            (true, true, 45.0),
        ] {
            let case = format!(
                "{axis:?} pinned in a clip at {pixels}, preceded {preceded}, rounded {rounded}"
            );
            let size = sized(axis, HEADER, CROSS);
            let clip = if rounded {
                rrect_clip(corners(axis, 5.0, 5.0), ClipOverlapBehavior::PreserveShape)
            } else {
                rect_clip(ClipOverlapBehavior::FollowEdge)
            };
            let pinned = clip.child(
                sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
                    .label("pinned header")
                    .child(
                        box_node(RenderColoredBox::red(size.width, size.height)).label("pinned"),
                    ),
            );
            let slivers = if preceded {
                vec![header(axis), pinned, filler(axis, 300.0)]
            } else {
                vec![pinned, filler(axis, 300.0)]
            };
            let run = frame(axis, viewport(axis, pixels, slivers));
            let id = run.id("pinned");
            // Each offset is in its parent's space, and the viewport is at the root's origin.
            let origin = Point::ZERO
                + run.offset(run.id("clip"))
                + run.offset(run.id("pinned header"))
                + run.offset(id);
            let painted = Rect::from_origin_size(origin, size);
            let leading = if preceded { HEADER } else { 0.0 };
            assert_eq!(
                painted,
                physical(axis, (leading, leading + HEADER), (0.0, CROSS)),
                "{case}: premise: the header is pinned"
            );
            let (reported, layer) = if rounded {
                (
                    reported::<RRect>(&run),
                    layer_clip_rrects(&run).last().map(RRect::bounding_rect),
                )
            } else {
                (reported::<Rect>(&run), layer_clip_rect(&run))
            };
            assert_eq!(reported, Some(painted), "{case}: reported");
            assert_eq!(layer, Some(painted), "{case}: painted");
            assert!(
                hits(&run, "pinned", at(axis, leading + HEADER / 2.0, 40.0)),
                "{case}: hit"
            );
        }

        // Geometry the commit accepts that no sliver of this crate reports. An obstruction longer
        // than the scroll extent leaves the maximum paint rectangle's leading edge at the
        // sliver's own, and a preceding sliver that lays out more than it paints (a negative
        // overlap) leaves a following clip's leading edge at its own.
        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [rect_clip(ClipOverlapBehavior::None).child(fixed(
                    SliverGeometry::new(0.0, 40.0, 0.0).with_max_scroll_obstruction(20.0),
                ))],
            ),
        );
        assert_eq!(
            reported::<Rect>(&run),
            Some(physical(axis, (0.0, 40.0), (0.0, CROSS))),
            "{axis:?}: an obstruction longer than the scroll extent"
        );
        let run = frame(
            axis,
            viewport(
                axis,
                30.0,
                [
                    fixed(SliverGeometry::new(0.0, 0.0, 0.0).with_layout_extent(20.0)),
                    rect_clip(ClipOverlapBehavior::FollowEdge).child(adapted(axis, 200.0)),
                    filler(axis, 200.0),
                ],
            ),
        );
        assert_eq!(
            reported::<Rect>(&run),
            Some(physical(axis, (20.0, 190.0), (0.0, CROSS))),
            "{axis:?}: a negative overlap"
        );
        // A maximum paint extent shorter than half the scroll extent (as a fill-remaining sliver
        // reports, its maximum the paint extent), scrolled past twice that extent: the moved edge
        // stops at the opposite one, so the walks are told an empty clip, not the inverted
        // rectangle they would read as the band from -70 to -10.
        for behavior in [
            ClipOverlapBehavior::FollowEdge,
            ClipOverlapBehavior::PreserveShape,
        ] {
            let run = frame(
                axis,
                viewport(
                    axis,
                    80.0,
                    [
                        rect_clip(behavior).child(fixed(SliverGeometry::new(100.0, 10.0, 0.0))),
                        filler(axis, 300.0),
                    ],
                ),
            );
            assert_eq!(
                reported::<Rect>(&run),
                Some(physical(axis, (-70.0, -70.0), (0.0, CROSS))),
                "{axis:?} {behavior:?}: a moved edge stops at the opposite one"
            );
        }
    }
}

/// A rounded clip under an overlap keeps its corner radii. Under `FollowEdge` its leading edge
/// moves to the end of the overlap until nothing is left; under `PreserveShape` it stops
/// shrinking once only its corners are left, at the length they are drawn at (radii longer than
/// the clip across count at their fitted length), and then moves with its content under the
/// header, where the content is hit; with corners of different radii it keeps the longer one at
/// each end, and it moves no further than minus what lies between them. A clip left empty pushes
/// no layer and hits nothing, and a negative radius is a square corner. The overlap behaviour
/// and the radii are set on a mounted clip as well, each a relayout.
pub(super) fn harness_sliver_clip_rrect_preserves_its_shape_under_an_overlap() {
    const CONTENT: f64 = 60.0;
    for axis in AXES {
        // 10 along the main axis as drawn: a circular 10, and 15 by 60 elliptical, which fits
        // the 80 across at two thirds.
        for (radius, cross_radius) in [(10.0, 10.0), (15.0, 60.0)] {
            let radii = corners(axis, radius, cross_radius);
            for (pixels, behavior, main) in [
                (0.0, ClipOverlapBehavior::FollowEdge, Some((30.0, 90.0))),
                (0.0, ClipOverlapBehavior::PreserveShape, Some((30.0, 90.0))),
                (55.0, ClipOverlapBehavior::None, Some((-25.0, 35.0))),
                (55.0, ClipOverlapBehavior::FollowEdge, Some((30.0, 35.0))),
                (55.0, ClipOverlapBehavior::PreserveShape, Some((15.0, 35.0))),
                (75.0, ClipOverlapBehavior::FollowEdge, None),
                (75.0, ClipOverlapBehavior::PreserveShape, Some((-5.0, 15.0))),
            ] {
                let case = format!("{axis:?} {radius}x{cross_radius} {behavior:?} at {pixels}");
                let run = frame(
                    axis,
                    viewport(
                        axis,
                        pixels,
                        [
                            header(axis),
                            rrect_clip(radii, behavior).child(adapted(axis, CONTENT)),
                            filler(axis, 300.0),
                        ],
                    ),
                );
                let under = at(axis, 20.0, 40.0);
                let Some(main) = main else {
                    let empty = physical(axis, (15.0, 15.0), (0.0, CROSS));
                    assert_eq!(reported::<RRect>(&run), Some(empty), "{case}: reported");
                    assert_eq!(layer_clip_rrects(&run), Vec::new(), "{case}: no layer");
                    assert!(
                        !hits(&run, "content", at(axis, 10.0, 40.0)),
                        "{case}: nothing hit"
                    );
                    continue;
                };
                let bounds = physical(axis, main, (0.0, CROSS));
                let expected = RRect::new(
                    bounds,
                    radii.top_left,
                    radii.top_right,
                    radii.bottom_right,
                    radii.bottom_left,
                );
                assert_eq!(layer_clip_rrects(&run), vec![expected], "{case}: painted");
                assert_eq!(reported::<RRect>(&run), Some(bounds), "{case}: reported");
                let content_under = main.0 < 20.0 && 20.0 < main.1;
                assert_eq!(
                    hits(&run, "content", under),
                    content_under,
                    "{case}: a point under the header"
                );
            }
        }

        // Corners of different radii keep the longer radius at each end of the main axis: 8 and
        // 4 here, along either axis. A clip scrolled past twice what lies between its corners
        // (20 of 60 under radii of 20) moves its leading edge no further than minus that part.
        let uneven = BorderRadius {
            top_left: Radius::elliptical(8.0, 8.0),
            top_right: Radius::elliptical(4.0, 2.0),
            bottom_right: Radius::elliptical(4.0, 4.0),
            bottom_left: Radius::elliptical(2.0, 4.0),
        };
        for (radii, pixels, main) in [
            (uneven, 55.0, (23.0, 35.0)),
            (corners(axis, 20.0, 20.0), 80.0, (-20.0, 10.0)),
        ] {
            let case = format!("{axis:?} {radii:?} at {pixels}");
            let run = frame(
                axis,
                viewport(
                    axis,
                    pixels,
                    [
                        header(axis),
                        rrect_clip(radii, ClipOverlapBehavior::PreserveShape)
                            .child(adapted(axis, CONTENT)),
                        filler(axis, 300.0),
                    ],
                ),
            );
            let bounds = physical(axis, main, (0.0, CROSS));
            assert_eq!(reported::<RRect>(&run), Some(bounds), "{case}: reported");
            assert_eq!(
                layer_clip_rrects(&run),
                vec![RRect::new(
                    bounds,
                    radii.top_left,
                    radii.top_right,
                    radii.bottom_right,
                    radii.bottom_left,
                )],
                "{case}: painted"
            );
        }

        // A negative radius is a square corner: the layer is pushed with zero radii, and under
        // `PreserveShape` the clip moves as a rectangle does.
        let negative = corners(axis, -10.0, -10.0);
        for (pixels, main) in [(0.0, (30.0, 90.0)), (55.0, (30.0, 35.0))] {
            let case = format!("{axis:?} a negative radius at {pixels}");
            let run = frame(
                axis,
                viewport(
                    axis,
                    pixels,
                    [
                        header(axis),
                        rrect_clip(negative, ClipOverlapBehavior::PreserveShape)
                            .child(adapted(axis, CONTENT)),
                        filler(axis, 300.0),
                    ],
                ),
            );
            let bounds = physical(axis, main, (0.0, CROSS));
            assert_eq!(reported::<RRect>(&run), Some(bounds), "{case}: reported");
            assert_eq!(
                layer_clip_rrects(&run),
                vec![RRect::from_rect(bounds)],
                "{case}: painted with square corners"
            );
        }

        let radii = corners(axis, 10.0, 10.0);
        let mut run = frame(
            axis,
            viewport(
                axis,
                55.0,
                [
                    header(axis),
                    rrect_clip(radii, ClipOverlapBehavior::FollowEdge)
                        .child(adapted(axis, CONTENT)),
                    filler(axis, 300.0),
                ],
            ),
        );
        let id = run.id("clip");
        let same = run
            .owner_mut()
            .update_render_object::<RenderSliverClipRRect>(id, |clip| {
                clip.set_overlap_behavior(ClipOverlapBehavior::FollowEdge)
                    | clip.set_border_radius(radii)
            });
        assert_eq!(same, Some(RenderUpdateImpact::NONE), "{axis:?}: unchanged");
        let impact = run
            .owner_mut()
            .update_render_object::<RenderSliverClipRRect>(id, |clip| {
                clip.set_overlap_behavior(ClipOverlapBehavior::PreserveShape)
            });
        assert_eq!(
            impact,
            Some(RenderUpdateImpact::LAYOUT),
            "{axis:?}: relayout"
        );
        run.pump();
        assert_eq!(
            reported::<RRect>(&run),
            Some(physical(axis, (15.0, 35.0), (0.0, CROSS))),
            "{axis:?}: the clip follows a new behaviour"
        );
        // Smaller corners leave less of the clip to keep under the overlap, so its leading edge
        // stops later.
        let smaller = corners(axis, 5.0, 5.0);
        let impact = run
            .owner_mut()
            .update_render_object::<RenderSliverClipRRect>(id, |clip| {
                clip.set_border_radius(smaller)
            });
        assert_eq!(
            impact,
            Some(RenderUpdateImpact::LAYOUT),
            "{axis:?}: relayout"
        );
        run.pump();
        let owner = run.owner();
        let clip = owner
            .render_object::<RenderSliverClipRRect>(id)
            .expect("a rounded clip");
        assert_eq!(clip.border_radius(), smaller, "{axis:?}");
        assert_eq!(
            layer_clip_rrects(&run),
            vec![RRect::new(
                physical(axis, (25.0, 35.0), (0.0, CROSS)),
                smaller.top_left,
                smaller.top_right,
                smaller.bottom_right,
                smaller.bottom_left,
            )],
            "{axis:?}: the clip follows new radii"
        );
    }
}

/// How a [`FailingBox`] lays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    /// It takes its size.
    None,
    /// It returns an error the walk hands back as the pass's error.
    Recoverable,
    /// It returns an error the walk turns into a stand-in.
    Unrecoverable,
    /// It panics, which the walk contains and turns into a stand-in.
    Panic,
}

/// A box of `size` that fails its layout as `failure` says.
#[derive(Debug)]
pub(super) struct FailingBox {
    pub(super) size: Size,
    pub(super) failure: Rc<Cell<Failure>>,
}

impl Inspect for FailingBox {
    fn kind(&self) -> &'static str {
        "FailingBox"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for FailingBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.failure.get().lay_out("FailingBox")?;
        Ok(ctx.constraints().constrain(self.size))
    }
}

impl Failure {
    /// Fails a layout as the failure says; `Ok` for [`Failure::None`].
    fn lay_out(self, who: &str) -> RenderResult<()> {
        match self {
            Failure::None => Ok(()),
            Failure::Recoverable => Err(RenderError::TextContextBusy),
            Failure::Unrecoverable => Err(RenderError::TextContextUnavailable),
            Failure::Panic => panic!("{who}: a layout that panics"),
        }
    }
}

/// A sliver of content `extent` long that lays out as a sliver adapting one box does and fails
/// as `failure` says, before it lays out its box child, if it has one, at the content's size. It
/// keeps where its last layout that succeeded placed the content, in its paint coordinates, as a
/// sliver that positions children does, and paints a red rectangle there; it takes every hit
/// that reaches it.
#[derive(Debug)]
pub(super) struct FailingSliver {
    extent: f64,
    failure: Rc<Cell<Failure>>,
    placed: Rect,
}

impl FailingSliver {
    /// A sliver of content `extent` long that fails as `failure` says.
    pub(super) fn new(extent: f64, failure: Rc<Cell<Failure>>) -> Self {
        Self {
            extent,
            failure,
            placed: Rect::ZERO,
        }
    }
}

impl Inspect for FailingSliver {
    fn kind(&self) -> &'static str {
        "FailingSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for FailingSliver {
    type Arity = Optional;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Optional, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        self.failure.get().lay_out("FailingSliver")?;
        let constraints = *ctx.constraints();
        let paint_extent = (self.extent - constraints.scroll_offset)
            .clamp(0.0, constraints.remaining_paint_extent);
        let start = 0.0 - constraints.scroll_offset;
        let cross = constraints.cross_axis_extent;
        if ctx.child_count() > 0 {
            let content = match constraints.axis() {
                Axis::Vertical => Size::new(cross, self.extent),
                Axis::Horizontal => Size::new(self.extent, cross),
            };
            let _: Size = ctx.layout_box_child(0, BoxConstraints::tight(content))?;
        }
        // The content runs from minus the scroll offset; from the far edge of the paint extent
        // where the axis points up or left.
        self.placed = match constraints
            .growth_direction
            .apply_to_axis_direction(constraints.axis_direction)
        {
            AxisDirection::TopToBottom => Rect::from_ltwh(0.0, start, cross, self.extent),
            AxisDirection::LeftToRight => Rect::from_ltwh(start, 0.0, self.extent, cross),
            AxisDirection::BottomToTop => {
                Rect::from_ltwh(0.0, paint_extent - start - self.extent, cross, self.extent)
            }
            AxisDirection::RightToLeft => {
                Rect::from_ltwh(paint_extent - start - self.extent, 0.0, self.extent, cross)
            }
        };
        Ok(SliverGeometry::new(self.extent, paint_extent, 0.0).with_max_paint_extent(self.extent))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Optional>) {
        ctx.canvas().draw_rect(
            self.placed,
            &flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED),
        );
    }

    fn hit_test(
        &self,
        _ctx: &mut SliverHitTestContext<'_, Optional, SliverPhysicalParentData>,
    ) -> bool {
        true
    }
}

/// The content of the [`FailingSliver`] [`served_from_another_offset`] runs.
pub(super) const SERVED_EXTENT: f64 = 200.0;
/// The offset at which that sliver last lays out.
pub(super) const SERVED_FROM: f64 = 30.0;
/// The offset at which it fails and is then served.
const SERVED_AT: f64 = 120.0;

/// A sliver labelled `wrapper`, which `wrap` builds around a [`FailingSliver`]
/// [`SERVED_EXTENT`] long labelled `failing`, and a filler after it, in a viewport that lays
/// them out at [`SERVED_FROM`] pixels. The child then fails as `failure` says at `SERVED_AT`
/// pixels, a pass that hands the wrapper a zero stand-in, after which `failed` is called with the
/// run; a later relayout of the wrapper at `SERVED_AT` serves the poisoned child the geometry it
/// committed at `SERVED_FROM`, and the run is returned after that pass. `failure` is one the walk
/// turns into a stand-in.
pub(super) fn served_from_another_offset<W: 'static>(
    axis: AxisDirection,
    wrap: impl FnOnce(TreeNode) -> TreeNode,
    failure: Failure,
    failed: impl FnOnce(&FrameRun),
) -> FrameRun {
    let cross = if axis.axis() == Axis::Vertical {
        AxisDirection::LeftToRight
    } else {
        AxisDirection::TopToBottom
    };
    let fails = Rc::new(Cell::new(Failure::None));
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = RenderTester::mount(
        box_node(RenderViewport::with_offset(axis, cross, position))
            .label("viewport")
            .child(
                wrap(
                    sliver_node(FailingSliver::new(SERVED_EXTENT, fails.clone())).label("failing"),
                )
                .label("wrapper"),
            )
            .child(filler(axis, 300.0)),
    )
    .with_size(sized(axis, MAIN, CROSS))
    .run_frame();
    let viewport = run.id("viewport");
    let scroll_to = |run: &mut FrameRun, pixels: f64| {
        writer.set_pixels(pixels, OffsetWriteCause::UserInput);
        run.update::<RenderViewport<ScrollPosition>>(viewport, |_| {});
    };
    scroll_to(&mut run, SERVED_FROM);
    run.pump();
    fails.set(failure);
    scroll_to(&mut run, SERVED_AT);
    assert!(
        run.try_pump().is_ok(),
        "{axis:?} {failure:?}: the walk hands a stand-in"
    );
    failed(&run);
    let wrapper = run.id("wrapper");
    run.update::<W>(wrapper, |_| {});
    assert!(run.try_pump().is_ok(), "{axis:?} {failure:?}: a later pass");
    run
}

/// How a pass-through sliver's child hands back the geometry the sliver kept, in a pass a
/// stand-in reached, under constraints that place it elsewhere.
#[derive(Debug, Clone, Copy)]
pub(super) enum Degraded {
    /// A box under an overflow box, which a box 60 long holds under a sliver adapter, keeps
    /// failing; the cross axis widens from 40 to 60, which lays the box out again, and the
    /// adapter's extent stays 60.
    DescendantWidened,
    /// A sliver adapter's box child, 1000 long, is poisoned and served the size it committed as
    /// the viewport scrolls from 300 to 400 and to 500, where the adapter's geometry is the same.
    ChildServedWhileScrolling,
    /// A sliver child fails once, so the sliver is handed zero geometry, and lays out again when
    /// the cross axis widens from 40 to 60, its own box child failing in that pass.
    ChildRecoversWidened,
}

impl Degraded {
    /// Every case.
    pub(super) const ALL: [Self; 3] = [
        Self::DescendantWidened,
        Self::ChildServedWhileScrolling,
        Self::ChildRecoversWidened,
    ];
}

/// A sliver labelled `label`, which `wrap` builds around a child degraded as `degraded` says,
/// run to its last pass, and the rectangle, in the root's coordinates, of the sliver's maximum
/// paint rectangle in that pass, where its child lays out.
pub(super) fn degraded_child_run(
    axis: AxisDirection,
    wrap: impl FnOnce(TreeNode) -> TreeNode,
    label: &'static str,
    degraded: Degraded,
) -> (FrameRun, Rect) {
    const NARROW: f64 = 40.0;
    const WIDE: f64 = 60.0;
    const EXTENT: f64 = 60.0;
    let box_fails = Rc::new(Cell::new(Failure::None));
    let failing_box = |main: f64| {
        box_node(FailingBox {
            size: sized(axis, main, WIDE),
            failure: box_fails.clone(),
        })
        .label("failing")
    };
    let widen = |run: &mut FrameRun| {
        let limit = run.id("limit");
        run.update::<RenderSliverConstrainedCrossAxis>(limit, |limit| {
            let _ = limit
                .set_max_extent(WIDE)
                .expect("a finite nonnegative limit");
        });
        assert!(run.try_pump().is_ok(), "{axis:?} {degraded:?}: widened");
    };
    let narrowed = |wrapped: TreeNode| {
        viewport(
            axis,
            0.0,
            [sliver_node(
                RenderSliverConstrainedCrossAxis::try_new(NARROW)
                    .expect("a finite nonnegative limit"),
            )
            .label("limit")
            .child(wrapped)],
        )
    };
    match degraded {
        Degraded::DescendantWidened => {
            let (width, height) = if axis.axis() == Axis::Vertical {
                (None, Some(EXTENT))
            } else {
                (Some(EXTENT), None)
            };
            let mut run = frame(
                axis,
                narrowed(
                    wrap(
                        sliver_node(RenderSliverToBoxAdapter::new()).child(
                            box_node(RenderConstrainedBox::new(BoxConstraints::tight_for(
                                width, height,
                            )))
                            .child(
                                box_node(RenderConstrainedOverflowBox::new(
                                    Alignment::TOP_LEFT,
                                    None,
                                    None,
                                    None,
                                    None,
                                    flui_objects::OverflowBoxFit::Max,
                                ))
                                .child(failing_box(EXTENT)),
                            ),
                        ),
                    )
                    .label(label),
                ),
            );
            box_fails.set(Failure::Unrecoverable);
            let failing = run.id("failing");
            run.update::<FailingBox>(failing, |_| {});
            // The box is laid out under tight constraints, so it is its own relayout root: its
            // first failure is the error of the pass that lays it out, and it is poisoned.
            let _ = run.try_pump();
            widen(&mut run);
            (run, physical(axis, (0.0, EXTENT), (0.0, WIDE)))
        }
        Degraded::ChildServedWhileScrolling => {
            const CONTENT: f64 = 1000.0;
            let cross = if axis.axis() == Axis::Vertical {
                AxisDirection::LeftToRight
            } else {
                AxisDirection::TopToBottom
            };
            let (position, writer) = ScrollPosition::with_writer(0.0);
            let mut run = RenderTester::mount(
                box_node(RenderViewport::with_offset(axis, cross, position))
                    .label("viewport")
                    .child(
                        wrap(
                            sliver_node(RenderSliverToBoxAdapter::new())
                                .child(failing_box(CONTENT)),
                        )
                        .label(label),
                    )
                    .child(filler(axis, 300.0)),
            )
            .with_size(sized(axis, MAIN, CROSS))
            .run_frame();
            let viewport = run.id("viewport");
            let scroll_to = |run: &mut FrameRun, pixels: f64| {
                writer.set_pixels(pixels, OffsetWriteCause::UserInput);
                run.update::<RenderViewport<ScrollPosition>>(viewport, |_| {});
                assert!(run.try_pump().is_ok(), "{axis:?} {degraded:?}: at {pixels}");
            };
            scroll_to(&mut run, 300.0);
            box_fails.set(Failure::Unrecoverable);
            let failing = run.id("failing");
            run.update::<FailingBox>(failing, |_| {});
            assert!(
                run.try_pump().is_ok(),
                "{axis:?} {degraded:?}: the box fails"
            );
            scroll_to(&mut run, 400.0);
            scroll_to(&mut run, 500.0);
            (run, physical(axis, (-500.0, CONTENT - 500.0), (0.0, CROSS)))
        }
        Degraded::ChildRecoversWidened => {
            let sliver_fails = Rc::new(Cell::new(Failure::None));
            let mut run = frame(
                axis,
                narrowed(
                    wrap(
                        sliver_node(FailingSliver::new(EXTENT, sliver_fails.clone()))
                            .label("failing_sliver")
                            .child(failing_box(EXTENT)),
                    )
                    .label(label),
                ),
            );
            sliver_fails.set(Failure::Unrecoverable);
            let failing = run.id("failing_sliver");
            run.update::<FailingSliver>(failing, |_| {});
            assert!(
                run.try_pump().is_ok(),
                "{axis:?} {degraded:?}: the sliver fails"
            );
            sliver_fails.set(Failure::None);
            box_fails.set(Failure::Unrecoverable);
            widen(&mut run);
            (run, physical(axis, (0.0, EXTENT), (0.0, WIDE)))
        }
    }
}

/// What turns the direction a sliver's content grows in, in [`flipped_child_runs`].
#[derive(Debug, Clone, Copy)]
pub(super) enum Flip {
    /// The viewport's axis direction is reversed along the same axis.
    Axis,
    /// The viewport's center moves past the sliver, whose growth direction reverses.
    Growth,
}

/// The layout line of the one node of `kind`: its kind and the facts its layout kept.
pub(super) fn layout_line(run: &FrameRun, kind: &str) -> String {
    let layout = seam::layout(run.owner());
    layout
        .lines()
        .find(|line| line.contains(kind))
        .unwrap_or_else(|| panic!("a line of {kind}:\n{layout}"))
        .trim()
        .to_owned()
}

/// Two runs of a sliver labelled `label`, which `wrap` builds around a [`FailingSliver`] 60 long
/// with a box child, scrolled to 20 pixels, before a filler. In the first the sliver fails once,
/// so the wrapper is handed zero geometry, and lays out again as `flip` turns the direction its
/// content grows in, its box child failing in that pass, so the pass is degraded and hands back
/// the geometry the wrapper kept. The second is mounted in the flipped state with nothing
/// failing.
pub(super) fn flipped_child_runs(
    axis: AxisDirection,
    wrap: impl Fn(TreeNode) -> TreeNode,
    label: &'static str,
    flip: Flip,
) -> (FrameRun, FrameRun) {
    const PIXELS: f64 = 20.0;
    const EXTENT: f64 = 60.0;
    let reversed = match axis {
        AxisDirection::TopToBottom => AxisDirection::BottomToTop,
        AxisDirection::BottomToTop => AxisDirection::TopToBottom,
        AxisDirection::LeftToRight => AxisDirection::RightToLeft,
        AxisDirection::RightToLeft => AxisDirection::LeftToRight,
    };
    let tree =
        |axis: AxisDirection, sliver_fails: &Rc<Cell<Failure>>, box_fails: &Rc<Cell<Failure>>| {
            let child = sliver_node(FailingSliver::new(EXTENT, sliver_fails.clone()))
                .label("failing_sliver")
                .child(
                    box_node(FailingBox {
                        size: sized(axis, EXTENT, CROSS),
                        failure: box_fails.clone(),
                    })
                    .label("failing"),
                );
            viewport(
                axis,
                PIXELS,
                [wrap(child).label(label), filler(axis, 300.0)],
            )
        };
    let sliver_fails = Rc::new(Cell::new(Failure::None));
    let box_fails = Rc::new(Cell::new(Failure::None));
    let mut run = frame(axis, tree(axis, &sliver_fails, &box_fails));
    sliver_fails.set(Failure::Unrecoverable);
    let failing_sliver = run.id("failing_sliver");
    run.update::<FailingSliver>(failing_sliver, |_| {});
    assert!(
        run.try_pump().is_ok(),
        "{axis:?} {flip:?}: the sliver fails"
    );
    sliver_fails.set(Failure::None);
    box_fails.set(Failure::Unrecoverable);
    let failing = run.id("failing");
    run.update::<FailingBox>(failing, |_| {});
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _ = match flip {
            Flip::Axis => viewport.set_axis_direction(reversed),
            Flip::Growth => viewport.set_center(Some(1)),
        };
    });
    assert!(run.try_pump().is_ok(), "{axis:?} {flip:?}: flipped");

    let healthy = Rc::new(Cell::new(Failure::None));
    let control = match flip {
        Flip::Axis => frame(reversed, tree(reversed, &healthy, &healthy)),
        Flip::Growth => {
            let mut control = frame(axis, tree(axis, &healthy, &healthy));
            let viewport = control.id("viewport");
            control.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
                let _ = viewport.set_center(Some(1));
            });
            control.pump();
            control
        }
    };
    (run, control)
}
/// A sliver clip around a child whose pass a stand-in reached, and whose geometry equals the
/// one the clip kept, clips where the child lays out in that pass: at the cross extent it is
/// widened to, and at the scroll offset the viewport is scrolled to, in the clip it reports to
/// the walks. The clip keeps its whole
/// rectangle (`ClipOverlapBehavior::None`), so the shape is the maximum paint rectangle.
pub(super) fn harness_sliver_clip_follows_the_constraints_over_a_degraded_child() {
    for axis in AXES {
        for degraded in Degraded::ALL {
            let (run, expected) = degraded_child_run(
                axis,
                |child| rect_clip(ClipOverlapBehavior::None).child(child),
                "clip",
                degraded,
            );
            // The clip reported to the walks, in the root's coordinates: the limit a widened
            // case puts between the viewport and the clip offsets it too.
            let reported = reported::<Rect>(&run).map(|rect| {
                run.try_id("limit")
                    .map_or(rect, |limit| rect.translate_offset(run.offset(limit)))
            });
            assert_eq!(reported, Some(expected), "{axis:?} {degraded:?}: the clip");
        }
        for flip in [Flip::Axis, Flip::Growth] {
            let (run, control) = flipped_child_runs(
                axis,
                |child| rect_clip(ClipOverlapBehavior::None).child(child),
                "clip",
                flip,
            );
            assert_eq!(
                layout_line(&run, "RenderSliverClipRect"),
                layout_line(&control, "RenderSliverClipRect"),
                "{axis:?} {flip:?}: the clip of the flipped child"
            );
        }
    }
}

/// A point outside the clip does not reach the child: outside a rounded clip's corner (inside
/// its bounding rectangle, where a rectangle takes it) in either growth direction, on the line
/// an empty clip leaves and past the end of a clip, whose edges are inclusive. A layout that
/// fails leaves nothing hit or published; a child replaced by a stand-in is shown as the
/// pipeline serves it, clipped where it paints when it is served at another scroll offset than
/// the one it last laid out at. At `Clip::None` the corner takes the hit, the child is painted
/// and nothing is reported to the walks. The content's input region and semantics are bounded
/// by the clip's rectangle. The rectangle clips hard by default and the rounded one with
/// anti-aliasing, and the clip layer carries the behaviour; a change of behaviour repaints, and
/// one that crosses `Clip::None` republishes semantics.
pub(super) fn harness_sliver_clip_rejects_a_hit_outside_the_clip() {
    const CONTENT: f64 = 60.0;
    assert_eq!(RenderSliverClipRect::new().clip_behavior(), Clip::HardEdge);
    assert_eq!(
        RenderSliverClipRRect::default().clip_behavior(),
        Clip::AntiAlias
    );
    assert_eq!(
        RenderSliverClipRect::new().overlap_behavior(),
        ClipOverlapBehavior::FollowEdge
    );
    for axis in AXES {
        let corner = at(axis, 2.0, 2.0);
        let middle = at(axis, 30.0, 40.0);
        let bounds = physical(axis, (0.0, CONTENT), (0.0, CROSS));

        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [rect_clip(ClipOverlapBehavior::FollowEdge).child(adapted(axis, CONTENT))],
            ),
        );
        assert!(
            hits(&run, "content", corner),
            "{axis:?}: a rectangle's corner"
        );

        // The layer paint pushes clips with the behaviour the object holds, for each shape.
        for behavior in [
            Clip::HardEdge,
            Clip::AntiAlias,
            Clip::AntiAliasWithSaveLayer,
        ] {
            let mut rect = RenderSliverClipRect::new();
            let _ = rect.set_clip_behavior(behavior);
            let mut rrect = RenderSliverClipRRect::new();
            let _ = rrect.set_clip_behavior(behavior);
            for clip in [sliver_node(rect), sliver_node(rrect)] {
                let run = frame(
                    axis,
                    viewport(axis, 0.0, [clip.child(adapted(axis, CONTENT))]),
                );
                assert_eq!(
                    layer_clip_behaviors(&run),
                    vec![behavior],
                    "{axis:?} {behavior:?}: the layer's behaviour"
                );
            }
        }

        let radii = corners(axis, 20.0, 20.0);
        let mut run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [
                    rrect_clip(radii, ClipOverlapBehavior::FollowEdge)
                        .child(adapted(axis, CONTENT)),
                    filler(axis, 200.0),
                ],
            ),
        );
        assert!(
            !hits(&run, "content", corner),
            "{axis:?}: outside the corner"
        );
        assert!(hits(&run, "content", middle), "{axis:?}: inside");
        assert_eq!(reported::<RRect>(&run), Some(bounds), "{axis:?}: reported");
        assert_eq!(regions(&run), vec![bounds], "{axis:?}: the region");
        assert_eq!(
            published(&run, "content"),
            Some((bounds, false)),
            "{axis:?}: the semantics"
        );

        let id = run.id("clip");
        let set = |run: &mut FrameRun, behavior: Clip| {
            run.owner_mut()
                .update_render_object::<RenderSliverClipRRect>(id, |clip| {
                    clip.set_clip_behavior(behavior)
                })
        };
        assert_eq!(
            set(&mut run, Clip::AntiAlias),
            Some(RenderUpdateImpact::NONE)
        );
        assert_eq!(
            set(&mut run, Clip::HardEdge),
            Some(RenderUpdateImpact::PAINT)
        );
        assert_eq!(
            set(&mut run, Clip::None),
            Some(RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS)
        );
        run.pump();
        assert!(
            hits(&run, "content", corner),
            "{axis:?}: Clip::None takes the corner"
        );
        assert_eq!(
            reported::<RRect>(&run),
            None,
            "{axis:?}: Clip::None reports nothing"
        );
        assert_eq!(
            layer_clip_rrects(&run),
            Vec::new(),
            "{axis:?}: and paints no clip"
        );
        // The viewport paints the filler first, then the child, each a picture of its own.
        assert_eq!(
            run.layer_tree().map_or_default(inspect::picture_count),
            2,
            "{axis:?}: Clip::None paints the child"
        );
        assert_eq!(
            set(&mut run, Clip::HardEdge),
            Some(RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS)
        );
        run.pump();
        assert!(!hits(&run, "content", corner), "{axis:?}: clipped again");

        // A hit is read in the clip's paint coordinates in both growth directions: with only
        // the top-left corner rounded, only that corner refuses it. A reversed growth comes
        // from a center sliver after the clip and an anchor at the viewport's far edge.
        let one_corner = BorderRadius {
            top_left: Radius::circular(20.0),
            ..BorderRadius::default()
        };
        for reversed in [false, true] {
            let case = format!("{axis:?} one corner, growth reversed {reversed}");
            let cross = if axis.axis() == Axis::Vertical {
                AxisDirection::LeftToRight
            } else {
                AxisDirection::TopToBottom
            };
            let mut port = RenderViewport::with_offset(axis, cross, ScrollPosition::fixed(0.0));
            if reversed {
                let _impact = port.set_center(Some(1));
                let _impact = port.set_anchor(1.0);
            }
            let run = frame(
                axis,
                box_node(port)
                    .child(
                        rrect_clip(one_corner, ClipOverlapBehavior::FollowEdge)
                            .child(adapted(axis, CONTENT)),
                    )
                    .child(filler(axis, 200.0)),
            );
            let main = if reversed {
                (MAIN - CONTENT, MAIN)
            } else {
                (0.0, CONTENT)
            };
            let clip = physical(axis, main, (0.0, CROSS));
            assert_eq!(reported::<RRect>(&run), Some(clip), "{case}: premise");
            let (left, top, right, bottom) = (
                clip.left() + 2.0,
                clip.top() + 2.0,
                clip.right() - 2.0,
                clip.bottom() - 2.0,
            );
            assert!(
                !hits(&run, "content", Point::new(left, top)),
                "{case}: the rounded corner"
            );
            for point in [
                Point::new(right, top),
                Point::new(right, bottom),
                Point::new(left, bottom),
            ] {
                assert!(hits(&run, "content", point), "{case}: a square corner");
            }
        }

        // A child that takes hits past its paint extent, scrolled wholly under the header,
        // leaves the clip empty along the main axis, a line where the header's edge meets the
        // child's end: no hit reaches the child there unless the clip is off.
        for clip in [Clip::HardEdge, Clip::None] {
            let mut node = RenderSliverClipRect::new();
            let _ = node.set_clip_behavior(clip);
            let run = frame(
                axis,
                viewport(
                    axis,
                    20.0,
                    [
                        header(axis),
                        sliver_node(node).label("clip").child(fixed(
                            SliverGeometry::new(10.0, 10.0, 0.0).with_hit_test_extent(40.0),
                        )),
                        filler(axis, 300.0),
                    ],
                ),
            );
            assert_eq!(
                hits(&run, "fixed", at(axis, 20.0, 40.0)),
                clip == Clip::None,
                "{axis:?} {clip:?}: the line of an empty clip"
            );
        }

        // Containment is inclusive on every edge until ADR-0098 §3 is built (`docs/gaps.md`):
        // a hit on the main-axis end of a clip 10 long reaches a child that takes hits past its
        // paint extent, and one past that end does not. Once §3 is built, the end of a forward
        // axis refuses it.
        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [rect_clip(ClipOverlapBehavior::FollowEdge).child(fixed(
                    SliverGeometry::new(10.0, 10.0, 0.0).with_hit_test_extent(40.0),
                ))],
            ),
        );
        assert!(
            hits(&run, "fixed", at(axis, 10.0, 40.0)),
            "{axis:?}: the end of the clip"
        );
        assert!(
            !hits(&run, "fixed", at(axis, 11.0, 40.0)),
            "{axis:?}: past the end of the clip"
        );

        // A layout that fails: an error the walk hands back ends the frame and leaves the record
        // empty, so nothing is hit or published; an error the walk turns into a stand-in, and a
        // panic, hand the clip a zero stand-in geometry, over which the shape is empty, and a
        // later pass serves the poisoned child's last committed geometry, which the clip shows
        // as the pipeline serves it, at every clip behaviour.
        for (failure, clip) in [
            (Failure::Recoverable, Clip::HardEdge),
            (Failure::Unrecoverable, Clip::HardEdge),
            (Failure::Unrecoverable, Clip::None),
            (Failure::Panic, Clip::HardEdge),
            (Failure::Panic, Clip::None),
        ] {
            let case = format!("{axis:?} {failure:?} at {clip:?}");
            let fails = Rc::new(Cell::new(Failure::None));
            let mut node = RenderSliverClipRect::new();
            let _ = node.set_clip_behavior(clip);
            let mut run = frame(
                axis,
                viewport(
                    axis,
                    0.0,
                    [sliver_node(node).label("clip").child(
                        sliver_node(RenderSliverToBoxAdapter::new()).child(
                            box_node(
                                RenderSemanticsAnnotations::from_configuration(labelled("failing"))
                                    .with_container(true),
                            )
                            .child(
                                box_node(FailingBox {
                                    size: sized(axis, CONTENT, CROSS),
                                    failure: fails.clone(),
                                })
                                .label("failing"),
                            ),
                        ),
                    )],
                ),
            );
            assert!(hits(&run, "failing", middle), "{case}: premise");
            assert!(published(&run, "failing").is_some(), "{case}: premise");
            fails.set(failure);
            let failing = run.id("failing");
            run.update::<FailingBox>(failing, |_| {});
            let clip_id = run.id("clip");
            let visits = |run: &FrameRun| {
                run.owner()
                    .render_object::<RenderSliverClipRect>(clip_id)
                    .expect("a clip")
                    .visits_child_for_semantics(0, Size::ZERO)
            };
            if failure == Failure::Recoverable {
                assert!(run.try_pump().is_err(), "{case}: the layout fails");
                assert!(!hits(&run, "failing", middle), "{case}: not hit");
                assert!(!visits(&run), "{case}: not published");
                continue;
            }
            assert!(run.try_pump().is_ok(), "{case}: the walk hands a stand-in");
            assert!(!hits(&run, "failing", middle), "{case}: not hit");
            // The empty shape cuts the child from the semantics walk. At `Clip::None` nothing
            // cuts it, and the semantics walk publishes the child that failed, as it does beside a
            // lazy sliver (`docs/gaps.md`, "A lazy sliver whose child's layout fails is hit and
            // published before it is painted").
            assert_eq!(
                published(&run, "failing").is_some(),
                clip == Clip::None,
                "{case}: published"
            );
            // Any relayout of the clip: the poisoned child is skipped and serves its last size.
            let _ = run
                .owner_mut()
                .update_render_object::<RenderSliverClipRect>(clip_id, |clip| {
                    clip.set_overlap_behavior(ClipOverlapBehavior::None)
                });
            assert!(run.try_pump().is_ok(), "{case}: a later pass");
            assert!(hits(&run, "failing", middle), "{case}: hit as served");
            assert_eq!(
                published(&run, "failing"),
                Some((bounds, false)),
                "{case}: published as served"
            );
        }

        // A child that last laid out at one scroll offset and is served at another keeps the
        // content where that layout placed it, and the clip is built where the content is: a
        // point past the end of a clip built at the later offset reaches it.
        for failure in [Failure::Unrecoverable, Failure::Panic] {
            let case = format!("{axis:?} {failure:?} served from another offset");
            let point = at(axis, 90.0, CROSS / 2.0);
            let run = served_from_another_offset::<RenderSliverClipRect>(
                axis,
                |failing| sliver_node(RenderSliverClipRect::new()).child(failing),
                failure,
                |run| assert!(!hits(run, "failing", point), "{case}: not hit as it fails"),
            );
            assert!(hits(&run, "failing", point), "{case}: hit where it paints");
        }
    }
}

/// A leaf sliver of endless content: its scroll extent and its maximum paint extent are
/// infinite, and it paints and caches what the viewport leaves it. It keeps the constraints it
/// was last laid out under.
#[derive(Debug)]
pub(super) struct EndlessSliver {
    pub(super) constraints: Rc<RefCell<Option<SliverConstraints>>>,
}

impl Inspect for EndlessSliver {
    fn kind(&self) -> &'static str {
        "EndlessSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for EndlessSliver {
    type Arity = Leaf;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Leaf, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        *self.constraints.borrow_mut() = Some(constraints);
        Ok(
            SliverGeometry::new(f64::INFINITY, constraints.remaining_paint_extent, 0.0)
                .with_max_paint_extent(f64::INFINITY)
                .with_cache_extent(constraints.remaining_cache_extent),
        )
    }

    fn hit_test_self(&self, _main: f64, _cross: f64) -> bool {
        true
    }
}

/// A leaf sliver that reports `geometry` whatever its constraints and takes a hit wherever the
/// viewport delivers one: geometry the commit accepts that no sliver of this crate reports.
#[derive(Debug)]
struct FixedGeometrySliver {
    geometry: SliverGeometry,
}

impl Inspect for FixedGeometrySliver {
    fn kind(&self) -> &'static str {
        "FixedGeometrySliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for FixedGeometrySliver {
    type Arity = Leaf;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut SliverLayoutContext<'_, Leaf, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        Ok(self.geometry)
    }

    fn hit_test_self(&self, _main: f64, _cross: f64) -> bool {
        true
    }
}

/// A sliver labelled `fixed` that reports `geometry`.
pub(super) fn fixed(geometry: SliverGeometry) -> TreeNode {
    sliver_node(FixedGeometrySliver { geometry }).label("fixed")
}

/// A sliver that lays its child out under its own constraints with an infinite cross-axis
/// extent and hands the child's geometry on: a parent the commit accepts (the constraints ask
/// only for a cross extent of at least zero) that no sliver of this crate is.
#[derive(Debug)]
pub(super) struct UnboundedCrossAxisSliver;

impl Inspect for UnboundedCrossAxisSliver {
    fn kind(&self) -> &'static str {
        "UnboundedCrossAxisSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for UnboundedCrossAxisSliver {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        let mut constraints = *ctx.constraints();
        constraints.cross_axis_extent = f64::INFINITY;
        ctx.layout_child(0, constraints)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

/// The clip of a child whose maximum paint extent is infinite is bounded by the cache the
/// child reports: it starts at minus the scroll offset and runs `scroll_offset + cache_extent +
/// cache_origin`, never a non-finite rectangle. A radius that is not finite leaves the clip
/// without a shape, and so does a cross axis that is not finite under a parent that hands one
/// on, for either shape: no clip is reported or pushed, and the child is not painted, hit or
/// published unless the behaviour is `Clip::None`, which reads no shape and shows it whole.
pub(super) fn harness_sliver_clip_of_an_unbounded_child_is_finite() {
    for axis in AXES {
        // Under `None` the clip is the maximum paint rectangle, from minus the scroll offset;
        // under `FollowEdge` with no overlap its leading edge is the viewport's.
        for (behavior, leading) in [
            (ClipOverlapBehavior::None, -50.0),
            (ClipOverlapBehavior::FollowEdge, 0.0),
        ] {
            let case = format!("{axis:?} {behavior:?}");
            let seen = Rc::new(RefCell::new(None));
            let run = frame(
                axis,
                viewport(
                    axis,
                    50.0,
                    [rect_clip(behavior).child(
                        sliver_node(EndlessSliver {
                            constraints: seen.clone(),
                        })
                        .label("endless"),
                    )],
                ),
            );
            let constraints = seen.borrow().expect("the child was laid out");
            let geometry = run.sliver_geometry(run.id("endless"));
            let length =
                constraints.scroll_offset + geometry.cache_extent + constraints.cache_origin;
            assert!(
                length.is_finite() && length > MAIN,
                "{case}: premise: {length}"
            );
            let clip = physical(axis, (leading, length - 50.0), (0.0, CROSS));
            assert_eq!(reported::<Rect>(&run), Some(clip), "{case}: reported");
            assert_eq!(layer_clip_rect(&run), Some(clip), "{case}: painted");
            assert!(hits(&run, "endless", at(axis, 50.0, 40.0)), "{case}: hit");
            assert!(
                seam::layout(run.owner()).contains("clip="),
                "{case}: the layout fact"
            );
        }

        for radius in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for clip in [Clip::AntiAlias, Clip::None] {
                let case = format!("{axis:?} radius {radius} at {clip:?}");
                let mut node = RenderSliverClipRRect::new();
                let _ = node.set_border_radius(corners(axis, radius, 10.0));
                let _ = node.set_clip_behavior(clip);
                let run = frame(
                    axis,
                    viewport(
                        axis,
                        0.0,
                        [sliver_node(node).label("clip").child(adapted(axis, 60.0))],
                    ),
                );
                // At `Clip::None` no shape is read, so the child is shown whole.
                let shown = clip == Clip::None;
                let whole = physical(axis, (0.0, 60.0), (0.0, CROSS));
                assert_eq!(reported::<RRect>(&run), None, "{case}: no clip");
                assert_eq!(
                    hits(&run, "content", at(axis, 30.0, 40.0)),
                    shown,
                    "{case}: hit"
                );
                assert_eq!(
                    published(&run, "content"),
                    shown.then_some((whole, false)),
                    "{case}: published"
                );
                assert_eq!(
                    regions(&run),
                    if shown { vec![whole] } else { Vec::new() },
                    "{case}: the region"
                );
                assert_eq!(
                    run.layer_tree().map_or_default(inspect::picture_count),
                    usize::from(shown),
                    "{case}: painted"
                );
            }
        }

        // A cross axis that is not finite, which the constraints accept and the maximum paint
        // rectangle takes where the child claims no cross extent, leaves either shape without
        // one in the same way.
        under_an_unbounded_cross_axis::<Rect>(axis, "rectangle");
        under_an_unbounded_cross_axis::<RRect>(axis, "rounded rectangle");
    }
}

/// A child that claims a narrower cross axis than the viewport gives (a cross-axis limit)
/// is clipped to the narrow extent, so its content painted across the rest of the viewport is
/// cut there, in paint and in the input region it reports.
pub(super) fn harness_sliver_clip_under_a_narrowed_cross_axis_takes_the_narrow_extent() {
    const NARROW: f64 = 40.0;
    const CONTENT: f64 = 60.0;
    for axis in AXES {
        let (width, height) = if axis.axis() == Axis::Vertical {
            (Some(70.0), None)
        } else {
            (None, Some(70.0))
        };
        let wide = box_node(RenderConstrainedOverflowBox::new(
            Alignment::TOP_LEFT,
            width,
            width,
            height,
            height,
            flui_objects::OverflowBoxFit::DeferToChild,
        ))
        .child(content(axis, CONTENT, 70.0));
        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [rect_clip(ClipOverlapBehavior::FollowEdge).child(
                    sliver_node(
                        RenderSliverConstrainedCrossAxis::try_new(NARROW)
                            .expect("a finite nonnegative limit"),
                    )
                    .child(sliver_node(RenderSliverToBoxAdapter::new()).child(wide)),
                )],
            ),
        );
        let clip = physical(axis, (0.0, CONTENT), (0.0, NARROW));
        assert_eq!(
            run.sliver_geometry(run.id("clip")).cross_axis_extent,
            Some(NARROW),
            "{axis:?}: premise"
        );
        assert_eq!(reported::<Rect>(&run), Some(clip), "{axis:?}: reported");
        assert_eq!(layer_clip_rect(&run), Some(clip), "{axis:?}: painted");
        assert_eq!(regions(&run), vec![clip], "{axis:?}: the region");
        assert!(window(axis).contains_rect(&clip), "{axis:?}");
    }
}

/// A clip of shape `S` under [`UnboundedCrossAxisSliver`] along `axis`, around a child that
/// claims no cross extent: no clip is reported or pushed, and the child is hit only at
/// `Clip::None`.
fn under_an_unbounded_cross_axis<S: SliverClipGeometry>(axis: AxisDirection, shape: &str) {
    for clip in [Clip::HardEdge, Clip::AntiAlias, Clip::None] {
        let case = format!("{axis:?} {shape} under an infinite cross axis at {clip:?}");
        let mut node = RenderSliverClip::<S>::new();
        let _ = node.set_clip_behavior(clip);
        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [sliver_node(UnboundedCrossAxisSliver).child(
                    sliver_node(node)
                        .label("clip")
                        .child(fixed(SliverGeometry::new(60.0, 60.0, 0.0))),
                )],
            ),
        );
        let shown = clip == Clip::None;
        assert_eq!(reported::<S>(&run), None, "{case}: no clip");
        assert_eq!(
            layer_clip_behaviors(&run),
            Vec::new(),
            "{case}: no clip pushed"
        );
        assert_eq!(
            hits(&run, "fixed", at(axis, 30.0, 40.0)),
            shown,
            "{case}: hit"
        );
    }
}
