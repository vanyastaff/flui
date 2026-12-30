//! Rows of the sliver clips (`sliver/sliver_clip.rs`): `RenderSliverClipRect` and
//! `RenderSliverClipRRect`, which clip their sliver child to a shape over the maximum paint
//! rectangle, moved to the end of a preceding pinned sliver's overlap.
//!
//! Every row runs in the four axis directions of the viewport of `harness/sliver_testing.rs`,
//! [`MAIN`] long and [`CROSS`] across. A position along the main axis is measured from the
//! viewport's leading edge, and [`physical`] turns a main and a cross range into the rectangle in
//! the root's coordinates. The clip a row expects is checked where each reader sees it: the clip
//! layer paint pushes, the clip the object reports to the semantics and input-region walks, the
//! input region and the semantics rectangle of the clipped content, and hits.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Point, RRect, Radius, Rect, Size};
use flui_layer::Layer;
use flui_objects::{
    ClipOverlapBehavior, HeaderFrameRecord, RenderColoredBox, RenderConstrainedOverflowBox,
    RenderIgnorePointer, RenderInputRegion, RenderPinnedHeaderSliver, RenderSemanticsAnnotations,
    RenderSizedBox, RenderSliverClip, RenderSliverClipRRect, RenderSliverClipRect,
    RenderSliverConstrainedCrossAxis, RenderSliverMainAxisGroup, RenderSliverToBoxAdapter,
    RenderViewport, SliverClipGeometry,
};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_painting::styling::BorderRadius;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{AxisDirection, SliverGeometry};
use flui_rendering::input_regions::{InputRegion, InputRegionKind};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::SliverProtocol;
use flui_rendering::testing::{FrameRun, Probe, TreeNode, box_node, inspect, seam, sliver_node};
use flui_rendering::traits::RenderObject;
use flui_rendering::view::ScrollPosition;

use super::sliver_testing::{
    AXES, CROSS, Degraded, EndlessSliver, FailingBox, Failure, Flip, MAIN, SERVED_AT,
    SERVED_EXTENT, UnboundedCrossAxisSliver, at, degraded_child_run, filler, fixed,
    flipped_child_runs, frame, hits, layout_line, physical, served_from_another_offset, sized,
    viewport,
};
use super::{annotated, labelled};

/// The extent of the pinned header before the clip.
const HEADER: f64 = 30.0;
/// The region the clipped content reports.
const EXCLUSION: InputRegionKind = InputRegionKind::SystemGestureExclusion;

/// A pinned header [`HEADER`] long whose child takes no hit, so a hit under it reaches the
/// slivers it overlaps.
fn header(axis: AxisDirection) -> TreeNode {
    let size = sized(axis, HEADER, CROSS);
    sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
        .label("header")
        .child(
            box_node(Mounted::new(RenderIgnorePointer::new(true))).child(box_node(
                RenderSizedBox::new(Some(size.width), Some(size.height)),
            )),
        )
}

/// A semantics container labelled `content` over an input region over a colored box `main`
/// long and `cross` across, labelled `content` for hits.
fn content(axis: AxisDirection, main: f64, cross: f64) -> TreeNode {
    let size = sized(axis, main, cross);
    annotated(
        RenderSemanticsAnnotations::from_configuration(labelled("content")).with_container(true),
    )
    .child(
        box_node(Mounted::new(RenderInputRegion::new(EXCLUSION)))
            .child(box_node(RenderColoredBox::red(size.width, size.height)).label("content")),
    )
}

/// A sliver adapting [`content`] `main` long across the whole viewport.
fn adapted(axis: AxisDirection, main: f64) -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new()).child(content(axis, main, CROSS))
}

/// A rectangular clip labelled `clip` under `behavior`.
fn rect_clip(behavior: ClipOverlapBehavior) -> TreeNode {
    sliver_node(Mounted::new(
        RenderSliverClipRect::new().with_overlap_behavior(behavior),
    ))
    .label("clip")
}

/// A rounded clip labelled `clip` with `corners` under `behavior`.
fn rrect_clip(corners: BorderRadius, behavior: ClipOverlapBehavior) -> TreeNode {
    sliver_node(Mounted::new(
        RenderSliverClipRRect::new()
            .with_border_radius(corners)
            .with_overlap_behavior(behavior),
    ))
    .label("clip")
}

/// Hands the clip labelled `clip` its next configuration, and answers what that marks.
fn reconfigure<S: SliverClipGeometry>(
    run: &mut FrameRun,
    mut next: RenderSliverClip<S>,
) -> Option<RenderUpdateImpact> {
    let id = run.id("clip");
    run.owner_mut()
        .update_render_object::<Mounted<RenderSliverClip<S>>>(id, |clip| clip.update(&mut next))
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
        .render_object::<Mounted<RenderSliverClip<S>>>(id)
        .expect("the clip is of the shape asked for");
    let offset = run.offset(id);
    RenderObject::<SliverProtocol>::describe_approximate_paint_clip(clip, 0, Size::ZERO)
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

/// The rectangle, in the root's coordinates, of the semantics node labelled `label`, and
/// whether it is hidden; `None` when nothing publishes it.
fn published(run: &FrameRun, label: &str) -> Option<(Rect, bool)> {
    fn walk(
        owner: &flui_semantics::SemanticsOwner,
        id: flui_foundation::SemanticsId,
        label: &str,
    ) -> Option<(Rect, bool)> {
        let node = owner.get(id).expect("rooted semantics node");
        if node.label() == Some(label) {
            return Some((owner.tree().window_rect(id)?, node.config().is_hidden()));
        }
        node.children()
            .iter()
            .find_map(|&child| walk(owner, child, label))
    }
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    owner.root().and_then(|root| walk(owner, root, label))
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

        // A header that a group pins leaves with it, so a clip of the group follows the edge of the
        // header before it to its end. The group is 200 long, and at 190 its last 10 are past that
        // edge.
        let size = sized(axis, HEADER, CROSS);
        let group = sliver_node(RenderSliverMainAxisGroup::new())
            .child(
                sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
                    .child(box_node(RenderColoredBox::red(size.width, size.height))),
            )
            .child(adapted(axis, CONTENT - HEADER));
        let run = frame(
            axis,
            viewport(
                axis,
                190.0,
                [
                    header(axis),
                    rect_clip(ClipOverlapBehavior::FollowEdge).child(group),
                    filler(axis, 300.0),
                ],
            ),
        );
        assert_eq!(
            reported::<Rect>(&run),
            Some(physical(axis, (HEADER, HEADER + 10.0), (0.0, CROSS))),
            "{axis:?}: a group whose header leaves with it"
        );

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
/// and the radii are changed on a mounted clip as well, which lays nothing out.
///
/// Red-check: a change of either lays the sliver out again.
/// ```diff
/// src/shown.rs
/// -        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
/// +        RenderUpdateImpact::LAYOUT
/// ```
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

        // A corner without a positive radius on both axes is square, and under `PreserveShape`
        // the clip moves as a rectangle does. A negative radius is pushed as zero.
        let negative = (corners(axis, -10.0, -10.0), corners(axis, 0.0, 0.0));
        let along = corners(axis, 10.0, 0.0);
        for ((radii, pushed), pixels, main) in [
            (negative, 0.0, (30.0, 90.0)),
            (negative, 55.0, (30.0, 35.0)),
            ((along, along), 55.0, (30.0, 35.0)),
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
                    pushed.top_left,
                    pushed.top_right,
                    pushed.bottom_right,
                    pushed.bottom_left,
                )],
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
        let clip = RenderSliverClipRRect::new().with_border_radius(radii);
        assert_eq!(
            reconfigure(&mut run, clip.clone()),
            Some(RenderUpdateImpact::NONE),
            "{axis:?}: unchanged"
        );
        let clip = clip.with_overlap_behavior(ClipOverlapBehavior::PreserveShape);
        assert_eq!(
            reconfigure(&mut run, clip.clone()),
            Some(RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS),
            "{axis:?}: repainted and published again"
        );
        let laid_out = run.owner().counters().nodes_laid_out;
        run.pump();
        assert_eq!(
            reported::<RRect>(&run),
            Some(physical(axis, (15.0, 35.0), (0.0, CROSS))),
            "{axis:?}: the clip follows a new behaviour"
        );
        // Smaller corners leave less of the clip to keep under the overlap, so its leading edge
        // stops later.
        let smaller = corners(axis, 5.0, 5.0);
        assert_eq!(
            reconfigure(&mut run, clip.with_border_radius(smaller)),
            Some(RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS),
            "{axis:?}: repainted and published again"
        );
        run.pump();
        assert_eq!(
            run.owner().counters().nodes_laid_out,
            laid_out,
            "{axis:?}: neither lays anything out"
        );
        let owner = run.owner();
        let clip = owner
            .render_object::<Mounted<RenderSliverClipRRect>>(id)
            .expect("a rounded clip")
            .configuration();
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

/// A sliver clip around a child whose pass a stand-in reached, and whose geometry equals the
/// one of an earlier pass, clips where the child lays out in that pass: at the cross extent it
/// is widened to, at the scroll offset the viewport is scrolled to and in the direction it is
/// flipped to, in the clip it reports to the walks. The clip keeps its whole rectangle
/// (`ClipOverlapBehavior::None`), so the shape is the maximum paint rectangle.
///
/// Red-check: keep the constraints of the serving pass for a child that was laid out in others.
/// ```diff
/// /crates/flui-rendering/src/layout/node.rs
/// -                constraints: ctx.served_child_constraints(0).unwrap_or(constraints),
/// +                constraints,
/// ```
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
///
/// Red-check: keep the layout of the pass before while one that fails runs.
/// ```diff
/// /crates/flui-rendering/src/layout/node.rs
/// -        self.begin_layout();
///          if ctx.child_count() == 0 {
/// ```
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
            let rect = RenderSliverClipRect::new().with_clip_behavior(behavior);
            let rrect = RenderSliverClipRRect::new().with_clip_behavior(behavior);
            for clip in [
                sliver_node(Mounted::new(rect)),
                sliver_node(Mounted::new(rrect)),
            ] {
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

        let set = |run: &mut FrameRun, behavior: Clip| {
            let rounded = RenderSliverClipRRect::new().with_border_radius(radii);
            reconfigure(run, rounded.with_clip_behavior(behavior))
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
            let node = Mounted::new(RenderSliverClipRect::new().with_clip_behavior(clip));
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
            let node = Mounted::new(RenderSliverClipRect::new().with_clip_behavior(clip));
            let mut run = frame(
                axis,
                viewport(
                    axis,
                    0.0,
                    [sliver_node(node).label("clip").child(
                        sliver_node(RenderSliverToBoxAdapter::new()).child(
                            annotated(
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
                    .render_object::<Mounted<RenderSliverClipRect>>(clip_id)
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
            // cuts the zero-area container above the poisoned box, so semantics publishes it.
            assert_eq!(
                published(&run, "failing").is_some(),
                clip == Clip::None,
                "{case}: published"
            );
            // Any relayout of the clip: the poisoned child is skipped and serves its last size.
            run.update::<Mounted<RenderSliverClipRect>>(clip_id, |_| {});
            assert!(run.try_pump().is_ok(), "{case}: a later pass");
            assert!(hits(&run, "failing", middle), "{case}: hit as served");
            assert_eq!(
                published(&run, "failing"),
                Some((bounds, false)),
                "{case}: published as served"
            );
        }

        // A child that last laid out at one scroll offset and is served at another keeps the
        // content where that layout placed it, from -30, and the clip is built over those served
        // constraints too: both a point 50 along and one 90 along lie inside the served content
        // and hit the child.
        for failure in [Failure::Unrecoverable, Failure::Panic] {
            let case = format!("{axis:?} {failure:?} served from another offset");
            let inside = at(axis, 50.0, CROSS / 2.0);
            let past_serving_end = at(axis, SERVED_EXTENT - SERVED_AT + 10.0, CROSS / 2.0);
            let run = served_from_another_offset::<Mounted<RenderSliverClipRect>>(
                axis,
                |failing| sliver_node(Mounted::new(RenderSliverClipRect::new())).child(failing),
                failure,
                |run| assert!(!hits(run, "failing", inside), "{case}: not hit as it fails"),
            );
            assert!(hits(&run, "failing", inside), "{case}: hit inside the clip");
            assert!(
                hits(&run, "failing", past_serving_end),
                "{case}: the clip follows the served child's constraints and hits the child"
            );
        }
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
                let node = Mounted::new(
                    RenderSliverClipRRect::new()
                        .with_border_radius(corners(axis, radius, 10.0))
                        .with_clip_behavior(clip),
                );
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
        let wide = box_node(Mounted::new(RenderConstrainedOverflowBox::new(
            Alignment::TOP_LEFT,
            width,
            width,
            height,
            height,
            flui_objects::OverflowBoxFit::DeferToChild,
        )))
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
        let node = Mounted::new(RenderSliverClip::<S>::new().with_clip_behavior(clip));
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
