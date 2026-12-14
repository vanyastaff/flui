//! Record-side draw accumulation: `DrawBatcher` owns the two mutable, non-GPU
//! assets used only while recording, the `tessellator` (lyon) and the
//! `path_cache` (tessellations keyed by path and scale).
//!
//! For each record call the caller (`FramePainter`) passes in the draw state
//! and the accumulation targets as plain borrowed parameters:
//! - `segment: &mut DrawSegment`      — current accumulation buffer
//! - `draw_order: &mut Vec<DrawItem>` — ordered list of sealed segments
//! - `state: &GpuStateStack`          — read-only transform/scissor queries
//! - `opacity: f32`                   — current opacity, read before the call
//!
//! This borrow seam lets the painter borrow its batcher, segment, draw order
//! and state stack at once; reading `opacity` into an `f32` local before the
//! call keeps the layer compositor from being borrowed across the batcher
//! invocation.
//!
//! # Shader dispatch
//!
//! `dispatch_shader` (gradient and shader fills for rect, rrect and circle, and
//! the tessellated outline of a shaded path) lives on `DrawBatcher`, as do the
//! gradient methods (`draw_gradient_rect`, `draw_sweep_gradient_rect`) and
//! `draw_inset_shadow`. Each takes `(&mut DrawSegment, &GpuStateStack, ...)` through
//! the same seam. `draw_path` owns the tessellation-cache hit and miss logic;
//! `draw_vertices` owns the per-vertex colour and uv assembly and the u16→u32
//! index conversion.
//!
//! # Invariants
//!
//! - A non-`SrcOver` segment is sealed in `add_tessellated_with_key`, right
//!   after its batch entry is appended, through `&mut draw_order`.
//! - Scissor coalescing reads `state.current_scissor()` as a `Copy` value at
//!   the moment of the draw.
//! - Opacity is baked at record time: the `FramePainter` shim reads it before
//!   the batcher call, ahead of any change to the compositor stack.
//! - Recording allocates nothing per draw beyond the segment's own growth.

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

use crate::{
    pipelines::variants::PipelineKey,
    record::command_ir::{
        AdvancedShapeOp, DrawItem, DrawRun, DrawSegment, SsaaPathOp, TessellatedBatch,
    },
    record::path_cache::PathCache,
    record::state_stack::GpuStateStack,
    record::tessellator::Tessellator,
    record::vertex::Vertex,
};

mod bands;
mod gradients;
pub(crate) use gradients::MAX_GRADIENT_STOPS;
use gradients::ShaderGeometry;
pub(crate) use text::{GlyphCull, GlyphInk, field_quad_bounds, outside_scissor};
mod images;
pub(crate) use images::ExternalTexturePlacement;
mod paths;
#[cfg(test)]
mod pixel_edges;
mod shapes;
mod text;

/// Pool of pre-allocated `DrawSegment` arenas and `SsaaPathOp` vertex/index
/// buffers recycled across flushes and frames with zero heap allocations.
pub(crate) struct SegmentPool {
    #[expect(
        clippy::vec_box,
        reason = "DrawSegment is > 1 KiB and moves into SealedSegment without re-boxing on warm frames"
    )]
    pub(crate) segments: Vec<Box<DrawSegment>>,
    pub(crate) ssaa_buffers: Vec<(
        crate::record::budget::BudgetVec<Vertex>,
        crate::record::budget::BudgetVec<u32>,
    )>,
}

impl SegmentPool {
    pub(crate) fn new() -> Self {
        Self {
            segments: Vec::with_capacity(4),
            ssaa_buffers: Vec::with_capacity(4),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.segments.clear();
        self.segments.shrink_to_fit();
        self.ssaa_buffers.clear();
        self.ssaa_buffers.shrink_to_fit();
    }

    pub(crate) fn park_segment(&mut self, mut segment: Box<DrawSegment>) {
        if self.segments.len() < crate::painter::MAX_RECYCLED_SEGMENTS {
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
    pub(crate) fn take_ssaa_buffers(
        &mut self,
        budget: &mut crate::record::budget::RecordingBudget,
    ) -> (
        crate::record::budget::BudgetVec<Vertex>,
        crate::record::budget::BudgetVec<u32>,
    ) {
        if let Some((mut vertices, mut indices)) = self.ssaa_buffers.pop() {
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

    pub(crate) fn park_ssaa_buffers(
        &mut self,
        mut vertices: crate::record::budget::BudgetVec<Vertex>,
        mut indices: crate::record::budget::BudgetVec<u32>,
    ) {
        if self.ssaa_buffers.len() < crate::painter::MAX_RECYCLED_SEGMENTS {
            let mut parked = crate::record::budget::RecordingBudget::default_frame();
            vertices.reset_with_budget(&mut parked);
            indices.reset_with_budget(&mut parked);
            self.ssaa_buffers.push((vertices, indices));
        }
    }

    pub(crate) fn finish_current_segment(
        &mut self,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
    ) {
        if segment.is_empty() && segment.recording_result().is_ok() {
            return;
        }
        if let Some(mut recycled) = self.take_segment() {
            recycled.clear_for_reuse(segment.budget.clone());
            std::mem::swap(&mut *recycled, segment);
            if recycled.is_empty() {
                self.park_segment(recycled);
            } else {
                draw_order.push(DrawItem::Segment(recycled.seal_boxed()));
            }
        } else {
            DrawBatcher::finish_current_segment(segment, draw_order);
        }
    }

    pub(crate) fn finish_boxed_segment(
        &mut self,
        current_segment: &mut Box<DrawSegment>,
        draw_order: &mut Vec<DrawItem>,
    ) {
        if current_segment.is_empty() && current_segment.recording_result().is_ok() {
            return;
        }
        if let Some(mut replacement) = self.take_segment() {
            replacement.clear_for_reuse(current_segment.budget.clone());
            let completed = std::mem::replace(current_segment, replacement);
            if completed.is_empty() {
                self.park_segment(completed);
            } else {
                draw_order.push(DrawItem::Segment(completed.seal_boxed()));
            }
        } else {
            DrawBatcher::finish_current_segment(current_segment, draw_order);
        }
    }
}

/// Owns the tessellator and per-frame geometry caches used during draw recording.
///
/// Separated from `FramePainter` so the record-side mutable state (`tessellator`,
/// `path_cache`) can be borrowed independently from the
/// flush-side state (`texture_batch`) and the draw accumulation targets
/// (`current_segment`, `draw_order`).  See the module-level doc for the borrow
/// seam contract.
pub(crate) struct DrawBatcher {
    /// Lyon-based path tessellator for complex shapes.
    pub(crate) tessellator: Tessellator,

    /// Per-frame tessellation cache: avoids re-tessellating identical paths within
    /// a frame.
    pub(crate) path_cache: PathCache,

    /// Recycled `DrawSegment` and `SsaaPathOp` arenas.
    pub(crate) pool: SegmentPool,

    /// Reusable scratch buffer for gradient-shaded mesh vertex positions.
    pub(super) scratch_positions: Vec<[f32; 2]>,

    /// Reusable scratch buffer for `u16 -> u32` widened vertex indices.
    pub(super) scratch_indices: Vec<u32>,

    /// Reusable deduplication map for 3D live `DisplayList` surfaces.
    pub(crate) spatial_dedup: rustc_hash::FxHashMap<(usize, u32, u32, [u8; 4]), u16>,

    /// Recycled isolated 2D state stacks for live 3D surface recording.
    pub(crate) isolated_state: Vec<(GpuStateStack, crate::layers::compositor::LayerCompositor)>,
}

// GPU rendering routinely converts between f32/u8/u32 for pixel coordinates,
// color channels, and buffer indices. These truncations are intentional.
impl DrawBatcher {
    /// Construct a `DrawBatcher` with the same cache capacities used by the
    /// original `FramePainter::with_shared_device`.
    pub(crate) fn new() -> Self {
        Self {
            tessellator: Tessellator::new(),
            path_cache: PathCache::new(512),
            pool: SegmentPool::new(),
            scratch_positions: Vec::new(),
            scratch_indices: Vec::new(),
            spatial_dedup: rustc_hash::FxHashMap::default(),
            isolated_state: Vec::new(),
        }
    }

    /// Release pooled segments and scratch containers.
    pub(crate) fn reclaim_scratch(&mut self) {
        self.pool.clear();
        self.spatial_dedup.clear();
        self.spatial_dedup.shrink_to_fit();
        self.isolated_state.clear();
        self.isolated_state.shrink_to_fit();
    }

    /// Reclaim tessellation cache and, on `Critical`, segment/scratch pools.
    pub(crate) fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.path_cache.reclaim(level);
        if level != flui_foundation::memory::MemoryPressureLevel::Moderate {
            self.reclaim_scratch();
        }
    }

    // ===== Segment accumulation primitives =====

    /// Fast-path SDF clip interning from `state`: returns `0` in one 1-byte load
    /// when no SDF clip is active, avoiding 72-byte `ResolvedClip` construction.
    #[inline]
    pub(crate) fn intern_state_clip(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
    ) -> u32 {
        if !state.has_sdf_clip() {
            return 0;
        }
        Self::intern_clip(segment, draw_order, state.active_clip())
    }

    /// Optional-order variant of [`Self::intern_state_clip`] used by gradient recorders.
    #[inline]
    pub(crate) fn intern_optional_state_clip(
        segment: &mut DrawSegment,
        draw_order: Option<&mut Vec<DrawItem>>,
        state: &GpuStateStack,
    ) -> u32 {
        if !state.has_sdf_clip() {
            return 0;
        }
        match draw_order {
            Some(order) => Self::intern_clip(segment, order, state.active_clip()),
            None => segment.clip_table.intern(state.active_clip()).unwrap_or(0),
        }
    }

    /// Interns `clip` into `segment.clip_table`, sealing `segment` first if its
    /// table is full. Returns the slot index (`0` for unclipped).
    #[cold]
    pub(crate) fn intern_clip(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        clip: crate::record::state_stack::ResolvedClip,
    ) -> u32 {
        if let Some(id) = segment.clip_table.intern(clip) {
            return id;
        }
        Self::finish_current_segment(segment, draw_order);
        segment
            .clip_table
            .intern(clip)
            .expect("BUG: fresh segment clip table always admits one entry")
    }

    /// Seal `segment` and push it onto `draw_order`, then start a fresh empty
    /// segment.  An empty segment is never pushed (avoids empty GPU passes).
    ///
    /// This is the **single place** that performs `current_segment → draw_order`
    /// promotion.  Every seal — whether triggered by an explicit Z-interleave
    /// (an ordered backdrop), by the non-`SrcOver` draw-order
    /// contract in [`DrawBatcher::add_tessellated_with_key`], or by the final
    /// flush before GPU submission — routes through here.
    ///
    /// The successor is [`DrawSegment::empty_successor`]: zero-capacity arenas
    /// that carry the frame budget on, so a seal allocates nothing and the
    /// next batch grows its arenas on first push.
    pub(crate) fn finish_current_segment(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
    ) {
        // The completed data moves out in O(1); `segment` becomes the
        // zero-capacity successor.
        let replacement = segment.empty_successor();
        let completed = std::mem::replace(segment, replacement);
        if !completed.is_empty() {
            draw_order.push(DrawItem::Segment(completed.seal()));
        }
        // An empty `completed` is dropped here: it holds no data and no
        // capacity worth recycling.
    }

    /// Append tessellated vertices/indices to `segment` under the given pipeline
    /// key, starting a new `TessellatedBatch` on a key or scissor change.
    ///
    /// # Draw-order contract for non-`SrcOver` blend modes
    ///
    /// After appending a non-`SrcOver` entry the segment is immediately sealed.
    /// This guarantees the blend-mode shape flushes **after** any instanced draws
    /// recorded into the same segment, which is required for destructive modes
    /// (Clear, DstOut, Src, SrcIn, DstIn, SrcOut, SrcAtop, DstAtop, Xor).
    /// `SrcOver` shapes do not trigger a split; the common path has zero overhead.
    ///
    /// # Advanced (dst-read) blend diversion
    ///
    /// Advanced blend modes (W3C compositing modes: Multiply, Screen, Overlay, …)
    /// cannot be expressed as fixed-function blends and require a backdrop copy at
    /// replay time.  When `key.blend_mode().is_advanced()` is true:
    ///
    /// 1. The current `segment` (prior content) is sealed first so that earlier
    ///    draws flush to the surface before the backdrop is sampled — preserving
    ///    Z-order correctness.
    /// 2. The new shape's geometry is isolated into a fresh `DrawSegment` inside
    ///    an `AdvancedShapeOp` and pushed as `DrawItem::AdvancedShape`.
    /// 3. `PipelineKey::from_paint` returns a `with_blend(mode)` key for
    ///    advanced modes (carrying the original mode), so `key.blend_mode().is_advanced()`
    ///    fires here and the key never reaches `PipelineVariants::get_or_create`.
    ///
    /// Plus and Modulate are Porter-Duff (`is_advanced()` = false) and take the
    /// existing fixed-function path unchanged.
    pub(crate) fn add_tessellated_with_key(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        key: PipelineKey,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        if indices.is_empty() {
            return;
        }

        // ── Advanced (dst-read) diversion — ABOVE the Porter-Duff seal ───────
        //
        // Check before appending to `segment` so we can (a) seal prior content
        // cleanly and (b) build an isolated one-shape DrawSegment without having
        // to undo an append.
        if key.blend_mode().is_advanced() {
            // Step 1: seal whatever content preceded this shape so it lands on
            // the surface before the backdrop is copied.  Z-order guarantee:
            // flush_advanced_layer is called AFTER all prior draw_order items
            // are flushed in the submit loop.
            Self::finish_current_segment(segment, draw_order);

            let clip_for_isolated = state.active_clip();
            let (shape_segment, device_bounds) = segment.record_sibling(|shape_segment| {
                // Indices reference vertices[0..], so base_index = 0.
                shape_segment
                    .vertices
                    .extend(&mut shape_segment.budget, vertices);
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
                    },
                );
                shape_segment.record_run(DrawRun::Tess(0..1), state.clip_chain_ref());
                device_bounds
            });

            draw_order.push(DrawItem::AdvancedShape(AdvancedShapeOp {
                segment: shape_segment.seal(),
                mode: key.blend_mode(),
                device_bounds,
                stage: None,
            }));

            return;
        }

        let base_index = segment.vertices.len() as u32;
        let index_start = segment.indices.len() as u32;

        segment.vertices.extend(&mut segment.budget, vertices);
        segment
            .indices
            .extend(&mut segment.budget, indices.iter().map(|&i| i + base_index));

        let index_count = indices.len() as u32;

        segment.push_tess_batch(
            TessellatedBatch {
                pipeline_key: key,
                scissor: state.current_scissor(),
                index_start,
                index_count,
                clip: state.active_clip(),
            },
            state.clip_chain_ref(),
        );

        // Draw-order contract: close the segment after any non-SrcOver blend.
        if key.blend_mode() != BlendMode::SrcOver {
            Self::finish_current_segment(segment, draw_order);
        }
    }

    /// Divert a geometry fill into a `DrawItem::SsaaPath` for SSAA-based
    /// anti-aliasing.
    ///
    /// Called from:
    /// - `DrawBatcher::draw_path` (in `batches/paths.rs`) for arbitrary path fills
    ///   whose blend mode is tile-safe or advanced.
    /// - `batches/shapes.rs` non-SrcOver branches for rect/rrect/circle/oval/arc
    ///   fills whose blend mode is tile-safe or advanced.
    ///
    /// Closed-form SrcOver shapes (rect/rrect/circle/oval/arc) route to the
    /// instanced affine-SDF path and must **not** call this method.
    ///
    /// Coverage-destructive Porter-Duff modes (Clear, Src, SrcIn, DstIn, SrcOut,
    /// DstAtop, Modulate) must NOT call this method, they keep the tessellated
    /// path so transparent tile padding does not destructively write to the
    /// destination outside the geometry boundary.
    ///
    /// ## What this does
    ///
    /// 1. Seals the current `segment` so prior content flushes before the SSAA
    ///    tile (Z-order correctness, same as the advanced-shape diversion).
    /// 2. Builds an isolated `DrawSegment` containing only this path's geometry.
    /// 3. Computes the device-space AABB of the already-transformed vertices.
    /// 4. Pushes `DrawItem::SsaaPath(SsaaPathOp { segment, device_bounds, blend })`.
    ///
    /// All GPU work (2× render + box downsample + composite) happens at replay
    /// time in `GpuReplay::render_ssaa_path`.
    pub(crate) fn divert_path_to_ssaa(
        pool: &mut SegmentPool,
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        blend: BlendMode,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        if indices.is_empty() {
            return;
        }

        // Step 1: seal prior content using the recycled segment pool so it
        // appears below the SSAA tile with zero heap allocations.
        pool.finish_current_segment(segment, draw_order);

        let clip_for_isolated = state.active_clip();
        let (mut path_vertices, mut path_indices) = pool.take_ssaa_buffers(&mut segment.budget);
        path_vertices.extend(&mut segment.budget, vertices);
        let device_bounds = vertices_aabb(&path_vertices);
        path_indices.extend_from_slice(&mut segment.budget, indices);
        let record_error = segment.budget.error();

        draw_order.push(DrawItem::SsaaPath(SsaaPathOp {
            vertices: path_vertices,
            indices: path_indices,
            batch: TessellatedBatch {
                pipeline_key: PipelineKey::alpha_blend(),
                scissor: state.current_scissor(),
                index_start: 0,
                index_count: indices.len() as u32,
                clip: clip_for_isolated,
            },
            clip: state.clip_chain_ref().clone(),
            record_error,
            device_bounds,
            blend,
        }));
    }

    /// Apply the current world transform to every vertex position in `vertices`
    /// (already tessellated in local space) and submit to the tessellated batch.
    ///
    /// `shape.wgsl` only converts px→clip via the viewport uniform; it has no
    /// model-matrix uniform, so the CPU must bake the transform at record time.
    pub(crate) fn submit_transformed_geometry(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: &[u32],
        key: PipelineKey,
    ) {
        if segment.recording_result().is_err() {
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
        Self::add_tessellated_with_key(segment, draw_order, state, vertices, indices, key);
    }

    /// Prime the tessellator's flatten tolerance from the current CTM max-basis
    /// length.  Must be called immediately before any `tessellate_*` invocation.
    pub(crate) fn prime_tessellator_scale(&mut self, state: &GpuStateStack) {
        self.tessellator.set_max_scale(state.max_scale());
    }

    /// Convert a `Shader` into GPU `GradientStop`s on the stack (no heap alloc for ≤8 stops).
    ///
    /// Called by `DrawBatcher::dispatch_shader` which lives in the same module.
    pub(crate) fn shader_to_gradient_stops(
        shader: &flui_painting::paint::Shader,
    ) -> smallvec::SmallVec<[crate::record::effects::GradientStop; 8]> {
        let (base, color_space) = shader.unwrap_color_space();
        let (colors, stops) = match base {
            flui_painting::paint::Shader::LinearGradient { colors, stops, .. }
            | flui_painting::paint::Shader::RadialGradient { colors, stops, .. }
            | flui_painting::paint::Shader::SweepGradient { colors, stops, .. } => {
                (colors.as_slice(), stops.as_deref())
            }
            flui_painting::paint::Shader::Solid { color } => {
                let mut values = smallvec::SmallVec::new();
                values.extend_from_slice(&[
                    crate::record::effects::GradientStop::new(*color, 0.0),
                    crate::record::effects::GradientStop::new(*color, 1.0),
                ]);
                return values;
            }
            _ => return smallvec::SmallVec::new(),
        };

        let count = colors.len();
        let mut values = smallvec::SmallVec::with_capacity(count);
        values.extend((0..count).map(|i| {
            let even = i as f32 / (count - 1).max(1) as f32;
            let position = stops
                .and_then(|s| s.get(i).copied())
                .map_or(even, |p| p as f32);
            crate::record::effects::GradientStop::new_in_space(colors[i], position, color_space)
        }));
        values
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::budget::RecordingBudget;

    /// A path a supersampled tile draws is charged to the frame's budget
    /// once, as it is recorded: a path that fills the element cap exactly
    /// records within it and replays within it.
    ///
    /// Red-check: build the replay segment on the frame's budget as the
    /// recording left it, so the replay charges the path's vertices and
    /// indices again, and the replay is refused at the cap.
    #[test]
    fn a_supersampled_path_recorded_at_the_cap_replays_within_it() {
        let corner = |x: f32, y: f32| Vertex::new([x, y], [1.0; 4], [0.0; 2]);
        let vertices = [corner(0.0, 0.0), corner(8.0, 0.0), corner(0.0, 8.0)];
        let indices = [0_u32, 1, 2];
        let cap = vertices.len() + indices.len();
        let mut segment = DrawSegment::with_budget(RecordingBudget::new(1024 * 1024, cap));
        let mut order = Vec::new();
        DrawBatcher::divert_path_to_ssaa(
            &mut SegmentPool::new(),
            &mut segment,
            &mut order,
            &GpuStateStack::new(),
            vertices,
            &indices,
            BlendMode::SrcOver,
        );
        assert!(
            segment.recording_result().is_ok(),
            "the path fills the cap and records within it"
        );
        let [DrawItem::SsaaPath(op)] = order.as_slice() else {
            panic!("the path is diverted to one supersampled tile");
        };
        let replayed = op
            .try_to_segment()
            .expect("a path recorded within the cap replays within it");
        assert_eq!(
            (replayed.vertices.len(), replayed.indices.len()),
            (vertices.len(), indices.len()),
            "the replay draws the whole path"
        );
    }
}
