//! A retained [`SceneVersion`] drawn by the engine's own walk (ADR-0304 §9),
//! read back through the retained target.
//!
//! Each test drives [`RetainedCapture`](crate::tests::retained_capture::RetainedCapture),
//! the windowed renderer's `FrameProtocol` and `record_frame_content`, with
//! the damage the scene owner published for the patch. The oracle is the
//! same frame drawn from the version's flattened tree, which is how the
//! engine drew a version before it walked one.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Rect};
use flui_layer::{
    BoundaryContent, Chunk, DamageRegion, Placement, Scene, SceneNodeId, SceneOp, SceneOwner,
    SceneVersion, SceneWriter, SurfaceKey,
};
use flui_painting::styling::Color;
use flui_painting::{Canvas, paint::Paint};

use crate::frame::damage::FramePlan;
use crate::frame::region_cost::RegionShape;
use crate::record::cache::admission::DRAWS_TO_ADMIT;
use crate::tests::retained_capture::RetainedCapture;

mod backdrops;
mod recordings;
mod scrolled_lists;
mod wheel_offscreens;
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
mod window_renderer;
mod work_counts;

const SIDE: u32 = 128;
const SURFACE: SurfaceKey = SurfaceKey::new((SIDE, SIDE), flui_foundation::SurfaceGeneration::ZERO);

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];

/// Four boundaries in a row, each a 16×16 square at `x = 8 + 28·i`,
/// `y = 8`, painted by its own chunk.
struct Row {
    owner: SceneOwner,
    boxes: [SceneNodeId; 4],
}

impl Row {
    fn new(colors: [Color; 4]) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let boxes: [SceneNodeId; 4] = std::array::from_fn(|_| writer.mint_node());
        let mut content = BoundaryContent::builder();
        for &node in &boxes {
            content.slot(node);
        }
        for (index, color) in colors.into_iter().enumerate() {
            publish(&mut writer, boxes[index], index, color);
        }
        for (index, &node) in boxes.iter().enumerate() {
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(8.0 + 28.0 * index as f64, 8.0))
                    .expect("a finite offset"),
            });
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the row applies");
        Self { owner, boxes }
    }

    /// Recolours box `index` and answers the damage of the patch.
    fn recolor(&mut self, index: usize, color: Color) -> DamageRegion {
        let mut writer = self.owner.writer();
        publish(&mut writer, self.boxes[index], index, color);
        self.owner.apply(SURFACE).expect("a recolour applies");
        self.owner.patch_damage()
    }

    /// Moves box `index` to `x` and answers the damage of the patch.
    fn place(&mut self, index: usize, x: f64) -> DamageRegion {
        let mut writer = self.owner.writer();
        writer.push(SceneOp::Place {
            node: self.boxes[index],
            placement: Placement::try_new(Offset::new(x, 8.0)).expect("a finite offset"),
        });
        self.owner.apply(SURFACE).expect("a move applies");
        self.owner.patch_damage()
    }

    fn version(&self) -> SceneVersion {
        self.owner.current().clone()
    }
}

/// Queues `node`'s content, box `index`'s square of `color`.
fn publish(writer: &mut SceneWriter<'_>, node: SceneNodeId, index: usize, color: Color) {
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), &Paint::fill(color));
    publish_drawn(writer, node, index, canvas.finish());
}

/// Queues `node`'s content, `drawn` in box `index`.
fn publish_drawn(
    writer: &mut SceneWriter<'_>,
    node: SceneNodeId,
    index: usize,
    drawn: flui_painting::DisplayList,
) {
    let version = writer.next_content_version().expect("a content version");
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(index + 2),
        0,
        version,
        drawn,
    )));
    writer.push(SceneOp::Publish {
        node,
        content: Arc::new(content.finish()),
    });
}

fn apply(capture: &mut RetainedCapture, region: DamageRegion) {
    capture.apply_damage(region);
}

fn px(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIDE + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

/// The centre of box `index`.
fn centre(index: u32) -> (u32, u32) {
    (16 + 28 * index, 16)
}

/// Draws `version` with `damage` into each capture: one walks the version,
/// the other draws its flattened tree. Answers the plan the walk ran.
fn both(
    walked: &mut RetainedCapture,
    flattened: &mut RetainedCapture,
    version: &SceneVersion,
    damage: DamageRegion,
) -> Option<FramePlan> {
    apply(walked, damage);
    walked
        .render_scene(&Scene::from_version(version.clone()))
        .expect("the walked frame renders");
    apply(flattened, damage);
    flattened
        .render_scene(&Scene::new(version.flatten()))
        .expect("the flattened frame renders");
    assert_eq!(walked.last_plan(), flattened.last_plan());
    walked.last_plan()
}

/// A partial frame of a version redraws what the patch damaged and leaves
/// the rest of the retained target alone, pixel for pixel as the flattened
/// tree draws it. A sentinel painted outside the damage stands for the
/// previous frame and survives; the recoloured box reads its new colour.
#[test]
fn a_partial_frame_of_a_version_draws_as_its_flattened_tree() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut walked = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut flattened = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut row = Row::new([Color::RED, Color::RED, Color::RED, Color::RED]);
    let version = row.version();
    let full = DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    both(&mut walked, &mut flattened, &version, full);
    // A one-pixel damage moves both onto the retained target.
    let warm = DamageRegion::Region(flui_layer::Region::new(
        flui_layer::DamageRect::try_covering(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), SURFACE.size)
            .expect("a finite rect")
            .expect("a rect on the surface"),
    ));
    both(&mut walked, &mut flattened, &version, warm);
    let sentinel = (100, 100, 8, 8);
    walked.paint_retained(sentinel, GREEN);
    flattened.paint_retained(sentinel, GREEN);

    let damage = row.recolor(2, Color::BLUE);
    assert!(matches!(damage, DamageRegion::Region(_)), "{damage:?}");
    let plan = both(&mut walked, &mut flattened, &row.version(), damage);
    assert!(
        matches!(plan, Some(FramePlan::RetainedPartial(_))),
        "{plan:?}"
    );

    assert_eq!(
        differing(&walked, &flattened),
        0,
        "pixels the walk drew unlike the flattened tree"
    );
    let pixels = walked.read_rgba().expect("readback");
    let (x, y) = centre(2);
    assert_eq!(px(&pixels, x, y), BLUE, "the recoloured box");
    for index in [0, 1, 3] {
        let (x, y) = centre(index);
        assert_eq!(px(&pixels, x, y), RED, "box {index} stands still");
    }
    assert_eq!(
        px(&pixels, 104, 104),
        GREEN,
        "outside the damage, untouched"
    );
    assert_eq!(px(&pixels, 2, 60), WHITE, "the background");
}

/// A frame that panics once recorded commits nothing, so the next frame
/// redraws the whole version whatever its own damage: the box the panicked
/// frame recoloured reads its colour although the next patch damages only
/// another box.
#[test]
fn a_raster_panic_renders_the_next_frame_in_full() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut row = Row::new([Color::RED, Color::RED, Color::RED, Color::RED]);
    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the first frame renders");
    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the warm-up renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));

    let damage = row.recolor(1, Color::BLUE);
    apply(&mut capture, damage);
    capture.panic_after_next_record();
    let scene = Scene::from_version(row.version());
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: the test holds the raster frame's own panic"
    )]
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        capture.render_scene(&scene)
    }));
    assert!(unwound.is_err(), "the injected panic unwinds the frame");

    // Box 3 alone is damaged now; box 1's colour was never shown.
    let damage = row.recolor(3, Color::BLUE);
    apply(&mut capture, damage);
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the frame after the panic renders");
    let plan = capture.last_plan();
    assert!(
        matches!(plan, Some(FramePlan::Direct | FramePlan::RetainedFull)),
        "a full frame, whatever its damage: {plan:?}"
    );
    let pixels = capture.read_rgba().expect("readback");
    for (index, colour) in [(0, RED), (1, BLUE), (2, RED), (3, BLUE)] {
        let (x, y) = centre(index);
        assert_eq!(px(&pixels, x, y), colour, "box {index}");
    }
}

/// How many pixels of the two captures differ.
fn differing(walked: &RetainedCapture, flattened: &RetainedCapture) -> usize {
    let pixels = walked.read_rgba().expect("readback");
    let oracle = flattened.read_rgba().expect("readback");
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(oracle.as_chunks::<4>().0)
        .filter(|(walked, flat)| walked != flat)
        .count()
}

/// A damage that ends inside a pixel redraws that whole pixel, so a
/// boundary that reaches only the part of it the damage leaves out still
/// draws its share there, as the flattened tree does.
#[test]
fn a_boundary_in_the_last_partly_damaged_pixel_draws_its_share() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut walked = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut flattened = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut row = Row::new([Color::RED, Color::RED, Color::RED, Color::RED]);
    // Box 1 starts 0.3 into pixel 35, so its fitted edge takes pixel 35 whole (ADR-0425 §1).
    let _ = row.place(1, 35.3);
    let version = row.version();
    let full = DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    both(&mut walked, &mut flattened, &version, full);
    for capture in [&mut walked, &mut flattened] {
        capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        capture
            .render_scene(&Scene::new(version.flatten()))
            .expect("the warm-up renders");
    }

    // The damage ends at 35.2, short of box 1, and its scissor takes pixel
    // 35 whole.
    let damage = Rect::from_ltrb(20.0, 10.0, 35.2, 20.0);
    walked.mark_dirty(damage);
    walked
        .render_scene(&Scene::from_version(version.clone()))
        .expect("the walked frame renders");
    flattened.mark_dirty(damage);
    flattened
        .render_scene(&Scene::new(version.flatten()))
        .expect("the flattened frame renders");
    assert!(
        matches!(walked.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "{:?}",
        walked.last_plan()
    );
    let pixels = walked.read_rgba().expect("readback");
    assert_ne!(px(&pixels, 35, 16), WHITE, "box 1's share of pixel 35");
    assert_eq!(
        differing(&walked, &flattened),
        0,
        "pixels the walk drew unlike the flattened tree"
    );
}

/// The root's content: a hard clip of `clip` over one chunk that darkens by
/// `color` over a square larger than the clip.
fn clipped_darken(writer: &mut SceneWriter<'_>, clip: Rect<f64>, color: Color) {
    let version = writer.next_content_version().expect("a content version");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        clip.expand(10.0),
        &Paint::fill(color).with_blend_mode(flui_painting::paint::BlendMode::Darken),
    );
    let mut content = BoundaryContent::builder();
    content.push_effect(
        flui_layer::Effect::from(flui_layer::ClipRectLayer::hard_edge(clip)),
        RenderId::new(2),
        0,
    );
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(3),
        0,
        version,
        canvas.finish(),
    )));
    content.pop_effect();
    let root = writer.current().root();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
}

/// A destination-reading chunk larger than the clip over it damages the
/// clip, and the frame that redraws it draws as the flattened tree does:
/// what the chunk reads and writes outside the clip is cut away, so it does
/// not straddle the damage, and the next frame stays partial.
#[test]
fn a_clipped_destination_reading_chunk_redraws_inside_its_clip() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut walked = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut flattened = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let clip = Rect::from_xywh(40.0, 40.0, 24.0, 24.0);
    let mut owner = SceneOwner::new();
    clipped_darken(&mut owner.writer(), clip, Color::rgba(0, 128, 255, 255));
    owner.apply(SURFACE).expect("the scene applies");
    let version = owner.current().clone();
    both(
        &mut walked,
        &mut flattened,
        &version,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    let warm = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
    for capture in [&mut walked, &mut flattened] {
        capture.mark_dirty(warm);
        capture
            .render_scene(&Scene::new(version.flatten()))
            .expect("the warm-up renders");
    }

    clipped_darken(&mut owner.writer(), clip, Color::rgba(255, 0, 128, 255));
    owner.apply(SURFACE).expect("a recolour applies");
    let damage = owner.patch_damage();
    let DamageRegion::Region(region) = damage else {
        panic!("a recolour damages a region: {damage:?}");
    };
    let damaged = region.bounds().to_rect();
    assert!(
        damaged.contains_rect(&clip) && !damaged.contains_rect(&clip.expand(10.0)),
        "the damage is the clip, short of the chunk: {damaged:?}"
    );
    let plan = both(&mut walked, &mut flattened, owner.current(), damage);
    assert!(
        matches!(plan, Some(FramePlan::RetainedPartial(_))),
        "{plan:?}"
    );
    assert_eq!(
        differing(&walked, &flattened),
        0,
        "pixels the walk drew unlike the flattened tree"
    );
    // The frame was correct, so nothing forces the next one to repaint in
    // full.
    walked.mark_dirty(warm);
    walked
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the next frame renders");
    assert!(
        matches!(walked.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "a correct frame forced a full repaint: {:?}",
        walked.last_plan()
    );
}

/// Two boxes in opposite corners and one between them, under a translucent
/// chunk of the root that covers the whole surface.
struct Corners {
    owner: SceneOwner,
    /// The top-left box, the box between, and the bottom-right box.
    boxes: [SceneNodeId; 3],
}

impl Corners {
    /// Where each box sits: two corners, and between them a box neither
    /// corner's damage reaches.
    const ORIGINS: [(f64, f64); 3] = [(4.0, 4.0), (56.0, 56.0), (108.0, 108.0)];

    fn new() -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let boxes: [SceneNodeId; 3] = std::array::from_fn(|_| writer.mint_node());
        let mut content = BoundaryContent::builder();
        for &node in &boxes {
            content.slot(node);
        }
        // Over the boxes in paint order, so a pass that draws it twice, or
        // a clear it is not drawn over, shows in every pixel it covers.
        let version = writer.next_content_version().expect("a content version");
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            &Paint::fill(Color::rgba(0, 160, 0, 96)),
        );
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(10),
            0,
            version,
            canvas.finish(),
        )));
        for (index, color) in [Color::RED, Color::BLUE, Color::RED]
            .into_iter()
            .enumerate()
        {
            publish(&mut writer, boxes[index], index, color);
        }
        for (&node, (x, y)) in boxes.iter().zip(Self::ORIGINS) {
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(x, y)).expect("a finite offset"),
            });
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the corners apply");
        Self { owner, boxes }
    }

    /// Recolours both corner boxes in one patch and answers its damage.
    fn recolor_corners(&mut self, color: Color) -> DamageRegion {
        let mut writer = self.owner.writer();
        publish(&mut writer, self.boxes[0], 0, color);
        publish(&mut writer, self.boxes[2], 2, color);
        self.owner.apply(SURFACE).expect("a recolour applies");
        self.owner.patch_damage()
    }

    fn version(&self) -> SceneVersion {
        self.owner.current().clone()
    }
}

/// A region of two rects in opposite corners redraws rect by rect, each pass
/// under its own scissor and culled by its own rect, and the frame equals a
/// full frame of the same version pixel for pixel. The translucent chunk
/// between the rects, which meets both, blends there once, and no pixel
/// outside the rects is written: one scissor around both rects with the
/// walk culled per rect would clear the box between them without redrawing
/// it and blend the translucent chunk twice.
#[test]
fn region_frames_match_a_full_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    partial.pin_region_shape(Some(RegionShape::Rects));
    let mut corners = Corners::new();
    apply(
        &mut partial,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    partial
        .render_scene(&Scene::from_version(corners.version()))
        .expect("the first frame renders");
    // A one-pixel damage moves the capture onto the retained target.
    partial.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    partial
        .render_scene(&Scene::from_version(corners.version()))
        .expect("the warm-up renders");
    assert_eq!(partial.last_plan(), Some(FramePlan::RetainedFull));
    let before = partial.read_rgba().expect("readback");

    let damage = corners.recolor_corners(Color::BLUE);
    let DamageRegion::Region(region) = damage else {
        panic!("a recolour damages a region: {damage:?}");
    };
    assert_eq!(region.rects().len(), 2, "one rect per corner: {region:?}");
    apply(&mut partial, damage);
    partial
        .render_scene(&Scene::from_version(corners.version()))
        .expect("the region frame renders");
    assert_eq!(
        partial.last_plan(),
        Some(FramePlan::RetainedPartial(region)),
        "two distant rects redraw rect by rect"
    );
    assert_eq!(partial.counters().region_passes, 2, "one pass per rect");

    let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut full,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    full.render_scene(&Scene::from_version(corners.version()))
        .expect("the full frame renders");
    assert_eq!(
        full.counters().region_passes,
        0,
        "a full frame has no region pass"
    );
    assert_eq!(
        differing(&partial, &full),
        0,
        "pixels the region frame drew unlike the full frame"
    );

    let after = partial.read_rgba().expect("readback");
    let inside = |x: u32, y: u32| {
        region
            .rects()
            .iter()
            .any(|r| (r.left()..r.right()).contains(&x) && (r.top()..r.bottom()).contains(&y))
    };
    let written_outside = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| !inside(x, y) && px(&before, x, y) != px(&after, x, y))
        .count();
    assert_eq!(written_outside, 0, "pixels outside the region changed");
    // The samples the assertions above stand on: the box between the rects
    // and a corner box both read through the translucent chunk.
    let (between, corner) = (px(&after, 64, 64), px(&after, 12, 12));
    assert!(
        between[2] > between[1] && between[1] > 0,
        "the box between, blue under green: {between:?}"
    );
    assert!(
        corner[2] > 0 && corner[0] == 0,
        "the recoloured corner, blue under green: {corner:?}"
    );
}

/// A region of two distant boxes redrawn under their bounding box (ADR-0304 §9)
/// covers the gap between them: the closure then reaches the filter in the gap, and the
/// frame still draws as a full one, and outside its one pass the bytes are
/// the last frame's.
#[test]
fn a_region_redrawn_under_its_bounding_box_matches_a_full_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    partial.pin_region_shape(Some(RegionShape::Bounds));
    let mut owner = SceneOwner::new();
    let boxes: [SceneNodeId; 2] = {
        let mut writer = owner.writer();
        let boxes = std::array::from_fn(|_| writer.mint_node());
        gap_reader(&mut writer, boxes, Color::RED, true);
        boxes
    };
    owner.apply(SURFACE).expect("the scene applies");
    apply(
        &mut partial,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    partial
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the first frame renders");
    partial.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    partial
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the warm-up renders");
    let before = partial.read_rgba().expect("readback");

    gap_reader(&mut owner.writer(), boxes, Color::WHITE, false);
    owner.apply(SURFACE).expect("a recolour applies");
    let damage = owner.patch_damage();
    let DamageRegion::Region(region) = damage else {
        panic!("a recolour damages a region: {damage:?}");
    };
    assert_eq!(region.rects().len(), 2, "one rect per box: {region:?}");
    apply(&mut partial, damage);
    partial
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the region frame renders");
    let Some(FramePlan::RetainedPartial(planned)) = partial.last_plan() else {
        panic!("a region frame: {:?}", partial.last_plan());
    };
    let [planned] = planned.rects() else {
        panic!("one pass under the box: {planned:?}");
    };
    let planned = *planned;
    let bounds = region.bounds();
    assert!(
        planned.left() <= bounds.left() && planned.right() >= bounds.right(),
        "the pass covers the gap between the boxes: {planned:?}"
    );
    assert!(
        planned.bottom() > bounds.bottom(),
        "the closure over the box reaches the filter below it: {planned:?}"
    );
    assert_eq!(partial.counters().region_passes, 1, "one pass");
    let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut full,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    full.render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the full frame renders");
    let (pixels, oracle) = (
        partial.read_rgba().expect("readback"),
        full.read_rgba().expect("readback"),
    );
    let stale = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            px(&pixels, x, y)
                .iter()
                .zip(px(&oracle, x, y))
                .any(|(&a, b)| a.abs_diff(b) > 2)
        })
        .count();
    assert_eq!(
        stale, 0,
        "pixels the region frame drew unlike the full frame"
    );
    // Outside the one pass the frame redrew, the bytes are the warm-up's.
    let inside = |x: u32, y: u32| {
        (planned.left()..planned.right()).contains(&x)
            && (planned.top()..planned.bottom()).contains(&y)
    };
    let written_outside = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| !inside(x, y) && px(&before, x, y) != px(&pixels, x, y))
        .count();
    assert_eq!(written_outside, 0, "pixels outside the pass changed");
}

#[test]
fn retained_capture_reports_mid_frame_pipeline_builds_and_glyph_occupancy() {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::Offset;
    use flui_painting::{
        FontCollection, TextContext, TextPainter,
        paint::{FragmentProgram, Shader},
        typography::{TextSpan, TextStyle},
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let program = FragmentProgram::try_new(
        "protocol_build_count_probe",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv.x, 0.5, 0.25, 1.0);
        }",
        0,
    )
    .expect("valid fragment program");

    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(
            TextSpan::new("FrameProtocol").with_style(
                TextStyle::new()
                    .with_font_size(16.0)
                    .with_color(Color::BLACK),
            ),
        )
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, 120.0)
        .expect("layout text");

    let build_scene = |x: f64| {
        let mut owner = SceneOwner::new();
        {
            let mut writer = owner.writer();
            let root = writer.current().root();
            let version = writer.next_content_version().expect("content version");
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(x, 4.0, 24.0, 24.0),
                &Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader())),
            );
            text.paint(&mut canvas, Offset::new(4.0, 32.0));
            let mut content = BoundaryContent::builder();
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(11),
                0,
                version,
                canvas.finish(),
            )));
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(content.finish()),
            });
        }
        owner.apply(SURFACE).expect("scene applies");
        Scene::from_version(owner.current().clone())
    };

    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    capture
        .render_scene(&build_scene(4.0))
        .expect("cold frame renders");
    let first = capture.counters();
    assert!(
        first.pipeline_builds >= 1,
        "FrameProtocol must record mid-frame FragmentProgram compilation: {first:?}"
    );
    assert!(
        first.glyph_atlas_occupancy_permille > 0,
        "FrameProtocol must report glyph atlas occupancy on RetainedCapture: {first:?}"
    );

    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::DamageOff),
    );
    capture
        .render_scene(&build_scene(12.0))
        .expect("warm frame renders");
    let second = capture.counters();
    assert_eq!(
        second.pipeline_builds, 0,
        "warmed FragmentProgram compiles zero pipelines on the second frame: {second:?}"
    );
}
/// One chunk owned by `owner`, at `writer`'s next content version, painted by
/// `paint`.
fn chunk_of(writer: &mut SceneWriter<'_>, owner: usize, paint: fn(&mut Canvas)) -> Arc<Chunk> {
    let mut canvas = Canvas::new();
    paint(&mut canvas);
    Arc::new(Chunk::new(
        RenderId::new(owner),
        0,
        writer.next_content_version().expect("a content version"),
        canvas.finish(),
    ))
}

/// Publishes a root of `chunks`, the ones from `clipped` on under a rounded
/// clip of `radius` when there is one, and answers the version.
fn publish_root(
    owner: &mut SceneOwner,
    chunks: &[Arc<Chunk>],
    clipped: Option<(usize, f64)>,
) -> SceneVersion {
    use flui_foundation::geometry::{RRect, Radius};
    use flui_layer::{ClipRRectLayer, Effect};
    use flui_painting::paint::Clip;

    let mut writer = owner.writer();
    let mut content = BoundaryContent::builder();
    for (index, chunk) in chunks.iter().enumerate() {
        if let Some((_, radius)) = clipped.filter(|&(from, _)| from == index) {
            content.push_effect(
                Effect::from(ClipRRectLayer::new(
                    RRect::from_rect_and_radius(
                        Rect::from_xywh(2.0, 2.0, 120.0, 120.0),
                        Radius::circular(radius),
                    ),
                    Clip::AntiAlias,
                )),
                RenderId::new(40),
                0,
            );
        }
        content.chunk(Arc::clone(chunk));
    }
    if clipped.is_some() {
        content.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
    owner.apply(SURFACE).expect("the root applies");
    owner.current().clone()
}

pub(super) fn paint_text(canvas: &mut Canvas, word: &str, at: Offset<f64>) {
    use flui_painting::typography::{TextSpan, TextStyle};

    let style = TextStyle::new()
        .with_font_size(14.0)
        .with_color(Color::BLACK);
    paint_span(canvas, TextSpan::styled(word.to_owned(), style), at);
}

/// Draws `version` in full, with the cache unread when `reason` is
/// `DamageOff`.
fn full_frame(
    capture: &mut RetainedCapture,
    version: &SceneVersion,
    reason: flui_layer::FullReason,
) -> Drawn {
    apply(capture, DamageRegion::Full(reason));
    capture
        .render_scene(&Scene::from_version(version.clone()))
        .expect("a full frame renders");
    assert!(
        matches!(
            capture.last_plan(),
            Some(FramePlan::Direct | FramePlan::RetainedFull)
        ),
        "{:?}",
        capture.last_plan()
    );
    drawn(capture)
}

/// How many of the pixels of `a` and `b` differ.
fn pixels_differing(a: &[u8], b: &[u8]) -> usize {
    let (a, _) = a.as_chunks::<4>();
    let (b, _) = b.as_chunks::<4>();
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// Two tall boxes of `color` over stripes and, when `root_too`, the root:
/// the stripes, the boxes' slots and between them a backdrop filter that
/// reaches below them, which neither box's damage meets.
fn gap_reader(writer: &mut SceneWriter<'_>, boxes: [SceneNodeId; 2], color: Color, root_too: bool) {
    use flui_layer::{BackdropFilterLayer, Effect};
    use flui_painting::paint::{BlendMode, FilterLength, ImageFilter};

    for (index, (&node, x)) in boxes.iter().zip([0.0, 70.0]).enumerate() {
        let version = writer.next_content_version().expect("a content version");
        let mut canvas = Canvas::new();
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 30.0, 100.0), &Paint::fill(color));
        let mut boxed = BoundaryContent::builder();
        boxed.chunk(Arc::new(Chunk::new(
            RenderId::new(index + 2),
            0,
            version,
            canvas.finish(),
        )));
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(boxed.finish()),
        });
        if root_too {
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(x, 0.0)).expect("a finite offset"),
            });
        }
    }
    if !root_too {
        return;
    }
    let root = writer.current().root();
    let mut content = BoundaryContent::builder();
    let version = writer.next_content_version().expect("a content version");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(Color::GREEN),
    );
    for x in (0..SIDE).step_by(8) {
        canvas.draw_rect(
            Rect::from_xywh(f64::from(x), 0.0, 4.0, f64::from(SIDE)),
            &Paint::fill(Color::BLUE),
        );
    }
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(20),
        0,
        version,
        canvas.finish(),
    )));
    for &node in &boxes {
        content.slot(node);
    }
    content.push_effect(
        Effect::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(3.0)),
            BlendMode::SrcOver,
            Rect::from_ltrb(45.0, 60.0, 55.0, 120.0),
        )),
        RenderId::new(21),
        0,
    );
    content.pop_effect();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
}
fn paint_span(canvas: &mut Canvas, text: flui_painting::typography::TextSpan, at: Offset<f64>) {
    use flui_foundation::TextDirection;
    use flui_painting::TextPainter;

    let mut painter = TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(
            &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
            0.0,
            100.0,
        )
        .expect("the fixture's text lays out");
    painter.paint(canvas, at);
}

/// What one frame did, recorded and drew.
struct Drawn {
    counters: crate::frame::protocol::RasterCounters,
    ir: Vec<u8>,
    pixels: Vec<u8>,
}

fn drawn(capture: &RetainedCapture) -> Drawn {
    Drawn {
        counters: capture.counters(),
        ir: capture
            .last_ir()
            .expect("the capture keeps its IR")
            .to_vec(),
        pixels: capture.read_rgba().expect("readback"),
    }
}
