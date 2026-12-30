//! Record-side draw accumulation: `DrawBatcher` owns the two mutable, non-GPU
//! assets used only while recording, the `tessellator` (lyon) and the
//! `path_cache` (tessellations keyed by path and scale).
//!
//! For each record call the caller (`FramePainter`) passes in the draw state
//! and the accumulation target as borrowed parameters:
//! - `target: &mut RecordTarget`: the open segment, the draw order its sealed
//!   predecessors stand in, and the pool a seal takes the next segment from
//! - `state: &GpuStateStack`: read-only transform/scissor queries
//!
//! This borrow seam lets the painter borrow its batcher, its target and its
//! state stack at once. Layer opacity never reaches the batcher: a
//! translucent layer records into its own group and is composited at replay.
//!
//! # Shader dispatch
//!
//! `dispatch_shader` (gradient and shader fills for rect, rrect and circle, and
//! the tessellated outline of a shaded path) lives on `DrawBatcher`, as does
//! `draw_box_shadow`. Each takes `(&mut RecordTarget, &GpuStateStack, ...)`
//! through the same seam. `draw_path` owns the tessellation-cache hit and miss
//! logic; `draw_vertices` (`vertices.rs`) owns the per-vertex colour and uv assembly and the
//! expansion of a strip or a fan into its triangle list.
//!
//! # Invariants
//!
//! - Every seal of the open segment is [`RecordTarget::seal`], and its
//!   successor comes from the pool: a warm frame seals without allocating.
//! - A draw under a mode the device mixes with a copy of what is under it is a
//!   segment of its own, and seals the open one before it.
//! - Scissor coalescing reads `state.current_scissor()` as a `Copy` value at
//!   the moment of the draw.
//! - Opacity is baked at record time: the `FramePainter` shim reads it before
//!   the batcher call, ahead of any change to the compositor stack.
//! - Recording allocates nothing per draw beyond the segment's own growth.

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

use crate::{
    record::budget::RecordingBudget,
    record::command_ir::{
        AdvancedShapeOp, BackdropOp, DrawItem, DrawRun, DrawSegment, PathShadowOp, SealedSegment,
        Silhouette, TessEdges, TessellatedBatch,
    },
    record::path_cache::PathCache,
    record::ramps::Ramps,
    record::run_order::RunOrder,
    record::shadow_sheet::SheetTile,
    record::spatial::IsolatedSurface,
    record::state_stack::GpuStateStack,
    record::tessellator::Tessellator,
    record::vertex::Vertex,
    resources::{generation::Generation, recency::EntryId},
    shaders::keys::{BlendSources, PipelineKey},
};

mod bands;
pub(crate) mod corners;
mod elliptical_rings;
mod frame_fills;
pub(crate) use frame_fills::FillRoute;
mod gradients;
use gradients::ShaderGeometry;
pub(crate) use gradients::{
    GRADIENT_STOPS_PER_SEGMENT, MAX_GRADIENT_STOPS, gradient_rule, validate_gradient_payload,
};
#[cfg(all(test, feature = "testing"))]
pub(crate) use text::COLOR_MAX_DEVICE_SIZE;
pub(crate) use text::{GlyphDraw, GlyphInk, ParagraphDrawn, field_quad_bounds, outside_scissor};
mod images;
mod mesh_gradients;
pub(crate) use images::ExternalTexturePlacement;
mod lines;
mod paths;
#[cfg(test)]
mod pixel_edges;
mod rings;
pub(crate) use rings::stroked_or_blurred_ring;
mod shader_fills;
mod shadows;
mod shapes;
pub(crate) use shapes::{arc_draws, arc_path};
mod text;
mod vertices;

/// How many segments, and how many pairs of path shadow buffers, a
/// [`SegmentPool`] keeps between recordings.
pub(crate) const MAX_RECYCLED_SEGMENTS: usize = 32;

/// The recordings of frames that are done, whose buffers the next recording
/// fills in place of new ones.
///
/// A painter takes a segment out as it records and gives a frame's items back
/// once they are replayed ([`Self::recycle_draw_items`]). The replay between
/// the two borrows them and knows no pool.
pub(crate) struct SegmentPool {
    #[expect(
        clippy::vec_box,
        reason = "DrawSegment is > 1 KiB and moves into SealedSegment without re-boxing on warm frames"
    )]
    pub(crate) segments: Vec<Box<DrawSegment>>,
    pub(crate) path_shadow_buffers: Vec<(
        crate::record::budget::BudgetVec<Vertex>,
        crate::record::budget::BudgetVec<u32>,
    )>,
    /// The scratch of [`Self::join_runs`].
    run_order: RunOrder,
    /// The items that [`super::layer_share`] and [`super::content_place`] put in another order, while they do.
    pub(crate) moved: Vec<DrawItem>,
    /// The tiles of the path shadows [`super::content_place`] is putting in one sheet.
    pub(crate) shadow_tiles: Vec<SheetTile>,
}

impl SegmentPool {
    pub(crate) fn new() -> Self {
        Self {
            segments: Vec::with_capacity(4),
            path_shadow_buffers: Vec::with_capacity(4),
            run_order: RunOrder::default(),
            moved: Vec::new(),
            shadow_tiles: Vec::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.segments.clear();
        self.segments.shrink_to_fit();
        self.path_shadow_buffers.clear();
        self.path_shadow_buffers.shrink_to_fit();
        self.run_order.release();
        self.shadow_tiles = Vec::new();
        self.moved = Vec::new();
    }

    /// Whether draws keep the slot of a clip that holds them whole, to compare with.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn keep_every_slot(&mut self, keep: bool) {
        self.run_order.keeps_every_slot = keep;
    }

    /// Whether each draw keeps the scissor it was recorded under, to compare with.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn keep_every_scissor(&mut self, keep: bool) {
        self.run_order.keeps_every_scissor = keep;
    }

    /// Joins the runs of every segment in `items` ([`RunOrder::join`]), those
    /// of nested groups and surfaces included, once the frame is recorded.
    ///
    /// Not where a segment is sealed: a list that faults takes the segment it
    /// began in back out of the order and cuts it to the runs it held there
    /// (`FramePainter::rewind_to`), which a join would have merged.
    pub(crate) fn join_runs(&mut self, items: &mut [DrawItem]) {
        for_each_segment(items, &mut |segment| segment.join_runs(&mut self.run_order));
    }

    pub(crate) fn park_segment(&mut self, mut segment: Box<DrawSegment>) {
        if self.segments.len() < MAX_RECYCLED_SEGMENTS {
            segment.clear_for_reuse(crate::record::budget::RecordingBudget::default_frame());
            self.segments.push(segment);
        }
    }

    /// Takes the oldest parked segment that already retains heap arena capacity,
    /// falling back to the oldest empty shell when only cold shells are parked.
    pub(crate) fn take_segment(&mut self) -> Option<Box<DrawSegment>> {
        if self.segments.is_empty() {
            return None;
        }
        let idx = self
            .segments
            .iter()
            .position(|seg| seg.has_retained_capacity())
            .unwrap_or(0);
        Some(self.segments.remove(idx))
    }

    /// Takes the oldest parked segment only when it already retains heap arena
    /// capacity.
    pub(crate) fn take_warm_segment(&mut self) -> Option<Box<DrawSegment>> {
        let idx = self
            .segments
            .iter()
            .position(|seg| seg.has_retained_capacity())?;
        Some(self.segments.remove(idx))
    }

    /// A parked vertex and index buffer pair, emptied onto `budget`, or a new
    /// empty pair when none is parked.
    pub(crate) fn take_path_shadow_buffers(
        &mut self,
        budget: &mut crate::record::budget::RecordingBudget,
    ) -> (
        crate::record::budget::BudgetVec<Vertex>,
        crate::record::budget::BudgetVec<u32>,
    ) {
        if let Some((mut vertices, mut indices)) = self.path_shadow_buffers.pop() {
            vertices.reset_with_budget(budget);
            indices.reset_with_budget(budget);
            (vertices, indices)
        } else {
            (
                crate::record::budget::BudgetVec::new(),
                crate::record::budget::BudgetVec::new(),
            )
        }
    }

    pub(crate) fn park_path_shadow_buffers(
        &mut self,
        mut vertices: crate::record::budget::BudgetVec<Vertex>,
        mut indices: crate::record::budget::BudgetVec<u32>,
    ) {
        if self.path_shadow_buffers.len() < MAX_RECYCLED_SEGMENTS {
            let mut parked = crate::record::budget::RecordingBudget::default_frame();
            vertices.reset_with_budget(&mut parked);
            indices.reset_with_budget(&mut parked);
            self.path_shadow_buffers.push((vertices, indices));
        }
    }

    /// Parks the buffers of `silhouette`; the tiles of one are the path cache's.
    pub(crate) fn park_silhouette(&mut self, silhouette: Silhouette) {
        match silhouette {
            Silhouette::Triangles { vertices, indices } => {
                self.park_path_shadow_buffers(vertices, indices);
            }
            Silhouette::Tiles { .. } => {}
        }
    }

    /// Takes back the segments and path shadow buffers `items` hold, those of
    /// nested layers, image filters and live surfaces included, up to
    /// [`MAX_RECYCLED_SEGMENTS`] of each. Recorded items end here whether they
    /// were replayed, refused by the replay or left out of the frame; the
    /// replay only reads them.
    pub(crate) fn recycle_draw_items(
        &mut self,
        items: impl IntoIterator<Item = crate::record::command_ir::DrawItem>,
    ) {
        use crate::record::command_ir::DrawItem;

        for item in items {
            match item {
                DrawItem::Segment(sealed) => self.park_segment(sealed.into_boxed()),
                DrawItem::OpacityLayer(layer) => {
                    self.recycle_draw_items(layer.items);
                    self.park_segment(layer.final_segment.into_boxed());
                }
                DrawItem::AdvancedShape(op) => self.park_segment(op.segment.into_boxed()),
                DrawItem::PathShadow(op) => {
                    self.park_silhouette(op.silhouette);
                }
                DrawItem::Filter(op) => {
                    self.recycle_draw_items(op.items);
                    self.park_segment(op.input.into_boxed());
                }
                DrawItem::Spatial(op) => {
                    for surface in op.payload.into_surfaces() {
                        self.recycle_surface(surface);
                    }
                }
                DrawItem::Backdrop(_) => {}
            }
        }
    }

    /// Takes back what a surface recorded apart from the frame holds, as
    /// [`Self::recycle_draw_items`] does.
    pub(crate) fn recycle_surface(&mut self, surface: IsolatedSurface) {
        self.recycle_draw_items(surface.items);
        self.park_segment(surface.final_segment.into_boxed());
    }

    /// The segment that takes an open segment's place: a parked one cleared
    /// for reuse onto `budget`, or a new one on `budget` when none is parked.
    pub(crate) fn successor(&mut self, budget: RecordingBudget) -> Box<DrawSegment> {
        if let Some(mut recycled) = self.take_segment() {
            recycled.clear_for_reuse(budget);
            recycled
        } else {
            Box::new(DrawSegment::with_budget(budget))
        }
    }
}

/// Where a draw is recorded: the open segment, the order its sealed
/// predecessors and the other draw items stand in, and the pool a seal takes
/// the next segment from.
pub(crate) struct RecordTarget<'a> {
    pub(crate) segment: &'a mut Box<DrawSegment>,
    pub(crate) order: &'a mut Vec<DrawItem>,
    pub(crate) pool: &'a mut SegmentPool,
    pub(crate) ramps: &'a mut Ramps,
    /// What modes the device draws in the pass of their neighbours.
    pub(crate) blends: BlendSources,
}

impl RecordTarget<'_> {
    /// Seals the open segment into the order and opens its successor from the
    /// pool, on the same budget.
    ///
    /// A segment that records nothing stays open, since the order has no use for
    /// an empty one; its clip table starts over, because no draw names an entry
    /// of it, so a seal always leaves a table with room. A segment that holds only
    /// a recording error is not empty: it is pushed, and replay reports its error.
    pub(crate) fn seal(&mut self) {
        if self.segment.is_empty() {
            self.segment.clip_table.clear();
        } else {
            self.push_open_segment();
        }
    }

    /// Adds `item`, which draws in passes of its own, to the order, after what is recorded so far. A
    /// pane that reads nothing drawn is left, with the panes before it, to the segment after it.
    pub(crate) fn push_apart(&mut self, item: DrawItem) {
        self.seal();
        if !matches!(&item, DrawItem::Backdrop(pane) if !reads_what_is_drawn(pane, self.order)) {
            self.close();
        }
        self.order.push(item);
    }

    /// Seals the open segment where no draw of the order can follow in its pass: before an item that
    /// draws in passes of its own, and at the end of the order or of a rect of a partial frame.
    ///
    /// An empty one is pushed too where the order ends in two panes that the lowering has it draw in
    /// its pass ([`SealedSegment::show_beneath`]): the last of them reads nothing that is drawn.
    pub(crate) fn close(&mut self) {
        self.seal();
        if let [before @ .., DrawItem::Backdrop(_), DrawItem::Backdrop(last)] =
            self.order.as_slice()
            && !reads_what_is_drawn(last, &self.order[..=before.len()])
        {
            self.push_open_segment();
        }
    }

    /// Adds the items of a layer that composites nothing of its own. The panes they begin with join the
    /// ones the order ends in, as they would had the layer not been opened.
    pub(crate) fn extend(&mut self, items: Vec<DrawItem>) {
        let mut items = items.into_iter().peekable();
        while let Some(pane) = items.next_if(|item| matches!(item, DrawItem::Backdrop(_))) {
            self.push_apart(pane);
        }
        if (items.peek()).is_some_and(|item| !matches!(item, DrawItem::Segment(_))) {
            self.close();
        }
        self.order.extend(items);
    }

    fn push_open_segment(&mut self) {
        let successor = self.pool.successor(self.segment.budget.clone());
        let completed = std::mem::replace(self.segment, successor);
        self.order.push(DrawItem::Segment(completed.seal_boxed()));
    }
}

/// Whether `pane` reads what was drawn before it: the first of its group does. `earlier` is the order
/// it follows.
fn reads_what_is_drawn(pane: &BackdropOp, earlier: &[DrawItem]) -> bool {
    pane.group.is_none()
        || !(earlier.iter().rev())
            .any(|item| matches!(item, DrawItem::Backdrop(one) if pane.is_in_the_group_of(one)))
}

/// What [`for_each_draw`] meets: the draws of a segment, or a shape or a path shadow on its own.
enum Drawn<'a> {
    Segment(&'a mut SealedSegment),
    /// The one shape of a [`DrawItem::AdvancedShape`].
    Apart(&'a SealedSegment),
    PathShadow(&'a PathShadowOp),
}

/// Calls `visit` with every segment, shape apart and path shadow in `items`, in order, those of nested
/// groups and surfaces included.
fn for_each_draw(items: &mut [DrawItem], visit: &mut impl FnMut(Drawn<'_>)) {
    for item in items {
        match item {
            DrawItem::Segment(segment) => visit(Drawn::Segment(segment)),
            DrawItem::PathShadow(op) => visit(Drawn::PathShadow(op)),
            DrawItem::OpacityLayer(layer) => {
                for_each_draw(&mut layer.items, visit);
                visit(Drawn::Segment(&mut layer.final_segment));
            }
            DrawItem::Filter(op) => {
                for_each_draw(&mut op.items, visit);
                visit(Drawn::Segment(&mut op.input));
            }
            DrawItem::Spatial(op) => {
                for surface in op.payload.surfaces_mut() {
                    for_each_draw(&mut surface.items, visit);
                    visit(Drawn::Segment(&mut surface.final_segment));
                }
            }
            DrawItem::AdvancedShape(op) => visit(Drawn::Apart(&op.segment)),
            DrawItem::Backdrop(_) => {}
        }
    }
}

/// Calls `visit` with every segment in `items`, in order, those of nested
/// groups and surfaces included, and not a shape apart, which is one draw.
fn for_each_segment(items: &mut [DrawItem], visit: &mut impl FnMut(&mut SealedSegment)) {
    for_each_draw(items, &mut |drawn| {
        if let Drawn::Segment(segment) = drawn {
            visit(segment);
        }
    });
}

/// Visits, by their place in the path cache, the tiles that `items` draw whatever draws the
/// other paths of the frame: those without anti-aliasing, those a fill by an image or a program
/// covers, those of a shape mixed with a copy of what is under it, and those a path shadow is cut
/// from.
pub(crate) fn for_each_lasting_tiles(
    items: &mut [DrawItem],
    visit: &mut impl FnMut(EntryId, Generation),
) {
    for_each_draw(items, &mut |drawn| match drawn {
        Drawn::Segment(segment) => {
            for path in segment.hard_tile_batches() {
                visit(path.slot, path.generation);
            }
            for path in segment.tiled_shader_fills() {
                visit(path.slot, path.generation);
            }
        }
        // Its foreground is a pass of its own, which its tiles draw at one sample.
        Drawn::Apart(segment) => {
            for path in segment
                .smooth_tile_batches()
                .chain(segment.hard_tile_batches())
            {
                visit(path.slot, path.generation);
            }
        }
        Drawn::PathShadow(op) => {
            if let Silhouette::Tiles {
                slot, generation, ..
            } = op.silhouette
            {
                visit(slot, generation);
            }
        }
    });
}

/// Owns the tessellator and per-frame geometry caches used during draw recording.
///
/// Separated from `FramePainter` so the record-side mutable state (`tessellator`,
/// `path_cache`) can be borrowed independently from the
/// flush-side state (`texture_batch`) and the [`RecordTarget`] a draw records
/// into (`current_segment`, `draw_order`, `segment_pool`). See the module-level
/// doc for the borrow seam contract.
pub(crate) struct DrawBatcher {
    /// Lyon-based path tessellator for complex shapes.
    pub(crate) tessellator: Tessellator,

    /// Per-frame tessellation cache: avoids re-tessellating identical paths within
    /// a frame.
    pub(crate) path_cache: PathCache,

    /// Reusable scratch buffer for gradient-shaded mesh vertex positions.
    pub(super) scratch_positions: Vec<[f32; 2]>,

    /// Reusable scratch buffer for a vertex mesh's triangle list: a list's whole
    /// triangles, or the triangles a strip or a fan expands to.
    pub(super) scratch_indices: Vec<u32>,

    /// Reusable list of a frame's fills, for the frame drawn from triangles.
    fill_copies: Vec<frame_fills::FillCopies>,

    /// Reusable deduplication map for 3D live `DisplayList` surfaces.
    pub(crate) spatial_dedup: rustc_hash::FxHashMap<super::spatial::SharedSurfaceKey, u16>,

    /// Recycled isolated 2D state stacks for live 3D surface recording.
    pub(crate) isolated_state: Vec<(GpuStateStack, crate::record::compositor::LayerCompositor)>,
}

// GPU rendering routinely converts between f32/u8/u32 for pixel coordinates,
// color channels, and buffer indices. These truncations are intentional.
impl DrawBatcher {
    /// Construct a `DrawBatcher` with the same cache capacities used by the
    /// original `FramePainter::with_shared_device`.
    pub(crate) fn new() -> Self {
        Self {
            tessellator: Tessellator::new(),
            // MemoryLedger (ADR-0461) bounds total geometry bytes and evicts
            // idle entries after 120 draws; 4096 entries prevents LRU thrashing
            // on dense icon/chart/SVG frames while `PathCache::with_hasher`
            // keeps initial allocation capped at 512 slots.
            path_cache: PathCache::new(4096),
            scratch_positions: Vec::new(),
            scratch_indices: Vec::new(),
            fill_copies: Vec::new(),
            spatial_dedup: rustc_hash::FxHashMap::default(),
            isolated_state: Vec::new(),
        }
    }

    /// Release the scratch containers.
    pub(crate) fn reclaim_scratch(&mut self) {
        self.fill_copies = Vec::new();
        self.spatial_dedup.clear();
        self.spatial_dedup.shrink_to_fit();
        self.isolated_state.clear();
        self.isolated_state.shrink_to_fit();
    }

    // ===== Segment accumulation primitives =====

    /// Fast-path SDF clip interning from `state`: returns `0` in one 4-byte load
    /// when no SDF clip is active, avoiding a copy of the 80-byte `ClipSlot`.
    #[inline]
    pub(crate) fn intern_state_clip(target: &mut RecordTarget<'_>, state: &GpuStateStack) -> u32 {
        if !state.has_sdf_clip() {
            return 0;
        }
        Self::intern_clip(target, state.active_clip())
    }

    /// Interns `clip` into the open segment's clip table, sealing the segment
    /// first if its table is full. Returns the slot index (`0` for unclipped).
    #[cold]
    pub(crate) fn intern_clip(
        target: &mut RecordTarget<'_>,
        clip: crate::record::clip_slot::ClipSlot,
    ) -> u32 {
        if let Some(id) = target.segment.clip_table.intern(clip) {
            return id;
        }
        target.seal();
        target
            .segment
            .clip_table
            .intern(clip)
            .expect("BUG: fresh segment clip table always admits one entry")
    }

    /// Classify whether a tessellated stroke with `effective_paint` (after
    /// `effective_stroke_paint`) under `state` requires single-coverage depth
    /// testing (ADR-0481 §1).
    pub(crate) fn classify_stroke_coverage(
        effective_paint: &flui_painting::paint::Paint,
        state: &GpuStateStack,
        blends: BlendSources,
    ) -> crate::device::samples::SingleCoverage {
        use crate::device::samples::SingleCoverage;
        use flui_painting::paint::Shader;

        if effective_paint.mask_filter.is_some() {
            return SingleCoverage::NotNeeded;
        }
        if let Some(Shader::Image(_) | Shader::Fragment(_)) = &effective_paint.shader {
            return SingleCoverage::Required;
        }
        let is_same_twice = match effective_paint.blend_mode {
            BlendMode::Dst | BlendMode::Clear | BlendMode::Src => true,
            // A mode drawn apart is drawn `SrcOver` there.
            mode if mode == BlendMode::SrcOver || !blends.draws_in_place(mode) => {
                stroke_source_is_opaque(effective_paint)
            }
            _ => false,
        };
        if is_same_twice && !state.is_cut() {
            SingleCoverage::NotNeeded
        } else {
            SingleCoverage::Required
        }
    }

    /// Classify a tessellated draw (fill or stroke) with `effective_paint`
    /// under `state` (ADR-0481 §1). Fills are always `SingleCoverage::NotNeeded`.
    pub(crate) fn classify_tessellated_coverage(
        effective_paint: &flui_painting::paint::Paint,
        state: &GpuStateStack,
        blends: BlendSources,
    ) -> crate::device::samples::SingleCoverage {
        if effective_paint.style != flui_painting::paint::PaintStyle::Stroke {
            return crate::device::samples::SingleCoverage::NotNeeded;
        }
        Self::classify_stroke_coverage(effective_paint, state, blends)
    }

    /// Whether a stroked draw under `paint` (after applying
    /// `effective_stroke_paint`) and `state` requires single-coverage depth
    /// testing (ADR-0481 §1).
    pub(crate) fn stroke_requires_single_coverage(
        paint: &flui_painting::paint::Paint,
        state: &GpuStateStack,
        blends: BlendSources,
    ) -> bool {
        let stroke_cow: std::borrow::Cow<'_, flui_painting::paint::Paint> =
            if paint.style == flui_painting::paint::PaintStyle::Stroke {
                std::borrow::Cow::Borrowed(paint)
            } else {
                let mut p = paint.clone();
                p.style = flui_painting::paint::PaintStyle::Stroke;
                std::borrow::Cow::Owned(p)
            };
        let effective = paths::effective_stroke_paint(stroke_cow.as_ref(), state);
        Self::classify_stroke_coverage(effective.as_ref(), state, blends)
            == crate::device::samples::SingleCoverage::Required
    }

    /// Appends triangles in device space to the open segment under `key`.
    ///
    /// A shape under a mode the device draws in place ([`BlendSources::draws_in_place`]) is a
    /// draw of the segment's pass in the order it was recorded in, whatever the mode: no run
    /// joins an earlier one past it (`RunOrder::join`). One under another mode is recorded
    /// `SrcOver` in a segment of its own, which replay draws apart and mixes with a copy of what
    /// is under it (`DrawItem::AdvancedShape`); its segment is sealed before.
    ///
    /// A mesh with a vertex that is not finite, as a transform past the `f32` range leaves
    /// it, draws nothing: the check reads the device-space positions the GPU would.
    pub(crate) fn add_tessellated_with_key(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        key: PipelineKey,
        single_coverage: crate::device::samples::SingleCoverage,
        edges: TessEdges,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        if indices.is_empty() {
            return;
        }

        if !target.blends.draws_in_place(key.blend_mode()) {
            // What precedes the shape is drawn before the pixels under it are copied.
            target.seal();
            let clip_for_isolated = state.active_clip();
            let Some((shape_segment, device_bounds)) =
                target.segment.try_record_sibling(|shape_segment| {
                    // Indices reference vertices[0..], so base_index = 0.
                    shape_segment
                        .vertices
                        .extend(&mut shape_segment.budget, vertices);
                    if !shape_segment
                        .vertices
                        .iter()
                        .all(Vertex::has_finite_position)
                    {
                        return None;
                    }
                    let device_bounds = vertices_aabb(&shape_segment.vertices);
                    shape_segment
                        .indices
                        .extend_from_slice(&mut shape_segment.budget, indices);
                    shape_segment.tess_batches.push(
                        &mut shape_segment.budget,
                        TessellatedBatch {
                            pipeline_key: PipelineKey::alpha_blend(),
                            scissor: state.current_scissor(),
                            index_start: 0,
                            index_count: indices.len() as u32,
                            clip: clip_for_isolated,
                            single_coverage,
                            edges,
                        },
                    );
                    shape_segment.record_run(DrawRun::Tess(0..1), state.clip_chain_ref());
                    Some(device_bounds)
                })
            else {
                return;
            };

            target.push_apart(DrawItem::AdvancedShape(AdvancedShapeOp {
                segment: shape_segment.seal(),
                mode: key.blend_mode(),
                device_bounds,
                stage: None,
            }));

            return;
        }

        let vertex_start = target.segment.vertices.len();
        let base_index = vertex_start as u32;
        let index_start = target.segment.indices.len() as u32;

        target
            .segment
            .vertices
            .extend(&mut target.segment.budget, vertices);
        if !target.segment.vertices[vertex_start..]
            .iter()
            .all(Vertex::has_finite_position)
        {
            target
                .segment
                .vertices
                .truncate(&mut target.segment.budget, vertex_start);
            return;
        }
        target.segment.indices.extend(
            &mut target.segment.budget,
            indices.iter().map(|&i| i + base_index),
        );

        let index_count = indices.len() as u32;

        target.segment.push_tess_batch(
            TessellatedBatch {
                pipeline_key: key,
                scissor: state.current_scissor(),
                index_start,
                index_count,
                clip: state.active_clip(),
                single_coverage,
                edges,
            },
            state.clip_chain_ref(),
            None,
        );
    }

    /// Apply the current world transform to every vertex position in `vertices`
    /// (already tessellated in local space) and submit to the tessellated batch.
    ///
    /// `shape.wgsl` only converts px→clip via the viewport uniform; it has no
    /// model-matrix uniform, so the CPU must bake the transform at record time.
    pub(crate) fn submit_transformed_geometry(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        key: PipelineKey,
        single_coverage: crate::device::samples::SingleCoverage,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        let transform = state.current_transform();
        let m00 = transform.x_axis.x;
        let m01 = transform.x_axis.y;
        let m10 = transform.y_axis.x;
        let m11 = transform.y_axis.y;
        let tx = transform.w_axis.x;
        let ty = transform.w_axis.y;
        let vertices = vertices.into_iter().map(|mut v| {
            let x = v.position[0];
            let y = v.position[1];
            v.position = [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty];
            v
        });
        Self::add_tessellated_with_key(
            target,
            state,
            vertices,
            indices,
            key,
            single_coverage,
            TessEdges::Free,
        );
    }

    /// Prime the tessellator's flatten tolerance from the current CTM max-basis
    /// length.  Must be called immediately before any `tessellate_*` invocation.
    pub(crate) fn prime_tessellator_scale(&mut self, state: &GpuStateStack) {
        self.tessellator.set_max_scale(state.max_scale());
    }
}

// ─── Module-level helpers ─────────────────────────────────────────────────────

/// Compute the axis-aligned bounding box of a slice of device-space [`Vertex`]
/// positions.
///
/// Returns an empty rect at the origin if `vertices` is empty (cannot happen in
/// practice: `add_tessellated_with_key` returns early on empty indices before
/// this is called).
///
/// The AABB is used by `flush_advanced_layer` to determine `device_bounds` for
/// the backdrop-copy region and the `src_uv` remap.
fn vertices_aabb(vertices: &[Vertex]) -> Rect<f64> {
    if vertices.is_empty() {
        return Rect::from_xywh(0.0, 0.0, 0.0, 0.0);
    }

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;

    for v in vertices {
        let x = v.position[0];
        let y = v.position[1];
        if x < min_x {
            min_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if x > max_x {
            max_x = x;
        }
        if y > max_y {
            max_y = y;
        }
    }

    Rect::from_ltrb(
        f64::from(min_x),
        f64::from(min_y),
        f64::from(max_x),
        f64::from(max_y),
    )
}

/// Whether a stroke paint's effective source alpha is `1.0` everywhere
/// (ADR-0481 §1).
fn stroke_source_is_opaque(paint: &flui_painting::paint::Paint) -> bool {
    use flui_painting::paint::Shader;
    let Some(raw) = &paint.shader else {
        return paint.color.is_opaque();
    };
    match raw {
        Shader::Solid { color } => color.is_opaque(),
        Shader::LinearGradient { ramp, .. }
        | Shader::RadialGradient { ramp, .. }
        | Shader::SweepGradient { ramp, .. } => {
            paint.color.is_opaque() && ramp.stops().iter().all(|stop| stop.color.is_opaque())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws that intern a clip and then record nothing (a paragraph of
    /// spaces, a paragraph culled glyph by glyph) fill the clip table of a
    /// segment that stays empty. The next clip seals, and the seal leaves a
    /// table with room.
    ///
    /// Red-check: return from `RecordTarget::seal` for an empty segment
    /// without clearing its clip table, and the last intern panics.
    /// ```diff
    /// src/record/batches.rs
    /// -            self.segment.clip_table.clear();
    /// ```
    #[test]
    fn a_full_clip_table_of_an_empty_segment_takes_the_next_clip() {
        let clip = |x: f32| {
            let bounds = flui_foundation::geometry::Rect::from_xywh(f64::from(x), 0.0, 10.0, 10.0);
            crate::record::clip_slot::ClipSlot::rrect(
                flui_foundation::geometry::RRect::from_rect_circular(bounds, 2.0),
                &glam::DMat4::IDENTITY,
                false,
            )
            .expect("a box of ten by ten has a slot")
        };
        let mut segment = Box::new(DrawSegment::new());
        let mut order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let mut x = 0.0_f32;
        while target.segment.clip_table.can_intern(clip(x)) {
            DrawBatcher::intern_clip(&mut target, clip(x));
            x += 1.0;
        }
        assert!(target.segment.is_empty(), "no draw was recorded");

        let id = DrawBatcher::intern_clip(&mut target, clip(x));

        assert_ne!(id, 0, "the clip has an entry of its own");
        assert!(order.is_empty(), "an empty segment is not pushed");
    }

    /// A dense frame of 1000 distinct static paths stays resident in
    /// `DrawBatcher`'s `PathCache` without LRU thrashing.
    #[test]
    fn dense_static_paths_fit_without_thrashing_the_cache() {
        use flui_foundation::geometry::Point;
        use flui_painting::{
            paint::{Paint, Path},
            styling::Color,
        };

        let mut batcher = DrawBatcher::new();
        let paint = Paint::fill(Color::BLACK);
        let paths: Vec<Path> = (0..1000_u32)
            .map(|i| {
                let x = f64::from(i);
                let mut p = Path::new();
                p.move_to(Point::new(x, 0.0));
                p.line_to(Point::new(x + 10.0, 2.0));
                p.line_to(Point::new(x + 4.0, 10.0));
                p.close();
                p
            })
            .collect();

        for p in &paths {
            let key = batcher.path_cache.key(p, &paint, 1.0);
            batcher
                .path_cache
                .insert(&key, &[[0.0, 0.0], [10.0, 2.0], [4.0, 10.0]], &[0, 1, 2]);
        }

        assert_eq!(batcher.path_cache.len(), 1000);
        for p in &paths {
            let key = batcher.path_cache.key(p, &paint, 1.0);
            assert!(
                batcher.path_cache.get(&key).is_some(),
                "all 1000 paths must remain cached without eviction"
            );
        }
    }
}
