//! Command IR data types for the `FramePainter` draw-record pipeline.
//!
//! This module owns the type definitions for the per-frame record-side IR:
//! the batching/segment/layer types that accumulate draw commands before
//! the painter flushes them to wgpu.
//!
//! **Scope:** pure type definitions + their inherent impls.  The painter's
//! record methods (rect/rrect/circle/…) and flush/replay methods remain in
//! `painter`.  These types are re-exported `pub(crate)` so `painter`
//! and future batcher/compositor modules can import from one place.

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

use crate::{
    filters::resample::ResampleFilter,
    pipelines::variants::PipelineKey,
    record::effects::GradientStop,
    record::instancing::{
        ArcInstance, CircleInstance, EllipticalRectInstance, GlyphInstance, InstanceBatch,
        LinearGradientInstance, RadialGradientInstance, RectInstance, ShadowInstance,
        SweepGradientInstance, TextureInstance,
    },
    record::vertex::Vertex,
    resources::texture_cache::TextureKey,
};

mod filter;

pub(crate) use filter::{
    FilterFrame, FilterOp, GammaDirection, ImageFilterPass, ImageFilterSpec, LayerFilter,
    LayerFilterChain, MorphOp, ProjectivePass,
};

/// A recorded scissor: `None` for no active clip, which is the whole attachment.
pub(crate) type ScissorRect = Option<crate::pixel_space::RootRect>;

/// Tracks a sub-range of instances that share the same scissor state.
/// Used to split instanced draw calls when clipping changes.
#[derive(Debug, Clone)]
pub(crate) struct ScissorRegion {
    pub(crate) scissor: ScissorRect,
    pub(crate) start: u32,
    pub(crate) count: u32,
}

/// Tracks a sub-range of gradient instances that share both a scissor state and
/// a blend mode.
///
/// A gradient carries its paint's blend mode all the way to the GPU, and the
/// blend mode is pipeline state, so a run ends when EITHER changes. The
/// non-gradient instanced batches keep [`ScissorRegion`]: their pipelines are
/// fixed `ALPHA_BLENDING` and a blend mode on their runs would be a field
/// nothing reads, claiming a capability those pipelines do not have.
#[derive(Debug, Clone)]
pub(crate) struct GradientRun {
    pub(crate) scissor: ScissorRect,
    /// The fixed-function blend mode this run's pipeline is keyed by.
    ///
    /// Never advanced: `dispatch_shader` diverts those into
    /// `DrawItem::AdvancedShape` before a run is recorded.
    pub(crate) blend: BlendMode,
    pub(crate) start: u32,
    pub(crate) count: u32,
    /// The index range of [`DrawSegment::gradient_mesh_indices`] this run's
    /// single instance covers, or `None` for instances drawn as their quad.
    ///
    /// A mesh run holds exactly one instance and never merges: its geometry
    /// is its own, not the next instance's.
    pub(crate) mesh: Option<std::ops::Range<u32>>,
}

/// A recorded span of consecutive instances in one batch arena: a
/// [`ScissorRegion`] or a [`GradientRun`].
pub(crate) trait InstanceSpan {
    fn instances(&self) -> std::ops::Range<usize>;
}

impl InstanceSpan for ScissorRegion {
    fn instances(&self) -> std::ops::Range<usize> {
        self.start as usize..self.start as usize + self.count as usize
    }
}

impl InstanceSpan for GradientRun {
    fn instances(&self) -> std::ops::Range<usize> {
        self.start as usize..self.start as usize + self.count as usize
    }
}

/// The instances of `range` each span holds, with that span, in order.
///
/// `spans` tile their arena in order, as the recorder pushes them. Replay
/// draws exactly these pieces, and the clip footprint reads the same ones, so
/// a mask is never cut to a span replay does not draw.
pub(crate) fn spans_within<T: InstanceSpan>(
    spans: &[T],
    range: std::ops::Range<usize>,
) -> impl Iterator<Item = (std::ops::Range<usize>, &T)> {
    let (low, high) = (range.start, range.end);
    let first = spans.partition_point(|span| span.instances().end <= low);
    spans[first..]
        .iter()
        .take_while(move |span| span.instances().start < high)
        .filter_map(move |span| {
            let held = span.instances();
            let piece = low.max(held.start)..high.min(held.end);
            (piece.start < piece.end).then_some((piece, span))
        })
}

/// The per-batch SDF clip, in the layout `shape.wgsl`'s `ClipUniform` expects.
///
/// `vec4` members because WGSL uniform layout aligns them to 16 bytes; the
/// three arrays are the same values `TessellatedBatch` stores, regrouped.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ClipUniform {
    /// Clip-local `[x, y, w, h]`.
    pub(crate) bounds: [f32; 4],
    /// Horizontal semi-axes `[tl, tr, br, bl]`, in the same space as `bounds`.
    pub(crate) radii: [f32; 4],
    /// Vertical semi-axes `[tl, tr, br, bl]`, in the same space as `bounds`.
    pub(crate) radii_y: [f32; 4],
    /// `[kind, _, hard, _]`: 0 = none, 1 = rrect, 2 = rounded superellipse, 3 = elliptical rrect.
    pub(crate) kind: [u32; 4],
    /// Device-to-clip-local linear part `[a, b, c, d]`, columns first.
    pub(crate) device_to_local: [f32; 4],
    /// Device-to-clip-local translation `[tx, ty, 0, 0]`.
    pub(crate) local_origin: [f32; 4],
}

impl ClipUniform {
    /// Regroup a [`ResolvedClip`](crate::record::state_stack::ResolvedClip) into the
    /// `vec4` members WGSL uniform layout wants.
    pub(crate) fn from_resolved(clip: crate::record::state_stack::ResolvedClip) -> Self {
        let m = clip.device_to_local;
        Self {
            bounds: [clip.rrect[0], clip.rrect[1], clip.rrect[2], clip.rrect[3]],
            radii: [clip.rrect[4], clip.rrect[5], clip.rrect[6], clip.rrect[7]],
            radii_y: clip.radii_y,
            kind: clip.kind,
            device_to_local: [m[0], m[1], m[2], m[3]],
            local_origin: [m[4], m[5], 0.0, 0.0],
        }
    }
}

/// A recorded batch of tessellated geometry sharing the same pipeline key.
///
/// During a frame, each call to
/// [`crate::record::batches::DrawBatcher::add_tessellated_with_key`] appends
/// vertices/indices to the global buffers.  When the pipeline key changes a
/// new batch is started so that the render pass can switch pipelines at the
/// correct index boundary.
#[derive(Debug, Clone)]
pub(crate) struct TessellatedBatch {
    /// Pipeline variant to use for this batch
    pub(crate) pipeline_key: PipelineKey,
    /// Scissor rect active when this batch was recorded
    pub(crate) scissor: ScissorRect,
    /// First index (inclusive) into the shared index buffer
    pub(crate) index_start: u32,
    /// Number of indices in this batch
    pub(crate) index_count: u32,
    /// The SDF clip active when this batch was recorded.
    ///
    /// Tessellated geometry carries no per-instance slot — there are no
    /// instances, only vertices — so the clip lives on the batch and is bound
    /// as a uniform for its draw. The batch is the right granularity because
    /// `add_tessellated_with_key` only merges into the previous batch when the
    /// pipeline key AND the clip both match.
    pub(crate) clip: crate::record::state_stack::ResolvedClip,
}

// ─── Offscreen / layer snapshots ─────────────────────────────────────────────

/// Saved render state for `save_layer`/`restore_layer` offscreen compositing.
///
/// When `save_layer` is called, the current draw state is captured into this
/// struct and a fresh segment begins. All subsequent drawing goes into the new
/// segment. On `restore_layer`, the offscreen content is composited back onto
/// the parent surface with the layer's opacity applied as a group.
// Saved draw-order owns nested effect payloads.
pub(crate) struct SavedLayer {
    pub(crate) force_isolation: bool,
    /// Previous draw order (restored on pop)
    pub(crate) saved_draw_order: Vec<DrawItem>,
    /// Previous segment (restored on pop)
    pub(crate) saved_segment: Box<DrawSegment>,
    /// Opacity to apply when compositing the offscreen layer
    pub(crate) layer_opacity: f32,
    /// The layer's region in device space `[x, y, w, h]`: its bounds mapped
    /// through the transform and already cut by the clip, which a composite
    /// changes in full (`ARCHITECTURE.md`, "Layers, effects and compositing"). `None` falls back
    /// to the full
    /// viewport, which only filter layers ask for.
    pub(crate) bounds: Option<[f32; 4]>,
    /// Blend mode to apply when compositing this layer onto its parent.
    ///
    /// Stored on the record side so the compositor dispatch can read it without
    /// coupling the flush path to the record path.  Defaults to `SrcOver`.
    pub(crate) layer_blend: BlendMode,
    /// Color-filter chain applied to the rendered layer before compositing.
    ///
    /// Empty chain = a plain premultiplied composite (the common fast path).
    /// A non-empty chain is folded left-to-right in `flush_opacity_layer`:
    /// each filter reads the previous output and writes into a fresh pooled
    /// texture (ping-pong, ≤2 live textures regardless of chain length N).
    /// `LayerFilter::ColorMatrix(_)` routes through the color-matrix GPU pass.
    pub(crate) filters: LayerFilterChain,
    /// Image filter (bounds-GROWING) to apply via `DrawItem::Filter` instead of
    /// the normal `DrawItem::OpacityLayer` path.
    ///
    /// When `Some`, `restore_layer` emits a `DrawItem::Filter` carrying the
    /// isolated offscreen content and the pass chain derived from this spec.
    /// A filter layer never reintegrates: `pop_layer` answers
    /// `RestoreOutcome::ImageFiltered` for it.
    pub(crate) image_filter: Option<ImageFilterSpec>,
    /// The clip a layer applies to its COMPOSITE rather than to the draws
    /// inside it: a `Clip::AntiAliasWithSaveLayer` layer's own clip, or, for a
    /// layer whose mode replaces the destination, the ambient rounded clip or
    /// its rotated bounds as a hard clip, without which the composite would
    /// change pixels outside its region.
    ///
    /// `Some` marks the layer as one that must composite, and forces the
    /// composite path: for a clip-opened layer the whole point of the mode is
    /// that the offscreen exists, so the `Reintegrate` fast-path — which
    /// splices the children straight back into the parent draw order — must
    /// not swallow it.
    ///
    /// `Some(ResolvedClip::NONE)` is a real value, not an empty one: a
    /// rectangular clip is the hardware scissor, which already applied to every
    /// draw inside the offscreen and is binary, so the composite carries no SDF
    /// of its own. `None` means the composite needs no clip beyond its region.
    pub(crate) composite_clip: Option<GroupClip>,
}

/// A decoded image draw retains source identity and floating filter parameters.
#[derive(Debug, Clone)]
pub(crate) struct CachedImageDraw {
    pub(crate) key: TextureKey,
    pub(crate) instance: TextureInstance,
    pub(crate) scissor: ScissorRect,
    pub(crate) mode: flui_painting::paint::BlendMode,
    pub(crate) filter: Option<crate::filters::image_source::ImageSourceFilter>,
}

// ─── Draw segment ─────────────────────────────────────────────────────────────

/// A segment of draw commands that share the same rendering phase ordering.
///
/// When an offscreen texture is queued, the current segment is finalized and
/// a new one starts. This ensures that content drawn before the offscreen
/// texture renders before it, and content drawn after renders after it,
/// preserving correct Z-order.
///
/// `Clone` is derived because every field is plain CPU data. What the derive
/// enforces is narrower than "no GPU handle": raw `wgpu::Texture` /
/// `TextureView` / `Buffer` are `Clone` in wgpu 30 (ref-counted handles), so
/// only a `PooledTexture` — this crate's owned texture, `!Clone` because it
/// returns its slot on `Drop` — is barred by the derive. Textures are acquired
/// at replay, never stored here. No test checks at run time that replay
/// leaves the IR unchanged.
#[derive(Debug, Clone)]
pub(crate) struct DrawSegment {
    pub(crate) budget: crate::record::budget::RecordingBudget,
    /// Rectangle instance batch
    pub(crate) rect_batch: InstanceBatch<RectInstance>,
    /// Rounded boxes with elliptical corners, the variant beside `rect_batch`
    /// (ADR-0427 §1).
    pub(crate) elliptical_rect_batch: InstanceBatch<EllipticalRectInstance>,
    /// Circle instance batch
    pub(crate) circle_batch: InstanceBatch<CircleInstance>,
    /// Arc instance batch
    pub(crate) arc_batch: InstanceBatch<ArcInstance>,
    /// Shadow instance batch
    pub(crate) shadow_batch: InstanceBatch<ShadowInstance>,
    /// Linear gradient instance batch
    pub(crate) linear_gradient_batch: InstanceBatch<LinearGradientInstance>,
    /// Radial gradient instance batch
    pub(crate) radial_gradient_batch: InstanceBatch<RadialGradientInstance>,
    /// Sweep gradient instance batch
    pub(crate) sweep_gradient_batch: InstanceBatch<SweepGradientInstance>,
    /// Accumulated gradient stops for this segment
    pub(crate) current_gradient_stops: crate::record::budget::BudgetVec<GradientStop>,
    /// Tessellated geometry a gradient instance covers instead of its quad,
    /// in the instance's unit-square coordinates (`[0, 1]²` spans its bounds),
    /// so the gradient vertex stage places a mesh vertex exactly as it places
    /// a quad corner.
    pub(crate) gradient_mesh_vertices: crate::record::budget::BudgetVec<[f32; 2]>,
    /// Indices into [`Self::gradient_mesh_vertices`], absolute within the segment.
    pub(crate) gradient_mesh_indices: crate::record::budget::BudgetVec<u32>,
    /// Batched vertices for tessellation path
    pub(crate) vertices: crate::record::budget::BudgetVec<Vertex>,
    /// Batched indices for tessellation path
    pub(crate) indices: crate::record::budget::BudgetVec<u32>,
    /// Recorded tessellated batches for this segment
    pub(crate) tess_batches: crate::record::budget::BudgetVec<TessellatedBatch>,
    /// Glyph quads, sampled from the painter's glyph atlas. Text is a batch
    /// like any other, so it takes its place in the segment's phase order
    /// and in every offscreen path a segment can replay through.
    pub(crate) glyph_batch: InstanceBatch<GlyphInstance>,
    /// Scissor regions for the glyph batch.
    pub(crate) glyph_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Scissor regions for rect instanced batch
    pub(crate) rect_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Scissor regions for the elliptical rounded box batch
    pub(crate) elliptical_rect_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Scissor regions for circle instanced batch
    pub(crate) circle_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Scissor regions for arc instanced batch
    pub(crate) arc_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Scissor regions for the analytic shadow batch. A shadow's penumbra
    /// reaches past its shape, so its recorded scissor (a clip's enclosing
    /// rectangle, a partial frame's damage) is what keeps it inside them.
    pub(crate) shadow_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Draw runs for the linear gradient batch, split by scissor and blend mode.
    pub(crate) linear_gradient_runs: crate::record::budget::BudgetVec<GradientRun>,
    /// Draw runs for the radial gradient batch, split by scissor and blend mode.
    pub(crate) radial_gradient_runs: crate::record::budget::BudgetVec<GradientRun>,
    /// Draw runs for the sweep gradient batch, split by scissor and blend mode.
    pub(crate) sweep_gradient_runs: crate::record::budget::BudgetVec<GradientRun>,
    /// Cached image draws queued for this segment.
    ///
    /// Advanced groups record SrcOver internally and apply their operator once
    /// at the group boundary. Each decoded tap is filtered before interpolation
    /// and tint.
    pub(crate) cached_images: crate::record::budget::BudgetVec<CachedImageDraw>,
    /// Allocation, alpha and sampling are frozen at recording. Texel contents
    /// remain live: writes into the same allocation are visible at submission.
    pub(crate) external_images: crate::record::budget::BudgetVec<(
        crate::resources::external_textures::ExternalAllocationLease,
        TextureInstance,
        ScissorRect,
        crate::resources::external_textures::ExternalSampling,
    )>,

    /// Actual attachment samples map back to immutable root/device clip coordinates.
    pub(crate) attachment_to_root: [f64; 6],
    /// Deduplicated per-segment SDF clip table (slot 0 = unclipped).
    pub(crate) clip_table: crate::record::clip_table::ClipTable,
    pub(crate) runs: crate::record::budget::BudgetVec<RecordedRun>,
    pub(crate) record_error: Option<RecordError>,
}

#[derive(Debug, Clone)]
pub(crate) enum RecordError {
    External(crate::error::ExternalTextureError),
    Geometry(crate::error::GeometryError),
    Backdrop(&'static str),
    ImageFilter(&'static str),
    Limit {
        resource: &'static str,
        requested: usize,
        limit: usize,
    },
}

impl RecordError {
    /// The replay error this recording failure reports.
    pub(crate) fn into_error(self) -> crate::error::Error {
        match self {
            Self::External(error) => error.into(),
            Self::Geometry(error) => error.into(),
            Self::ImageFilter(reason) => crate::error::Error::UnsupportedImageFilter { reason },
            Self::Backdrop(reason) => crate::error::Error::UnsupportedBackdropFilter { reason },
            Self::Limit {
                resource,
                requested,
                limit,
            } => crate::error::Error::PreparedResourceLimit {
                resource,
                requested,
                limit,
            },
        }
    }
}

/// Ownership handoff from mutable recording to immutable replay.
#[derive(Debug, Clone)]
pub(crate) struct SealedSegment(Box<DrawSegment>);

impl SealedSegment {
    pub(crate) fn into_boxed(self) -> Box<DrawSegment> {
        self.0
    }
}
impl std::ops::Deref for SealedSegment {
    type Target = DrawSegment;
    fn deref(&self) -> &DrawSegment {
        &self.0
    }
}

/// Geometric coverage owned by an effect/group composite, never by its children.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GroupClip {
    pub(crate) chain: crate::record::clip_chain::ClipChain,
}

/// A compatible ordered run owns the exact clip snapshot active at recording.
#[derive(Debug, Clone)]
pub(crate) struct RecordedRun {
    pub(crate) kind: DrawRun,
    pub(crate) clip: crate::record::clip_chain::ClipChain,
}

/// Painter-order typed ranges, each indexing only its corresponding arena.
#[derive(Debug, Clone)]
pub(crate) enum DrawRun {
    Rect(std::ops::Range<usize>),
    EllipticalRect(std::ops::Range<usize>),
    Circle(std::ops::Range<usize>),
    Arc(std::ops::Range<usize>),
    Shadow(std::ops::Range<usize>),
    LinearGradient(std::ops::Range<usize>),
    RadialGradient(std::ops::Range<usize>),
    SweepGradient(std::ops::Range<usize>),
    Tess(std::ops::Range<usize>),
    CachedImage(std::ops::Range<usize>),
    ExternalImage(std::ops::Range<usize>),
    Glyph(std::ops::Range<usize>),
}

/// Snapshot of `DrawSegment` cached-image state before an inline `ImageRepeat` loop.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CachedImageCheckpoint {
    images_len: usize,
    runs_len: usize,
    last_cached_end: Option<usize>,
    clips_len: usize,
}

impl DrawSegment {
    /// Create an empty draw segment with pre-allocated batch capacities.
    pub(crate) fn new() -> Self {
        Self::with_budget(crate::record::budget::RecordingBudget::default_frame())
    }
    /// An empty segment on this one's budget, left in this one's place once
    /// its content is taken (a filter op's input after its replay).
    pub(crate) fn empty_successor(&self) -> Self {
        Self::with_budget(self.budget.clone())
    }

    /// Records `record` into an empty sibling segment that draws on this
    /// segment's budget, the one frame cap every segment shares, and keeps
    /// the sibling: its charges and its first failure are this segment's
    /// once `record` returns.
    pub(crate) fn record_sibling<T>(&mut self, record: impl FnOnce(&mut Self) -> T) -> (Self, T) {
        let mut sibling = Self::with_budget(self.budget.clone());
        let kept = record(&mut sibling);
        self.budget = sibling.budget.clone();
        (sibling, kept)
    }

    /// [`Self::record_sibling`] for a recording that may discard its sibling.
    ///
    /// A sibling `record` keeps (`Some`) hands its budget back whole. A
    /// sibling it discards (`None`) hands back only its first failure, so a
    /// refused or invalid draw still fails the frame while the content no one
    /// draws is not charged. The budget returns on every exit of `record`,
    /// which is why no other path branches a sibling off.
    pub(crate) fn try_record_sibling<T>(
        &mut self,
        record: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<(Self, T)> {
        let mut sibling = Self::with_budget(self.budget.clone());
        let Some(kept) = record(&mut sibling) else {
            self.budget.adopt_error_from(&sibling.budget);
            return None;
        };
        self.budget = sibling.budget.clone();
        Some((sibling, kept))
    }

    pub(crate) fn with_budget(budget: crate::record::budget::RecordingBudget) -> Self {
        Self {
            budget,
            rect_batch: InstanceBatch::new(0),
            elliptical_rect_batch: InstanceBatch::new(0),
            circle_batch: InstanceBatch::new(0),
            arc_batch: InstanceBatch::new(0),
            shadow_batch: InstanceBatch::new(0),
            linear_gradient_batch: InstanceBatch::new(0),
            radial_gradient_batch: InstanceBatch::new(0),
            sweep_gradient_batch: InstanceBatch::new(0),
            current_gradient_stops: crate::record::budget::BudgetVec::new(),
            gradient_mesh_vertices: crate::record::budget::BudgetVec::new(),
            gradient_mesh_indices: crate::record::budget::BudgetVec::new(),
            vertices: crate::record::budget::BudgetVec::new(),
            indices: crate::record::budget::BudgetVec::new(),
            tess_batches: crate::record::budget::BudgetVec::new(),
            rect_scissors: crate::record::budget::BudgetVec::new(),
            elliptical_rect_scissors: crate::record::budget::BudgetVec::new(),
            circle_scissors: crate::record::budget::BudgetVec::new(),
            arc_scissors: crate::record::budget::BudgetVec::new(),
            shadow_scissors: crate::record::budget::BudgetVec::new(),
            linear_gradient_runs: crate::record::budget::BudgetVec::new(),
            radial_gradient_runs: crate::record::budget::BudgetVec::new(),
            sweep_gradient_runs: crate::record::budget::BudgetVec::new(),
            cached_images: crate::record::budget::BudgetVec::new(),
            external_images: crate::record::budget::BudgetVec::new(),
            glyph_batch: InstanceBatch::new(0),
            glyph_scissors: crate::record::budget::BudgetVec::new(),
            attachment_to_root: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            clip_table: crate::record::clip_table::ClipTable::default(),
            runs: crate::record::budget::BudgetVec::new(),
            record_error: None,
        }
    }
    /// Clear all 27 arenas while retaining their heap capacities, attaching a
    /// new frame or sibling budget.
    pub(crate) fn clear_for_reuse(&mut self, budget: crate::record::budget::RecordingBudget) {
        self.budget = budget;
        self.attachment_to_root = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        self.clip_table.clear();
        self.record_error = None;
        let b = &mut self.budget;
        self.current_gradient_stops.reset_with_budget(b);
        self.gradient_mesh_vertices.reset_with_budget(b);
        self.gradient_mesh_indices.reset_with_budget(b);
        self.vertices.reset_with_budget(b);
        self.indices.reset_with_budget(b);
        self.tess_batches.reset_with_budget(b);
        self.glyph_scissors.reset_with_budget(b);
        self.rect_scissors.reset_with_budget(b);
        self.elliptical_rect_scissors.reset_with_budget(b);
        self.circle_scissors.reset_with_budget(b);
        self.arc_scissors.reset_with_budget(b);
        self.shadow_scissors.reset_with_budget(b);
        self.linear_gradient_runs.reset_with_budget(b);
        self.radial_gradient_runs.reset_with_budget(b);
        self.sweep_gradient_runs.reset_with_budget(b);
        self.cached_images.reset_with_budget(b);
        self.external_images.reset_with_budget(b);
        self.runs.reset_with_budget(b);
        self.rect_batch.instances.reset_with_budget(b);
        self.elliptical_rect_batch.instances.reset_with_budget(b);
        self.circle_batch.instances.reset_with_budget(b);
        self.arc_batch.instances.reset_with_budget(b);
        self.shadow_batch.instances.reset_with_budget(b);
        self.linear_gradient_batch.instances.reset_with_budget(b);
        self.radial_gradient_batch.instances.reset_with_budget(b);
        self.sweep_gradient_batch.instances.reset_with_budget(b);
        self.glyph_batch.instances.reset_with_budget(b);
    }
    /// Reset this segment for a fresh frame, keeping its heap arenas and
    /// charging their retained capacities against a fresh default frame budget.
    pub(crate) fn clear_for_new_frame(&mut self) {
        self.attachment_to_root = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        self.clip_table.clear();
        self.record_error = None;
        let retained = self.current_gradient_stops.clear_for_new_frame()
            + self.gradient_mesh_vertices.clear_for_new_frame()
            + self.gradient_mesh_indices.clear_for_new_frame()
            + self.vertices.clear_for_new_frame()
            + self.indices.clear_for_new_frame()
            + self.tess_batches.clear_for_new_frame()
            + self.glyph_scissors.clear_for_new_frame()
            + self.rect_scissors.clear_for_new_frame()
            + self.elliptical_rect_scissors.clear_for_new_frame()
            + self.circle_scissors.clear_for_new_frame()
            + self.arc_scissors.clear_for_new_frame()
            + self.shadow_scissors.clear_for_new_frame()
            + self.linear_gradient_runs.clear_for_new_frame()
            + self.radial_gradient_runs.clear_for_new_frame()
            + self.sweep_gradient_runs.clear_for_new_frame()
            + self.cached_images.clear_for_new_frame()
            + self.external_images.clear_for_new_frame()
            + self.runs.clear_for_new_frame()
            + self.rect_batch.instances.clear_for_new_frame()
            + self.elliptical_rect_batch.instances.clear_for_new_frame()
            + self.circle_batch.instances.clear_for_new_frame()
            + self.arc_batch.instances.clear_for_new_frame()
            + self.shadow_batch.instances.clear_for_new_frame()
            + self.linear_gradient_batch.instances.clear_for_new_frame()
            + self.radial_gradient_batch.instances.clear_for_new_frame()
            + self.sweep_gradient_batch.instances.clear_for_new_frame()
            + self.glyph_batch.instances.clear_for_new_frame();
        self.budget = crate::record::budget::RecordingBudget::default_frame();
        self.budget.reset_for_new_frame(retained);
    }
    pub(crate) fn rebase_attachment(&mut self, x: f64, y: f64, sx: f64, sy: f64) {
        let [xx, yx, xy, yy, tx, ty] = self.attachment_to_root;
        self.attachment_to_root = [
            xx * sx,
            yx * sx,
            xy * sy,
            yy * sy,
            xx * x + xy * y + tx,
            yx * x + yy * y + ty,
        ];
    }
    pub(crate) fn recording_result(&self) -> crate::error::Result<()> {
        match self.record_error.clone().or_else(|| self.budget.error()) {
            Some(error) => Err(error.into_error()),
            None => Ok(()),
        }
    }
    pub(crate) fn record_external_error(&mut self, error: crate::error::ExternalTextureError) {
        self.budget.record_error(RecordError::External(error));
        if self.record_error.is_none() {
            self.record_error = self.budget.error();
        }
    }

    /// Captures a rollback point before a multi-tile cached-image append so a
    /// refused tile leaves `cached_images`, `runs`, and `clip_table` untouched.
    pub(crate) fn checkpoint_cached_images(&self) -> CachedImageCheckpoint {
        let last_cached_end = match self.runs.last() {
            Some(RecordedRun {
                kind: DrawRun::CachedImage(range),
                ..
            }) => Some(range.end),
            _ => None,
        };
        CachedImageCheckpoint {
            images_len: self.cached_images.len(),
            runs_len: self.runs.len(),
            last_cached_end,
            clips_len: self.clip_table.len(),
        }
    }

    /// Restores `cached_images`, `runs`, and `clip_table` to `checkpoint`.
    pub(crate) fn restore_cached_images(&mut self, checkpoint: CachedImageCheckpoint) {
        self.cached_images
            .truncate(&mut self.budget, checkpoint.images_len);
        self.runs.truncate(&mut self.budget, checkpoint.runs_len);
        if let (
            Some(end),
            Some(RecordedRun {
                kind: DrawRun::CachedImage(range),
                ..
            }),
        ) = (checkpoint.last_cached_end, self.runs.last_mut())
        {
            range.end = end;
        }
        self.clip_table.truncate(checkpoint.clips_len);
    }
    /// Visits the hardware scissor of every piece of `run` that replay draws:
    /// each fragment the run writes passes one of them. `None` is the whole
    /// attachment.
    pub(crate) fn visit_scissors(&self, run: &DrawRun, visit: &mut dyn FnMut(ScissorRect)) {
        fn pieces<T: InstanceSpan>(
            spans: &[T],
            range: &std::ops::Range<usize>,
            scissor: fn(&T) -> ScissorRect,
            visit: &mut dyn FnMut(ScissorRect),
        ) {
            for (_, span) in spans_within(spans, range.clone()) {
                visit(scissor(span));
            }
        }
        let region = |region: &ScissorRegion| region.scissor;
        let gradient = |run: &GradientRun| run.scissor;
        match run {
            DrawRun::Rect(range) => pieces(&self.rect_scissors, range, region, visit),
            DrawRun::EllipticalRect(range) => {
                pieces(&self.elliptical_rect_scissors, range, region, visit);
            }
            DrawRun::Circle(range) => pieces(&self.circle_scissors, range, region, visit),
            DrawRun::Arc(range) => pieces(&self.arc_scissors, range, region, visit),
            DrawRun::Shadow(range) => pieces(&self.shadow_scissors, range, region, visit),
            DrawRun::Glyph(range) => pieces(&self.glyph_scissors, range, region, visit),
            DrawRun::LinearGradient(range) => {
                pieces(&self.linear_gradient_runs, range, gradient, visit);
            }
            DrawRun::RadialGradient(range) => {
                pieces(&self.radial_gradient_runs, range, gradient, visit);
            }
            DrawRun::SweepGradient(range) => {
                pieces(&self.sweep_gradient_runs, range, gradient, visit);
            }
            DrawRun::Tess(range) => {
                for batch in &self.tess_batches[range.clone()] {
                    visit(batch.scissor);
                }
            }
            DrawRun::CachedImage(range) => {
                for draw in &self.cached_images[range.clone()] {
                    visit(draw.scissor);
                }
            }
            DrawRun::ExternalImage(range) => {
                for (_, _, scissor, _) in &self.external_images[range.clone()] {
                    visit(*scissor);
                }
            }
        }
    }
    pub(crate) fn has_retained_capacity(&self) -> bool {
        self.charged_footprint().0 > 0
    }

    fn charged_footprint(&self) -> (usize, usize) {
        let mut bytes = 0usize;
        let mut elems = 0usize;
        let mut add = |(b, e): (usize, usize)| {
            bytes = bytes.saturating_add(b);
            elems = elems.saturating_add(e);
        };
        add(self.current_gradient_stops.charged_footprint());
        add(self.gradient_mesh_vertices.charged_footprint());
        add(self.gradient_mesh_indices.charged_footprint());
        add(self.vertices.charged_footprint());
        add(self.indices.charged_footprint());
        add(self.tess_batches.charged_footprint());
        add(self.glyph_scissors.charged_footprint());
        add(self.rect_scissors.charged_footprint());
        add(self.elliptical_rect_scissors.charged_footprint());
        add(self.circle_scissors.charged_footprint());
        add(self.arc_scissors.charged_footprint());
        add(self.shadow_scissors.charged_footprint());
        add(self.linear_gradient_runs.charged_footprint());
        add(self.radial_gradient_runs.charged_footprint());
        add(self.sweep_gradient_runs.charged_footprint());
        add(self.cached_images.charged_footprint());
        add(self.external_images.charged_footprint());
        add(self.runs.charged_footprint());
        add(self.rect_batch.instances.charged_footprint());
        add(self.elliptical_rect_batch.instances.charged_footprint());
        add(self.circle_batch.instances.charged_footprint());
        add(self.arc_batch.instances.charged_footprint());
        add(self.shadow_batch.instances.charged_footprint());
        add(self.linear_gradient_batch.instances.charged_footprint());
        add(self.radial_gradient_batch.instances.charged_footprint());
        add(self.sweep_gradient_batch.instances.charged_footprint());
        add(self.glyph_batch.instances.charged_footprint());
        (bytes, elems)
    }
    pub(crate) fn seal(self) -> SealedSegment {
        Box::new(self).seal_boxed()
    }

    /// Seals an already-boxed segment with zero allocation.
    pub(crate) fn seal_boxed(mut self: Box<Self>) -> SealedSegment {
        if self.record_error.is_none() {
            self.record_error = self.budget.error();
        }
        SealedSegment(self)
    }

    pub(crate) fn record_run(&mut self, run: DrawRun, clip: &crate::record::clip_chain::ClipChain) {
        if self.budget.error().is_some() {
            return;
        }
        use DrawRun::{
            Arc, CachedImage, Circle, EllipticalRect, ExternalImage, Glyph, LinearGradient,
            RadialGradient, Rect, Shadow, SweepGradient, Tess,
        };
        let previous = self
            .runs
            .last_mut()
            .filter(|previous| previous.clip == *clip);
        let merge = match (previous.map(|previous| &mut previous.kind), &run) {
            (Some(Rect(a)), Rect(b))
            | (Some(EllipticalRect(a)), EllipticalRect(b))
            | (Some(Circle(a)), Circle(b))
            | (Some(Arc(a)), Arc(b))
            | (Some(Shadow(a)), Shadow(b))
            | (Some(LinearGradient(a)), LinearGradient(b))
            | (Some(RadialGradient(a)), RadialGradient(b))
            | (Some(SweepGradient(a)), SweepGradient(b))
            | (Some(Tess(a)), Tess(b))
            | (Some(CachedImage(a)), CachedImage(b))
            | (Some(ExternalImage(a)), ExternalImage(b))
            | (Some(Glyph(a)), Glyph(b))
                if a.end == b.start =>
            {
                a.end = b.end;
                true
            }
            _ => false,
        };
        if !merge {
            self.runs.push(
                &mut self.budget,
                RecordedRun {
                    kind: run,
                    clip: clip.clone(),
                },
            );
        }
    }

    /// Appends a tessellated batch whose indices follow the segment's last,
    /// extending that batch instead when it is the last run, under the same
    /// clip chain, and draws with the same pipeline, scissor and clip: two
    /// rounded clips can share one bounding scissor (same rect, different
    /// radii), and a batch's clip is what its draw binds.
    pub(crate) fn push_tess_batch(
        &mut self,
        batch: TessellatedBatch,
        chain: &crate::record::clip_chain::ClipChain,
    ) {
        let batch_index = self.tess_batches.len();
        let adjacent = self.runs.last().is_some_and(|run| {
            &run.clip == chain
                && matches!(&run.kind, DrawRun::Tess(range) if range.end == batch_index)
        });
        let merged = adjacent
            && self.tess_batches.last_mut().is_some_and(|last| {
                if last.pipeline_key == batch.pipeline_key
                    && last.scissor == batch.scissor
                    && last.clip == batch.clip
                    && last.index_start.checked_add(last.index_count) == Some(batch.index_start)
                    && let Some(count) = last.index_count.checked_add(batch.index_count)
                {
                    last.index_count = count;
                    return true;
                }
                false
            });
        if !merged {
            self.tess_batches.push(&mut self.budget, batch);
            self.record_run(DrawRun::Tess(batch_index..batch_index + 1), chain);
        }
    }

    pub(crate) fn record_limit(&mut self, resource: &'static str, requested: usize, limit: usize) {
        self.budget.record_error(RecordError::Limit {
            resource,
            requested,
            limit,
        });
        if self.record_error.is_none() {
            self.record_error = self.budget.error();
        }
    }

    /// Record an instance addition for a given scissor region tracker.
    /// Extends the last region if the scissor matches, or creates a new one.
    pub(crate) fn push_scissor_region(
        budget: &mut crate::record::budget::RecordingBudget,
        regions: &mut crate::record::budget::BudgetVec<ScissorRegion>,
        scissor: ScissorRect,
    ) {
        Self::push_scissor_span(budget, regions, scissor, 1);
    }

    /// [`Self::push_scissor_region`] for `count` instances at once: the one
    /// merge rule a recording and a replayed recording both follow.
    pub(crate) fn push_scissor_span(
        budget: &mut crate::record::budget::RecordingBudget,
        regions: &mut crate::record::budget::BudgetVec<ScissorRegion>,
        scissor: ScissorRect,
        count: u32,
    ) {
        if budget.has_failed() {
            return;
        }
        if let Some(last) = regions.last_mut()
            && last.scissor == scissor
        {
            last.count += count;
            return;
        }
        let start = regions.last().map_or(0, |r| r.start + r.count);
        regions.push(
            budget,
            ScissorRegion {
                scissor,
                start,
                count,
            },
        );
    }

    /// Record a gradient instance addition against its run tracker.
    pub(crate) fn push_gradient_run(
        budget: &mut crate::record::budget::RecordingBudget,
        runs: &mut crate::record::budget::BudgetVec<GradientRun>,
        scissor: ScissorRect,
        blend: BlendMode,
        mesh: Option<std::ops::Range<u32>>,
    ) {
        Self::push_gradient_span(budget, runs, scissor, blend, 1, mesh);
    }

    /// [`Self::push_gradient_run`] for `count` instances at once (one for a
    /// mesh run): the one merge rule a recording and a replayed recording
    /// both follow.
    pub(crate) fn push_gradient_span(
        budget: &mut crate::record::budget::RecordingBudget,
        runs: &mut crate::record::budget::BudgetVec<GradientRun>,
        scissor: ScissorRect,
        blend: BlendMode,
        count: u32,
        mesh: Option<std::ops::Range<u32>>,
    ) {
        if budget.has_failed() {
            return;
        }
        if mesh.is_none()
            && let Some(last) = runs.last_mut()
            && last.mesh.is_none()
            && last.scissor == scissor
            && last.blend == blend
        {
            last.count += count;
            return;
        }
        let start = runs.last().map_or(0, |r| r.start + r.count);
        runs.push(
            budget,
            GradientRun {
                scissor,
                blend,
                start,
                count,
                mesh,
            },
        );
    }

    /// Append a gradient mesh in unit-square coordinates and return the range
    /// of [`Self::gradient_mesh_indices`] that draws it, or `None` when the
    /// recording budget refused it (the refusal is recorded on the budget).
    pub(crate) fn append_gradient_mesh(
        &mut self,
        vertices: impl ExactSizeIterator<Item = [f32; 2]>,
        indices: &[u32],
    ) -> Option<std::ops::Range<u32>> {
        // Indices address the whole arena as u32; a mesh past that is refused, not wrapped.
        let base = self.gradient_mesh_vertices.len();
        let start = self.gradient_mesh_indices.len();
        let end = start.saturating_add(indices.len());
        for (resource, requested) in [
            (
                "gradient mesh vertices",
                base.saturating_add(vertices.len()),
            ),
            ("gradient mesh indices", end),
        ] {
            if requested > u32::MAX as usize {
                self.record_limit(resource, requested, u32::MAX as usize);
                return None;
            }
        }
        let (base, end) = (base as u32, end as u32);
        self.gradient_mesh_vertices
            .extend(&mut self.budget, vertices);
        self.gradient_mesh_indices
            .extend(&mut self.budget, indices.iter().map(|&index| index + base));
        if self.budget.error().is_some() {
            return None;
        }
        Some(start as u32..end)
    }

    /// Whether this segment records nothing at all.
    pub(crate) fn is_empty(&self) -> bool {
        self.record_error.is_none()
            && self.budget.error().is_none()
            && self.rect_batch.is_empty()
            && self.elliptical_rect_batch.is_empty()
            && self.circle_batch.is_empty()
            && self.arc_batch.is_empty()
            && self.shadow_batch.is_empty()
            && self.linear_gradient_batch.is_empty()
            && self.radial_gradient_batch.is_empty()
            && self.sweep_gradient_batch.is_empty()
            && self.vertices.is_empty()
            && self.tess_batches.is_empty()
            && self.cached_images.is_empty()
            && self.external_images.is_empty()
            && self.glyph_batch.is_empty()
    }
}

impl Default for DrawSegment {
    fn default() -> Self {
        Self::with_budget(crate::record::budget::RecordingBudget::default_frame())
    }
}

/// A single tessellated shape that requires a dst-read (advanced) blend.
///
/// Created by [`crate::record::batches::DrawBatcher::add_tessellated_with_key`] when
/// the pipeline key carries an advanced (W3C composite) blend mode.  Instead
/// of batching the shape into the current `DrawSegment` (which would use
/// fixed-function blending), the shape's geometry is isolated here and rendered
/// offscreen at replay time so `flush_advanced_layer` can read the backdrop and
/// compute the correct non-separable blend.
///
/// ## Record-side contract
///
/// `AdvancedShapeOp` derives `Clone` like [`DrawSegment`]: it holds CPU data
/// only, and a `PooledTexture` field (the one `!Clone` texture type here)
/// cannot be added without the derive failing. See `DrawSegment`'s doc for
/// what that does and does not prove.
///
/// ## AA note
///
/// The tessellated geometry is rendered at `sample_count=1` with no SDF
/// anti-aliasing, so its edges are aliased. A shape large enough for the SSAA
/// tile (`is_ssaa_eligible`) is routed there first, so only the shapes that
/// stay tessellated reach this op.
#[derive(Clone)]
pub(crate) struct AdvancedShapeOp {
    /// Tessellated geometry for this shape (vertices already baked to device
    /// space; indices relative to segment-local base).
    pub(crate) segment: SealedSegment,
    /// Advanced blend mode to apply when compositing the shape onto the surface.
    pub(crate) mode: BlendMode,
    /// Device-space AABB of the producer's coverage in device pixels.
    ///
    /// For tessellated shapes: computed as the AABB of `segment.vertices[*].position`
    /// (baked to device space at record time).
    ///
    /// For gradient and image producers: the transformed quad/rect or union of
    /// tile/sprite destination rects in device space (no vertex array is stored for
    /// these instanced producers).
    ///
    /// Used by `flush_advanced_layer` for the backdrop-copy region, the `src_uv`
    /// remap, and the damage-straddle guard.
    pub(crate) device_bounds: Rect<f64>,
    /// The frame graph stage the lowering declared for the foreground
    /// (ADR-0429); `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<crate::graph::frame::StageId>,
}

// ─── SSAA-path op ────────────────────────────────────────────────────────────

/// A single geometry fill routed to the SSAA offscreen tile for anti-aliased
/// compositing.
///
/// Created by:
/// - `DrawBatcher::draw_path` (in `batches/paths.rs`) for arbitrary path fills
///   (SrcOver, tile-safe Porter-Duff, and advanced blend modes).
/// - `batches/shapes.rs` non-SrcOver branches for rect/rrect/circle/oval/arc fills
///   when the blend mode is tile-safe or advanced.
///
/// Instead of batching the tessellated geometry directly into the main
/// `DrawSegment` (which renders aliased at `sample_count=1`), the geometry is
/// isolated here and rendered at replay time into a 2× supersampled pooled
/// offscreen, box-downsampled to a premultiplied 1× tile, and composited via
/// one of three paths depending on `blend`:
///
/// - **SrcOver / tile-safe Porter-Duff** (`is_tile_safe_for_ssaa(blend)` = true):
///   premultiplied texture composite with `blend_state_for(blend)` fixed-function
///   blend.  Transparent-padding pixels are a no-op on the destination.
/// - **Advanced (dst-read)** (`blend.is_advanced()` = true):
///   `flush_advanced_layer` with the 1× tile as the foreground texture.
///   W3C composite with correct coverage.
/// - **Coverage-destructive Porter-Duff** (all other non-advanced modes):
///   NOT routed here — these keep the existing tessellated (aliased) path because
///   the transparent tile padding would destructively modify the destination
///   outside the geometry boundary.  See the coverage-destructive exception list
///   in `batches/shapes.rs` and `batches/paths.rs`.
///
/// ## Record-side contract
///
/// `SsaaPathOp` derives `Clone` like [`AdvancedShapeOp`]: CPU data only.
/// Holds only the path's tessellated vertices, indices, single batch and clip
/// chain (~200 B instead of a full 2.5 KB `DrawSegment` with 25 `BudgetVec`s).
#[derive(Clone)]
pub(crate) struct SsaaPathOp {
    /// Device-space vertices for this path.
    pub(crate) vertices: crate::record::budget::BudgetVec<Vertex>,
    /// 0-based triangle indices into `vertices`.
    pub(crate) indices: crate::record::budget::BudgetVec<u32>,
    /// Single tessellated batch metadata (scissor, SDF clip, SrcOver pipeline).
    pub(crate) batch: TessellatedBatch,
    /// Captured clip chain active when the path was recorded.
    pub(crate) clip: crate::record::clip_chain::ClipChain,
    /// The frame's first recording failure once the path was recorded, which
    /// its replay reports. The path's vertices and indices were charged to
    /// the frame's budget as they were recorded, so the replay charges
    /// nothing again.
    pub(crate) record_error: Option<RecordError>,
    /// Device-space AABB of the path's coverage in device pixels.
    ///
    /// Used to size the SSAA tile: `ceil(device_bounds.width) × ceil(device_bounds.height)`,
    /// clamped to `[1, viewport]`.  Computed as the AABB of
    /// `vertices[*].position` at record time.
    pub(crate) device_bounds: Rect<f64>,
    /// Blend mode to use when compositing the SSAA 1× tile onto the surface.
    ///
    /// Determines the composite strategy in `GpuReplay::render_ssaa_path`:
    /// tile-safe → fixed-function premul blend; advanced → `flush_advanced_layer`.
    /// Coverage-destructive modes never reach this struct (they stay tessellated).
    pub(crate) blend: BlendMode,
}

impl SsaaPathOp {
    /// Materialize a `DrawSegment` for GPU replay. Its content was charged to
    /// the frame's budget when the path was recorded, so the segment draws on
    /// a replay budget that charges nothing and fails only with the
    /// recording's own failure: a path recorded within the cap replays within
    /// it.
    pub(crate) fn try_to_segment(&self) -> crate::error::Result<DrawSegment> {
        let mut seg = DrawSegment::with_budget(crate::record::budget::RecordingBudget::replaying(
            self.record_error.clone(),
        ));
        seg.vertices
            .extend_from_slice(&mut seg.budget, &self.vertices);
        seg.indices
            .extend_from_slice(&mut seg.budget, &self.indices);
        seg.tess_batches.push(&mut seg.budget, self.batch.clone());
        seg.record_run(DrawRun::Tess(0..1), &self.clip);
        seg.recording_result()?;
        Ok(seg)
    }
}

/// A path's drop shadow: its silhouette blurred by a Gaussian and composited
/// tinted at its offset (ADR-0428), for a path no analytic shadow instance
/// fits.
///
/// CPU data only, like [`SsaaPathOp`]: the GPU passes and their textures are
/// made at replay (`GpuReplay::render_path_shadow`).
#[derive(Clone)]
pub(crate) struct PathShadowOp {
    /// The silhouette's triangles, in device pixels of the root attachment.
    pub(crate) vertices: crate::record::budget::BudgetVec<Vertex>,
    /// 0-based triangle indices into `vertices`.
    pub(crate) indices: crate::record::budget::BudgetVec<u32>,
    /// The axis-aligned bounds of `vertices`.
    pub(crate) device_bounds: Rect<f64>,
    /// The Gaussian's standard deviation in device pixels, finite and positive.
    pub(crate) sigma: f32,
    /// Where the blurred silhouette lands relative to the path, in device pixels.
    pub(crate) offset: [f32; 2],
    /// The shadow's straight-alpha colour.
    pub(crate) color: [f32; 4],
    /// How the blurred mask combines with the crisp silhouette (ADR-0455 §2).
    pub(crate) blur_style: flui_painting::paint::BlurStyle,
    /// Blend mode used when compositing the blurred tile onto the target.
    pub(crate) blend_mode: flui_painting::paint::BlendMode,
    /// The scissor active when the shadow was recorded.
    pub(crate) scissor: ScissorRect,
    /// The clip the composite applies, `None` when the shadow was unclipped.
    pub(crate) clip: Option<GroupClip>,
    /// The recording segment's attachment mapping, which the clip is read in.
    pub(crate) attachment_to_root: [f64; 6],
    /// The frame's first recording failure once the shadow was recorded, which
    /// its replay reports.
    pub(crate) record_error: Option<RecordError>,
    /// The frame graph stages the lowering declared for this op (ADR-0429);
    /// `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<crate::graph::frame::StageId>,
}

// ─── Draw item (top-level ordering enum) ─────────────────────────────────────

/// An item in the draw order list: either a segment of batched commands,
/// an offscreen texture to composite, an opacity layer, or an advanced shape,
/// or an SSAA-supersampled path tile.
pub(crate) enum DrawItem {
    /// An ordered read/filter/write of the current attachment, before subsequent children.
    Backdrop(BackdropOp),
    /// A segment of instanced/tessellated/gradient draw commands.
    Segment(SealedSegment),
    /// An opacity layer: a group of draw items to render offscreen and composite
    /// with the given alpha. Created by `save_layer`/`restore_layer`.
    OpacityLayer(PendingOpacityLayer),
    /// A single tessellated shape drawn with an advanced (dst-read) blend mode.
    ///
    /// Isolated from its surrounding `DrawSegment` at record time so that
    /// `GpuReplay::submit` can render it to an offscreen foreground and call
    /// `flush_advanced_layer` for the backdrop-compositing pass.
    AdvancedShape(AdvancedShapeOp),
    /// An arbitrary SrcOver path fill rendered via SSAA (2× supersample →
    /// box-downsample → premultiplied tile composite).
    ///
    /// Isolated from the surrounding `DrawSegment` at record time so that
    /// `GpuReplay::submit` can execute the 2× render + downsample + composite
    /// sequence at replay time.  Z-order is the insertion position in
    /// `draw_order`.
    SsaaPath(SsaaPathOp),
    /// A path's blurred drop shadow, drawn at replay by a `RenderGraph` chain
    /// of mask, two blur passes and a tinted composite (ADR-0428).
    PathShadow(PathShadowOp),
    /// A bounds-GROWING image filter over an isolated content segment.
    ///
    /// The content segment is rendered to a full-viewport pooled offscreen at
    /// replay time, the pass chain is applied (ping-pong, ≤2 live textures),
    /// and the filtered result is composited at `output_support` via the existing
    /// premultiplied offscreen composite seam (`flush_texture_batch_premultiplied`).
    ///
    /// Z-order is the insertion position in `draw_order`: every earlier item
    /// is on the target before the filter result is composited over it.
    Filter(Box<FilterOp>),
    /// Tiled `Shader::Image` or validated user `Shader::Fragment` draw operation.
    ShaderFill(Box<ShaderFillOp>),
    /// `3D-in-2D` PBR viewport (`Scene3d`) or `2D-in-3D` perspective card group (`CardScene3d`).
    Spatial(crate::scene3d::SpatialOp),
}

/// Specific shader payload carried by [`ShaderFillOp`].
pub(crate) enum ShaderFillPayload {
    Image(flui_painting::paint::ImageShader),
    Fragment(flui_painting::paint::FragmentShader),
}

/// Ordered draw operation for `Shader::Image` and `Shader::Fragment`.
pub(crate) struct ShaderFillOp {
    pub(crate) payload: ShaderFillPayload,
    pub(crate) bounds: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) corner_radii_y: [f32; 4],
    pub(crate) transform: [f32; 4],
    pub(crate) transform_translate: [f32; 4],
    pub(crate) opacity: f32,
    pub(crate) blend: flui_painting::paint::BlendMode,
    pub(crate) scissor: ScissorRect,
    pub(crate) clip: crate::record::clip_chain::ClipChain,
    pub(crate) attachment_to_root: [f64; 6],
    pub(crate) mesh: Option<(Vec<[f32; 2]>, Vec<u32>)>,
}

// Boxing `DrawSegment` inside `SealedSegment` and cold-path `FilterOp` keeps
// `DrawItem` compact (<= 448 B instead of ~2.8 KB) while `FramePainter::recycled_segments`
// reuses `Box<DrawSegment>` across frames with zero warm-frame allocations.
const _: () = assert!(std::mem::size_of::<DrawItem>() <= 448);

/// What a backdrop read does to the pixels under it, in device pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BackdropEffect {
    /// A Gaussian or Dual Kawase blur with device sigmas and boundary tiling.
    Blur {
        sigma: [f32; 2],
        tile_mode: flui_painting::paint::TileMode,
    },
    /// The backdrop resampled through an affine map: the output pixel
    /// centred at `p` shows the backdrop at `map · p`, read through `filter`.
    Resample {
        map: glam::DAffine2,
        filter: ResampleFilter,
    },
}

/// Backdrop input is independent of the output clip and damage write region.
pub(crate) struct BackdropOp {
    pub(crate) attachment_to_root: [f64; 6],
    pub(crate) clip: GroupClip,
    pub(crate) scissor: ScissorRect,
    pub(crate) output_bounds: Rect<f64>,
    /// The whole pixels the clips of the enclosing layers' composites show of the
    /// target (`LayerCompositor::composite_clip_bounds`): the filter neither
    /// reads nor writes past it, as the scene's cull skips what lies there.
    pub(crate) layer_clip_bounds: Option<Rect<f64>>,
    pub(crate) effect: BackdropEffect,
    pub(crate) blend: BlendMode,
    /// Grouped filters read one backdrop snapshot per item list and pass.
    pub(crate) group: Option<flui_layer::BackdropGroupKey>,
    /// The pass of a partial frame the filter was recorded in
    /// (`FramePainter::begin_region_pass`); `0` in a frame of one pass.
    pub(crate) region_pass: u32,
    /// The frame graph stages the lowering declared for this op (ADR-0429);
    /// `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<crate::graph::frame::StageId>,
}

// ─── Opacity layer ────────────────────────────────────────────────────────────

/// A pending opacity layer waiting to be rendered offscreen and composited.
///
/// Created by [`crate::painter::FramePainter::restore_layer`] when opacity < 1.0.
/// During [`crate::painter::FramePainter::render`], the contained segments are
/// flushed into the content transient the frame graph bound to its stage, its
/// filter chain runs, and the last texture is composited onto
/// its attachment with the layer opacity applied as tint alpha (ADR-0429).
// Nested draw payloads are not debug-derived.
pub(crate) struct PendingOpacityLayer {
    /// Draw items accumulated between save_layer and restore_layer
    pub(crate) items: Vec<DrawItem>,
    /// Final segment at the time of restore_layer (may have content)
    pub(crate) final_segment: SealedSegment,
    /// Group opacity to apply during compositing (0.0–1.0)
    pub(crate) opacity: f32,
    /// The layer's region in device coordinates, already cut by the clip:
    /// the composite quad, every pixel of which the composite writes with
    /// [`Self::blend`].
    pub(crate) bounds: Rect<f64>,
    /// Blend mode to apply when compositing this layer onto its parent.
    ///
    /// Stored on the pending layer so the flush path can read it without
    /// coupling it to the record path.  `SrcOver` for plain opacity layers;
    /// the paint's mode, Porter-Duff or advanced, for `saveLayer` with an
    /// explicit one.
    pub(crate) blend: BlendMode,
    /// Color-filter chain applied to the rendered layer before compositing.
    ///
    /// Forwarded from [`SavedLayer::filters`] at restore time. Empty chain =
    /// plain premultiplied composite (the common fast path). Folded left-to-right
    /// in `flush_opacity_layer`, each filter into the step the frame graph
    /// bound to it (ADR-0429).
    pub(crate) filters: LayerFilterChain,
    /// The SDF clip applied to this layer's COMPOSITE: a
    /// `Clip::AntiAliasWithSaveLayer` layer's clip, or the clip a
    /// destination-replacing layer's region needs beyond its rectangle.
    ///
    /// Forwarded from [`SavedLayer::composite_clip`] at restore time and
    /// attached to the composite's `TextureInstance` in `flush_opacity_layer`,
    /// so the clip's coverage multiplies the finished group exactly once.
    pub(crate) composite_clip: Option<GroupClip>,
    /// The frame graph stages the lowering declared for the layer
    /// (ADR-0429); `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<crate::graph::frame::StageId>,
}
