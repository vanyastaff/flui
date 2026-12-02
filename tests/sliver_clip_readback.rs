//! Pixels at the edge between two adjacent clipped slivers at a fractional scroll offset.
//!
//! A vertical viewport 16 by 16 over a blue backdrop holds two slivers of one red box each, each
//! clipped by a sliver clip, the first 8.25 long and the second long enough to fill the rest.
//! Scrolled by half a pixel, the edge they share lies at 7.75, inside device row 7, with one
//! logical pixel to a device pixel. Every row of the middle column is red where the two clips
//! meet without a seam; a row that blends in the backdrop is the seam of a fraction of a pixel
//! flutter/flutter#129870 records. The two boxes at `Clip::None` are the control: a seam they
//! show too is the edges of their fill, not of the clips.
//!
//! It lives in the facade for the reason `composited_layer_update_readback` does: it needs both
//! the render pipeline and `flui_engine::HeadlessRenderer`.

use flui_engine::HeadlessRenderer;
use flui_foundation::geometry::{RRect, Size};
use flui_objects::{
    RenderColoredBox, RenderDecoratedBox, RenderSliverClip, RenderSliverClipRRect,
    RenderSliverClipRect, RenderSliverToBoxAdapter, RenderViewport, SliverClipGeometry,
};
use flui_painting::paint::Clip;
use flui_painting::styling::{BoxDecoration, Color};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{SceneHost, TreeNode, box_node, sliver_node, tree};
use flui_rendering::view::ScrollPosition;

/// The surface's side, in device pixels; one logical pixel is one device pixel.
const SIDE: u32 = 16;
/// The first sliver's extent: with the scroll offset, its trailing edge lies inside a row.
const FIRST: f64 = 8.25;
/// The scroll offset.
const OFFSET: f64 = 0.5;
/// The colour of both slivers' boxes, `RenderColoredBox::red`.
const RED: [u8; 4] = [255, 0, 0, 255];
/// The backdrop's colour, which a seam lets through.
const BACKDROP: [u8; 4] = [0, 0, 255, 255];
/// How far a channel may stray from the slivers' colour: a seam blends in a part of the
/// backdrop that a rounding of the colour does not reach.
const TOLERANCE: u8 = 2;

/// A sliver clip of shape `S` at `clip`, around a red box `extent` long.
fn clipped<S: SliverClipGeometry>(clip: Clip, extent: f64) -> TreeNode {
    let mut sliver = RenderSliverClip::<S>::default();
    let _ = sliver.set_clip_behavior(clip);
    sliver_node(sliver).child(
        sliver_node(RenderSliverToBoxAdapter::new())
            .child(box_node(RenderColoredBox::red(f64::from(SIDE), extent))),
    )
}

/// The middle column's pixels, top to bottom, of the backdrop under a viewport scrolled by
/// [`OFFSET`] around two adjacent slivers each clipped by a clip of shape `S` at `clip`.
fn middle_column<S: SliverClipGeometry>(renderer: &HeadlessRenderer, clip: Clip) -> Vec<[u8; 4]> {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let backdrop = Color::rgba(BACKDROP[0], BACKDROP[1], BACKDROP[2], BACKDROP[3]);
    let (root, _registry) = tree::mount(
        &mut owner,
        box_node(RenderDecoratedBox::new(BoxDecoration::with_color(backdrop))).child(
            box_node(RenderViewport::with_offset(
                AxisDirection::TopToBottom,
                AxisDirection::LeftToRight,
                ScrollPosition::fixed(OFFSET),
            ))
            .child(clipped::<S>(clip, FIRST))
            .child(clipped::<S>(clip, 2.0 * f64::from(SIDE))),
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

/// A case's read of the middle column on a renderer.
type ReadColumn = fn(&HeadlessRenderer) -> Vec<[u8; 4]>;

/// Whether `actual` is `expected` within `TOLERANCE` on every channel.
fn near(actual: [u8; 4], expected: [u8; 4]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= TOLERANCE)
}

/// Two clipped slivers that meet at 7.75 cover every row between them: the row the edge
/// crosses is red, as are the rows on either side, for a rectangle clip at its default hard
/// edge, anti-aliased and at `Clip::None` (the boxes alone), and for a rounded clip with square
/// corners at its default anti-aliasing.
///
/// The row fails until the engine snaps content and clip edges (ADR-0098 §6; the entry
/// "Adjacent slivers at a fractional scroll offset leave a seam" in `docs/gaps.md`): on
/// lavapipe the edge row reads a blend of red and the backdrop in every case.
fn adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset() {
    // No skip without an adapter: a readback that passes without one proves nothing.
    let renderer = pollster::block_on(HeadlessRenderer::new()).expect("a GPU adapter for readback");
    let cases: [(&str, ReadColumn); 4] = [
        ("RenderSliverClipRect at Clip::None", |renderer| {
            middle_column::<flui_foundation::geometry::Rect>(renderer, Clip::None)
        }),
        ("RenderSliverClipRect at HardEdge", |renderer| {
            middle_column::<flui_foundation::geometry::Rect>(renderer, Clip::HardEdge)
        }),
        ("RenderSliverClipRect at AntiAlias", |renderer| {
            middle_column::<flui_foundation::geometry::Rect>(renderer, Clip::AntiAlias)
        }),
        ("RenderSliverClipRRect at AntiAlias", |renderer| {
            middle_column::<RRect>(renderer, Clip::AntiAlias)
        }),
    ];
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
    for (case, column) in cases {
        let column = column(&renderer);
        for (row, pixel) in column.iter().enumerate() {
            if !near(*pixel, RED) {
                seams.push(format!("{case}: row {row} reads {pixel:?}"));
            }
        }
    }
    assert!(
        seams.is_empty(),
        "a seam between the clipped slivers:\n{}",
        seams.join("\n")
    );
}

/// The GPU readback of two adjacent clipped slivers at a fractional scroll offset, on the
/// available GPU adapter.
#[test]
#[ignore = "needs a GPU adapter, and fails until the engine snaps edges (ADR-0098 §6, docs/gaps.md), so CI's readback filter leaves it out"]
fn sliver_clip_readbacks() {
    crate::run_rows(
        "sliver_clip_readbacks",
        &[(
            "adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset",
            adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset,
        )],
    );
}
