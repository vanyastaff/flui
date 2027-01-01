//! How much a frame does: the chunks it records, its passes, copies, masks and pipelines.

use super::*;

/// A frame counts what its walk and recording did (ADR-0304 §9): a full
/// frame whose surface holds every box enters every boundary and records
/// every chunk, asking the cull once for each box and never for the chunk of one, which
/// lands whole, a partial frame over one box enters the root and that box, asks the
/// cull about the root's four slots alone, since the box lies in its damage, and records its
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
    // is tested once, and lands on it whole, so no chunk is.
    expected_full.cull_tests = 4;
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
    expected_partial.cull_tests = 4;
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
    use flui_layer::{BackdropFilterLayer, EffectLayer};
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
                EffectLayer::from(BackdropFilterLayer::new(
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
