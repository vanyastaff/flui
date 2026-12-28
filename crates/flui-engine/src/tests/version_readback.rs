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

const SIDE: u32 = 128;
const SURFACE: SurfaceKey = SurfaceKey {
    size: (SIDE, SIDE),
    generation: flui_foundation::SurfaceGeneration::ZERO,
};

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
    let version = writer.next_content_version().expect("a content version");
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), &Paint::fill(color));
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(index + 2),
        0,
        version,
        canvas.finish(),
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

/// A version's region of two distant boxes is redrawn box by box, and a
/// filter in the gap between them, which neither box's damage meets and
/// whose backdrop did not change, is left as the last frame drew it: the
/// frame draws as a full one, and its two passes redraw only the boxes. The
/// region's bounding box would redraw the gap, cutting the filter there.
#[test]
fn a_backdrop_effect_in_the_gap_between_a_regions_rects_is_left_alone() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    partial.pin_region_shape(Some(RegionShape::Rects));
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
    let retained = partial.read_retained_rgba().expect("readback");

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
    assert_eq!(
        partial.last_plan(),
        Some(FramePlan::RetainedPartial(region)),
        "the closure adds nothing, and the region is redrawn rect by rect"
    );
    assert_eq!(partial.counters().region_passes, 2, "one pass per box");
    // The filter's gap, and every other pixel outside the boxes' rects,
    // holds the bytes the frame started from.
    let now = partial.read_retained_rgba().expect("readback");
    let inside = |x: u32, y: u32| {
        region
            .rects()
            .iter()
            .any(|r| (r.left()..r.right()).contains(&x) && (r.top()..r.bottom()).contains(&y))
    };
    let rewritten = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| !inside(x, y) && px(&retained, x, y) != px(&now, x, y))
        .count();
    assert_eq!(rewritten, 0, "pixels outside the rects were rewritten");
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
}

/// Where `grouped_readers` puts the group's first member.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FirstMember {
    /// An effect of the root.
    InRoot,
    /// The effect of its own child node.
    Alone,
    /// Its own child, under a clip that leaves it nothing to write.
    Clipped,
    /// Its own child, and the second member, in a save layer under a clip
    /// that leaves the first nothing to show.
    ClippedThroughLayer,
}

/// A retained root holding a box (`nodes[0]`), then a backdrop group's two
/// members with a white square painted between them. The first member is an
/// effect of the root or, as `placed` says, of its own child `nodes[1]`,
/// there under a clip that hides it, or with the second member in a save
/// layer whose clip hides the first. Without `root_too` only the box's content is published, in `color`.
fn grouped_readers(
    writer: &mut SceneWriter<'_>,
    nodes: [SceneNodeId; 2],
    color: Color,
    group: &flui_layer::BackdropGroupKey,
    placed: FirstMember,
    root_too: bool,
) {
    use flui_layer::{BackdropFilterLayer, Effect};
    use flui_painting::paint::{BlendMode, FilterLength, ImageFilter};

    let picture = |writer: &mut SceneWriter<'_>, id: usize, paint: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        paint(&mut canvas);
        Arc::new(Chunk::new(
            RenderId::new(id),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        ))
    };
    let mut boxed = BoundaryContent::builder();
    boxed.chunk(picture(writer, 2, &|canvas| {
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 24.0, 24.0), &Paint::fill(color));
    }));
    writer.push(SceneOp::Publish {
        node: nodes[0],
        content: Arc::new(boxed.finish()),
    });
    if !root_too {
        return;
    }
    writer.push(SceneOp::Place {
        node: nodes[0],
        placement: Placement::try_new(Offset::new(100.0, 4.0)).expect("a finite offset"),
    });
    let member = |bounds: Rect<f64>| {
        Effect::from(
            BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(3.0)),
                BlendMode::SrcOver,
                bounds,
            )
            .with_group(Some(group.clone())),
        )
    };
    let first = member(Rect::from_ltrb(8.0, 8.0, 24.0, 24.0));
    let mut content = BoundaryContent::builder();
    content.chunk(picture(writer, 20, &|canvas| {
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
    }));
    content.slot(nodes[0]);
    if placed == FirstMember::ClippedThroughLayer {
        // A save layer under a clip that shows the second member alone: the
        // first draws into the layer, whose composite the clip cuts.
        content.push_effect(
            Effect::from(flui_layer::ClipRectLayer::new(
                Rect::from_ltrb(90.0, 0.0, 128.0, 40.0),
                flui_painting::paint::Clip::AntiAliasWithSaveLayer,
            )),
            RenderId::new(5),
            0,
        );
    }
    if placed == FirstMember::InRoot {
        content.push_effect(first, RenderId::new(21), 0);
        content.pop_effect();
    } else {
        let mut alone = BoundaryContent::builder();
        alone.push_effect(first, RenderId::new(3), 0);
        alone.pop_effect();
        writer.push(SceneOp::Publish {
            node: nodes[1],
            content: Arc::new(alone.finish()),
        });
        writer.push(SceneOp::Place {
            node: nodes[1],
            placement: Placement::try_new(Offset::ZERO).expect("a finite offset"),
        });
        if placed == FirstMember::Clipped {
            // Over none of the member's pixels.
            content.push_effect(
                Effect::from(flui_layer::ClipRectLayer::new(
                    Rect::from_ltrb(60.0, 8.0, 70.0, 24.0),
                    flui_painting::paint::Clip::HardEdge,
                )),
                RenderId::new(4),
                0,
            );
            content.slot(nodes[1]);
            content.pop_effect();
        } else {
            content.slot(nodes[1]);
        }
    }
    // Painted after the group's capture: the second member must not see it.
    content.chunk(picture(writer, 22, &|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(106.0, 10.0, 12.0, 12.0),
            &Paint::fill(Color::WHITE),
        );
    }));
    content.push_effect(
        member(Rect::from_ltrb(104.0, 8.0, 120.0, 24.0)),
        RenderId::new(23),
        0,
    );
    content.pop_effect();
    if placed == FirstMember::ClippedThroughLayer {
        content.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
}

/// A version's backdrop group reads the backdrop as it stood at its first
/// member, in a partial frame as in a full one: damage that meets only the
/// second member still replays the first, which captures, so the second
/// does not blur the square painted between them. Each row puts the first
/// member somewhere the damage does not reach; the last plans one pass per
/// rect, with a second rect far from the group.
#[test]
fn a_backdrop_group_outside_the_damage_still_captures_at_its_first_member() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (case, where the first member is, a second rect far from the group)
    for (case, placed, far_rect) in [
        ("first member in the root", FirstMember::InRoot, false),
        ("first member in its own node", FirstMember::Alone, false),
        ("one pass per rect", FirstMember::Alone, true),
        // It writes nothing, in a full frame as in a partial one.
        ("first member hidden by a clip", FirstMember::Clipped, false),
        (
            "first member hidden by a clip over a save layer",
            FirstMember::ClippedThroughLayer,
            false,
        ),
    ] {
        let group = flui_layer::BackdropGroupKey::new();
        let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        partial.pin_region_shape(Some(RegionShape::Rects));
        let mut owner = SceneOwner::new();
        let nodes: [SceneNodeId; 2] = {
            let mut writer = owner.writer();
            let nodes = std::array::from_fn(|_| writer.mint_node());
            grouped_readers(&mut writer, nodes, Color::RED, &group, placed, true);
            nodes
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

        grouped_readers(
            &mut owner.writer(),
            nodes,
            Color::BLUE,
            &group,
            placed,
            false,
        );
        owner.apply(SURFACE).expect("a recolour applies");
        apply(&mut partial, owner.patch_damage());
        if far_rect {
            // A second rect far from the group.
            partial.mark_dirty(Rect::from_xywh(50.0, 100.0, 10.0, 10.0));
        }
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the partial frame renders");
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the frame is partial: {:?}",
            partial.last_plan()
        );
        if far_rect {
            // The group's members share one rect, the far one has its own.
            assert_eq!(partial.counters().region_passes, 2, "{case}: two passes");
        }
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
        // Hidden, the first member does not capture: the second reads the square.
        assert_eq!(
            px(&oracle, 112, 16)[0] < 200,
            !matches!(
                placed,
                FirstMember::Clipped | FirstMember::ClippedThroughLayer
            ),
            "{case}: precondition: the second member blurs the backdrop as it stood at the capture"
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
            "{case}: pixels the partial frame drew unlike the full frame"
        );
    }
}

/// The layers that `clipped_reader` puts around its content.
#[derive(Clone, Copy, Debug)]
enum LayerClip {
    /// A clip that opens its own layer and cuts that layer's composite.
    SaveLayer,
    /// A hard clip over an opacity layer, which takes the clip to its
    /// composite.
    HardOverOpacity,
    /// A save-layer clip over an image filter's layer: the clip shows what
    /// the filter draws from the input it requires, a little past the clip.
    SaveLayerOverImageFilter,
    /// No clip: a layer that changes nothing, an image filter composing no
    /// filter, which isolates nothing in any frame.
    Unchanging,
}

/// A retained root over stripes, then, under `clip` (x `left`..128), a red
/// box (x 70..`right`) left of the clip (`nodes[0]`), a box at (100, 4) in `color`
/// (`nodes[1]`) and a blur reading the clip's left edge. Without
/// `root_too` only the second box's content is published.
fn clipped_reader(
    writer: &mut SceneWriter<'_>,
    nodes: [SceneNodeId; 2],
    color: Color,
    clip: LayerClip,
    [left, right]: [f64; 2],
    root_too: bool,
) {
    use flui_layer::{BackdropFilterLayer, ClipRectLayer, Effect, ImageFilterLayer, OpacityLayer};
    use flui_painting::paint::{BlendMode, Clip, FilterLength, ImageFilter};

    let picture = |writer: &mut SceneWriter<'_>, id: usize, paint: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        paint(&mut canvas);
        Arc::new(Chunk::new(
            RenderId::new(id),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        ))
    };
    let mut boxed = BoundaryContent::builder();
    boxed.chunk(picture(writer, 2, &|canvas| {
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 24.0, 24.0), &Paint::fill(color));
    }));
    writer.push(SceneOp::Publish {
        node: nodes[1],
        content: Arc::new(boxed.finish()),
    });
    if !root_too {
        return;
    }
    let mut boxed_left = BoundaryContent::builder();
    boxed_left.chunk(picture(writer, 3, &|canvas| {
        canvas.draw_rect(
            Rect::from_ltrb(70.0, 4.0, right, 28.0),
            &Paint::fill(Color::RED),
        );
    }));
    writer.push(SceneOp::Publish {
        node: nodes[0],
        content: Arc::new(boxed_left.finish()),
    });
    for (node, at) in [
        (nodes[0], Offset::ZERO),
        (nodes[1], Offset::new(100.0, 4.0)),
    ] {
        writer.push(SceneOp::Place {
            node,
            placement: Placement::try_new(at).expect("a finite offset"),
        });
    }
    let mut content = BoundaryContent::builder();
    content.chunk(picture(writer, 20, &|canvas| {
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
    }));
    let window = Rect::from_ltrb(left, 0.0, 128.0, 40.0);
    let layers = match clip {
        LayerClip::SaveLayer => vec![Effect::from(ClipRectLayer::new(
            window,
            Clip::AntiAliasWithSaveLayer,
        ))],
        LayerClip::HardOverOpacity => vec![
            Effect::from(ClipRectLayer::new(window, Clip::HardEdge)),
            Effect::from(OpacityLayer::new(0.5)),
        ],
        LayerClip::Unchanging => vec![Effect::from(ImageFilterLayer::new(ImageFilter::Compose(
            Vec::new(),
        )))],
        LayerClip::SaveLayerOverImageFilter => vec![
            Effect::from(ClipRectLayer::new(window, Clip::AntiAliasWithSaveLayer)),
            Effect::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                1.0,
            )))),
        ],
    };
    let depth = layers.len();
    for (index, layer) in layers.into_iter().enumerate() {
        content.push_effect(layer, RenderId::new(4 + index), 0);
    }
    content.slot(nodes[0]);
    content.slot(nodes[1]);
    content.push_effect(
        Effect::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(3.0)),
            BlendMode::SrcOver,
            Rect::from_ltrb(90.0, 8.0, 110.0, 24.0),
        )),
        RenderId::new(23),
        0,
    );
    content.pop_effect();
    for _ in 0..depth {
        content.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
}

/// A backdrop filter inside a layer whose composite a clip cuts reads only
/// what the clip shows. The layer's children draw into it unclipped, but a
/// partial frame skips a node the clip hides, so a filter that read past
/// the clip would blur the hidden box in a full frame and not in a partial
/// one. At a fractional edge the box ends where the clip starts, inside the
/// pixel the clip's edge covers in part, which shows it. A layer that
/// changes nothing isolates no backdrop, in a partial frame as in a full one:
/// its children keep the damage scissor rather than give it to a composite.
#[test]
fn a_backdrop_filter_in_a_clipped_layer_reads_only_inside_the_clip() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (clip, [clip's left edge, the hidden box's right edge])
    for (clip, edges) in [
        (LayerClip::SaveLayer, [90.0, 86.0]),
        (LayerClip::HardOverOpacity, [90.0, 86.0]),
        (LayerClip::SaveLayerOverImageFilter, [90.0, 86.0]),
        (LayerClip::SaveLayer, [89.6, 89.6]),
        (LayerClip::HardOverOpacity, [89.4, 89.4]),
        (LayerClip::Unchanging, [90.0, 86.0]),
    ] {
        let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let nodes: [SceneNodeId; 2] = {
            let mut writer = owner.writer();
            let nodes = std::array::from_fn(|_| writer.mint_node());
            clipped_reader(&mut writer, nodes, Color::WHITE, clip, edges, true);
            nodes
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

        clipped_reader(&mut owner.writer(), nodes, Color::BLUE, clip, edges, false);
        owner.apply(SURFACE).expect("a recolour applies");
        apply(&mut partial, owner.patch_damage());
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the partial frame renders");
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{clip:?} at {edges:?}: the frame is partial: {:?}",
            partial.last_plan()
        );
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
            "{clip:?} at {edges:?}: pixels the partial frame drew unlike the full frame"
        );
    }
}

/// Publishes `holder`, whose own content clips a box ending at `right` with
/// an anti-aliased clip from 89.4, filled with `color`, and slots it in the
/// root at the origin when `root_too`.
fn content_clipped_box(
    writer: &mut SceneWriter<'_>,
    holder: SceneNodeId,
    color: Color,
    right: f64,
    root_too: bool,
) {
    use flui_layer::{ClipRectLayer, Effect};
    use flui_painting::paint::Clip;

    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_ltrb(70.0, 4.0, right, 28.0), &Paint::fill(color));
    let mut content = BoundaryContent::builder();
    content.push_effect(
        Effect::from(ClipRectLayer::new(
            Rect::from_ltrb(89.4, 0.0, 128.0, 40.0),
            Clip::AntiAlias,
        )),
        RenderId::new(1),
        0,
    );
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(2),
        0,
        writer.next_content_version().expect("a content version"),
        canvas.finish(),
    )));
    content.pop_effect();
    writer.push(SceneOp::Publish {
        node: holder,
        content: Arc::new(content.finish()),
    });
    if !root_too {
        return;
    }
    writer.push(SceneOp::Place {
        node: holder,
        placement: Placement::try_new(Offset::ZERO).expect("a finite offset"),
    });
    let mut top = BoundaryContent::builder();
    top.slot(holder);
    let root = writer.current().root();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(top.finish()),
    });
}

/// A box that a clip in its node's own content cuts away but for the pixel
/// the clip's fitted edge at 89 keeps (ADR-0425 §1): a partial frame repaints
/// that pixel as a full frame does.
#[test]
fn a_box_a_content_clip_shows_in_one_pixel_repaints_in_a_partial_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for right in [89.5, 89.9] {
        let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let holder = {
            let mut writer = owner.writer();
            let holder = writer.mint_node();
            content_clipped_box(&mut writer, holder, Color::RED, right, true);
            holder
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

        content_clipped_box(&mut owner.writer(), holder, Color::BLUE, right, false);
        owner.apply(SURFACE).expect("a recolour applies");
        apply(&mut partial, owner.patch_damage());
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the partial frame renders");
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "box to {right}: the frame is partial: {:?}",
            partial.last_plan()
        );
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
        assert_ne!(
            px(&oracle, 89, 16),
            px(&oracle, 120, 16),
            "box to {right}: the clip's edge pixel shows the box"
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
            "box to {right}: pixels the partial frame drew unlike the full frame"
        );
    }
}

/// One full frame of stripes and bars in save layers nested under `clips` (each an
/// x range), under an image filter's blur of `spread` when there is one,
/// with a blur backdrop over `backdrop` after them.
fn clipped_stripes(
    renderer: &crate::headless::HeadlessRenderer,
    clips: &[(f64, f64)],
    spread: Option<f64>,
    backdrop: Option<Rect<f64>>,
) -> Vec<u8> {
    use flui_layer::{BackdropFilterLayer, ClipRectLayer, Effect, ImageFilterLayer};
    use flui_painting::paint::{BlendMode, Clip, FilterLength, ImageFilter};

    let mut owner = SceneOwner::new();
    {
        let mut writer = owner.writer();
        let mut canvas = Canvas::new();
        for x in (60..SIDE).step_by(4) {
            let color = if x % 8 == 0 {
                Color::BLUE
            } else {
                Color::GREEN
            };
            canvas.draw_rect(
                Rect::from_xywh(f64::from(x), 0.0, 4.0, 40.0),
                &Paint::fill(color),
            );
        }
        // Black bars across, one over row 16, so a column also blurs along
        // its length.
        for y in [7.0, 15.0, 23.0, 31.0] {
            canvas.draw_rect(
                Rect::from_xywh(60.0, y, f64::from(SIDE) - 60.0, 2.0),
                &Paint::fill(Color::BLACK),
            );
        }
        let stripes = Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        ));
        let mut content = BoundaryContent::builder();
        for (index, &(left, right)) in clips.iter().enumerate() {
            content.push_effect(
                Effect::from(ClipRectLayer::new(
                    Rect::from_ltrb(left, 0.0, right, 40.0),
                    Clip::AntiAliasWithSaveLayer,
                )),
                RenderId::new(10 + index),
                0,
            );
        }
        if let Some(sigma) = spread {
            content.push_effect(
                Effect::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                    sigma,
                )))),
                RenderId::new(4),
                0,
            );
        }
        content.chunk(stripes);
        if let Some(bounds) = backdrop {
            content.push_effect(
                Effect::from(BackdropFilterLayer::new(
                    ImageFilter::blur(FilterLength::new(3.0)),
                    BlendMode::SrcOver,
                    bounds,
                )),
                RenderId::new(5),
                0,
            );
            content.pop_effect();
        }
        if spread.is_some() {
            content.pop_effect();
        }
        for _ in clips {
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner.apply(SURFACE).expect("the scene applies");
    let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut full,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    full.render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the frame renders");
    full.read_rgba().expect("readback")
}

/// Whether any pixel of row 16 between `columns` differs in the two frames.
fn row_differs(a: &[u8], b: &[u8], columns: std::ops::Range<u32>) -> bool {
    columns.into_iter().any(|x| {
        px(a, x, 16)
            .iter()
            .zip(px(b, x, 16))
            .any(|(&a, b)| a.abs_diff(b) > 2)
    })
}

/// A backdrop filter under an image filter's layer draws what the image
/// filter spreads into a clip over that layer, though the filter's own
/// output lies past the clip: the clip bounds the filter by the input the
/// image filter requires to draw what the clip shows, not by the clip.
#[test]
fn a_backdrop_filter_under_an_image_filter_draws_what_the_filter_spreads_into_the_clip() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Wholly left of the clip, inside what the blur draws it from.
    let backdrop = Rect::from_ltrb(84.0, 8.0, 90.0, 24.0);
    let with = clipped_stripes(&renderer, &[(90.0, 128.0)], Some(2.0), Some(backdrop));
    let without = clipped_stripes(&renderer, &[(90.0, 128.0)], Some(2.0), None);
    assert!(
        row_differs(&with, &without, 90..96),
        "the image filter spreads the backdrop filter's output into the clip"
    );
}

/// A backdrop filter in a clipped layer filters the pixel a clip's fitted
/// edge keeps (ADR-0425 §1), as it does the pixels the clip covers, and the
/// pixel two nested clips' fitted edges keep where their exact intersection
/// is a tenth of a pixel wide.
#[test]
fn a_backdrop_filter_filters_the_pixel_a_clip_edge_shows_in_part() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let backdrop = Some(Rect::from_ltrb(80.0, 8.0, 110.0, 24.0));
    // (case, the nested clips, the pixel their fitted edges keep)
    for (case, clips, edge) in [
        ("one clip", &[(90.4, 128.0)][..], 90),
        (
            "two clips sharing a pixel",
            &[(89.45, 128.0), (0.0, 89.55)][..],
            89,
        ),
    ] {
        let with = clipped_stripes(&renderer, clips, None, backdrop);
        let without = clipped_stripes(&renderer, clips, None, None);
        assert_ne!(
            px(&without, edge, 16),
            px(&without, 0, 16),
            "{case}: precondition: the clips show the pixel their fitted edges keep"
        );
        if clips.len() == 1 {
            assert!(
                row_differs(&with, &without, edge + 1..edge + 2),
                "{case}: precondition: the filter blurs the stripes the clip covers"
            );
        }
        assert!(
            row_differs(&with, &without, edge..edge + 1),
            "{case}: the filter blurs the pixel the clip's fitted edge keeps: {:?} {:?}",
            px(&with, edge, 16),
            px(&without, edge, 16)
        );
    }
}

/// A frame counts what its walk and recording did (ADR-0304 §9): a full
/// frame whose surface holds every box enters every boundary and records
/// every chunk, asking the cull once for each, a partial frame over one box
/// enters the root and that box, asks the
/// cull about the root's four slots and the box's chunk, and records that
/// chunk alone in one pass, and a frame with nothing to draw counts nothing.
#[test]
fn a_frame_counts_the_chunks_it_records() {
    use crate::frame::protocol::RasterCounters;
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
    let counters = capture.counters();
    assert_eq!(
        counters
            .memory
            .holder(flui_foundation::MemoryHolderKind::Recordings),
        0,
        "a full frame keeps no chunk it drew once"
    );
    let mut expected_full = RasterCounters::default();
    expected_full.nodes_entered = 5;
    // A full frame is culled by the surface: each of the four boxes' slots
    // and each of their chunks is tested once, and every one lands on it.
    expected_full.cull_tests = 8;
    expected_full.chunks_recorded = 4;
    expected_full.memory = counters.memory;
    expected_full.pipeline_builds = counters.pipeline_builds;
    expected_full.glyph_atlas_occupancy_permille = counters.glyph_atlas_occupancy_permille;
    expected_full.texture_atlas_occupancy_permille = counters.texture_atlas_occupancy_permille;
    expected_full.gpu = counters.gpu;
    assert_eq!(
        counters, expected_full,
        "a full frame walks the whole row, and keeps no chunk it drew once"
    );
    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the warm-up renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));

    let damage = row.recolor(1, Color::BLUE);
    apply(&mut capture, damage);
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the partial frame renders");
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "{:?}",
        capture.last_plan()
    );
    let counters = capture.counters();
    let mut expected_partial = RasterCounters::default();
    expected_partial.nodes_entered = 2;
    expected_partial.cull_tests = 5;
    expected_partial.chunks_recorded = 1;
    expected_partial.region_passes = 1;
    expected_partial.memory = counters.memory;
    expected_partial.pipeline_builds = counters.pipeline_builds;
    expected_partial.glyph_atlas_occupancy_permille = counters.glyph_atlas_occupancy_permille;
    expected_partial.texture_atlas_occupancy_permille = counters.texture_atlas_occupancy_permille;
    expected_partial.gpu = counters.gpu;
    assert_eq!(counters, expected_partial, "a partial frame over one box");

    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the frame with no damage renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::Skip));
    let skipped = capture.counters();
    assert_ne!(
        skipped.memory,
        flui_foundation::EngineMemory::default(),
        "a skipped frame carries what the ledger holds"
    );
    let mut drew = skipped;
    drew.memory = flui_foundation::EngineMemory::default();
    assert_eq!(
        drew,
        RasterCounters::default(),
        "a skipped frame keeps no count of the frame before it"
    );
}

/// A frame tallies what its encoding asks of the GPU (`GpuWork`). Four
/// boxes of one colour are one instanced run: one pipeline, the viewport's
/// and the run's bind groups, one draw. A direct frame folds its clear into
/// that content pass; a retained full frame also creates the target and blits it to the
/// surface; a partial frame over one box clears inside the box within its one
/// pass, and copies twice, seeding the target from the committed image and
/// blitting it to the surface; a skipped frame asks nothing.
#[test]
fn a_frame_counts_the_gpu_work_it_encodes() {
    use crate::device::encoder::GpuWork;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let one_run = GpuWork::default()
        .render_passes(1)
        .pipeline_binds(1)
        .bind_group_binds(1)
        .draws(1);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut row = Row::new([Color::RED, Color::RED, Color::RED, Color::RED]);
    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the first frame renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::Direct));
    let direct_gpu = capture.counters().gpu;
    assert!(direct_gpu.uploaded_bytes > 0);
    assert_eq!(
        direct_gpu,
        one_run
            .texture_creations(1)
            .bind_group_creations(1)
            .uploaded_bytes(direct_gpu.uploaded_bytes),
        "a direct cold frame creates its Early-Z depth attachment and viewport bind group"
    );

    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the warm-up renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
    let full_gpu = capture.counters().gpu;
    assert!(full_gpu.uploaded_bytes > 0);
    assert_eq!(
        full_gpu,
        one_run
            .texture_copies(1)
            .texture_creations(1)
            .uploaded_bytes(full_gpu.uploaded_bytes),
        "a retained full frame creates its target and blits it"
    );

    let damage = row.recolor(1, Color::BLUE);
    apply(&mut capture, damage);
    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the partial frame renders");
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "{:?}",
        capture.last_plan()
    );
    let partial_gpu = capture.counters().gpu;
    assert!(partial_gpu.uploaded_bytes > 0);
    assert_eq!(
        partial_gpu,
        GpuWork::default()
            .render_passes(2)
            .pipeline_binds(2)
            .bind_group_binds(2)
            .draws(2)
            .texture_copies(1)
            .bind_group_creations(1)
            .uploaded_bytes(partial_gpu.uploaded_bytes),
        "a partial frame draws into its single retained target in place, clears its damage to the \
         background in a pass of its own, draws one pass and blits its target (ADR-0464 §1)"
    );

    capture
        .render_scene(&Scene::from_version(row.version()))
        .expect("the frame with no damage renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::Skip));
    assert_eq!(
        capture.counters().gpu,
        GpuWork::default(),
        "a skipped frame"
    );
}

/// A backdrop filter's work joins its frame's count: the snapshot of what
/// lies below it is a texture copy, and each pass of the filter draws once,
/// without an index buffer.
#[test]
fn a_backdrop_filter_counts_its_snapshot_and_a_draw_per_pass() {
    use flui_painting::paint::{FilterLength, ImageFilter};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let plain = backdrop_frame_work(&renderer, None);
    let filtered = backdrop_frame_work(&renderer, Some(ImageFilter::blur(FilterLength::new(3.0))));
    let passes = filtered.render_passes - plain.render_passes;
    assert!(
        passes > 0,
        "the filter draws in passes of its own: {filtered:?}"
    );
    assert!(
        filtered.texture_copies > plain.texture_copies,
        "the filter snapshots its backdrop: {plain:?} then {filtered:?}"
    );
    assert!(
        filtered.draws - plain.draws >= passes,
        "each pass of the filter draws: {plain:?} then {filtered:?}"
    );
}

/// A backdrop chain reads its backdrop once: a colour step, a blur and a
/// dilation over one copy take the texture copies of a lone blur, and each
/// of their passes draws (ADR-0468 §2).
#[test]
fn a_backdrop_chain_records_one_copy() {
    use flui_painting::paint::{ColorMatrix, FilterLength, ImageFilter};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let blur = backdrop_frame_work(&renderer, Some(ImageFilter::blur(FilterLength::new(3.0))));
    let chain = backdrop_frame_work(
        &renderer,
        Some(ImageFilter::Compose(vec![
            ImageFilter::Matrix(ColorMatrix::new([
                0.0, 1.0, 0.0, 0.0, 0.0, //
                1.0, 0.0, 0.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 0.0, 1.0, 0.0,
            ])),
            ImageFilter::blur(FilterLength::new(3.0)),
            ImageFilter::Dilate {
                radius: FilterLength::new(1.0),
            },
        ])),
    );
    assert_eq!(
        chain.texture_copies, blur.texture_copies,
        "one copy feeds every step: {blur:?} then {chain:?}"
    );
    // The colour step and the dilation's two passes draw beside the blur's.
    assert!(
        chain.render_passes >= blur.render_passes + 3,
        "each step draws over the copy: {blur:?} then {chain:?}"
    );
}

/// The GPU work of one frame of a green surface under `filter` as a backdrop
/// filter over 20..60 on both axes, or of the surface alone.
fn backdrop_frame_work(
    renderer: &crate::headless::HeadlessRenderer,
    filter: Option<flui_painting::paint::ImageFilter>,
) -> crate::device::encoder::GpuWork {
    use flui_layer::{BackdropFilterLayer, Effect};
    use flui_painting::paint::BlendMode;

    let mut owner = SceneOwner::new();
    {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a content version");
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            &Paint::fill(Color::GREEN),
        );
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            version,
            canvas.finish(),
        )));
        if let Some(filter) = filter {
            content.push_effect(
                Effect::from(BackdropFilterLayer::new(
                    filter,
                    BlendMode::SrcOver,
                    Rect::from_ltrb(20.0, 20.0, 60.0, 60.0),
                )),
                RenderId::new(3),
                0,
            );
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
    }
    owner.apply(SURFACE).expect("the scene applies");
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    capture
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the frame renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::Direct));
    capture.counters().gpu
}

/// Two nested rounded clips whose interiors hold every pixel their draws can
/// write resolve no mask, and the frame is the frame of the inner clip alone:
/// rounded rectangles and superellipses on the surface, and rounded
/// rectangles inside a bounded layer, which draws into an offscreen
/// attachment of its own. Where a draw reaches a corner they still resolve
/// their mask and cut the corner.
#[test]
fn a_clip_that_contains_its_draws_resolves_no_mask() {
    use crate::device::encoder::GpuWork;
    use flui_foundation::geometry::{RRect, RSuperellipse};

    /// The shape around the inner clip, if any.
    #[derive(Clone, Copy)]
    enum Outer {
        Alone,
        Rounded,
        Squircle,
    }

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let outer_bounds = Rect::from_ltrb(8.0, 8.0, 120.0, 120.0);
    let layer_bounds = Rect::from_ltrb(30.0, 30.0, 100.0, 100.0);
    let frame = |outer: Outer, inner: Rect<f64>, layered: bool| -> (GpuWork, Vec<u8>) {
        let mut owner = SceneOwner::new();
        {
            let mut writer = owner.writer();
            let root = writer.current().root();
            let version = writer.next_content_version().expect("a content version");
            let mut canvas = Canvas::new();
            if layered {
                canvas.save_layer_alpha(Some(layer_bounds), 128);
            } else {
                canvas.save();
            }
            // Two nested shapes, which no slot holds together: their mask is
            // what an interior spares.
            for inset in [0.0, 2.0] {
                let bounds = outer_bounds.inset(inset);
                let radius = 24.0 - inset;
                match outer {
                    Outer::Alone => {}
                    Outer::Rounded => {
                        canvas.clip_rrect(RRect::from_rect_circular(bounds, radius));
                    }
                    Outer::Squircle => {
                        canvas
                            .clip_rsuperellipse(RSuperellipse::from_rect_circular(bounds, radius));
                    }
                }
            }
            canvas.clip_rect(inner);
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                &Paint::fill(Color::RED),
            );
            canvas.restore();
            let mut content = BoundaryContent::builder();
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(2),
                0,
                version,
                canvas.finish(),
            )));
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(content.finish()),
            });
        }
        owner.apply(SURFACE).expect("the scene applies");
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        apply(
            &mut capture,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        capture
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the frame renders");
        (
            capture.counters().gpu,
            capture.read_rgba().expect("readback"),
        )
    };

    // Both shapes' arms span 32..96 across their full width and height, so
    // this square lies clear of every corner.
    let inside = Rect::from_ltrb(40.0, 40.0, 88.0, 88.0);
    let (_, alone_pixels) = frame(Outer::Alone, inside, false);
    assert_eq!(px(&alone_pixels, 64, 64), [255, 0, 0, 255]);
    assert_eq!(px(&alone_pixels, 39, 39), [255, 255, 255, 255]);
    for (name, outer) in [
        ("rounded rectangle", Outer::Rounded),
        ("superellipse", Outer::Squircle),
    ] {
        let (contained, contained_pixels) = frame(outer, inside, false);
        assert_eq!(
            contained.clip_masks, 0,
            "draws inside the {name}'s interior need no mask: {contained:?}"
        );
        assert!(
            contained_pixels == alone_pixels,
            "the {name} changes no pixel of draws it contains"
        );
    }

    // In the layer the clip maps into the layer's attachment, and a scissor
    // holds the clip of the layer's own bounds.
    let (layer_alone, layer_alone_pixels) = frame(Outer::Alone, inside, true);
    let (layered, layered_pixels) = frame(Outer::Rounded, inside, true);
    assert_eq!(
        layer_alone.clip_masks, 0,
        "the layer composites through a scissor: {layer_alone:?}"
    );
    assert_eq!(
        layered.clip_masks, 0,
        "draws inside the rounded clip's interior need no mask in a layer: \
         {layered:?}"
    );
    assert_eq!(px(&layered_pixels, 64, 64), [255, 127, 127, 255]);
    assert!(
        layered_pixels == layer_alone_pixels,
        "the rounded clip changes no pixel of the layer's draws it contains"
    );

    // This square reaches into the top-left corner's curve.
    let (corner, corner_pixels) =
        frame(Outer::Rounded, Rect::from_ltrb(8.0, 8.0, 60.0, 60.0), false);
    assert_eq!(
        corner.clip_masks, 1,
        "draws that reach a corner resolve the rounded clips' mask: {corner:?}"
    );
    assert_eq!(
        px(&corner_pixels, 9, 9),
        [255, 255, 255, 255],
        "the corner outside the curve stays clear"
    );
    assert_eq!(px(&corner_pixels, 40, 40), [255, 0, 0, 255]);
}

/// A caret boundary over a list boundary of `rows` row boundaries, as
/// `flui-widgets`' perf scenario `caret_blink_in_10k_list` paints it: the
/// caret, a 2×16 bar at (4, 4), and below it the list at `y = 24`, whose
/// rows are 2 px strips that run far past the surface.
struct CaretOverList {
    owner: SceneOwner,
    caret: SceneNodeId,
    shown: bool,
}

impl CaretOverList {
    fn new(rows: usize) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let caret = writer.mint_node();
        let list = writer.mint_node();
        let mut list_content = BoundaryContent::builder();
        for row in 0..rows {
            let node = writer.mint_node();
            list_content.slot(node);
            let version = writer.next_content_version().expect("a content version");
            let mut canvas = Canvas::new();
            let shade = u8::try_from(row % 200).expect("a shade below 200");
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(SIDE), 2.0),
                &Paint::fill(Color::rgb(shade, 80, 120)),
            );
            let mut content = BoundaryContent::builder();
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(row + 3),
                0,
                version,
                canvas.finish(),
            )));
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(0.0, 2.0 * row as f64))
                    .expect("a finite offset"),
            });
        }
        writer.push(SceneOp::Publish {
            node: list,
            content: Arc::new(list_content.finish()),
        });
        writer.push(SceneOp::Place {
            node: list,
            placement: Placement::try_new(Offset::new(0.0, 24.0)).expect("a finite offset"),
        });
        Self::publish_caret(&mut writer, caret, true);
        writer.push(SceneOp::Place {
            node: caret,
            placement: Placement::try_new(Offset::new(4.0, 4.0)).expect("a finite offset"),
        });
        let mut content = BoundaryContent::builder();
        content.slot(caret);
        content.slot(list);
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the list applies");
        Self {
            owner,
            caret,
            shown: true,
        }
    }

    fn publish_caret(writer: &mut SceneWriter<'_>, caret: SceneNodeId, shown: bool) {
        let version = writer.next_content_version().expect("a content version");
        let mut canvas = Canvas::new();
        let color = if shown { Color::BLACK } else { Color::WHITE };
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 2.0, 16.0), &Paint::fill(color));
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(1),
            0,
            version,
            canvas.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: caret,
            content: Arc::new(content.finish()),
        });
    }

    /// Toggles the caret and answers the damage of the patch.
    fn blink(&mut self) -> DamageRegion {
        self.shown = !self.shown;
        let mut writer = self.owner.writer();
        Self::publish_caret(&mut writer, self.caret, self.shown);
        self.owner.apply(SURFACE).expect("a blink applies");
        self.owner.patch_damage()
    }

    fn version(&self) -> SceneVersion {
        self.owner.current().clone()
    }
}

/// The counters of `blinks` caret blinks over a list of `rows` row
/// boundaries, summed, after the first frame and a warm-up frame.
fn caret_blink_counters(
    renderer: &crate::headless::HeadlessRenderer,
    rows: usize,
    blinks: usize,
) -> crate::frame::protocol::RasterCounters {
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut list = CaretOverList::new(rows);
    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    capture
        .render_scene(&Scene::from_version(list.version()))
        .expect("the first frame renders");
    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture
        .render_scene(&Scene::from_version(list.version()))
        .expect("the warm-up renders");
    let mut total = crate::frame::protocol::RasterCounters::default();
    for _ in 0..blinks {
        let damage = list.blink();
        apply(&mut capture, damage);
        capture
            .render_scene(&Scene::from_version(list.version()))
            .expect("a blink renders");
        assert!(
            matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{rows} rows: a blink redraws the caret's region, {:?}",
            capture.last_plan()
        );
        let frame = capture.counters();
        total.nodes_entered += frame.nodes_entered;
        total.cull_tests += frame.cull_tests;
        total.chunks_recorded += frame.chunks_recorded;
        total.region_passes += frame.region_passes;
        total.recording_cache_hits += frame.recording_cache_hits;
    }
    total
}

/// The engine's half of the gate `caret_blink_in_10k_list` (ADR-0304,
/// Confirmation): a caret blink over a list of 1 000 row boundaries and over
/// one of 10 000 enters, asks and records as much, since the walk culls the
/// list's boundary by its footprint and never reaches a row. Each blink
/// records the caret's one chunk, in one pass.
#[test]
fn a_caret_blink_records_as_many_chunks_at_any_list_size() {
    const BLINKS: usize = 4;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let small = caret_blink_counters(&renderer, 1_000, BLINKS);
    let large = caret_blink_counters(&renderer, 10_000, BLINKS);
    assert_eq!(
        small, large,
        "a blink costs the same over 1 000 rows as over 10 000"
    );
    let blinks = BLINKS as u64;
    assert_eq!(
        (large.chunks_recorded, large.region_passes),
        (blinks, blinks),
        "one chunk, the caret's, in one pass per blink: {large:?}"
    );
}

/// Three list rows, each a background and a label, painted in one chunk: no
/// row's label overlaps another row's background, so the runs of each kind join
/// (ADR-0510) and each kind is one pipeline bind and one draw.
#[test]
fn rows_of_background_and_label_draw_each_kind_once() {
    use crate::device::encoder::GpuWork;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let rows = {
        let mut writer = owner.writer();
        chunk_of(&mut writer, 2, |canvas| {
            for row in 0..3_u8 {
                let top = 8.0 + 40.0 * f64::from(row);
                canvas.draw_rect(
                    Rect::from_xywh(4.0, top, 112.0, 32.0),
                    &Paint::fill(Color::rgba(230, 230, 240, 255)),
                );
                paint_text(canvas, "Row", Offset::new(12.0, top + 6.0));
            }
        })
    };
    let scene = Scene::from_version(publish_root(&mut owner, &[rows], None));
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    capture.render_scene(&scene).expect("the rows render");
    assert_eq!(capture.last_plan(), Some(FramePlan::Direct));
    let gpu = capture.counters().gpu;
    assert_eq!(
        gpu,
        GpuWork::default()
            .render_passes(1)
            .pipeline_binds(2)
            .bind_group_binds(2)
            .draws(2)
            // The glyph page's texture beside the pass's depth, and its group.
            .texture_creations(2)
            .bind_group_creations(2)
            .uploaded_bytes(gpu.uploaded_bytes),
        "one Early-Z content pass with folded clear: all opaque row backgrounds in 1 draw + all labels in 1 draw"
    );
}

/// Rows of a background, a dot with elliptical corners and a label under a rounded clip draw rect,
/// elliptical rect, glyph, rect, and so on through the ordered pass, for each
/// background lies over the row before it. Each clipped rect after a glyph run
/// binds the empty group 1 of its layout (`PipelineSet::shape_group_one`): with
/// no group there, wgpu-core does not rebind the clip table after the glyph
/// layout, and on D3D12 the rect reads the glyph atlas's descriptor table as its
/// clip table (WARP removes the device).
#[test]
fn a_clipped_rect_after_a_label_binds_its_own_group_one() {
    use crate::device::encoder::GpuWork;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let rows = {
        let mut writer = owner.writer();
        chunk_of(&mut writer, 2, |canvas| {
            for row in 0..3_u8 {
                let top = 8.0 + 16.0 * f64::from(row);
                canvas.draw_rect(
                    Rect::from_xywh(4.0, top, 112.0, 32.0),
                    &Paint::fill(Color::rgba(230, 230, 240, 200)),
                );
                canvas.draw_rrect(
                    flui_foundation::geometry::RRect::from_rect_xy(
                        Rect::from_xywh(112.0, top + 10.0, 12.0, 12.0),
                        6.0,
                        3.0,
                    ),
                    &Paint::fill(Color::rgba(40, 120, 200, 200)),
                );
                paint_text(canvas, "Row", Offset::new(-4.0, top + 6.0));
            }
        })
    };
    let scene = Scene::from_version(publish_root(&mut owner, &[rows], Some((0, 64.0))));
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    capture.render_scene(&scene).expect("the rows render");
    // Each rect binds the empty group 1 and the dot after it, which finds
    // it bound, binds no group: without that group the frame binds three
    // groups fewer (10), and binding it for each dot too binds three more.
    // The rounded clip is each draw's slot: no mask, no pass and no texture of its own. The
    // texture is the glyph page's.
    let gpu = capture.counters().gpu;
    assert_eq!(
        gpu,
        GpuWork::default()
            .render_passes(1)
            .pipeline_binds(9)
            .bind_group_binds(13)
            .draws(9)
            .texture_creations(1)
            .bind_group_creations(3)
            .uploaded_bytes(gpu.uploaded_bytes),
        "a rect after a label binds the empty group 1 of the clipped shape layout"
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

/// Two words, the first in the text's colour and the second in a gradient of its own.
fn paint_gradient_text(canvas: &mut Canvas, word: &str, at: Offset<f64>) {
    use flui_painting::styling::LinearGradient;
    use flui_painting::typography::{TextSpan, TextStyle};

    let gradient = LinearGradient::horizontal([Color::RED, Color::GREEN, Color::BLUE]);
    let style = TextStyle::new()
        .with_font_size(14.0)
        .with_color(Color::BLACK);
    let word = TextSpan::styled(word.to_owned(), TextStyle::new().with_gradient(gradient));
    let text = TextSpan::styled("a ", style).with_child(word);
    paint_span(canvas, text, at);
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

fn paint_gradient(canvas: &mut Canvas, rect: Rect<f64>, [from, to]: [Color; 2]) {
    use flui_painting::paint::{Shader, TileMode};

    canvas.draw_rect(
        rect,
        &Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
            Offset::new(rect.left(), rect.top()),
            Offset::new(rect.right(), rect.top()),
            [from, to],
            TileMode::Clamp,
        )),
    );
}

/// A small triangle, tessellated.
fn paint_triangle(canvas: &mut Canvas, at: Offset<f64>) {
    canvas.draw_path(
        &triangle_at(at),
        &Paint::fill(Color::GREEN).with_shared_edges(true),
    );
}

fn triangle_at(at: Offset<f64>) -> flui_painting::paint::Path {
    use flui_foundation::geometry::Point;

    let mut path = flui_painting::paint::Path::new();
    path.move_to(Point::new(at.dx, at.dy));
    path.line_to(Point::new(at.dx + 14.0, at.dy));
    path.line_to(Point::new(at.dx + 7.0, at.dy + 12.0));
    path.close();
    path
}

/// The triangle of [`paint_triangle`] in a gradient, whose mesh lies in the arena a fill by a
/// shader draws its triangles from.
fn paint_gradient_triangle(canvas: &mut Canvas, at: Offset<f64>) {
    use flui_painting::paint::{Shader, TileMode};

    let gradient = Shader::linear_gradient(
        at,
        Offset::new(at.dx + 14.0, at.dy),
        [Color::RED, Color::BLUE],
        TileMode::Clamp,
    );
    let paint = Paint::fill(Color::WHITE)
        .with_shader(gradient)
        .with_shared_edges(true);
    canvas.draw_path(&triangle_at(at), &paint);
}

/// A 4×4 image of two colours, small enough for the shared atlas.
fn paint_image(canvas: &mut Canvas, rect: Rect<f64>) {
    let texels = [RED, BLUE].concat().repeat(8);
    canvas.draw_image(
        flui_painting::paint::Image::from_rgba8(4, 4, texels),
        rect,
        None,
    );
}

fn paint_shadow(canvas: &mut Canvas, card: Rect<f64>) {
    use flui_foundation::geometry::RRect;
    use flui_painting::{BlurSigma, BoxShadowSide};

    canvas.draw_box_shadow(
        RRect::from_rect_circular(card, 4.0),
        BoxShadowSide::Outer,
        Offset::new(1.0, 2.0),
        BlurSigma::try_new(3.0).expect("a finite sigma"),
        Color::BLACK,
    );
}

/// A gradient over a path and one over a box, which leave stops and triangles
/// before what follows them.
fn paint_gradients(canvas: &mut Canvas) {
    paint_gradient_triangle(canvas, Offset::new(80.0, 80.0));
    let below = Rect::from_xywh(60.0, 60.0, 40.0, 8.0);
    paint_gradient(canvas, below, [Color::GREEN, Color::BLACK]);
}

/// A draw of each kind that names its clip, its stops or its triangles by an
/// index: shapes, gradients over a box and over a path, text in a gradient, a
/// shadow and an image of a texture of its own.
fn paint_each_kind(canvas: &mut Canvas) {
    use flui_foundation::geometry::RRect;
    use flui_painting::paint::{Image, Shader, TileMode};

    let fill = Paint::fill(Color::GREEN);
    let at = |x: f64, y: f64| Rect::from_xywh(x, y, 14.0, 10.0);
    canvas.draw_rect(at(1.0, 1.0), &fill);
    canvas.draw_rrect(RRect::from_rect_elliptical(at(17.0, 1.0), 6.0, 3.0), &fill);
    canvas.draw_oval(Rect::from_xywh(33.0, 1.0, 10.0, 10.0), &fill);
    canvas.draw_arc(at(49.0, 1.0), 0.3, 2.0, true, &fill);
    paint_shadow(canvas, at(65.0, 1.0));

    let ramp = [Color::RED, Color::BLUE];
    let over = |shader: Shader| Paint::fill(Color::WHITE).with_shader(shader);
    let (radial, sweep) = (Offset::new(24.0, 20.0), Offset::new(40.0, 20.0));
    paint_gradient(canvas, at(1.0, 15.0), ramp);
    canvas.draw_rect(
        at(17.0, 15.0),
        &over(Shader::radial_gradient(
            radial,
            8.0,
            ramp,
            TileMode::Clamp,
            None,
            None,
        )),
    );
    canvas.draw_rect(
        at(33.0, 15.0),
        &over(Shader::sweep_gradient(
            sweep,
            ramp,
            TileMode::Clamp,
            0.0,
            6.0,
        )),
    );
    paint_gradient_triangle(canvas, Offset::new(49.0, 15.0));
    paint_gradient_text(canvas, "cd", Offset::new(1.0, 40.0));

    let texels = GREEN.repeat(600 * 600);
    let image = Image::from_rgba8(600, 600, texels);
    canvas.draw_image(image, at(1.0, 60.0), None);
}

/// What a shader fills in each way it can: a box, a path and a textured mesh by an image, and a
/// stroke by a program.
fn paint_shader_fills(canvas: &mut Canvas, at: Offset<f64>) {
    use flui_foundation::geometry::Point;
    use flui_painting::{
        VertexMesh,
        paint::{
            FragmentProgram, Image, ImageShader, Path, Shader, TileMode, VertexBlendMode,
            VertexMode,
        },
    };

    let texels = [RED, BLUE].concat();
    let image = ImageShader::from_image(
        Image::from_rgba8(2, 1, texels),
        TileMode::Repeat,
        TileMode::Repeat,
    )
    .with_transform([[4.0, 0.0, 0.0], [0.0, 4.0, 0.0], [0.0, 0.0, 1.0]]);
    let tiled = Paint::fill(Color::WHITE).with_shader(Shader::image(image));
    canvas.draw_rect(Rect::from_xywh(at.dx, at.dy, 14.0, 10.0), &tiled);

    let corner = |x: f64, y: f64| Point::new(at.dx + x, at.dy + y);
    let mut triangle = Path::new();
    triangle.move_to(corner(16.0, 0.0));
    triangle.line_to(corner(30.0, 2.0));
    triangle.line_to(corner(20.0, 10.0));
    triangle.close();
    canvas.draw_path(&triangle, &tiled);

    let quad = VertexMesh::new(
        VertexMode::TriangleFan,
        vec![
            corner(0.0, 12.0),
            corner(12.0, 12.0),
            corner(14.0, 22.0),
            corner(2.0, 22.0),
        ],
        Some(vec![Color::WHITE; 4]),
        Some(
            [(0.0, 0.0), (8.0, 0.0), (8.0, 8.0), (0.0, 8.0)]
                .map(Point::from)
                .to_vec(),
        ),
        vec![0, 1, 2, 3],
    );
    canvas.draw_vertices(quad, VertexBlendMode::Modulate, &tiled);

    // The same shape in two gradients, whose stops lie one after the other's.
    for (x, end) in [(6.0, Color::GREEN), (10.0, Color::WHITE)] {
        let ramp = Shader::linear_gradient(
            Offset::ZERO,
            Offset::new(0.0, 8.0),
            [Color::RED, end],
            TileMode::Clamp,
        );
        let points = [(x, 2.0), (x + 4.0, 2.0), (x + 4.0, 8.0), (x, 8.0)];
        let mesh = VertexMesh::new(
            VertexMode::TriangleFan,
            points.map(|(x, y)| corner(x, y)).to_vec(),
            Some(vec![Color::rgba(255, 255, 255, 200); 4]),
            Some(points.map(Point::from).to_vec()),
            vec![0, 1, 2, 3],
        );
        let paint = Paint::fill(Color::WHITE).with_shader(ramp);
        canvas.draw_vertices(mesh, VertexBlendMode::Modulate, &paint);
    }

    let program = FragmentProgram::try_new(
        "kept_stroke",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv, 0.5, 0.5);
        }",
        0,
    )
    .expect("the stroke's program is valid");
    let mut hook = Path::new();
    hook.move_to(corner(18.0, 14.0));
    hook.line_to(corner(30.0, 14.0));
    hook.line_to(corner(22.0, 22.0));
    canvas.draw_path(
        &hook,
        &Paint::stroke(Color::WHITE, 3.0).with_shader(Shader::fragment(program.shader())),
    );
}

/// Pairs of rectangles that lie over each other, which a rounded clip at the corner cuts, each
/// pair in a mode whose coverage no pipeline folds, or none of a device with one blend source.
fn paint_overlapping_modes(canvas: &mut Canvas) {
    use flui_painting::paint::BlendMode;

    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
        &Paint::fill(Color::rgba(0, 128, 0, 200)),
    );
    let translucent = Color::rgba(90, 60, 200, 100);
    for (row, mode) in [BlendMode::Plus, BlendMode::DstIn, BlendMode::Modulate]
        .into_iter()
        .enumerate()
    {
        let paint = Paint::fill(translucent).with_blend_mode(mode);
        for left in [0.0, 8.0] {
            let top = 12.0 * row as f64;
            canvas.draw_rect(Rect::from_xywh(left, top, 24.0, 10.0), &paint);
        }
    }
}

/// Fills by images and programs over a green box, in modes that write where a draw covers nothing:
/// boxes that stand on whole pixels, which a rounded clip at the corner cuts, and a rounded one, with
/// a fill in the plain mode after the first two.
fn paint_replacing_fills(canvas: &mut Canvas) {
    use flui_foundation::geometry::RRect;
    use flui_painting::paint::{BlendMode, FragmentProgram, Image, ImageShader, Shader, TileMode};

    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
        &Paint::fill(Color::GREEN),
    );
    let program = FragmentProgram::try_new(
        "kept_replacing",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv, 0.5, 0.5);
        }",
        0,
    )
    .expect("the fill's program is valid");
    let image = ImageShader::from_image(
        Image::from_rgba8(2, 1, [RED, BLUE].concat()),
        TileMode::Repeat,
        TileMode::Repeat,
    );
    let tiled = |mode| {
        Paint::fill(Color::WHITE)
            .with_shader(Shader::image(image.clone()))
            .with_blend_mode(mode)
    };
    let programmed = |mode| {
        Paint::fill(Color::WHITE)
            .with_shader(Shader::fragment(program.shader()))
            .with_blend_mode(mode)
    };
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 10.0),
        &tiled(BlendMode::Src),
    );
    canvas.draw_rect(
        Rect::from_xywh(16.0, 2.0, 12.0, 10.0),
        &programmed(BlendMode::Plus),
    );
    canvas.draw_rect(
        Rect::from_xywh(30.0, 2.0, 12.0, 10.0),
        &programmed(BlendMode::SrcOver),
    );
    canvas.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(2.0, 14.0, 12.0, 10.0), 4.0),
        &tiled(BlendMode::Src),
    );
    canvas.draw_rect(
        Rect::from_xywh(16.0, 14.0, 12.0, 10.0),
        &programmed(BlendMode::DstIn),
    );
}

/// The chunks of [`mixed_scene`].
const MIXED_CHUNKS: u64 = 9;

/// A root of text, rects, a gradient, a path, an image and what shaders fill, then text, a
/// gradient and a path again, one chunk each: the later ones replay onto
/// arenas the earlier ones filled.
fn mixed_scene() -> SceneVersion {
    let mut owner = SceneOwner::new();
    let chunks = {
        let mut writer = owner.writer();
        [
            chunk_of(&mut writer, 2, |canvas| {
                paint_text(canvas, "Cached", Offset::new(4.0, 4.0));
            }),
            chunk_of(&mut writer, 3, |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(4.0, 30.0, 20.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                canvas.draw_rect(
                    Rect::from_xywh(30.0, 30.0, 20.0, 10.0),
                    &Paint::fill(Color::BLUE),
                );
            }),
            chunk_of(&mut writer, 4, |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(4.0, 50.0, 60.0, 12.0),
                    [Color::RED, Color::BLUE],
                );
            }),
            chunk_of(&mut writer, 5, |canvas| {
                paint_triangle(canvas, Offset::new(70.0, 50.0));
            }),
            chunk_of(&mut writer, 6, |canvas| {
                paint_image(canvas, Rect::from_xywh(4.0, 70.0, 16.0, 16.0));
            }),
            chunk_of(&mut writer, 10, |canvas| {
                paint_shader_fills(canvas, Offset::new(90.0, 70.0));
            }),
            chunk_of(&mut writer, 7, |canvas| {
                paint_text(canvas, "again", Offset::new(30.0, 70.0));
            }),
            chunk_of(&mut writer, 8, |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(4.0, 96.0, 60.0, 12.0),
                    [Color::GREEN, Color::BLACK],
                );
            }),
            chunk_of(&mut writer, 9, |canvas| {
                paint_triangle(canvas, Offset::new(70.0, 96.0));
            }),
        ]
    };
    publish_root(&mut owner, &chunks, None)
}

/// What one frame did, recorded and drew.
struct Drawn {
    counters: crate::frame::protocol::RasterCounters,
    ir: Vec<u8>,
    pixels: Vec<u8>,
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

/// How many of the pixels of `a` and `b` differ.
fn pixels_differing(a: &[u8], b: &[u8]) -> usize {
    let (a, _) = a.as_chunks::<4>();
    let (b, _) = b.as_chunks::<4>();
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// Draws `version` in full on each frame before the one that admits its
/// chunks to the recording cache, so the next full frame captures them.
fn draw_until_admitted(capture: &mut RetainedCapture, version: &SceneVersion) {
    for _ in 1..DRAWS_TO_ADMIT {
        full_frame(capture, version, flui_layer::FullReason::FirstFrame);
    }
}

/// A chunk drawn on fewer consecutive frames than admission asks is
/// recorded on each and never captured (ADR-0304 §9): a first frame keeps
/// no recording and charges the cache nothing.
#[test]
fn a_chunk_drawn_once_is_not_captured() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    for frame in 1..DRAWS_TO_ADMIT {
        let drawn = full_frame(&mut capture, &version, FullReason::FirstFrame);
        assert_eq!(
            (
                drawn.counters.chunks_recorded,
                drawn.counters.recording_cache_hits,
                drawn
                    .counters
                    .memory
                    .holder(flui_foundation::MemoryHolderKind::Recordings),
            ),
            (MIXED_CHUNKS, 0, 0),
            "frame {frame} records every chunk and keeps none"
        );
        assert_eq!(capture.recording_cache_work().0, 0, "frame {frame}");
    }
}

/// A chunk whose content, transform and surroundings are unchanged replays
/// what it recorded (ADR-0304 §9, ADR-0006 §6) once it is admitted: the
/// frames before the admitting one keep nothing, the admitting full frame of
/// a version of text, rects, a gradient, a path and an image records every
/// chunk and keeps each, and the next one records none, splices every one
/// from the cache and builds the IR the admitting frame recorded, byte for
/// byte, which draws the same pixels.
#[test]
fn a_cached_chunk_replays_the_command_stream_it_recorded() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    for frame in 1..DRAWS_TO_ADMIT {
        full_frame(&mut capture, &version, FullReason::FirstFrame);
        assert_eq!(
            capture.recording_cache_work().0,
            0,
            "frame {frame} keeps none"
        );
    }
    let first = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            first.counters.chunks_recorded,
            first.counters.recording_cache_hits
        ),
        (MIXED_CHUNKS, 0),
        "the admitting frame records every chunk"
    );
    assert_eq!(
        capture.recording_cache_work().0,
        usize::try_from(MIXED_CHUNKS).expect("a handful of chunks"),
        "and keeps each"
    );
    assert!(
        first
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|&pixel| pixel != WHITE),
        "precondition: the version draws"
    );

    let second = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            second.counters.chunks_recorded,
            second.counters.recording_cache_hits
        ),
        (0, MIXED_CHUNKS),
        "the next frame replays every chunk"
    );
    assert!(
        second.ir == first.ir,
        "the replayed IR is the recorded one ({} and {} bytes)",
        second.ir.len(),
        first.ir.len()
    );
    assert_eq!(pixels_differing(&first.pixels, &second.pixels), 0);
}

/// A chunk holding a path draws it in a four-sample pass whether the frame
/// records it or replays it from the recording cache: both frames report the
/// same `multisample_passes` and draw the same pixels (ADR-0454 §3).
#[test]
fn a_cached_chunk_draws_its_paths_at_four_samples() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, &version);
    let recorded = full_frame(&mut capture, &version, FullReason::FirstFrame);
    let replayed = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            recorded.counters.chunks_recorded,
            replayed.counters.recording_cache_hits
        ),
        (MIXED_CHUNKS, MIXED_CHUNKS),
        "precondition: the first frame records every chunk and the second replays each"
    );
    assert!(
        recorded.counters.gpu.multisample_passes > 0,
        "the recorded paths draw at four samples"
    );
    assert_eq!(
        replayed.counters.gpu.multisample_passes, recorded.counters.gpu.multisample_passes,
        "the replayed paths draw at four samples too"
    );
    assert_eq!(replayed.counters.gpu.sample_downgrades, 0);
    assert_eq!(pixels_differing(&recorded.pixels, &replayed.pixels), 0);

    // Reintegrated layer: an `OpacityLayer(1.0)` holding a path reintegrates
    // into its parent segment and still draws the path at four samples with
    // pixels identical to the path drawn directly without the wrapper.
    let build_layer_scene = |wrap_opacity_one: bool| {
        let mut canvas = Canvas::new();
        paint_triangle(&mut canvas, Offset::new(24.0, 24.0));
        let mut builder = flui_layer::SceneBuilder::new();
        if wrap_opacity_one {
            builder.push_opacity(1.0);
        }
        builder.add_picture(canvas.finish());
        if wrap_opacity_one {
            builder.pop();
        }
        builder.build()
    };
    let direct_scene = build_layer_scene(false);
    let reintegrated_scene = build_layer_scene(true);
    let mut direct_cap = renderer.retained_capture((SIDE, SIDE)).expect("direct");
    direct_cap
        .render_scene(&direct_scene)
        .expect("direct scene renders");
    let direct_pixels = direct_cap.read_rgba().expect("direct readback");
    let direct_gpu = direct_cap.counters().gpu;

    let mut reintegrated_cap = renderer
        .retained_capture((SIDE, SIDE))
        .expect("reintegrated");
    reintegrated_cap
        .render_scene(&reintegrated_scene)
        .expect("reintegrated scene renders");
    let reintegrated_pixels = reintegrated_cap.read_rgba().expect("reintegrated readback");
    let reintegrated_gpu = reintegrated_cap.counters().gpu;

    assert!(
        direct_gpu.multisample_passes > 0,
        "precondition: direct path draws at four samples"
    );
    assert_eq!(
        reintegrated_gpu.multisample_passes, direct_gpu.multisample_passes,
        "reintegrated layer draws its path at four samples"
    );
    assert_eq!(reintegrated_gpu.sample_downgrades, 0);
    assert_eq!(pixels_differing(&direct_pixels, &reintegrated_pixels), 0);
}

/// A boundary the pipeline repaints for one render object keeps the
/// recordings of the others' chunks (ADR-0304 §2), so the next full frame
/// replays every one of them from the cache, records the changed chunk alone,
/// and draws what a capture that records everything draws.
///
/// Red-check: paint mints a version for every chunk of a repainted boundary.
#[test]
fn a_repainted_boundary_replays_the_chunks_that_did_not_change() {
    use flui_foundation::geometry::Size;
    use flui_layer::{Entry, FullReason};
    use flui_objects::{RenderColoredBox, RenderFlex, RenderRepaintBoundary};
    use flui_rendering::{
        constraints::BoxConstraints,
        layout::Mounted,
        pipeline::PipelineOwner,
        testing::{SceneHost, box_node, tree, update_render_object},
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let square = |rgba: [f32; 4]| box_node(RenderColoredBox::new(rgba, Size::new(16.0, 16.0)));
    let red = [1.0, 0.0, 0.0, 1.0];
    let mut pipeline = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut pipeline,
        box_node(Mounted::new(RenderRepaintBoundary))
            .label("root")
            .child(
                box_node(RenderFlex::row())
                    .child(square(red))
                    .child(square([0.0, 1.0, 0.0, 1.0]).label("changing"))
                    .child(square(red))
                    .child(square(red)),
            ),
    );
    pipeline.set_root_id(Some(root));
    pipeline.set_root_constraints(Some(BoxConstraints::tight(Size::new(
        f64::from(SIDE),
        f64::from(SIDE),
    ))));
    let boundary = registry.get("root").expect("labelled");
    let changing = registry.get("changing").expect("labelled");
    let mut scene = SceneHost::new();
    let frame = |scene: &mut SceneHost, pipeline: &mut flui_rendering::PipelineOwner| {
        scene.run_frame(pipeline).expect("the frame paints");
    };
    frame(&mut scene, &mut pipeline);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, scene.version());
    full_frame(&mut capture, scene.version(), FullReason::FirstFrame);

    update_render_object::<RenderColoredBox>(&mut pipeline, changing, |square| {
        square.set_color([0.0, 0.0, 1.0, 1.0])
    });
    frame(&mut scene, &mut pipeline);
    let chunks = scene
        .content_of(&pipeline, boundary)
        .expect("the boundary is published")
        .entries()
        .iter()
        .filter(|entry| matches!(entry, Entry::Chunk { .. }))
        .count();
    assert_eq!(chunks, 4, "precondition: one chunk per square");

    let repainted = full_frame(&mut capture, scene.version(), FullReason::FirstFrame);
    assert_eq!(
        (
            repainted.counters.chunks_recorded,
            repainted.counters.recording_cache_hits
        ),
        (1, chunks as u64 - 1),
        "the recoloured chunk records, the clean ones replay"
    );

    let mut cold = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    cold.keep_recorded_ir();
    let recorded = full_frame(&mut cold, scene.version(), FullReason::FirstFrame);
    assert_eq!(
        recorded.counters.recording_cache_hits, 0,
        "precondition: the oracle records everything"
    );
    assert_eq!(
        pixels_differing(&repainted.pixels, &recorded.pixels),
        0,
        "the replayed frame draws what recording it draws"
    );
    let count = |pixels: &[u8], colour: [u8; 4]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|&&pixel| pixel == colour)
            .count()
    };
    assert_eq!(
        count(&repainted.pixels, BLUE),
        16 * 16,
        "the recoloured square"
    );
    assert_eq!(count(&repainted.pixels, GREEN), 0, "its old colour is gone");
    assert_eq!(
        count(&repainted.pixels, RED),
        3 * 16 * 16,
        "the clean squares"
    );
}

/// A partial frame of `version` between two full ones, damaging a corner
/// none of its chunks reaches: it records and replays nothing and keeps the
/// lineage drawn before, where a frame of another owner's version (a
/// hand-built tree included) would drop that lineage's recordings. The
/// capture renders through its retained target, so the frame is partial.
fn a_frame_beside_the_chunks(capture: &mut RetainedCapture, version: &SceneVersion) {
    let corner = Rect::from_xywh(f64::from(SIDE) - 4.0, f64::from(SIDE) - 4.0, 2.0, 2.0);
    apply(
        capture,
        DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_covering(corner, (SIDE, SIDE))
                .expect("a finite rect")
                .expect("the corner is on the surface"),
        )),
    );
    capture
        .render_scene(&Scene::from_version(version.clone()))
        .expect("the frame beside the chunks renders");
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "{:?}",
        capture.last_plan()
    );
    let counters = drawn(capture).counters;
    assert_eq!(
        (counters.chunks_recorded, counters.recording_cache_hits),
        (0, 0),
        "the frame beside the chunks draws none of them"
    );
}

/// A kept recording names glyph and image texels, so an event that moves
/// them misses the recordings that name them, and the next full frame draws
/// what a fresh renderer draws. A critical reclaim drops every recording
/// with the caches, and a switch of font source advances the recording
/// epoch (ADR-0304 §9): every chunk records anew. An image-atlas repack
/// places the image again under a new generation (ADR-0461 §3): its one
/// chunk records anew and the other seven replay. The first row, a frame
/// between that moves nothing, replays every chunk.
#[test]
fn an_atlas_reset_misses_the_recordings_that_name_its_texels() {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (row, what happens between the frames, whether the second frame and
    // the fresh one draw through the plugin font source, the chunks it
    // records and replays)
    type Between = fn(&mut RetainedCapture, &SceneVersion);
    let rows: [(&str, Between, bool, (u64, u64)); 4] = [
        (
            "a frame between",
            a_frame_beside_the_chunks,
            false,
            (0, MIXED_CHUNKS),
        ),
        (
            "a critical reclaim",
            |capture, _| capture.reclaim(MemoryPressureLevel::Critical),
            false,
            (MIXED_CHUNKS, 0),
        ),
        ("a font-source switch", |_, _| {}, true, (MIXED_CHUNKS, 0)),
        (
            "an image-atlas reset",
            |capture, version| {
                capture.mark_image_atlas_full();
                a_frame_beside_the_chunks(capture, version);
            },
            false,
            (1, MIXED_CHUNKS - 1),
        ),
    ];
    let version = mixed_scene();
    let second_frame = |capture: &mut RetainedCapture, plugin: bool| {
        apply(capture, DamageRegion::Full(FullReason::FirstFrame));
        let scene = Scene::from_version(version.clone());
        if plugin {
            capture.render_plugin_frame(&scene, false)
        } else {
            capture.render_scene(&scene)
        }
        .expect("the second frame renders");
        drawn(capture)
    };
    for (row, between, plugin, expected) in rows {
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        capture.keep_recorded_ir();
        capture.require_intermediate();
        draw_until_admitted(&mut capture, &version);
        let first = full_frame(&mut capture, &version, FullReason::FirstFrame);
        assert_eq!(
            first.counters.chunks_recorded, MIXED_CHUNKS,
            "{row}: the first frame records every chunk"
        );
        between(&mut capture, &version);
        let second = second_frame(&mut capture, plugin);
        assert_eq!(
            (
                second.counters.chunks_recorded,
                second.counters.recording_cache_hits
            ),
            expected,
            "{row}: chunks recorded and replayed"
        );
        let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        fresh.keep_recorded_ir();
        let oracle = second_frame(&mut fresh, plugin);
        assert_eq!(
            pixels_differing(&second.pixels, &oracle.pixels),
            0,
            "{row}: the frame draws what a fresh renderer draws"
        );
    }
}

/// A frame that drew nothing on screen is retried as a full frame of the
/// version it held. After a frame that failed once begun the retry records
/// no chunk: each comes from the cache, and the pixels are a fresh
/// renderer's. After a frame that panicked once recorded it records every
/// chunk again, since a raster panic drops the recordings (ADR-0304 §10),
/// and its counters report the recordings the panic dropped with those a
/// reclaim dropped before the panicked frame. The engine has no path that
/// re-renders a held version of its own, so each retry is the forced full
/// frame the frame protocol owes after the failure.
#[test]
fn a_frame_not_shown_is_retried_without_recording() {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = mixed_scene();
    let scene = Scene::from_version(version.clone());
    let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    fresh.keep_recorded_ir();
    let oracle = full_frame(&mut fresh, &version, FullReason::FirstFrame);

    // A frame shown, then one that fails after it began.
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, &version);
    full_frame(&mut capture, &version, FullReason::FirstFrame);
    apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
    capture.fail_next_frame_after_begin();
    assert!(
        capture.render_scene(&scene).is_err(),
        "the injected failure fails the frame"
    );
    capture.render_scene(&scene).expect("the retry renders");
    let retry = drawn(&capture);
    assert_eq!(
        (
            retry.counters.chunks_recorded,
            retry.counters.recording_cache_hits
        ),
        (0, MIXED_CHUNKS),
        "after a failed frame: the retry replays every chunk"
    );
    assert_eq!(
        pixels_differing(&retry.pixels, &oracle.pixels),
        0,
        "after a failed frame: the retry draws what a fresh renderer draws"
    );

    // A frame that keeps every recording, a reclaim that drops them, frames
    // that record them again and fail before they are submitted, then the
    // frame that admits them, which keeps them and panics before it is
    // submitted: no frame between reports what the reclaim dropped.
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    draw_until_admitted(&mut capture, &version);
    full_frame(&mut capture, &version, FullReason::FirstFrame);
    capture.reclaim(MemoryPressureLevel::Critical);
    for _ in 1..DRAWS_TO_ADMIT {
        apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
        capture.fail_next_frame_after_record();
        assert!(
            capture.render_scene(&scene).is_err(),
            "the injected failure fails the frame"
        );
    }
    apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
    capture.panic_after_next_record();
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: the test holds the raster frame's own panic"
    )]
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        capture.render_scene(&scene)
    }));
    assert!(unwound.is_err(), "the injected panic unwinds the frame");
    capture.render_scene(&scene).expect("the retry renders");
    let retry = drawn(&capture);
    assert_eq!(
        (
            retry.counters.chunks_recorded,
            retry.counters.recording_cache_hits,
            retry.counters.recording_cache_evictions
        ),
        (MIXED_CHUNKS, 0, 2 * MIXED_CHUNKS),
        "after a panicked frame: the retry records every chunk and reports \
         what the reclaim and the panic dropped"
    );
    assert_eq!(
        pixels_differing(&retry.pixels, &oracle.pixels),
        0,
        "after a panicked frame: the retry draws what a fresh renderer draws"
    );
}

/// A kept recording spliced after another prefix builds the IR that
/// recording it there builds: its first element merges into what the prefix
/// left or opens its own, as recorded in place, every offset rebased, and its
/// draws take the clip they are spliced under. Each row draws a root of two
/// chunks twice, the first chunk changed between the frames and the second
/// kept: one capture reads the cache, the other draws with damage off and so
/// records both chunks each frame.
#[test]
fn a_recording_spliced_after_another_prefix_equals_one_recorded_there() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Painting = fn(&mut Canvas);
    let rect: Painting = |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(10.0, 10.0, 20.0, 10.0),
            &Paint::fill(Color::RED),
        );
    };
    let other_rect: Painting = |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(40.0, 10.0, 20.0, 10.0),
            &Paint::fill(Color::BLUE),
        );
    };
    let path: Painting = |canvas| paint_triangle(canvas, Offset::new(10.0, 40.0));
    let gradient: Painting = |canvas| {
        paint_gradient(
            canvas,
            Rect::from_xywh(10.0, 60.0, 40.0, 8.0),
            [Color::RED, Color::BLUE],
        );
    };
    let text: Painting = |canvas| paint_text(canvas, "ab", Offset::new(10.0, 80.0));
    // (row, first chunk in frame one, in frame two, the kept chunk, its
    // rounded clip's radius in each frame, where there is one)
    type Radii = [Option<f64>; 2];
    let rows: [(&str, Painting, Painting, Painting, Radii); 22] = [
        (
            "a rect after a path, then after a rect",
            path,
            rect,
            other_rect,
            [None; 2],
        ),
        (
            "a rect after a rect, then after a path",
            rect,
            path,
            other_rect,
            [None; 2],
        ),
        (
            "a path, a rect and a path after a rect, then after a path",
            rect,
            path,
            |canvas| {
                paint_triangle(canvas, Offset::new(40.0, 40.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 40.0, 10.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                paint_triangle(canvas, Offset::new(90.0, 40.0));
            },
            [None; 2],
        ),
        (
            "a path after a path, then after a rect",
            path,
            rect,
            |canvas| paint_triangle(canvas, Offset::new(40.0, 40.0)),
            [None; 2],
        ),
        (
            "a path, a rect and a path after a path, then after a rect",
            path,
            rect,
            |canvas| {
                paint_triangle(canvas, Offset::new(40.0, 40.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 40.0, 10.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                paint_triangle(canvas, Offset::new(90.0, 40.0));
            },
            [None; 2],
        ),
        (
            "a gradient after a rect, then after a gradient",
            rect,
            gradient,
            |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(60.0, 60.0, 40.0, 8.0),
                    [Color::GREEN, Color::BLACK],
                );
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 70.0, 10.0, 10.0),
                    &Paint::fill(Color::GREEN),
                );
            },
            [None; 2],
        ),
        (
            "text after a rect, then after text",
            rect,
            text,
            |canvas| {
                paint_text(canvas, "cd", Offset::new(60.0, 80.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 100.0, 10.0, 10.0),
                    &Paint::fill(Color::GREEN),
                );
            },
            [None; 2],
        ),
        (
            "text in a gradient after a rect, then after a gradient",
            rect,
            gradient,
            |canvas| {
                paint_gradient_text(canvas, "cd", Offset::new(60.0, 80.0));
                canvas.draw_rect(
                    Rect::from_xywh(70.0, 100.0, 10.0, 10.0),
                    &Paint::fill(Color::GREEN),
                );
            },
            [None; 2],
        ),
        (
            "text in a gradient after text, then after text in a gradient",
            text,
            |canvas| paint_gradient_text(canvas, "ab", Offset::new(10.0, 80.0)),
            |canvas| {
                paint_gradient_text(canvas, "cd", Offset::new(60.0, 80.0));
                paint_gradient(
                    canvas,
                    Rect::from_xywh(60.0, 60.0, 40.0, 8.0),
                    [Color::GREEN, Color::BLACK],
                );
            },
            [None; 2],
        ),
        (
            "a rect after a gradient, then after text",
            gradient,
            text,
            other_rect,
            [None; 2],
        ),
        (
            "a rect under a rounded clip whose radius changes",
            rect,
            other_rect,
            |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 30.0, 30.0),
                    &Paint::fill(Color::GREEN),
                );
                paint_triangle(canvas, Offset::new(2.0, 2.0));
            },
            [Some(4.0), Some(12.0)],
        ),
        (
            "what shaders fill after a rect, then after fills of its own kind",
            rect,
            |canvas| paint_shader_fills(canvas, Offset::new(10.0, 10.0)),
            |canvas| paint_shader_fills(canvas, Offset::new(60.0, 40.0)),
            [None; 2],
        ),
        (
            "what shaders fill after a gradient's mesh, under a rounded clip whose radius changes",
            rect,
            |canvas| paint_gradient_triangle(canvas, Offset::new(10.0, 60.0)),
            |canvas| paint_shader_fills(canvas, Offset::new(1.0, 1.0)),
            [Some(4.0), Some(12.0)],
        ),
        (
            "fills that write where they cover nothing, entered as they were recorded",
            rect,
            other_rect,
            paint_replacing_fills,
            [None; 2],
        ),
        (
            "fills that write where they cover nothing, entered under a rounded clip",
            rect,
            other_rect,
            paint_replacing_fills,
            [None, Some(12.0)],
        ),
        (
            "fills that write where they cover nothing, entered from under a rounded clip",
            rect,
            other_rect,
            paint_replacing_fills,
            [Some(12.0), None],
        ),
        (
            "shadows after a rect, then after a shadow, under a rounded clip whose radius changes",
            rect,
            |canvas| paint_shadow(canvas, Rect::from_xywh(80.0, 80.0, 20.0, 20.0)),
            |canvas| {
                paint_shadow(canvas, Rect::from_xywh(2.0, 2.0, 30.0, 20.0));
                paint_shadow(canvas, Rect::from_xywh(40.0, 2.0, 30.0, 20.0));
            },
            [Some(4.0), Some(12.0)],
        ),
        (
            "shapes that lie over each other, mixed apart where a clip leaves parts of pixels, \
             entered under a rounded clip",
            rect,
            other_rect,
            paint_overlapping_modes,
            [None, Some(12.0)],
        ),
        (
            "shapes that lie over each other, entered from under a rounded clip",
            rect,
            other_rect,
            paint_overlapping_modes,
            [Some(12.0), None],
        ),
        (
            "a draw of each kind after gradients of a box and of a path, \
             under a rounded clip whose radius changes",
            rect,
            paint_gradients,
            paint_each_kind,
            [Some(4.0), Some(12.0)],
        ),
        (
            "a draw of each kind after gradients, entered under a rounded clip",
            rect,
            paint_gradients,
            paint_each_kind,
            [None, Some(12.0)],
        ),
        (
            "a path, text the clip's scissor hides whole and a path",
            rect,
            other_rect,
            |canvas| {
                paint_triangle(canvas, Offset::new(40.0, 40.0));
                paint_text(canvas, "cd", Offset::new(60.0, 126.0));
                paint_triangle(canvas, Offset::new(70.0, 40.0));
            },
            [Some(4.0), Some(4.0)],
        ),
    ];
    let one_source = pollster::block_on(renderer.without_dual_source_blending())
        .expect("a device with one blend source");
    let cases = [&renderer, &one_source]
        .into_iter()
        .flat_map(|renderer| rows.map(|row| (renderer, row)));
    for (renderer, (row, before, after, kept, [radius_one, radius_two])) in cases {
        let mut owner = SceneOwner::new();
        let (first, shared) = {
            let mut writer = owner.writer();
            (
                chunk_of(&mut writer, 2, before),
                chunk_of(&mut writer, 3, kept),
            )
        };
        let clip = |radius: Option<f64>| radius.map(|radius| (1, radius));
        let one = publish_root(&mut owner, &[first, Arc::clone(&shared)], clip(radius_one));
        let second = chunk_of(&mut owner.writer(), 2, after);
        let two = publish_root(&mut owner, &[second, shared], clip(radius_two));

        let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        recorded.keep_recorded_ir();
        draw_until_admitted(&mut cached, &one);
        let cached_one = full_frame(&mut cached, &one, FullReason::FirstFrame);
        let recorded_one = full_frame(&mut recorded, &one, FullReason::DamageOff);
        assert_eq!(
            pixels_differing(&cached_one.pixels, &recorded_one.pixels),
            0,
            "{row}: precondition: both captures draw the first frame alike"
        );
        let cached_two = full_frame(&mut cached, &two, FullReason::FirstFrame);
        let recorded_two = full_frame(&mut recorded, &two, FullReason::DamageOff);
        assert_eq!(
            (
                cached_two.counters.chunks_recorded,
                cached_two.counters.recording_cache_hits
            ),
            (1, 1),
            "{row}: the kept chunk is spliced"
        );
        assert_eq!(
            (
                recorded_two.counters.chunks_recorded,
                recorded_two.counters.recording_cache_hits
            ),
            (2, 0),
            "{row}: with damage off the cache is not read"
        );
        assert!(
            cached_two.ir == recorded_two.ir,
            "{row}: the spliced IR is the one recorded in place ({} and {} bytes)",
            cached_two.ir.len(),
            recorded_two.ir.len()
        );
        assert_eq!(
            pixels_differing(&cached_two.pixels, &recorded_two.pixels),
            0,
            "{row}: the spliced frame draws as the recorded one"
        );
    }
}

/// A chunk that begins with a shape of the kind the chunk before it ended with, both kept as
/// meshes, and goes on with triangles of its own draws the shape too where it is replayed after
/// something else.
///
/// Red-check: let `splice_runs` ask the tessellated batches for the first batch first: the shape
/// is in no run and is not drawn.
#[test]
fn a_kept_shape_that_joined_the_chunk_before_is_drawn_after_another() {
    use flui_foundation::geometry::Point;
    use flui_layer::FullReason;
    use flui_painting::paint::Path;

    /// Corners enough for a mesh of its own, once it is drawn a second time.
    fn shape(canvas: &mut Canvas, x: f64) {
        let mut path = Path::new();
        path.move_to(Point::new(10.0, 0.0));
        for corner in 1..300 {
            let angle = std::f64::consts::TAU * f64::from(corner) / 300.0;
            path.line_to(Point::new(10.0 * angle.cos(), 10.0 * angle.sin()));
        }
        path.close();
        canvas.save();
        canvas.translate(x, 60.0);
        canvas.draw_path(&path, &Paint::fill(Color::RED).with_shared_edges(true));
        canvas.restore();
    }

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let (first, kept) = {
        let mut writer = owner.writer();
        let first = chunk_of(&mut writer, 2, |canvas| shape(canvas, 20.0));
        let kept = chunk_of(&mut writer, 3, |canvas| {
            shape(canvas, 60.0);
            paint_triangle(canvas, Offset::new(80.0, 50.0));
        });
        (first, kept)
    };
    let one = publish_root(&mut owner, &[first, Arc::clone(&kept)], None);
    let second = chunk_of(&mut owner.writer(), 2, |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(10.0, 10.0, 20.0, 10.0),
            &Paint::fill(Color::BLUE),
        );
    });
    let two = publish_root(&mut owner, &[second, kept], None);

    let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    cached.keep_recorded_ir();
    draw_until_admitted(&mut cached, &one);
    full_frame(&mut cached, &one, FullReason::FirstFrame);
    let replayed = full_frame(&mut cached, &two, FullReason::FirstFrame);
    assert_eq!(replayed.counters.recording_cache_hits, 1);
    let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    fresh.keep_recorded_ir();
    let recorded = full_frame(&mut fresh, &two, FullReason::FirstFrame);
    assert_eq!(pixels_differing(&replayed.pixels, &recorded.pixels), 0);
}

/// Opaque strokes that cross themselves on the arc of `publish_root`'s clip of radius 12 in the
/// corner: in a colour, in a colour that replaces what is under it, and in a gradient.
fn paint_crossing_strokes(canvas: &mut Canvas) {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{BlendMode, Path, Shader, TileMode};

    let looped = |[x, y]: [f64; 2]| {
        let mut path = Path::new();
        path.move_to(Point::new(x - 8.0, y));
        path.line_to(Point::new(x + 20.0, y));
        path.line_to(Point::new(x + 20.0, y + 20.0));
        path.line_to(Point::new(x, y + 20.0));
        path.line_to(Point::new(x, y - 8.0));
        path
    };
    let stroke = Paint::stroke(Color::RED, 4.0).with_shared_edges(true);
    let ends = [Offset::ZERO, Offset::new(40.0, 0.0)];
    let gradient =
        Shader::linear_gradient(ends[0], ends[1], [Color::RED, Color::BLUE], TileMode::Clamp);
    canvas.draw_path(&looped([5.5, 5.5]), &stroke);
    let replacing = stroke.clone().with_blend_mode(BlendMode::Src);
    canvas.draw_path(&looped([4.0, 7.4]), &replacing);
    canvas.draw_path(&looped([7.4, 4.0]), &stroke.with_shader(gradient));
}

/// An opaque stroke that crosses itself takes a depth step under a clip that cuts pixels and none
/// under another (ADR-0481 §1), so a recording with one is made again where the clip it is entered
/// under cuts pixels otherwise than its own did, and is kept for it. A recording whose strokes take
/// their steps under every clip is replayed.
///
/// Red-check: let `ChunkRecording::stands_under` always answer `true`: the crossing blends twice.
#[test]
fn a_stroke_is_recorded_again_where_its_clip_begins_to_cut_pixels() {
    use flui_foundation::geometry::Point;
    use flui_layer::FullReason;
    use flui_painting::paint::PointMode;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let crossing_lines: fn(&mut Canvas) = |canvas| {
        let ends =
            [[0.0, 5.5], [40.0, 5.5], [5.5, 0.0], [5.5, 40.0]].map(|[x, y]| Point::new(x, y));
        canvas.draw_points_with_mode(
            PointMode::Lines,
            ends.to_vec(),
            &Paint::stroke(Color::RED, 4.0),
        );
    };
    let translucent: fn(&mut Canvas) = |canvas| {
        let paint = Paint::stroke(Color::RED.with_alpha(100), 4.0).with_shared_edges(true);
        let mut path = flui_painting::paint::Path::new();
        path.move_to(Point::new(0.0, 5.5));
        path.line_to(Point::new(30.0, 5.5));
        path.line_to(Point::new(5.5, 30.0));
        path.line_to(Point::new(5.5, 0.0));
        canvas.draw_path(&path, &paint);
    };
    type Painting = fn(&mut Canvas);
    type Radii = [Option<f64>; 2];
    let rows: [(&str, Painting, Radii, bool); 5] = [
        (
            "strokes entered under a clip",
            paint_crossing_strokes,
            [None, Some(12.0)],
            true,
        ),
        (
            "strokes entered from under one",
            paint_crossing_strokes,
            [Some(12.0), None],
            true,
        ),
        (
            "strokes under another clip",
            paint_crossing_strokes,
            [Some(12.0), Some(9.0)],
            false,
        ),
        (
            "crossing lines entered under a clip",
            crossing_lines,
            [None, Some(12.0)],
            true,
        ),
        (
            "a translucent stroke entered under one",
            translucent,
            [None, Some(12.0)],
            false,
        ),
    ];
    for (row, painting, radii, is_made_again) in rows {
        let mut owner = SceneOwner::new();
        let chunk = chunk_of(&mut owner.writer(), 2, painting);
        let [one, two] = radii.map(|radius| {
            let clip = radius.map(|radius| (0, radius));
            publish_root(&mut owner, &[Arc::clone(&chunk)], clip)
        });
        let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        recorded.keep_recorded_ir();
        draw_until_admitted(&mut cached, &one);
        full_frame(&mut cached, &one, FullReason::FirstFrame);

        let expected = full_frame(&mut recorded, &two, FullReason::DamageOff);
        let entered = full_frame(&mut cached, &two, FullReason::FirstFrame);
        let made_and_kept = |drawn: &Drawn| {
            let counters = &drawn.counters;
            (counters.chunks_recorded, counters.recording_cache_hits)
        };
        assert_eq!(
            pixels_differing(&entered.pixels, &expected.pixels),
            0,
            "{row}: the frame is the one recorded in place"
        );
        assert!(entered.ir == expected.ir, "{row}: and so are its draws");
        let again = if is_made_again { (1, 0) } else { (0, 1) };
        assert_eq!(made_and_kept(&entered), again, "{row}");

        draw_until_admitted(&mut cached, &two);
        let kept = full_frame(&mut cached, &two, FullReason::FirstFrame);
        assert_eq!(made_and_kept(&kept), (0, 1), "{row}: kept under its clip");
        assert_eq!(
            pixels_differing(&kept.pixels, &expected.pixels),
            0,
            "{row}: replayed"
        );
    }
}

/// A chunk moved by whole device pixels replays its recording with every
/// device position shifted, which is the IR recording it at the new position
/// builds (ADR-0304 §9). Each row draws one boundary of one chunk at one
/// offset and then at another, under a hard-edged clip or a device-pixel
/// ratio when it has one: one capture reads the cache, the other draws with
/// damage off and so records the chunk each frame. No scissor is in the key:
/// the splice applies the entry's and culls the glyphs outside it (ADR-0306
/// §2), so a chunk cut by a clip that moves with it and one moved under a
/// fixed clip both replay, and a chunk moved by a fraction of a pixel records
/// again. Text placed across 0, at a tie between subpixel bins and far from
/// 0 replays as it records. The frame that captures a chunk records every
/// glyph, the ones its scissor would cull too, so its IR can differ from the
/// frame drawn with damage off; its pixels do not.
#[test]
fn a_chunk_moved_by_whole_pixels_hits_the_recording_cache() {
    use flui_foundation::geometry::{Matrix4, Point, RRect, Radius};
    use flui_layer::{ClipRectLayer, Effect, FullReason, TransformLayer};
    use flui_painting::paint::{Clip, Path, Shader, TileMode};
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Painting = fn(&mut Canvas);
    // A hard-edged clip of the chunk: in the root, so the chunk moves under
    // it, or in the boundary, so it moves with the chunk.
    #[derive(Clone, Copy)]
    enum Cut {
        None,
        Fixed(Rect<f64>),
        Moving(Rect<f64>),
    }
    type Move = (f64, f64);
    struct MoveRow {
        row: &'static str,
        painting: Painting,
        cut: Cut,
        /// The boundary's offset in frame one and in frame two.
        before: Move,
        after: Move,
        /// Whether frame two replays the chunk.
        hits: bool,
        /// The device-pixel ratio the root scales by.
        ratio: f64,
        target: (u32, u32),
    }
    let row = |row, painting, before, after| MoveRow {
        row,
        painting,
        cut: Cut::None,
        before,
        after,
        hits: true,
        ratio: 1.0,
        target: (SIDE, SIDE),
    };
    let text: Painting = |canvas| paint_text(canvas, "Moved", Offset::new(2.0, 2.0));
    let shapes: Painting = |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 20.0, 10.0),
            &Paint::fill(Color::RED),
        );
        canvas.draw_rrect(
            RRect::from_rect_and_radius(
                Rect::from_xywh(0.0, 14.0, 20.0, 10.0),
                Radius::circular(4.0),
            ),
            &Paint::fill(Color::BLUE),
        );
        canvas.draw_circle(Point::new(30.0, 10.0), 6.0, &Paint::fill(Color::GREEN));
    };
    let rows = [
        row("text", text, (10.0, 20.0), (13.0, 17.0)),
        row(
            "a rect, a rounded rect and a circle",
            shapes,
            (10.0, 20.0),
            (14.0, 25.0),
        ),
        row(
            "a rotated rect and circle",
            |canvas| {
                canvas.save();
                canvas.translate(8.0, 4.0);
                canvas.rotate(0.5);
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 20.0, 10.0),
                    &Paint::fill(Color::RED),
                );
                canvas.draw_circle(Point::new(0.0, 0.0), 4.0, &Paint::fill(Color::BLUE));
                canvas.restore();
            },
            (20.0, 20.0),
            (17.0, 26.0),
        ),
        row(
            "rotated text",
            |canvas| {
                canvas.save();
                canvas.translate(8.0, 4.0);
                canvas.rotate(0.5);
                paint_text(canvas, "Moved", Offset::ZERO);
                canvas.restore();
            },
            (20.0, 20.0),
            (17.0, 26.0),
        ),
        row(
            "a gradient",
            |canvas| {
                paint_gradient(
                    canvas,
                    Rect::from_xywh(0.0, 0.0, 40.0, 8.0),
                    [Color::RED, Color::BLUE],
                );
            },
            (10.0, 20.0),
            (12.0, 29.0),
        ),
        row(
            "text in a gradient",
            |canvas| paint_gradient_text(canvas, "Moved", Offset::new(2.0, 2.0)),
            (10.0, 20.0),
            (13.0, 17.0),
        ),
        row(
            "rotated text in a gradient",
            |canvas| {
                canvas.save();
                canvas.translate(8.0, 4.0);
                canvas.rotate(0.5);
                paint_gradient_text(canvas, "Moved", Offset::ZERO);
                canvas.restore();
            },
            (20.0, 20.0),
            (17.0, 26.0),
        ),
        row(
            "a gradient on a rounded rect and on a path",
            |canvas| {
                let rect = Rect::from_xywh(0.0, 0.0, 40.0, 12.0);
                let shader = Shader::linear_gradient(
                    Offset::new(0.0, 0.0),
                    Offset::new(40.0, 0.0),
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                );
                canvas.draw_rrect(
                    RRect::from_rect_and_radius(rect, Radius::circular(5.0)),
                    &Paint::fill(Color::WHITE).with_shader(shader.clone()),
                );
                let mut path = Path::new();
                path.move_to(Point::new(0.0, 16.0));
                path.line_to(Point::new(30.0, 16.0));
                path.line_to(Point::new(15.0, 34.0));
                path.close();
                let paint = Paint::fill(Color::WHITE).with_shader(shader);
                canvas.draw_path(&path, &paint);
                // From triangles, which one that shares its edges is drawn from.
                canvas.translate(4.0, 3.0);
                canvas.draw_path(&path, &paint.with_shared_edges(true));
            },
            (10.0, 20.0),
            (13.0, 26.0),
        ),
        row(
            "a radial and a sweep gradient",
            |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 24.0, 24.0),
                    &Paint::fill(Color::WHITE).with_shader(Shader::radial_gradient(
                        Offset::new(12.0, 12.0),
                        12.0,
                        [Color::RED, Color::BLUE],
                        TileMode::Clamp,
                        None,
                        None,
                    )),
                );
                canvas.draw_rect(
                    Rect::from_xywh(30.0, 0.0, 24.0, 24.0),
                    &Paint::fill(Color::WHITE).with_shader(Shader::sweep_gradient(
                        Offset::new(42.0, 12.0),
                        [Color::RED, Color::GREEN, Color::BLUE],
                        TileMode::Clamp,
                        0.0,
                        std::f64::consts::TAU,
                    )),
                );
            },
            (10.0, 20.0),
            (15.0, 17.0),
        ),
        row(
            "two shadows and an arc",
            |canvas| {
                // A rectangle and a rounded rect each take the analytic
                // shadow instance, which a moved chunk shifts.
                canvas.draw_shadow(
                    &Path::rectangle(Rect::from_xywh(4.0, 4.0, 20.0, 12.0)),
                    Color::BLACK,
                    4.0,
                );
                let rounded = Path::from_rrect(RRect::from_rect_and_radius(
                    Rect::from_xywh(4.0, 24.0, 20.0, 12.0),
                    Radius::circular(3.0),
                ));
                canvas.draw_shadow(&rounded, Color::BLACK, 4.0);
                canvas.draw_arc(
                    Rect::from_xywh(30.0, 0.0, 20.0, 20.0),
                    0.0,
                    2.0,
                    true,
                    &Paint::fill(Color::GREEN),
                );
            },
            (10.0, 20.0),
            (14.0, 27.0),
        ),
        row(
            "a path",
            |canvas| paint_triangle(canvas, Offset::new(2.0, 2.0)),
            (10.0, 20.0),
            (7.0, 21.0),
        ),
        row(
            "an image",
            |canvas| paint_image(canvas, Rect::from_xywh(0.0, 0.0, 8.0, 8.0)),
            (10.0, 20.0),
            (15.0, 18.0),
        ),
        row(
            "text at a fractional offset",
            text,
            (10.25, 20.5),
            (13.25, 17.5),
        ),
        row(
            "shapes at a fractional offset",
            shapes,
            (10.375, 20.75),
            (6.375, 23.75),
        ),
        row(
            "shapes moved up and left",
            shapes,
            (30.0, 30.0),
            (25.0, 24.0),
        ),
        row("text up across 0", text, (10.0, -1.5), (10.0, -3.5)),
        row("text down across 0", text, (10.0, -3.5), (10.0, -1.5)),
        row("text left across 0", text, (-1.125, 20.0), (-2.125, 20.0)),
        row(
            "text left across 0 at a tie",
            text,
            (-1.375, 20.0),
            (-2.375, 20.0),
        ),
        MoveRow {
            target: (4224, 32),
            ..row(
                "text moved far right",
                text,
                (6.374_877_929_687_5, 4.0),
                (4_102.374_877_929_687_5, 4.0),
            )
        },
        MoveRow {
            target: (64, 1088),
            ..row(
                "text just above a row, moved far down",
                // Its offset would round onto the row at 1044 pixels.
                |canvas| {
                    let y = 3.0 - 2.0_f64.powi(-25) - 2.0_f64.powi(-45);
                    paint_text(canvas, "Moved", Offset::new(2.0, y));
                },
                (10.0, 20.0),
                (10.0, 1_044.0),
            )
        },
        MoveRow {
            target: (1152, 32),
            ..row(
                "text just below a bin edge, moved far right",
                // Its offset would round onto the bin edge at 1024 pixels.
                |canvas| {
                    let x = 2.125 - 2.0_f64.powi(-28) - 2.0_f64.powi(-45);
                    paint_text(canvas, "Moved", Offset::new(x, 2.0));
                },
                (10.0, 4.0),
                (1_034.0, 4.0),
            )
        },
        MoveRow {
            ratio: 2.0,
            ..row("text at a ratio of 2", text, (10.0, 20.0), (13.0, 17.0))
        },
        MoveRow {
            ratio: 1.25,
            ..row(
                "shapes at a ratio of 1.25",
                shapes,
                (8.0, 16.0),
                (12.0, 12.0),
            )
        },
        MoveRow {
            ratio: 1.25,
            ..row("text at a ratio of 1.25", text, (8.0, 16.0), (12.0, 12.0))
        },
        MoveRow {
            cut: Cut::Fixed(Rect::from_xywh(4.0, 4.0, 120.0, 120.0)),
            ..row(
                "text under a clip that holds it",
                text,
                (24.0, 20.0),
                (27.0, 17.0),
            )
        },
        MoveRow {
            cut: Cut::Fixed(Rect::from_xywh(0.0, 0.0, 40.0, 128.0)),
            ..row("text a fixed clip cuts", text, (24.0, 20.0), (27.0, 17.0))
        },
        MoveRow {
            cut: Cut::Moving(Rect::from_xywh(0.0, 0.0, 30.0, 40.0)),
            ..row(
                "text a clip moving with it cuts",
                text,
                (24.0, 20.0),
                (27.0, 17.0),
            )
        },
        MoveRow {
            hits: false,
            ..row(
                "text moved by half a pixel",
                text,
                (10.0, 20.0),
                (10.5, 20.0),
            )
        },
        // A path no analytic shadow fits is a draw item of its own, which
        // seals the segment the cache captures from, so its chunk records
        // again, as a chunk holding any other draw item does (ADR-0428).
        MoveRow {
            hits: false,
            ..row(
                "a blurred path shadow",
                |canvas| {
                    let mut path = Path::new();
                    path.add_rect(Rect::from_xywh(4.0, 4.0, 20.0, 12.0));
                    canvas.draw_shadow(&path, Color::BLACK, 4.0);
                },
                (10.0, 20.0),
                (14.0, 27.0),
            )
        },
    ];
    for MoveRow {
        row,
        painting,
        cut,
        before,
        after,
        hits,
        ratio,
        target,
    } in rows
    {
        let surface = SurfaceKey {
            size: target,
            generation: flui_foundation::SurfaceGeneration::ZERO,
        };
        let place = |writer: &mut SceneWriter<'_>, node, (x, y): Move| {
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(x, y)).expect("a finite offset"),
            });
        };
        let clipped = |content: &mut flui_layer::ContentBuilder, rect| {
            content.push_effect(
                Effect::from(ClipRectLayer::new(rect, Clip::HardEdge)),
                RenderId::new(1),
                0,
            );
        };
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let node = writer.mint_node();
        let mut content = BoundaryContent::builder();
        if let Cut::Moving(rect) = cut {
            clipped(&mut content, rect);
        }
        content.chunk(chunk_of(&mut writer, 2, painting));
        if let Cut::Moving(_) = cut {
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        let mut top = BoundaryContent::builder();
        let scaled = ratio != 1.0;
        if scaled {
            top.push_effect(
                Effect::from(TransformLayer::at_rest(Matrix4::scaling(ratio, ratio, 1.0))),
                RenderId::new(3),
                0,
            );
        }
        if let Cut::Fixed(rect) = cut {
            clipped(&mut top, rect);
        }
        top.slot(node);
        if let Cut::Fixed(_) = cut {
            top.pop_effect();
        }
        if scaled {
            top.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(top.finish()),
        });
        place(&mut writer, node, before);
        owner.apply(surface).expect("the boundary applies");
        let one = owner.current().clone();
        place(&mut owner.writer(), node, after);
        owner.apply(surface).expect("the move applies");
        let two = owner.current().clone();

        let mut cached = renderer.retained_capture(target).expect("capture");
        cached.keep_recorded_ir();
        let mut recorded = renderer.retained_capture(target).expect("capture");
        recorded.keep_recorded_ir();
        draw_until_admitted(&mut cached, &one);
        let cached_one = full_frame(&mut cached, &one, FullReason::FirstFrame);
        let recorded_one = full_frame(&mut recorded, &one, FullReason::DamageOff);
        assert_eq!(
            pixels_differing(&cached_one.pixels, &recorded_one.pixels),
            0,
            "{row}: precondition: both captures draw the first frame alike"
        );
        let cached_two = full_frame(&mut cached, &two, FullReason::FirstFrame);
        let recorded_two = full_frame(&mut recorded, &two, FullReason::DamageOff);
        assert_eq!(
            (
                cached_two.counters.chunks_recorded,
                cached_two.counters.recording_cache_hits
            ),
            if hits { (0, 1) } else { (1, 0) },
            "{row}: the moved chunk replays only when its key holds"
        );
        assert_eq!(
            recorded_two.counters.recording_cache_hits, 0,
            "{row}: with damage off the cache is not read"
        );
        assert!(
            cached_two.ir == recorded_two.ir,
            "{row}: the replayed IR is the one recorded at the new position ({} and {} bytes)",
            cached_two.ir.len(),
            recorded_two.ir.len()
        );
        assert_eq!(
            pixels_differing(&cached_two.pixels, &recorded_two.pixels),
            0,
            "{row}: the replayed frame draws as the recorded one"
        );
        assert_ne!(
            pixels_differing(&cached_one.pixels, &cached_two.pixels),
            0,
            "{row}: precondition: the move shows"
        );
    }
}

/// A fill of the whole target records the target's size, so a chunk drawn
/// at one size and then at another records again at the second and fills
/// it, as a fresh renderer does.
#[test]
fn a_target_fill_drawn_at_a_new_size_fills_the_new_size() {
    use flui_painting::paint::BlendMode;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let fill = chunk_of(&mut owner.writer(), 2, |canvas| {
        canvas.draw_color(Color::RED, BlendMode::SrcOver);
    });
    let scene = Scene::from_version(publish_root(&mut owner, &[fill], None));
    renderer
        .render_scene(&scene, (32, 32))
        .expect("the small frame renders");
    let large = renderer
        .render_scene(&scene, (64, 64))
        .expect("the large frame renders");
    let fresh = crate::tests::support::renderer_or_skip()
        .expect("a second renderer on the same device")
        .render_scene(&scene, (64, 64))
        .expect("the fresh frame renders");
    let corner = ((63 * 64 + 63) * 4) as usize;
    assert_eq!(&large[corner..corner + 4], &RED, "the far corner is filled");
    assert_eq!(pixels_differing(&large, &fresh), 0);
}

/// A chunk drawn on the frame that admits it while the glyph atlas was too
/// full to place a glyph it
/// asked for is not kept: the next frame records it again, with its glyphs,
/// replays the other chunks, and draws what a fresh renderer draws.
#[test]
fn a_chunk_drawn_without_a_glyph_is_recorded_again() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The two chunks of the mixed scene that draw text.
    const TEXT_CHUNKS: u64 = 2;
    let version = mixed_scene();
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.keep_recorded_ir();
    capture.hold_glyph_atlas_full(true);
    draw_until_admitted(&mut capture, &version);
    let first = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(first.counters.chunks_recorded, MIXED_CHUNKS);
    capture.hold_glyph_atlas_full(false);
    let second = full_frame(&mut capture, &version, FullReason::FirstFrame);
    assert_eq!(
        (
            second.counters.chunks_recorded,
            second.counters.recording_cache_hits
        ),
        (TEXT_CHUNKS, MIXED_CHUNKS - TEXT_CHUNKS),
        "the text chunks record again, the others replay"
    );
    let mut fresh = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    fresh.keep_recorded_ir();
    let oracle = full_frame(&mut fresh, &version, FullReason::FirstFrame);
    assert_ne!(
        pixels_differing(&first.pixels, &oracle.pixels),
        0,
        "precondition: the first frame drew without its glyphs"
    );
    assert_eq!(pixels_differing(&second.pixels, &oracle.pixels), 0);
}

/// A cache over its budget evicts, in each frame, what that frame's
/// recordings push out and touches nothing else: with 1 000 and with 10 000
/// recordings kept, the frames that recolour one box and admit its new
/// version evict and touch as
/// many entries of the cache at both sizes, counted by the cache's index and
/// recency list themselves, so no walk of what it keeps goes uncounted.
#[test]
fn a_cache_over_its_budget_looks_only_at_what_each_frame_evicts() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    const UPDATES: usize = 4;
    // Per size, each update's (entries looked at, evictions of its last
    // frame).
    let mut work = Vec::new();
    for kept in [1_000, 10_000] {
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let cell = writer.mint_node();
        let mut content = BoundaryContent::builder();
        for index in 0..kept {
            content.chunk(chunk_of(&mut writer, index + 2, |canvas| {
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
                    &Paint::fill(Color::GREEN),
                );
            }));
        }
        content.slot(cell);
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        publish(&mut writer, cell, kept, Color::RED);
        writer.push(SceneOp::Place {
            node: cell,
            placement: Placement::try_new(Offset::new(64.0, 64.0)).expect("a finite offset"),
        });
        owner.apply(SURFACE).expect("the scene applies");

        // Full frames until every chunk is kept: a frame tracks at most
        // `CANDIDATES` keys, so the larger scene takes more of them.
        let mut first = None;
        for _ in 0..8 {
            apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
            capture
                .render_scene(&Scene::from_version(owner.current().clone()))
                .expect("the first frames render");
            if capture.recording_cache_work().0 == kept + 1 {
                first = Some(capture.counters());
                break;
            }
        }
        let first = first.expect("every chunk is kept within a few frames");
        // Full from here on: each recording the cell adds pushes one out.
        // The budget bounds every class, the frame's own targets included:
        // the first frames' bytes and the two retained images the frames
        // from the warm-up on keep, which no order evicts.
        let retained_images = 2 * u64::from(SIDE) * u64::from(SIDE) * 4;
        capture.set_memory_budget(first.memory.total() + retained_images);
        capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        capture
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the warm-up renders");
        let _ = capture.recording_cache_work();

        let frames: Vec<(u64, u64)> = (0..UPDATES)
            .map(|update| {
                let mut writer = owner.writer();
                let color = [Color::BLUE, Color::RED][update % 2];
                publish(&mut writer, cell, kept, color);
                owner.apply(SURFACE).expect("a recolour applies");
                // The cell is drawn on the frames that admit its new
                // version, the last of which keeps it and evicts.
                let damage = owner.patch_damage();
                let mut visits = 0;
                let mut evictions = 0;
                for _ in 0..DRAWS_TO_ADMIT {
                    apply(&mut capture, damage);
                    capture
                        .render_scene(&Scene::from_version(owner.current().clone()))
                        .expect("the update renders");
                    let counters = capture.counters();
                    assert_eq!(counters.chunks_recorded, 1, "only the cell records");
                    visits += capture.recording_cache_work().1;
                    evictions = counters.recording_cache_evictions;
                }
                (visits, evictions)
            })
            .collect();
        for &(visits, evictions) in &frames {
            assert!(evictions > 0, "the cache is over its budget: {frames:?}");
            assert!(
                visits < 64,
                "a frame touches a few entries of the cache, at {kept}: {frames:?}"
            );
        }
        work.push(frames);
    }
    assert_eq!(work[0], work[1], "the work is the same at both sizes");
}

/// A slot that draws another scene owner's version drops, in that frame, the
/// recordings of the owner it drew before: a tree that was unmounted does not
/// keep its recordings until the budget evicts them. A new version of the
/// same owner keeps the recordings of its unchanged chunks.
#[test]
fn a_slot_that_draws_another_owners_version_drops_the_first_owners_recordings() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Each version is drawn on the frames that admit its chunks.
    let draw = |version: SceneVersion| {
        for _ in 0..DRAWS_TO_ADMIT {
            renderer
                .render_scene(&Scene::from_version(version.clone()), (SIDE, SIDE))
                .expect("the frame renders");
        }
        renderer.context().kept_recordings()
    };
    let first = Row::new([Color::RED; 4]);
    assert_eq!(draw(first.version()), Some(4), "the first owner's boxes");
    let mut second = Row::new([Color::BLUE; 4]);
    assert_eq!(
        draw(second.version()),
        Some(4),
        "the second owner's boxes, and none of the first's"
    );
    let _ = second.recolor(1, Color::GREEN);
    assert_eq!(
        draw(second.version()),
        Some(4),
        "recolouring one box evicts its old content version on admission"
    );
    renderer.detach_slot();
    assert_eq!(
        renderer.context().kept_recordings(),
        Some(0),
        "a detached slot's owner is drawn by no slot"
    );
    drop(first);
}

/// The capture, which owns its painter, plans its frames as a target that
/// owns one must: a frame of another scene owner's version drops the
/// recordings of the owner drawn before.
#[test]
fn a_renderer_frame_of_another_owners_version_drops_the_first_owners_recordings() {
    use flui_layer::FullReason;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    for (row, colors) in [("the first owner", Color::RED), ("the second", Color::BLUE)] {
        let owner = Row::new([colors; 4]);
        for _ in 0..DRAWS_TO_ADMIT {
            apply(&mut capture, DamageRegion::Full(FullReason::FirstFrame));
            capture
                .render_scene(&Scene::from_version(owner.version()))
                .expect("the frame renders");
        }
        assert_eq!(capture.recording_cache_work().0, 4, "{row}'s boxes alone");
    }
}

/// The height of a row of [`ScrolledList`], in device pixels.
const ROW_HEIGHT: f64 = 20.0;
/// The width of [`ScrolledList`]'s target.
const LIST_WIDTH: u32 = 96;
/// Where the clip of [`ScrolledList`] begins: inside a row, so its edges
/// cut the rows they cross.
const CLIP_TOP: f64 = 7.0;

/// A list of `rows` boundaries `ROW_HEIGHT` apart, each a box and a label in
/// one chunk, in a list boundary scrolled under a clip of `visible` rows
/// fixed in the root, whose top and bottom edges cut a row each and the
/// glyphs of its label.
struct ScrolledList {
    owner: SceneOwner,
    list: SceneNodeId,
    surface: SurfaceKey,
}

impl ScrolledList {
    fn new(visible: usize, rows: usize) -> Self {
        use flui_layer::{ClipRectLayer, Effect};
        use flui_painting::paint::Clip;

        let height = visible as f64 * ROW_HEIGHT;
        let surface = SurfaceKey {
            size: (LIST_WIDTH, (height + 2.0 * CLIP_TOP) as u32),
            generation: flui_foundation::SurfaceGeneration::ZERO,
        };
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let list = writer.mint_node();
        let mut items = BoundaryContent::builder();
        for index in 0..rows {
            let node = writer.mint_node();
            items.slot(node);
            let mut canvas = Canvas::new();
            let shade = [Color::rgb(255, 230, 200), Color::rgb(200, 230, 255)][index % 2];
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(LIST_WIDTH) - 8.0, ROW_HEIGHT - 2.0),
                &Paint::fill(shade),
            );
            paint_text(&mut canvas, &format!("Row {index}"), Offset::new(16.0, 2.0));
            let mut content = BoundaryContent::builder();
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(index + 10),
                0,
                writer.next_content_version().expect("a content version"),
                canvas.finish(),
            )));
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(0.0, index as f64 * ROW_HEIGHT))
                    .expect("a finite offset"),
            });
        }
        writer.push(SceneOp::Publish {
            node: list,
            content: Arc::new(items.finish()),
        });
        let mut top = BoundaryContent::builder();
        top.push_effect(
            Effect::from(ClipRectLayer::new(
                Rect::from_xywh(0.0, CLIP_TOP, f64::from(LIST_WIDTH), height),
                Clip::HardEdge,
            )),
            RenderId::new(1),
            0,
        );
        top.slot(list);
        top.pop_effect();
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(top.finish()),
        });
        writer.push(SceneOp::Place {
            node: list,
            placement: Placement::try_new(Offset::ZERO).expect("a finite offset"),
        });
        owner.apply(surface).expect("the list applies");
        Self {
            owner,
            list,
            surface,
        }
    }

    /// Scrolls the list `offset` device pixels down its rows and answers the
    /// damage of the patch.
    fn scroll_to(&mut self, offset: f64) -> DamageRegion {
        let mut writer = self.owner.writer();
        writer.push(SceneOp::Place {
            node: self.list,
            placement: Placement::try_new(Offset::new(0.0, -offset)).expect("a finite offset"),
        });
        self.owner.apply(self.surface).expect("the scroll applies");
        self.owner.patch_damage()
    }

    fn version(&self) -> SceneVersion {
        self.owner.current().clone()
    }
}

/// A list scrolled by whole pixels under a fixed clip replays every row it
/// kept from the recording cache, the rows the clip's edges cut included:
/// the scissor is applied at the splice, not keyed (ADR-0306 §2). A frame,
/// full or partial, enters no row the clip hides whole, so a row records
/// only on the draws that admit it after the scroll brings it under the
/// clip. Each frame draws, pixel for pixel, what a capture that records
/// every chunk draws, the glyphs of a row captured while the clip cut it
/// and scrolled into view since included.
///
/// Red-check: with the scissor in the key, the rows each frame brings under
/// an edge record again; with the glyphs a captured chunk's scissor hides
/// culled from its recording, a row scrolled into view lacks them.
#[test]
fn scroll_one_row_under_fixed_clip() {
    const VISIBLE: usize = 10;
    const FRAMES: usize = 40;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (row, step) in [("one row a frame", ROW_HEIGHT), ("one pixel a frame", 1.0)] {
        let rows = VISIBLE + 4 + (FRAMES as f64 * step / ROW_HEIGHT).ceil() as usize;
        let mut list = ScrolledList::new(VISIBLE, rows);
        let size = list.surface.size;
        let mut cached = renderer.retained_capture(size).expect("capture");
        let mut recorded = renderer.retained_capture(size).expect("capture");
        recorded.keep_recorded_ir();
        let first = list.version();
        for capture in [&mut cached, &mut recorded] {
            apply(
                capture,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
            );
            capture
                .render_scene(&Scene::from_version(first.clone()))
                .expect("the first frame renders");
        }
        // At most one row enters under the clip's bottom edge a frame, and a
        // row records on the draws that admit it and never after.
        let admit = u64::from(DRAWS_TO_ADMIT);
        let entered = (FRAMES as f64 * step / ROW_HEIGHT).ceil() as u64 + 1;
        let mut recorded_after_capture = 0;
        for frame in 1..=FRAMES {
            let damage = list.scroll_to(frame as f64 * step);
            let version = list.version();
            apply(&mut cached, damage);
            cached
                .render_scene(&Scene::from_version(version.clone()))
                .expect("a scrolled frame renders");
            full_frame(&mut recorded, &version, flui_layer::FullReason::DamageOff);
            // The full frame after the first draws, and so captures, every
            // row the clip shows or cuts, the cut ones with part of their
            // labels outside it, which a capture that culls by its scissor
            // would keep none of. From then on those rows replay, and a row
            // the scroll brings under the clip records until it is admitted.
            let counters = cached.counters();
            if frame + 1 == usize::from(DRAWS_TO_ADMIT) {
                assert_eq!(
                    counters.chunks_recorded,
                    VISIBLE as u64 + 1,
                    "{row}: precondition: the capture frame draws the rows the clip shows or cuts"
                );
            }
            if frame >= usize::from(DRAWS_TO_ADMIT) {
                assert!(
                    counters.recording_cache_hits + counters.chunks_recorded > VISIBLE as u64,
                    "{row}, frame {frame}: precondition: every row the clip shows is drawn \
                     ({counters:?})"
                );
                assert!(
                    counters.chunks_recorded <= admit,
                    "{row}, frame {frame}: only the rows the scroll brought in record \
                     ({counters:?})"
                );
                recorded_after_capture += counters.chunks_recorded;
            }
            let pixels = cached.read_rgba().expect("readback");
            assert_eq!(
                pixels_differing(&pixels, &recorded.read_rgba().expect("readback")),
                0,
                "{row}, frame {frame}: the scrolled frame draws as one that records every row"
            );
        }
        assert!(
            recorded_after_capture <= admit * entered,
            "{row}: every row replays once admitted, the cut ones included \
             ({recorded_after_capture} recorded for {entered} rows brought in)"
        );
    }
}

/// One chunk drawn under two clips, each cutting its text on another side,
/// is kept once and spliced under each: its recording holds every glyph,
/// and each splice culls the ones outside its own scissor, which is the IR
/// and the pixels a frame that records the chunk twice builds (ADR-0306 §2).
///
/// Red-check: with the scissor in the key the chunk is kept twice; with the
/// cull left at recording, the glyphs the first clip hides are missing
/// under the second; with no cull at the splice the IR keeps them.
#[test]
fn a_chunk_under_two_clips_draws_each_from_one_recording() {
    use flui_layer::{ClipRectLayer, Effect, FullReason};
    use flui_painting::paint::Clip;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let chunk = chunk_of(&mut writer, 2, |canvas| {
        paint_text(canvas, "Clipped", Offset::new(2.0, 2.0));
    });
    let nodes = [writer.mint_node(), writer.mint_node()];
    let mut top = BoundaryContent::builder();
    // The text spans about 10 to 60 pixels across: the first clip keeps its
    // left part, the second its right part.
    for (index, (&node, clip)) in nodes
        .iter()
        .zip([
            Rect::from_xywh(0.0, 0.0, 30.0, 50.0),
            Rect::from_xywh(30.0, 50.0, 98.0, 78.0),
        ])
        .enumerate()
    {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(&chunk));
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        writer.push(SceneOp::Place {
            node,
            placement: Placement::try_new(Offset::new(8.0, 8.0 + 52.0 * index as f64))
                .expect("a finite offset"),
        });
        top.push_effect(
            Effect::from(ClipRectLayer::new(clip, Clip::HardEdge)),
            RenderId::new(10 + index),
            0,
        );
        top.slot(node);
        top.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(top.finish()),
    });
    owner.apply(SURFACE).expect("the root applies");
    let version = owner.current().clone();

    let mut cached = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    cached.keep_recorded_ir();
    let mut recorded = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    recorded.keep_recorded_ir();
    draw_until_admitted(&mut cached, &version);
    full_frame(&mut cached, &version, FullReason::FirstFrame);
    assert_eq!(
        cached.recording_cache_work().0,
        1,
        "one recording serves both clips"
    );
    let spliced = full_frame(&mut cached, &version, FullReason::FirstFrame);
    let fresh = full_frame(&mut recorded, &version, FullReason::DamageOff);
    assert_eq!(
        (
            spliced.counters.chunks_recorded,
            spliced.counters.recording_cache_hits
        ),
        (0, 2),
        "the chunk is spliced under each clip"
    );
    assert!(
        spliced.ir == fresh.ir,
        "each splice culls as recording under its clip does ({} and {} bytes)",
        spliced.ir.len(),
        fresh.ir.len()
    );
    assert_eq!(pixels_differing(&spliced.pixels, &fresh.pixels), 0);
    let inked = |pixels: &[u8], rows: std::ops::Range<u32>, columns: std::ops::Range<u32>| {
        rows.flat_map(|y| columns.clone().map(move |x| (x, y)))
            .any(|(x, y)| px(pixels, x, y) != WHITE)
    };
    assert!(
        inked(&fresh.pixels, 8..30, 10..30) && inked(&fresh.pixels, 60..82, 30..70),
        "precondition: each clip shows a part of the text"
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
