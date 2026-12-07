//! Pixels at the edge between two adjacent clipped or decorated slivers.
//!
//! A vertical viewport 16 by 16 over a blue backdrop holds two slivers of one red box each, each
//! clipped by a sliver clip, the first ending at the edge they share and the second long enough
//! to fill the rest. With one logical pixel to a device pixel, every row of the middle column is
//! red where the two clips meet without a seam; a row that blends in the backdrop is a seam. The
//! two boxes at `Clip::None` are the control: a seam they show too is the edges of their fill,
//! not of the clips. Two decorated slivers, each painting red over a box that paints nothing, meet
//! the same way: a seam between them is the gap flutter/flutter#166822 records.
//!
//! Scrolled by a whole pixel, the edge lies on a row boundary and no row may blend: a clip off
//! by a pixel, or an anti-aliased clip edge where none is due, shows there. Scrolled by half a
//! pixel, the edge lies inside a row, the seam of a fraction of a pixel flutter/flutter#129870
//! records; that row fails until the engine snaps edges.
//!
//! It lives in the facade for the reason `composited_layer_update_readback` does: it needs both
//! the render pipeline and `flui_engine::HeadlessRenderer`.

use flui_engine::HeadlessRenderer;
use flui_foundation::geometry::{RRect, Rect, Size};
use flui_objects::{
    RenderColoredBox, RenderDecoratedBox, RenderDecoratedSliver, RenderSizedBox, RenderSliverClip,
    RenderSliverClipRRect, RenderSliverClipRect, RenderSliverToBoxAdapter, RenderViewport,
    SliverClipGeometry,
};
use flui_painting::paint::Clip;
use flui_painting::styling::{BoxDecoration, Color};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{SceneHost, TreeNode, box_node, sliver_node, tree};
use flui_rendering::view::ScrollPosition;

/// The surface's side, in device pixels; one logical pixel is one device pixel.
const SIDE: u32 = 16;
/// The colour of both slivers' boxes, `RenderColoredBox::red`.
const RED: [u8; 4] = [255, 0, 0, 255];
/// The backdrop's colour, which a seam lets through.
const BACKDROP: [u8; 4] = [0, 0, 255, 255];
/// How far a channel may stray from the slivers' colour: a seam blends in a part of the
/// backdrop that a rounding of the colour does not reach.
const TOLERANCE: u8 = 2;

/// Where the two slivers meet: the scroll offset, and the first sliver's extent.
#[derive(Debug, Clone, Copy)]
struct Edge {
    offset: f64,
    first: f64,
}

/// The edge at 8.0, a row boundary, scrolled by one pixel.
const WHOLE: Edge = Edge {
    offset: 1.0,
    first: 9.0,
};

/// The edge at 7.75, inside device row 7, scrolled by half a pixel.
const FRACTIONAL: Edge = Edge {
    offset: 0.5,
    first: 8.25,
};

/// A sliver clip of shape `S` at `clip`, around a red box `extent` long.
fn clipped<S: SliverClipGeometry>(clip: Clip, extent: f64) -> TreeNode {
    let mut sliver = RenderSliverClip::<S>::default();
    let _ = sliver.set_clip_behavior(clip);
    sliver_node(sliver).child(
        sliver_node(RenderSliverToBoxAdapter::new())
            .child(box_node(RenderColoredBox::red(f64::from(SIDE), extent))),
    )
}

/// A decorated sliver painting red over a box `extent` long that paints nothing: the red is the
/// decoration's alone.
fn decorated(extent: f64) -> TreeNode {
    let red = Color::rgba(RED[0], RED[1], RED[2], RED[3]);
    sliver_node(RenderDecoratedSliver::new(BoxDecoration::with_color(red))).child(
        sliver_node(RenderSliverToBoxAdapter::new()).child(box_node(RenderSizedBox::new(
            Some(f64::from(SIDE)),
            Some(extent),
        ))),
    )
}

/// The middle column's pixels, top to bottom, of the backdrop under a viewport scrolled to
/// `edge` around two adjacent slivers `sliver` builds, each from its extent.
fn middle_column(
    renderer: &HeadlessRenderer,
    edge: Edge,
    sliver: impl Fn(f64) -> TreeNode,
) -> Vec<[u8; 4]> {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let backdrop = Color::rgba(BACKDROP[0], BACKDROP[1], BACKDROP[2], BACKDROP[3]);
    let (root, _registry) = tree::mount(
        &mut owner,
        box_node(RenderDecoratedBox::new(BoxDecoration::with_color(backdrop))).child(
            box_node(RenderViewport::with_offset(
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                ScrollPosition::fixed(edge.offset),
            ))
            .child(sliver(edge.first))
            .child(sliver(2.0 * f64::from(SIDE))),
        ),
    );
    owner.set_root_id(Some(root));
    let side = f64::from(SIDE);
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(side, side))));
    let layers = SceneHost::new()
        .run_frame(&mut owner)
        .expect("a frame of the clipped slivers")
        .expect("the frame paints");
    let pixels = renderer
        .render_layer_tree(&layers, (SIDE, SIDE))
        .expect("the readback");
    let column = (SIDE / 2) as usize;
    (0..SIDE as usize)
        .map(|row| {
            let at = (row * SIDE as usize + column) * 4;
            <[u8; 4]>::try_from(&pixels[at..at + 4]).expect("an RGBA pixel")
        })
        .collect()
}

/// A case's read of the middle column on a renderer at an edge.
type ReadColumn = fn(&HeadlessRenderer, Edge) -> Vec<[u8; 4]>;

/// The cases: both boxes at `Clip::None`, the control, then each shape at each edge treatment,
/// then two decorated slivers whose decorations meet at the edge (flutter/flutter#166822).
const CASES: [(&str, ReadColumn); 6] = [
    ("RenderSliverClipRect at Clip::None", |renderer, edge| {
        middle_column(renderer, edge, |extent| clipped::<Rect>(Clip::None, extent))
    }),
    ("RenderSliverClipRect at HardEdge", |renderer, edge| {
        middle_column(renderer, edge, |extent| {
            clipped::<Rect>(Clip::HardEdge, extent)
        })
    }),
    ("RenderSliverClipRect at AntiAlias", |renderer, edge| {
        middle_column(renderer, edge, |extent| {
            clipped::<Rect>(Clip::AntiAlias, extent)
        })
    }),
    ("RenderSliverClipRRect at HardEdge", |renderer, edge| {
        middle_column(renderer, edge, |extent| {
            clipped::<RRect>(Clip::HardEdge, extent)
        })
    }),
    ("RenderSliverClipRRect at AntiAlias", |renderer, edge| {
        middle_column(renderer, edge, |extent| {
            clipped::<RRect>(Clip::AntiAlias, extent)
        })
    }),
    ("RenderDecoratedSliver", |renderer, edge| {
        middle_column(renderer, edge, decorated)
    }),
];

/// Whether `actual` is `expected` within `TOLERANCE` on every channel.
fn near(actual: [u8; 4], expected: [u8; 4]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= TOLERANCE)
}

/// Every row of every case at `edge` that is not red, as a line of a failure message.
fn seams(edge: Edge) -> Vec<String> {
    // No skip without an adapter: a readback that passes without one proves nothing.
    let renderer =
        pollster::block_on(HeadlessRenderer::try_new()).expect("a GPU adapter for readback");
    assert_eq!(
        RenderSliverClipRect::new().clip_behavior(),
        Clip::HardEdge,
        "the rectangle's default"
    );
    assert_eq!(
        RenderSliverClipRRect::new().clip_behavior(),
        Clip::AntiAlias,
        "the rounded clip's default"
    );
    let mut seams = Vec::new();
    for (case, column) in CASES {
        for (row, pixel) in column(&renderer, edge).iter().enumerate() {
            if !near(*pixel, RED) {
                seams.push(format!("{case}: row {row} reads {pixel:?}"));
            }
        }
    }
    seams
}

/// Two clipped slivers that meet at 8.0, scrolled by a whole pixel, cover every row: the rows on
/// either side of the edge are red, for both shapes at a hard and an anti-aliased edge, for the
/// boxes alone and for two decorated slivers.
fn adjacent_clipped_slivers_leave_no_seam_at_a_whole_pixel_offset() {
    let seams = seams(WHOLE);
    assert!(
        seams.is_empty(),
        "a seam between the slivers:\n{}",
        seams.join("\n")
    );
}

/// Two clipped slivers that meet at 7.75 cover every row between them: the row the edge
/// crosses is red, as are the rows on either side, for both shapes at a hard and an
/// anti-aliased edge, for the boxes alone and for two decorated slivers.
///
/// The row fails until the engine snaps content and clip edges (ADR-0098 §6; the entry
/// "Adjacent slivers at a fractional scroll offset leave a seam" in `docs/gaps.md`): on
/// lavapipe the edge row reads a blend of red and the backdrop in every case, the control's
/// included.
fn adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset() {
    let seams = seams(FRACTIONAL);
    assert!(
        seams.is_empty(),
        "a seam between the slivers:\n{}",
        seams.join("\n")
    );
}

/// The GPU readback of two adjacent clipped slivers at a whole-pixel scroll offset, on the
/// available GPU adapter.
#[test]
#[ignore = "needs a GPU adapter"]
fn sliver_clip_readbacks() {
    crate::run_rows(
        "sliver_clip_readbacks",
        &[(
            "adjacent_clipped_slivers_leave_no_seam_at_a_whole_pixel_offset",
            adjacent_clipped_slivers_leave_no_seam_at_a_whole_pixel_offset,
        )],
    );
}

/// The GPU readback of two adjacent clipped slivers at a fractional scroll offset, on the
/// available GPU adapter.
#[test]
#[ignore = "needs a GPU adapter, and fails until the engine snaps edges (ADR-0098 §6, docs/gaps.md), so CI's readback filter leaves it out"]
fn sliver_clip_seam_readbacks() {
    crate::run_rows(
        "sliver_clip_seam_readbacks",
        &[(
            "adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset",
            adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset,
        )],
    );
}
