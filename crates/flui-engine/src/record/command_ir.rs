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
use flui_painting::paint::{BlendMode, CoverageClass};
use smallvec::SmallVec;

use crate::{
    record::effects::GradientStop,
    record::glyph_quad::GlyphInstance,
    record::ink::PixelBox,
    record::instancing::{
        ArcInstance, EllipticalRectInstance, InstanceBatch, LinearGradientInstance,
        PlacedGlyphInstance, RadialGradientInstance, RectInstance, ShadowInstance,
        SweepGradientInstance, TextureInstance,
    },
    record::{lens::PaneLens, path_tiles::DrawnLean, run_order::RunOrder, vertex::Vertex},
    resources::{generation::Generation, texture_cache::TextureKey},
    shaders::keys::PipelineKey,
};

mod append;
mod clip_slots;
mod external;
mod filter;
mod parted;
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub(crate) mod printed;
mod shader_fills;
pub(crate) mod shared_scissors;
mod shared_target;
mod silhouette;

pub(crate) use external::{
    ExternalImage, ExternalSource, Onto, PlacedQuads, ShownBackdrop, ShownContent, ShownQuads,
};
pub(crate) use filter::{
    BlurTerminal, ChainStep, FilterFrame, FilterOp, GammaDirection, ImageFilterPass,
    ImageFilterSpec, LayerFilter, LayerFilterChain, MorphOp, ProgramFilterPass, ProjectivePass,
    blur_kernel,
};

pub(crate) use shader_fills::{
    FillPass, GradientPatches, MeshGradient, PlacedPath, ShaderFill, ShaderFillGeometry,
    ShaderFillPaint, TexturedMeshVertex,
};
pub(crate) use shared_target::SharedTarget;
pub(crate) use silhouette::{Silhouette, TilePlacement};

/// The stages an op was lowered to, in the frame graph that lowered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageId(pub(crate) u32);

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
    /// The blend mode this run's pipeline is keyed by.
    ///
    /// Always one the device draws in place (`BlendSources::draws_in_place`): `dispatch_shader`
    /// diverts the others into `DrawItem::AdvancedShape` before a run is recorded.
    pub(crate) blend: BlendMode,
    pub(crate) start: u32,
    pub(crate) count: u32,
    pub(crate) form: GradientForm,
    /// Whether this gradient mesh is a non-idempotent stroke requiring
    /// single-coverage depth testing (ADR-0481 §1).
    pub(crate) single_coverage: crate::device::samples::SingleCoverage,
}

/// What the instances of a [`GradientRun`] are drawn over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GradientForm {
    /// Their boxes, in two parts, with the edge the shader smooths.
    Box,
    /// Their boxes as quads without an edge, each of which ends between pixels and has a colour in all of
    /// them, under a mode that lays a mask (`lays_a_mask`).
    WholePixels,
    /// The triangles at this range of [`DrawSegment::gradient_mesh_indices`]. The run holds exactly one
    /// instance and never merges: its geometry is its own, not the next instance's.
    Mesh(std::ops::Range<u32>),
}

impl GradientForm {
    /// This form in a segment that holds `held` indices before those it names.
    pub(crate) fn after_indices(&self, held: u32) -> Self {
        match self {
            Self::Mesh(indices) => Self::Mesh(indices.start + held..indices.end + held),
            Self::Box | Self::WholePixels => self.clone(),
        }
    }
}

impl GradientRun {
    /// The indices of the triangles its instance is drawn over, where that is a mesh.
    pub(crate) const fn mesh(&self) -> Option<&std::ops::Range<u32>> {
        match &self.form {
            GradientForm::Mesh(indices) => Some(indices),
            GradientForm::Box | GradientForm::WholePixels => None,
        }
    }

    /// Whether a draw of it, a part of `run`, may leave a part of a pixel it covers.
    pub(crate) fn covers_in_part(&self, run: &RecordedRun) -> bool {
        run.is_cut_smoothly() || self.form != GradientForm::WholePixels
    }

    /// Whether one call can draw `next` after it, as far as their geometry goes.
    pub(crate) fn is_drawn_like(&self, next: &Self) -> bool {
        use crate::device::samples::SingleCoverage::NotNeeded;
        let is_plain = self.single_coverage == NotNeeded && next.single_coverage == NotNeeded;
        self.blend == next.blend && self.mesh().is_none() && self.form == next.form && is_plain
    }
}

/// How the partial coverage of an edge reaches the blender. The draws of a run are alike in it,
/// so one that takes passes of its own takes no neighbour along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeBlend {
    /// In the draw's colour.
    Folded,
    /// Beside the colour: as the weight a second blend source takes, or, where there is none,
    /// in passes of the draw's own.
    Apart,
    /// As [`Self::Apart`] where the clip leaves parts of pixels, and nowhere under another: the draws
    /// have no edge of their own ([`GradientForm::WholePixels`]).
    Absent,
    /// Beside the colour and in passes of the draw's own on every device: the sum of `Plus` is
    /// clamped before it could be mixed.
    Clamped,
}

impl EdgeBlend {
    fn of(mode: BlendMode) -> Self {
        match mode.coverage_class() {
            CoverageClass::Absorbing | CoverageClass::Advanced => Self::Folded,
            CoverageClass::Replacing | CoverageClass::Masking => Self::Apart,
            CoverageClass::Saturating => Self::Clamped,
        }
    }
}

/// Whether a draw of triangles under `mode` may be mixed in passes of its own, where what it
/// holds is one operation: two of them drawn together would be mixed once where both lie.
///
/// A clip that leaves parts of pixels is what mixes it so. A recording may be entered under one
/// it was not made under, so the mode alone answers; a pass that mixes nothing apart draws such
/// batches with one call (`TessellatedBatch::runs_on_into`).
fn is_mixed_alone(mode: BlendMode) -> bool {
    EdgeBlend::of(mode) != EdgeBlend::Folded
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
    pub(crate) clip: crate::record::clip_slot::ClipSlot,
    /// Whether this batch is a non-idempotent stroke requiring its own
    /// monotonic single-coverage depth step (ADR-0481 §1 & §2).
    pub(crate) single_coverage: crate::device::samples::SingleCoverage,
    /// Where the edges of its triangles lie.
    pub(crate) edges: TessEdges,
}

/// Where the edges of triangles lie, which says what pass smooths them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TessEdges {
    /// Anywhere: they are smoothed by the four samples of their pass (ADR-0454).
    Free,
    /// On the sides of pixels, so that one sample draws them as four do.
    OnPixels,
}

impl TessellatedBatch {
    /// Whether one draw can cover this batch and `next`: the same pipeline,
    /// scissor, clip and edges, indices that follow this batch's own, and no
    /// single-coverage step, which each stroke that needs one takes alone
    /// (ADR-0481 §2).
    pub(crate) fn runs_on_into(&self, next: &Self) -> bool {
        use crate::device::samples::SingleCoverage;
        self.single_coverage == SingleCoverage::NotNeeded
            && next.single_coverage == SingleCoverage::NotNeeded
            && self.pipeline_key == next.pipeline_key
            && self.scissor == next.scissor
            && self.clip == next.clip
            && self.edges == next.edges
            && self.index_start.checked_add(self.index_count) == Some(next.index_start)
            && next.index_start.checked_add(next.index_count).is_some()
    }
}

/// Per-instance GPU data for one draw of a GPU-resident cached path mesh
/// (ADR-0466 §2): six `f32` affine coefficients (`[m00, m01, m10, m11, tx, ty]`)
/// and four `f32` straight RGBA channels, 40 bytes.
///
/// The entry's slot and generation stay in [`ResidentMeshBatch`] on the CPU
/// and are never uploaded.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ResidentMeshDraw {
    /// Affine transform `[m00, m01, m10, m11, tx, ty]` mapping local mesh
    /// positions to device pixels: `x' = m00*x + m10*y + tx`,
    /// `y' = m01*x + m11*y + ty`.
    pub(crate) affine: [f32; 6],
    /// Straight RGBA colour `[r, g, b, a]` (premultiplied in the fragment
    /// stage), or what [`Self::in_gradient`] puts there.
    pub(crate) color: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ResidentMeshDraw>() == 40);

// Boxing `DrawSegment` inside `SealedSegment` and cold-path `FilterOp` keeps
// `DrawItem` compact (<= 448 B instead of ~2.8 KB) while `SegmentPool`
// reuses `Box<DrawSegment>` across frames with zero warm-frame allocations.
const _: () = assert!(std::mem::size_of::<DrawItem>() <= 448);

impl ResidentMeshDraw {
    /// What stands for the alpha of a draw in a gradient, whose stops hold its own, beside how
    /// the space of its mesh leans ([`DrawnLean`]), which is at least -1 and at most 5. As
    /// `GRADIENT_DRAW` of `path_fill_gradient.wgsl`.
    const GRADIENT: f32 = -8.0;

    /// A draw in the gradient whose header stands at `header` of the segment's stops
    /// ([`GradientHeader`](crate::record::effects::gradient_header::GradientHeader)), the
    /// origin of the mesh's space at `place` in the gradient's box, against which it leans by
    /// `lean`.
    pub(crate) const fn in_gradient(
        affine: [f32; 6],
        header: u32,
        place: [f32; 2],
        lean: DrawnLean,
    ) -> Self {
        let kind = Self::GRADIENT + lean.number();
        Self {
            affine,
            color: [place[0], place[1], header as f32, kind],
        }
    }

    /// Where the header of the gradient it is drawn in stands among the segment's stops;
    /// `None` for a draw in a colour.
    pub(crate) fn gradient_header(&self) -> Option<u32> {
        (self.color[3] < 0.0).then_some(self.color[2] as u32)
    }

    /// The draw where the stops its header stands among come after `base` others.
    #[must_use]
    pub(crate) fn with_stops_after(mut self, base: u32) -> Self {
        if let Some(header) = self.gradient_header() {
            self.color[2] = (header + base) as f32;
        }
        self
    }

    /// The draw with its header counted from the stop at `base`; `None` for a header before it.
    #[must_use]
    pub(crate) fn with_stops_from(mut self, base: u32) -> Option<Self> {
        if let Some(header) = self.gradient_header() {
            self.color[2] = header.checked_sub(base)? as f32;
        }
        Some(self)
    }

    /// Where the transform puts a local mesh position, in device pixels.
    pub(crate) fn place(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [m00, m01, m10, m11, tx, ty] = self.affine;
        [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty]
    }

    /// Vertex buffer layout for slot 0 of the instanced shape pipeline:
    /// untransformed `[f32; 2]` positions stepped per vertex (8 bytes).
    pub(crate) const fn position_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x2];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 2]>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBS,
        }
    }

    /// Vertex buffer layout for slot 1 of the instanced shape pipeline:
    /// 40-byte [`ResidentMeshDraw`] stepped per instance.
    pub(crate) const fn instance_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBS: [wgpu::VertexAttribute; 3] = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 16,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 3,
            },
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBS,
        }
    }
}

/// How a batch of [`DrawSegment::resident_mesh_batches`] draws its entry of
/// the path cache, and so the kind of the run it is recorded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathGeometry {
    /// The triangles of a mesh, whose edges four samples smooth (ADR-0466).
    Mesh,
    /// The tiles of a fill, which work out their coverage at one sample
    /// (ADR-0512).
    Tiles,
    /// The tiles of a path without anti-aliasing, whose pixels are whole: a frame that draws its
    /// fills from triangles (ADR-0515) keeps these, since four samples would soften their edges.
    HardTiles,
}

impl PathGeometry {
    /// A run of batches that draw this way.
    pub(crate) const fn run(self, range: std::ops::Range<usize>) -> DrawRun {
        match self {
            Self::Mesh => DrawRun::ResidentMesh(range),
            Self::Tiles | Self::HardTiles => DrawRun::PathTiles(range),
        }
    }
}

/// What a batch of [`DrawSegment::resident_mesh_batches`] fills its shape with, and so the
/// shader it draws with and what its instances hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathFill {
    /// One colour an instance.
    Color,
    /// A gradient an instance ([`ResidentMeshDraw::in_gradient`]).
    Gradient,
}

/// One recorded draw (or consecutive instanced range) of a GPU-resident path
/// mesh (ADR-0466 §2).
#[derive(Debug, Clone)]
pub(crate) struct ResidentMeshBatch {
    /// The entry's place in [`PathCache`](crate::record::path_cache::PathCache).
    pub(crate) slot: crate::resources::recency::EntryId,
    /// Placement generation checked at splice and replay (ADR-0461 §3).
    pub(crate) generation: Generation,
    /// Whether the entry is drawn as a mesh or as tiles.
    pub(crate) geometry: PathGeometry,
    /// Whether its instances are in a colour or in a gradient.
    pub(crate) fill: PathFill,
    /// The box of the mesh's positions, `[left, top, right, bottom]`, in the
    /// space each instance's transform maps from.
    pub(crate) mesh_bounds: [f32; 4],
    /// Pipeline variant to use for this batch.
    pub(crate) pipeline_key: PipelineKey,
    /// Scissor rect active when this batch was recorded.
    pub(crate) scissor: ScissorRect,
    /// Per-batch SDF clip active when this batch was recorded.
    pub(crate) clip: crate::record::clip_slot::ClipSlot,
    /// First instance index into [`DrawSegment::resident_mesh_instances`].
    pub(crate) instance_start: u32,
    /// Number of consecutive instances in this draw call.
    pub(crate) instance_count: u32,
    /// Whether this batch needs a single-coverage depth step (ADR-0481 §2).
    pub(crate) single_coverage: crate::device::samples::SingleCoverage,
}

impl ResidentMeshBatch {
    /// The batch's instances in [`DrawSegment::resident_mesh_instances`].
    pub(crate) const fn instances(&self) -> std::ops::Range<u32> {
        self.instance_start..self.instance_start + self.instance_count
    }

    /// Whether one draw can cover this batch's instances and `next`'s: they
    /// draw alike ([`Self::draws_with`]) and `next`'s follow this batch's own.
    pub(crate) fn runs_on_into(&self, next: &Self) -> bool {
        self.draws_with(next) && self.instances().end == next.instance_start
    }

    /// Whether this batch and `next` could be one draw, were their instances
    /// next to each other: the same entry, pipeline, scissor and clip, and no
    /// single-coverage step, which each stroke that needs one takes alone
    /// (ADR-0481 §2).
    pub(crate) fn draws_with(&self, next: &Self) -> bool {
        self.draws_in_state_of(next)
            && self.slot == next.slot
            && self.generation == next.generation
            && self.geometry == next.geometry
    }

    /// Whether `next` draws with what a draw of this batch binds beside its
    /// geometry: the pipeline, the fill, the scissor and the clip, and no
    /// single-coverage step.
    pub(crate) fn draws_in_state_of(&self, next: &Self) -> bool {
        use crate::device::samples::SingleCoverage;
        self.single_coverage == SingleCoverage::NotNeeded
            && next.single_coverage == SingleCoverage::NotNeeded
            && self.pipeline_key == next.pipeline_key
            && self.fill == next.fill
            && self.scissor == next.scissor
            && self.clip == next.clip
    }
}

/// A decoded image draw retains source identity and floating filter parameters.
#[derive(Debug, Clone)]
pub(crate) struct CachedImageDraw {
    pub(crate) key: TextureKey,
    /// The placement of the texture the instance's UV rectangle names: the
    /// replay binds only that placement, and a kept recording splices only
    /// while the texture cache still holds it (ADR-0461 §3).
    pub(crate) generation: Generation,
    /// Which program reads that placement's texels.
    pub(crate) route: crate::resources::texture_cache::TexelRoute,
    pub(crate) instance: TextureInstance,
    pub(crate) scissor: ScissorRect,
    pub(crate) mode: flui_painting::paint::BlendMode,
    pub(crate) filter: Option<crate::record::image_source::ImageSourceFilter>,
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
/// `TextureView` / `Buffer` are `Clone` (ref-counted handles), so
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
    /// Per-instance transforms and colours for GPU-resident path meshes
    /// (ADR-0466 §2).
    pub(crate) resident_mesh_instances: crate::record::budget::BudgetVec<ResidentMeshDraw>,
    /// The batches of paths drawn by instance: meshes resident on the GPU
    /// (ADR-0466 §2), in runs of [`DrawRun::ResidentMesh`], and the tiles of
    /// fills (ADR-0512), in runs of [`DrawRun::PathTiles`].
    pub(crate) resident_mesh_batches: crate::record::budget::BudgetVec<ResidentMeshBatch>,
    /// Letters, sampled from the painter's glyph atlas. Text is a batch
    /// like any other, so it takes its place in the segment's phase order
    /// and in every offscreen path a segment can replay through.
    pub(crate) glyph_batch: InstanceBatch<GlyphInstance>,
    pub(crate) glyph_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Glyphs that are mapped, read off a distance field or drawn in a gradient, and those of
    /// one paragraph with them.
    pub(crate) placed_glyph_batch: InstanceBatch<PlacedGlyphInstance>,
    pub(crate) placed_glyph_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Scissor regions for rect instanced batch
    pub(crate) rect_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
    /// Scissor regions for the elliptical rounded box batch
    pub(crate) elliptical_rect_scissors: crate::record::budget::BudgetVec<ScissorRegion>,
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
    /// A group whose mode takes a copy of the target records `SrcOver` and applies the mode once
    /// at the group boundary. An image's filter reads its interpolated sample, before the
    /// tint.
    pub(crate) cached_images: crate::record::budget::BudgetVec<CachedImageDraw>,
    /// Quads over textures made outside the segment. Texel contents remain live: writes into an
    /// application's allocation are visible at submission.
    pub(crate) external_images: crate::record::budget::BudgetVec<ExternalImage>,
    /// How many of the last of them are panes of glass its first run draws beneath the others
    /// ([`SealedSegment::show_beneath`]).
    pub(crate) shown_beneath: usize,
    /// Fills by image shaders and fragment programs.
    pub(crate) shader_fills: crate::record::budget::BudgetVec<ShaderFill>,
    /// The vertices of [`ShaderFillGeometry::TexturedMesh`].
    pub(crate) textured_mesh_vertices: crate::record::budget::BudgetVec<TexturedMeshVertex>,
    /// Indices into [`Self::textured_mesh_vertices`], absolute within the segment.
    pub(crate) textured_mesh_indices: crate::record::budget::BudgetVec<u32>,

    /// Whether a glyph takes the stripes of the display, so that all of the segment are drawn by
    /// the pipelines that know them: told once the frame is recorded (ADR-0528 §3).
    pub(crate) takes_stripes: bool,
    /// What [`Self::draws_tessellated_edges`] is, once it was asked of the recorded segment.
    pub(crate) has_edges: Option<bool>,
    /// Deduplicated per-segment SDF clip table (slot 0 = unclipped).
    pub(crate) clip_table: crate::record::clip_table::ClipTable,
    pub(crate) runs: crate::record::budget::BudgetVec<RecordedRun>,
    /// What the panes of glass recorded among the draws are told apart from them by.
    pub(crate) parted: parted::PartedDraws,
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

    /// [`DrawSegment::cut_to`].
    pub(crate) fn cut_to(&mut self, target: PixelBox, on: PixelBox) {
        self.0.cut_to(target, on);
    }

    /// [`DrawSegment::append`], once nothing is recorded into either any more.
    pub(crate) fn append(&mut self, other: &Self) -> bool {
        self.0.append(&other.0)
    }

    /// [`DrawSegment::draws_tessellated_edges`].
    pub(crate) fn draws_tessellated_edges(&mut self) -> bool {
        self.0.draws_tessellated_edges()
    }

    /// Has its draws read no clip that holds them whole, joins its runs and shares their scissors, which
    /// nothing recorded after may name.
    pub(crate) fn join_runs(&mut self, order: &mut RunOrder) {
        order.name_what_cuts(&mut self.0);
        order.join(&mut self.0);
        order.gather_copies(&mut self.0);
        order.share_scissors(&mut self.0);
    }

    /// [`DrawSegment::colour_letters`].
    pub(crate) fn colour_letters(&mut self, rgb: [f32; 3]) {
        self.0.colour_letters(rgb);
    }

    /// [`DrawSegment::settle_text`], once nothing is recorded into the segment any more.
    pub(crate) fn settle_text(
        &mut self,
        order: flui_platform::SubpixelOrder,
        target: PixelBox,
        place: &mut crate::record::opaque_place::OpaquePlace,
        mixed: &[PixelBox],
    ) {
        self.0.settle_text(order, target, place, mixed);
    }

    /// Has the segment's smooth tiles drawn from the triangles of the same fills,
    /// which [`PathCache`](crate::record::path_cache::PathCache) holds in the
    /// space of the tiles: the instances, the clips and the pixels a run may
    /// change stay as recorded.
    pub(crate) fn draw_tiles_as_meshes(&mut self) {
        let segment = &mut *self.0;
        for at in 0..segment.runs.len() {
            let kind = &segment.runs[at].kind;
            if let DrawRun::PathTiles(range) = kind
                && segment.path_geometry(kind) == Some(PathGeometry::Tiles)
            {
                segment.runs[at].kind = DrawRun::ResidentMesh(range.clone());
            }
        }
        for batch in &mut segment.resident_mesh_batches {
            if batch.geometry == PathGeometry::Tiles {
                batch.geometry = PathGeometry::Mesh;
            }
        }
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
    /// Number of `SingleCoverage::Required` draws inside this run, capped at
    /// `u16::MAX` (`65_535`) so every run fits in one `Depth16Unorm` pass
    /// (ADR-0481 §2).
    pub(crate) single_coverage_steps: u16,
    /// The pixels the run may change, where the recordings it was spliced
    /// from hold them; `None` for a run whose draws were recorded here,
    /// measured once the frame is recorded.
    pub(crate) ink: Option<PixelBox>,
    /// What cuts its draws: the form of [`Self::clip`] until [`SealedSegment::join_runs`], and from
    /// then on, of a chain whose shapes hold a draw whole, what the others make
    /// ([`DrawSegment::name_what_cuts`]).
    pub(crate) form: crate::record::clip_chain::ClipForm,
    /// Whether its quads read the copy taken for the reading run before it: that lies next to it, and none of
    /// the quads of both is on another.
    pub(crate) shares_copy: bool,
}

impl RecordedRun {
    /// Whether the clip may leave a part of a pixel its draws cover.
    pub(crate) fn is_cut_smoothly(&self) -> bool {
        self.form != crate::record::clip_chain::ClipForm::Scissor && self.clip.has_antialias()
    }

    /// Whether what is under its quads is copied before it is drawn.
    pub(crate) const fn takes_a_copy(&self) -> bool {
        matches!(self.kind, DrawRun::ReadingImage(_)) && !self.shares_copy
    }

    /// Takes `ink` into what the run may change, as draws are added to it:
    /// not known once either is not.
    pub(crate) fn reach_further(&mut self, ink: Option<PixelBox>) {
        self.ink = self.ink.zip(ink).map(|(held, more)| held.union(more));
    }
}

/// Painter-order typed ranges, each indexing only its corresponding arena.
#[derive(Debug, Clone)]
pub(crate) enum DrawRun {
    Rect(std::ops::Range<usize>),
    EllipticalRect(std::ops::Range<usize>),
    Arc(std::ops::Range<usize>),
    Shadow(std::ops::Range<usize>),
    LinearGradient(std::ops::Range<usize>),
    RadialGradient(std::ops::Range<usize>),
    SweepGradient(std::ops::Range<usize>),
    Tess(std::ops::Range<usize>),
    ResidentMesh(std::ops::Range<usize>),
    /// Batches of the same arena as [`Self::ResidentMesh`], each the tiles
    /// of a path's fill: they draw their own coverage at one sample
    /// (ADR-0512).
    PathTiles(std::ops::Range<usize>),
    CachedImage(std::ops::Range<usize>),
    /// Quads over textures made outside the segment, mixed by the blender.
    ExternalImage(std::ops::Range<usize>),
    /// Quads of the same arena, each mixed with a copy of what is under it, which the pass before
    /// theirs leaves (ADR-0429 §4). None of a run lies on another.
    ReadingImage(std::ops::Range<usize>),
    /// Fills by image shaders and fragment programs.
    ShaderFill(std::ops::Range<usize>),
    /// Letters on whole device pixels, in one colour each or a colour image.
    Glyph(std::ops::Range<usize>),
    /// Glyphs that are mapped or read off a distance field, and those of one paragraph with them.
    PlacedGlyph(std::ops::Range<usize>),
    /// Glyphs of the same arena as [`Self::PlacedGlyph`], some of which are drawn in a
    /// gradient whose stops the segment holds (ADR-0509).
    GradientGlyph(std::ops::Range<usize>),
}

impl DrawRun {
    /// Whether it draws glyphs of either arena.
    pub(crate) const fn is_of_glyphs(&self) -> bool {
        matches!(
            self,
            Self::Glyph(_) | Self::PlacedGlyph(_) | Self::GradientGlyph(_)
        )
    }

    /// The instances or batches the run draws, in the arena of its kind.
    pub(crate) fn range(&self) -> std::ops::Range<usize> {
        match self {
            Self::Rect(range)
            | Self::EllipticalRect(range)
            | Self::Arc(range)
            | Self::Shadow(range)
            | Self::LinearGradient(range)
            | Self::RadialGradient(range)
            | Self::SweepGradient(range)
            | Self::Tess(range)
            | Self::ResidentMesh(range)
            | Self::PathTiles(range)
            | Self::CachedImage(range)
            | Self::ExternalImage(range)
            | Self::ReadingImage(range)
            | Self::ShaderFill(range)
            | Self::Glyph(range)
            | Self::PlacedGlyph(range)
            | Self::GradientGlyph(range) => range.clone(),
        }
    }

    /// This run and `next`, one of its kind whose range begins where its own ends, as one
    /// run. Placed glyphs in colours and in gradients come to a run in gradients, whose pipeline
    /// draws both.
    pub(crate) fn joined_by(&self, next: &Self) -> Self {
        let (own, next_range) = (self.range(), next.range());
        debug_assert_eq!(own.end, next_range.start, "BUG: joined runs are contiguous");
        let kind = match next {
            Self::GradientGlyph(_) => next,
            _ => self,
        };
        kind.with_range(own.start..next_range.end)
    }

    /// A run of the same kind over `range`.
    pub(crate) fn with_range(&self, range: std::ops::Range<usize>) -> Self {
        match self {
            Self::Rect(_) => Self::Rect(range),
            Self::EllipticalRect(_) => Self::EllipticalRect(range),
            Self::Arc(_) => Self::Arc(range),
            Self::Shadow(_) => Self::Shadow(range),
            Self::LinearGradient(_) => Self::LinearGradient(range),
            Self::RadialGradient(_) => Self::RadialGradient(range),
            Self::SweepGradient(_) => Self::SweepGradient(range),
            Self::Tess(_) => Self::Tess(range),
            Self::ResidentMesh(_) => Self::ResidentMesh(range),
            Self::PathTiles(_) => Self::PathTiles(range),
            Self::CachedImage(_) => Self::CachedImage(range),
            Self::ExternalImage(_) => Self::ExternalImage(range),
            Self::ReadingImage(_) => Self::ReadingImage(range),
            Self::ShaderFill(_) => Self::ShaderFill(range),
            Self::Glyph(_) => Self::Glyph(range),
            Self::PlacedGlyph(_) => Self::PlacedGlyph(range),
            Self::GradientGlyph(_) => Self::GradientGlyph(range),
        }
    }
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
    /// Whether a run of the segment draws glyphs in a gradient.
    pub(crate) fn draws_glyphs_in_gradients(&self) -> bool {
        self.runs
            .iter()
            .any(|run| matches!(run.kind, DrawRun::GradientGlyph(_)))
    }

    /// Those of the baked batches of `range` that draw triangles with edges between pixels
    /// ([`TessEdges::Free`]).
    pub(crate) fn batches_with_edges(
        &self,
        range: std::ops::Range<usize>,
    ) -> impl Iterator<Item = &TessellatedBatch> {
        self.tess_batches[range]
            .iter()
            .filter(|batch| batch.index_count > 0 && batch.edges == TessEdges::Free)
    }

    /// Whether `run` draws triangles whose edges four samples smooth: a `Tess` run with a batch
    /// that holds indices and is not cut to pixels ([`TessEdges`]), or a gradient run with a
    /// span that carries a mesh.
    /// A pass that draws such a run opens at four samples (ADR-0454 §3).
    pub(crate) fn run_draws_tessellated_edges(&self, run: &DrawRun) -> bool {
        match run {
            DrawRun::Tess(range) => self.batches_with_edges(range.clone()).next().is_some(),
            DrawRun::ResidentMesh(range) => self.resident_mesh_batches[range.clone()]
                .iter()
                .any(|batch| batch.instance_count > 0),
            DrawRun::LinearGradient(_) | DrawRun::RadialGradient(_) | DrawRun::SweepGradient(_) => {
                self.gradient_spans(run)
                    .any(|(_, span)| span.mesh().is_some())
            }
            // Tiles work their coverage out at one sample.
            DrawRun::PathTiles(_)
            | DrawRun::Rect(_)
            | DrawRun::EllipticalRect(_)
            | DrawRun::Arc(_)
            | DrawRun::Shadow(_)
            | DrawRun::CachedImage(_)
            | DrawRun::ExternalImage(_)
            | DrawRun::ReadingImage(_)
            | DrawRun::ShaderFill(_)
            | DrawRun::Glyph(_)
            | DrawRun::PlacedGlyph(_)
            | DrawRun::GradientGlyph(_) => false,
        }
    }

    /// Whether a pass of the segment, into which no path is recorded any more, opens at four samples: one
    /// of its runs does [`Self::run_draws_tessellated_edges`]. Every batch is looked at once, however
    /// often segments are appended ([`Self::append`]).
    pub(crate) fn draws_tessellated_edges(&mut self) -> bool {
        if let Some(known) = self.has_edges {
            return known;
        }
        let is_mesh = |batch: &ResidentMeshBatch| {
            batch.geometry == PathGeometry::Mesh && batch.instance_count > 0
        };
        let spans = [
            &self.linear_gradient_runs,
            &self.radial_gradient_runs,
            &self.sweep_gradient_runs,
        ];
        let has_edges = (spans.iter()).any(|spans| spans.iter().any(|span| span.mesh().is_some()))
            || self
                .batches_with_edges(0..self.tess_batches.len())
                .next()
                .is_some()
            || self.resident_mesh_batches.iter().any(is_mesh);
        self.has_edges = Some(has_edges);
        has_edges
    }

    /// How the batches of `run` draw, which are all drawn alike until the frame joins its runs, for
    /// a run of
    /// [`Self::resident_mesh_batches`].
    pub(crate) fn path_geometry(&self, run: &DrawRun) -> Option<PathGeometry> {
        match run {
            DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => {
                let first = self.resident_mesh_batches.get(range.start)?;
                Some(first.geometry)
            }
            _ => None,
        }
    }

    /// The batches that draw tiles a frame may draw from triangles instead.
    pub(crate) fn smooth_tile_batches(&self) -> impl Iterator<Item = &ResidentMeshBatch> {
        self.batches_drawn(PathGeometry::Tiles)
    }

    /// The batches that draw tiles whatever draws the frame's other paths.
    pub(crate) fn hard_tile_batches(&self) -> impl Iterator<Item = &ResidentMeshBatch> {
        self.batches_drawn(PathGeometry::HardTiles)
    }

    fn batches_drawn(&self, geometry: PathGeometry) -> impl Iterator<Item = &ResidentMeshBatch> {
        self.resident_mesh_batches
            .iter()
            .filter(move |batch| batch.geometry == geometry)
    }

    /// The instances `batch`, one of the segment's, draws.
    pub(crate) fn mesh_instances(&self, batch: &ResidentMeshBatch) -> &[ResidentMeshDraw] {
        let range = batch.instances();
        &self.resident_mesh_instances[range.start as usize..range.end as usize]
    }

    /// The pieces of a gradient `run`, each with the span it draws under, in
    /// order; nothing for a run of another family.
    pub(crate) fn gradient_spans(
        &self,
        run: &DrawRun,
    ) -> impl Iterator<Item = (std::ops::Range<usize>, &GradientRun)> {
        let (spans, range): (&[GradientRun], _) = match run {
            DrawRun::LinearGradient(range) => (&self.linear_gradient_runs, range.clone()),
            DrawRun::RadialGradient(range) => (&self.radial_gradient_runs, range.clone()),
            DrawRun::SweepGradient(range) => (&self.sweep_gradient_runs, range.clone()),
            _ => (&[], 0..0),
        };
        spans_within(spans, range)
    }

    /// Create an empty draw segment with pre-allocated batch capacities.
    pub(crate) fn new() -> Self {
        Self::with_budget(crate::record::budget::RecordingBudget::default_frame())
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
    /// refused or invalid draw still fails the frame, or its list's scope where
    /// the fault is the list's own (ADR-0463 §2), while the content no one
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
            resident_mesh_instances: crate::record::budget::BudgetVec::new(),
            resident_mesh_batches: crate::record::budget::BudgetVec::new(),
            rect_scissors: crate::record::budget::BudgetVec::new(),
            elliptical_rect_scissors: crate::record::budget::BudgetVec::new(),
            arc_scissors: crate::record::budget::BudgetVec::new(),
            shadow_scissors: crate::record::budget::BudgetVec::new(),
            linear_gradient_runs: crate::record::budget::BudgetVec::new(),
            radial_gradient_runs: crate::record::budget::BudgetVec::new(),
            sweep_gradient_runs: crate::record::budget::BudgetVec::new(),
            cached_images: crate::record::budget::BudgetVec::new(),
            external_images: crate::record::budget::BudgetVec::new(),
            shown_beneath: 0,
            shader_fills: crate::record::budget::BudgetVec::new(),
            textured_mesh_vertices: crate::record::budget::BudgetVec::new(),
            textured_mesh_indices: crate::record::budget::BudgetVec::new(),
            glyph_batch: InstanceBatch::new(0),
            placed_glyph_batch: InstanceBatch::new(0),
            glyph_scissors: crate::record::budget::BudgetVec::new(),
            placed_glyph_scissors: crate::record::budget::BudgetVec::new(),
            takes_stripes: false,
            has_edges: None,
            clip_table: crate::record::clip_table::ClipTable::default(),
            runs: crate::record::budget::BudgetVec::new(),
            parted: parted::PartedDraws::default(),
            record_error: None,
        }
    }
    /// Clears every arena while retaining their heap capacities, attaching a
    /// new frame or sibling budget.
    pub(crate) fn clear_for_reuse(&mut self, budget: crate::record::budget::RecordingBudget) {
        self.budget = budget;
        self.takes_stripes = false;
        self.has_edges = None;
        self.parted.clear();
        self.shown_beneath = 0;
        self.clip_table.clear();
        self.record_error = None;
        let b = &mut self.budget;
        self.current_gradient_stops.reset_with_budget(b);
        self.gradient_mesh_vertices.reset_with_budget(b);
        self.gradient_mesh_indices.reset_with_budget(b);
        self.vertices.reset_with_budget(b);
        self.indices.reset_with_budget(b);
        self.tess_batches.reset_with_budget(b);
        self.resident_mesh_instances.reset_with_budget(b);
        self.resident_mesh_batches.reset_with_budget(b);
        self.glyph_scissors.reset_with_budget(b);
        self.placed_glyph_scissors.reset_with_budget(b);
        self.rect_scissors.reset_with_budget(b);
        self.elliptical_rect_scissors.reset_with_budget(b);
        self.arc_scissors.reset_with_budget(b);
        self.shadow_scissors.reset_with_budget(b);
        self.linear_gradient_runs.reset_with_budget(b);
        self.radial_gradient_runs.reset_with_budget(b);
        self.sweep_gradient_runs.reset_with_budget(b);
        self.cached_images.reset_with_budget(b);
        self.external_images.reset_with_budget(b);
        self.shader_fills.reset_with_budget(b);
        self.textured_mesh_vertices.reset_with_budget(b);
        self.textured_mesh_indices.reset_with_budget(b);
        self.runs.reset_with_budget(b);
        self.rect_batch.instances.reset_with_budget(b);
        self.elliptical_rect_batch.instances.reset_with_budget(b);
        self.arc_batch.instances.reset_with_budget(b);
        self.shadow_batch.instances.reset_with_budget(b);
        self.linear_gradient_batch.instances.reset_with_budget(b);
        self.radial_gradient_batch.instances.reset_with_budget(b);
        self.sweep_gradient_batch.instances.reset_with_budget(b);
        self.glyph_batch.instances.reset_with_budget(b);
        self.placed_glyph_batch.instances.reset_with_budget(b);
    }
    /// Reset this segment for a fresh frame, keeping its heap arenas and
    /// charging their retained capacities against a fresh default frame budget.
    pub(crate) fn clear_for_new_frame(&mut self) {
        self.takes_stripes = false;
        self.has_edges = None;
        self.parted.clear();
        self.shown_beneath = 0;
        self.clip_table.clear();
        self.record_error = None;
        let retained = self.current_gradient_stops.clear_for_new_frame()
            + self.gradient_mesh_vertices.clear_for_new_frame()
            + self.gradient_mesh_indices.clear_for_new_frame()
            + self.vertices.clear_for_new_frame()
            + self.indices.clear_for_new_frame()
            + self.tess_batches.clear_for_new_frame()
            + self.resident_mesh_instances.clear_for_new_frame()
            + self.resident_mesh_batches.clear_for_new_frame()
            + self.glyph_scissors.clear_for_new_frame()
            + self.placed_glyph_scissors.clear_for_new_frame()
            + self.rect_scissors.clear_for_new_frame()
            + self.elliptical_rect_scissors.clear_for_new_frame()
            + self.arc_scissors.clear_for_new_frame()
            + self.shadow_scissors.clear_for_new_frame()
            + self.linear_gradient_runs.clear_for_new_frame()
            + self.radial_gradient_runs.clear_for_new_frame()
            + self.sweep_gradient_runs.clear_for_new_frame()
            + self.cached_images.clear_for_new_frame()
            + self.external_images.clear_for_new_frame()
            + self.shader_fills.clear_for_new_frame()
            + self.textured_mesh_vertices.clear_for_new_frame()
            + self.textured_mesh_indices.clear_for_new_frame()
            + self.runs.clear_for_new_frame()
            + self.rect_batch.instances.clear_for_new_frame()
            + self.elliptical_rect_batch.instances.clear_for_new_frame()
            + self.arc_batch.instances.clear_for_new_frame()
            + self.shadow_batch.instances.clear_for_new_frame()
            + self.linear_gradient_batch.instances.clear_for_new_frame()
            + self.radial_gradient_batch.instances.clear_for_new_frame()
            + self.sweep_gradient_batch.instances.clear_for_new_frame()
            + self.glyph_batch.instances.clear_for_new_frame()
            + self.placed_glyph_batch.instances.clear_for_new_frame();
        self.budget = crate::record::budget::RecordingBudget::default_frame();
        self.budget.reset_for_new_frame(retained);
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
    pub(crate) fn visit_scissors(
        &self,
        run: &DrawRun,
        visit: &mut dyn FnMut(std::ops::Range<usize>, ScissorRect),
    ) {
        fn pieces<T: InstanceSpan>(
            spans: &[T],
            range: &std::ops::Range<usize>,
            scissor: fn(&T) -> ScissorRect,
            visit: &mut dyn FnMut(std::ops::Range<usize>, ScissorRect),
        ) {
            for (piece, span) in spans_within(spans, range.clone()) {
                visit(piece, scissor(span));
            }
        }
        let region = |region: &ScissorRegion| region.scissor;
        match run {
            DrawRun::Rect(range) => pieces(&self.rect_scissors, range, region, visit),
            DrawRun::EllipticalRect(range) => {
                pieces(&self.elliptical_rect_scissors, range, region, visit);
            }
            DrawRun::Arc(range) => pieces(&self.arc_scissors, range, region, visit),
            DrawRun::Shadow(range) => pieces(&self.shadow_scissors, range, region, visit),
            DrawRun::Glyph(range) => pieces(&self.glyph_scissors, range, region, visit),
            DrawRun::PlacedGlyph(range) | DrawRun::GradientGlyph(range) => {
                pieces(&self.placed_glyph_scissors, range, region, visit);
            }
            DrawRun::LinearGradient(_) | DrawRun::RadialGradient(_) | DrawRun::SweepGradient(_) => {
                for (piece, span) in self.gradient_spans(run) {
                    visit(piece, span.scissor);
                }
            }
            DrawRun::Tess(range) => {
                for (at, batch) in range.clone().zip(&self.tess_batches[range.clone()]) {
                    visit(at..at + 1, batch.scissor);
                }
            }
            DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => {
                for (at, batch) in range
                    .clone()
                    .zip(&self.resident_mesh_batches[range.clone()])
                {
                    visit(at..at + 1, batch.scissor);
                }
            }
            DrawRun::CachedImage(range) => {
                for (at, draw) in range.clone().zip(&self.cached_images[range.clone()]) {
                    visit(at..at + 1, draw.scissor);
                }
            }
            DrawRun::ExternalImage(range) | DrawRun::ReadingImage(range) => {
                for (at, image) in range.clone().zip(&self.external_images[range.clone()]) {
                    visit(at..at + 1, image.scissor);
                }
            }
            DrawRun::ShaderFill(range) => {
                for (at, fill) in range.clone().zip(&self.shader_fills[range.clone()]) {
                    visit(at..at + 1, fill.scissor);
                }
            }
        }
    }
    pub(crate) fn has_retained_capacity(&self) -> bool {
        self.charged_footprint().0 > 0
    }

    /// The capacity bytes and live elements this segment's arenas have
    /// charged.
    pub(crate) fn charged_footprint(&self) -> (usize, usize) {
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
        add(self.resident_mesh_instances.charged_footprint());
        add(self.resident_mesh_batches.charged_footprint());
        add(self.glyph_scissors.charged_footprint());
        add(self.placed_glyph_scissors.charged_footprint());
        add(self.rect_scissors.charged_footprint());
        add(self.elliptical_rect_scissors.charged_footprint());
        add(self.arc_scissors.charged_footprint());
        add(self.shadow_scissors.charged_footprint());
        add(self.linear_gradient_runs.charged_footprint());
        add(self.radial_gradient_runs.charged_footprint());
        add(self.sweep_gradient_runs.charged_footprint());
        add(self.cached_images.charged_footprint());
        add(self.external_images.charged_footprint());
        add(self.shader_fills.charged_footprint());
        add(self.textured_mesh_vertices.charged_footprint());
        add(self.textured_mesh_indices.charged_footprint());
        add(self.runs.charged_footprint());
        add(self.rect_batch.instances.charged_footprint());
        add(self.elliptical_rect_batch.instances.charged_footprint());
        add(self.arc_batch.instances.charged_footprint());
        add(self.shadow_batch.instances.charged_footprint());
        add(self.linear_gradient_batch.instances.charged_footprint());
        add(self.radial_gradient_batch.instances.charged_footprint());
        add(self.sweep_gradient_batch.instances.charged_footprint());
        add(self.glyph_batch.instances.charged_footprint());
        add(self.placed_glyph_batch.instances.charged_footprint());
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

    /// How the edges of the draws of `run` reach the blender, by its first: they do so alike.
    fn edge_blend(&self, run: &DrawRun) -> EdgeBlend {
        let mode = match run {
            DrawRun::Tess(range) => {
                (self.tess_batches.get(range.start)).map(|batch| batch.pipeline_key.blend_mode())
            }
            DrawRun::ResidentMesh(range) => (self.resident_mesh_batches.get(range.start))
                .map(|batch| batch.pipeline_key.blend_mode()),
            DrawRun::CachedImage(range) => {
                (self.cached_images.get(range.start)).map(|draw| draw.mode)
            }
            gradient => match self.gradient_spans(gradient).next() {
                Some((_, span)) if span.form == GradientForm::WholePixels => {
                    return EdgeBlend::Absent;
                }
                first => first.map(|(_, span)| span.blend),
            },
        };
        mode.map_or(EdgeBlend::Folded, EdgeBlend::of)
    }

    /// Number of `SingleCoverage::Required` draws inside `run`.
    pub(crate) fn run_single_coverage_steps(&self, run: &DrawRun) -> usize {
        use crate::device::samples::SingleCoverage;
        match run {
            DrawRun::Tess(range) => self.tess_batches[range.clone()]
                .iter()
                .filter(|b| b.single_coverage == SingleCoverage::Required)
                .count(),
            DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => self.resident_mesh_batches
                [range.clone()]
            .iter()
            .filter(|b| b.single_coverage == SingleCoverage::Required)
            .count(),
            DrawRun::ShaderFill(range) => self.shader_fills[range.clone()]
                .iter()
                .filter(|fill| fill.single_coverage == SingleCoverage::Required)
                .count(),
            _ => self
                .gradient_spans(run)
                .filter(|(_, span)| span.single_coverage == SingleCoverage::Required)
                .count(),
        }
    }

    /// Adds the draws `run` ranges over, after the ones recorded, to the last
    /// run when it is of their kind and clip and their edges blend alike, and else in a run of
    /// their own.
    pub(crate) fn record_run(&mut self, run: DrawRun, clip: &crate::record::clip_chain::ClipChain) {
        self.record_measured_run(run, clip, None);
    }

    /// [`Self::record_run`] of draws that may change no pixel out of `ink`,
    /// when that is known.
    pub(crate) fn record_measured_run(
        &mut self,
        run: DrawRun,
        clip: &crate::record::clip_chain::ClipChain,
        ink: Option<PixelBox>,
    ) {
        if self.budget.error().is_some() {
            return;
        }
        use crate::device::samples::SingleCoverage;
        use DrawRun::{
            Arc, CachedImage, EllipticalRect, ExternalImage, Glyph, GradientGlyph, LinearGradient,
            PathTiles, PlacedGlyph, RadialGradient, Rect, ResidentMesh, ShaderFill, Shadow,
            SweepGradient, Tess,
        };
        let incoming_steps = self.run_single_coverage_steps(&run);
        let is_open = self.last_open_run().is_some();
        let drawn_alike = (self.runs.last()).is_none_or(|previous| {
            self.fill_pass(&previous.kind) == self.fill_pass(&run)
                && self.edge_blend(&previous.kind) == self.edge_blend(&run)
                && self.path_geometry(&previous.kind) == self.path_geometry(&run)
        });
        let merge = if drawn_alike
            && let Some(previous) = self
                .runs
                .last_mut()
                .filter(|previous| is_open && previous.clip == *clip)
            && usize::from(previous.single_coverage_steps).saturating_add(incoming_steps)
                <= SingleCoverage::MAX_STEPS_PER_PASS
        {
            match (&mut previous.kind, &run) {
                (Rect(a), Rect(b))
                | (EllipticalRect(a), EllipticalRect(b))
                | (Arc(a), Arc(b))
                | (Shadow(a), Shadow(b))
                | (LinearGradient(a), LinearGradient(b))
                | (RadialGradient(a), RadialGradient(b))
                | (SweepGradient(a), SweepGradient(b))
                | (Tess(a), Tess(b))
                | (ResidentMesh(a), ResidentMesh(b))
                | (PathTiles(a), PathTiles(b))
                | (CachedImage(a), CachedImage(b))
                | (ExternalImage(a), ExternalImage(b))
                | (ShaderFill(a), ShaderFill(b))
                | (Glyph(a), Glyph(b))
                | (PlacedGlyph(a), PlacedGlyph(b))
                | (GradientGlyph(a), GradientGlyph(b))
                    if a.end == b.start =>
                {
                    a.end = b.end;
                    previous.single_coverage_steps =
                        (usize::from(previous.single_coverage_steps) + incoming_steps)
                            .min(SingleCoverage::MAX_STEPS_PER_PASS) as u16;
                    previous.reach_further(ink);
                    true
                }
                _ => false,
            }
        } else {
            false
        };
        if !merge {
            self.runs.push(
                &mut self.budget,
                RecordedRun {
                    kind: run,
                    clip: clip.clone(),
                    single_coverage_steps: incoming_steps.min(SingleCoverage::MAX_STEPS_PER_PASS)
                        as u16,
                    ink,
                    form: clip.form(),
                    shares_copy: false,
                },
            );
        }
    }

    /// Appends a tessellated batch whose indices follow the segment's last,
    /// extending that batch instead when it is the last run, under the same
    /// clip chain, and one draw can cover both
    /// ([`TessellatedBatch::runs_on_into`]).
    pub(crate) fn push_tess_batch(
        &mut self,
        batch: TessellatedBatch,
        chain: &crate::record::clip_chain::ClipChain,
        ink: Option<PixelBox>,
    ) {
        let batch_index = self.tess_batches.len();
        let adjacent = self.last_open_run().is_some_and(|run| {
            &run.clip == chain
                && matches!(&run.kind, DrawRun::Tess(range) if range.end == batch_index)
        });
        if adjacent
            && !is_mixed_alone(batch.pipeline_key.blend_mode())
            && let Some(last) = self.tess_batches.last_mut()
            && last.runs_on_into(&batch)
        {
            last.index_count += batch.index_count;
            if let Some(run) = self.runs.last_mut() {
                run.reach_further(ink);
            }
            return;
        }
        self.tess_batches.push(&mut self.budget, batch);
        self.record_measured_run(DrawRun::Tess(batch_index..batch_index + 1), chain, ink);
    }

    /// Appends a batch that draws a cached path by instance, a mesh or tiles
    /// ([`PathGeometry`]), whose instances follow the segment's
    /// last, extending that batch into one instanced draw call when it is the
    /// last run under the same clip chain and targets the same cached entry,
    /// generation, pipeline key, scissor and SDF clip (ADR-0466 §2).
    ///
    /// Two draws merge into one batch only when both have
    /// `SingleCoverage::NotNeeded` (ADR-0481 §2): each
    /// `SingleCoverage::Required` stroke keeps its own batch boundary so
    /// replay assigns its own monotonic depth step.
    pub(crate) fn push_resident_mesh_batch(
        &mut self,
        batch: ResidentMeshBatch,
        chain: &crate::record::clip_chain::ClipChain,
        ink: Option<PixelBox>,
    ) {
        let batch_index = self.resident_mesh_batches.len();
        let geometry = batch.geometry;
        // The coverage of tiles is in the draw's own pass whatever the mode.
        let is_mixed_alone =
            geometry == PathGeometry::Mesh && is_mixed_alone(batch.pipeline_key.blend_mode());
        let adjacent = self.last_open_run().is_some_and(|run| {
            &run.clip == chain
                && self.path_geometry(&run.kind) == Some(geometry)
                && run.kind.range().end == batch_index
        });
        let merged = adjacent
            && !is_mixed_alone
            && self.resident_mesh_batches.last_mut().is_some_and(|last| {
                let runs_on = last.runs_on_into(&batch);
                if runs_on {
                    last.instance_count += batch.instance_count;
                }
                runs_on
            });
        if !merged {
            self.resident_mesh_batches.push(&mut self.budget, batch);
            self.record_measured_run(geometry.run(batch_index..batch_index + 1), chain, ink);
        } else if let Some(run) = self.runs.last_mut() {
            run.reach_further(ink);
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
        form: GradientForm,
        single_coverage: crate::device::samples::SingleCoverage,
    ) {
        Self::push_gradient_span(budget, runs, scissor, blend, 1, form, single_coverage);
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
        form: GradientForm,
        single_coverage: crate::device::samples::SingleCoverage,
    ) {
        if budget.has_failed() {
            return;
        }
        let start = runs.last().map_or(0, |r| r.start + r.count);
        let run = GradientRun {
            scissor,
            blend,
            start,
            count,
            form,
            single_coverage,
        };
        if let Some(last) = runs.last_mut()
            && last.scissor == run.scissor
            && last.is_drawn_like(&run)
        {
            last.count += run.count;
            return;
        }
        runs.push(budget, run);
    }

    /// Whether this segment records nothing at all.
    pub(crate) fn is_empty(&self) -> bool {
        self.record_error.is_none()
            && self.budget.error().is_none()
            && self.rect_batch.is_empty()
            && self.elliptical_rect_batch.is_empty()
            && self.arc_batch.is_empty()
            && self.shadow_batch.is_empty()
            && self.linear_gradient_batch.is_empty()
            && self.radial_gradient_batch.is_empty()
            && self.sweep_gradient_batch.is_empty()
            && self.vertices.is_empty()
            && self.tess_batches.is_empty()
            && self.resident_mesh_batches.is_empty()
            && self.cached_images.is_empty()
            && self.external_images.is_empty()
            && self.shader_fills.is_empty()
            && self.glyph_batch.is_empty()
            && self.placed_glyph_batch.is_empty()
    }
}

impl Default for DrawSegment {
    fn default() -> Self {
        Self::with_budget(crate::record::budget::RecordingBudget::default_frame())
    }
}

/// A single draw mixed with a copy of what is under it.
///
/// Recorded (by [`crate::record::batches::DrawBatcher::add_tessellated_with_key`] for a shape)
/// where no blend state of the device draws the paint's mode
/// (`BlendSources::draws_in_place`). Instead
/// of batching the shape into the current `DrawSegment`, the shape's geometry is isolated here
/// and rendered offscreen at replay time, so that `flush_advanced_layer` can read the backdrop
/// and compute the blend.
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
/// A path in a colour is tiles, which cover by area in a pass at one sample
/// (ADR-0512 §4). Tessellated geometry draws into its offscreen target in a four-sample
/// pass that resolves into it (ADR-0454 §2). Either way the edges are smoothed before
/// the blend reads them.
#[derive(Clone)]
pub(crate) struct AdvancedShapeOp {
    /// The one draw of this shape: an instance of a path's tiles, or tessellated geometry
    /// (vertices already baked to device space; indices relative to segment-local base).
    pub(crate) segment: SealedSegment,
    /// The mode the shape is mixed with the backdrop by.
    pub(crate) mode: BlendMode,
    /// Device-space AABB of the producer's coverage in device pixels.
    ///
    /// For tessellated shapes: computed as the AABB of `segment.vertices[*].position`
    /// (baked to device space at record time).
    ///
    /// For tiles: the box their instance takes the bounds of the tiles to.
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
    pub(crate) stage: Option<StageId>,
}

/// How a segment shows a path shadow.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShownShadow {
    pub(crate) content: ShownContent,
    /// The content of the shadow whose turn draws the tiles of all that share their passes.
    pub(crate) sheet: ShownContent,
    /// The root pixels it writes, whole ones; `None` where none.
    pub(crate) output: Option<Rect<f64>>,
}

/// A path's drop shadow: its silhouette blurred by a Gaussian and composited
/// tinted at its offset (ADR-0428), for a path no analytic shadow instance
/// fits.
///
/// CPU data only, like [`AdvancedShapeOp`]: the GPU passes and their textures
/// are made at replay (`GpuReplay::replay_path_shadows`).
#[derive(Clone)]
pub(crate) struct PathShadowOp {
    /// The shape the mask is cut from.
    pub(crate) silhouette: Silhouette,
    /// The box around the silhouette, in device pixels of the root attachment.
    pub(crate) device_bounds: Rect<f64>,
    /// The Gaussian on the device, its deviations finite and positive.
    pub(crate) blur: flui_painting::paint::DeviceKernel,
    /// Where the blurred silhouette lands relative to the path, in device pixels.
    pub(crate) offset: [f32; 2],
    /// The shadow's straight-alpha colour.
    pub(crate) color: [f32; 4],
    /// How the blurred mask combines with the crisp silhouette (ADR-0455 §2).
    pub(crate) blur_style: flui_painting::paint::BlurStyle,
    /// Blend mode used when compositing the blurred tile onto the target.
    pub(crate) blend_mode: flui_painting::paint::BlendMode,
    /// Where a segment draws its quad (`record::content_place`), so that its own turn draws the tiles
    /// alone.
    pub(crate) shown_as: Option<ShownShadow>,
    /// The scissor active when the shadow was recorded.
    pub(crate) scissor: ScissorRect,
    /// The clip the composite applies, `None` when the shadow was unclipped.
    pub(crate) clip: Option<GroupClip>,
    /// The frame's first recording failure once the shadow was recorded, which
    /// its replay reports.
    pub(crate) record_error: Option<RecordError>,
    /// The frame graph stages the lowering declared for this op (ADR-0429);
    /// `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<StageId>,
}

// ─── Draw item (top-level ordering enum) ─────────────────────────────────────

/// An item in the draw order list: a segment of batched commands, or an item
/// a pass of its own draws (a backdrop, a layer, an advanced shape, a shadow,
/// a filter, a 3D scene).
pub(crate) enum DrawItem {
    /// An ordered read/filter/write of the current attachment, before subsequent children.
    Backdrop(BackdropOp),
    /// A segment of instanced/tessellated/gradient draw commands.
    Segment(SealedSegment),
    /// An opacity layer: a group of draw items to render offscreen and composite
    /// with the given alpha. Created by `save_layer`/`restore_layer`.
    OpacityLayer(PendingOpacityLayer),
    /// A single draw mixed with a copy of what is under it, under a mode no blend state of the
    /// device draws.
    ///
    /// Isolated from its surrounding `DrawSegment` at record time so that
    /// `GpuReplay::submit` can render it to an offscreen foreground and call
    /// `flush_advanced_layer` for the backdrop-compositing pass.
    AdvancedShape(AdvancedShapeOp),
    /// A path's blurred drop shadow, drawn at replay by a `RenderGraph` chain
    /// of mask, two blur passes and a tinted composite (ADR-0428).
    PathShadow(PathShadowOp),
    /// A bounds-GROWING image filter over an isolated content segment.
    ///
    /// The content segment is rendered to a full-viewport pooled offscreen at
    /// replay time, the pass chain is applied (ping-pong, ≤2 live textures),
    /// and the filtered result is composited at `output_support` via the existing
    /// premultiplied offscreen composite seam (`flush_texture_batch_premultiplied_with_mode_and_clip`).
    ///
    /// Z-order is the insertion position in `draw_order`: every earlier item
    /// is on the target before the filter result is composited over it.
    Filter(Box<FilterOp>),
    /// `3D-in-2D` PBR viewport (`Scene3d`) or `2D-in-3D` perspective card group (`CardScene3d`).
    Spatial(crate::record::spatial::SpatialOp),
}

impl DrawItem {
    /// Whether a segment draws what the item makes (`record::content_place`), so its own turn leaves the
    /// attachment as it is.
    pub(crate) fn is_shown_by_a_segment(&self) -> bool {
        match self {
            Self::OpacityLayer(layer) => !layer.shown_as.is_empty(),
            Self::Filter(op) => op.shown_as.is_some(),
            Self::PathShadow(op) => op.shown_as.is_some(),
            Self::Spatial(op) => op.shown_as.is_some(),
            Self::Segment(_) | Self::Backdrop(_) | Self::AdvancedShape(_) => false,
        }
    }
}

/// Backdrop input is independent of the output clip and damage write region.
pub(crate) struct BackdropOp {
    pub(crate) clip: GroupClip,
    pub(crate) scissor: ScissorRect,
    pub(crate) output_bounds: Rect<f64>,
    /// The whole pixels the clips of the enclosing layers' composites show of the
    /// target (`LayerCompositor::composite_clip_bounds`): the filter neither
    /// reads nor writes past it, as the scene's cull skips what lies there.
    pub(crate) layer_clip_bounds: Option<Rect<f64>>,
    /// The filter's device passes, in the order they run over the one copy
    /// of the backdrop (ADR-0468); inline for the usual single step.
    pub(crate) chain: SmallVec<[ImageFilterPass; 1]>,
    /// What its quad does to the texels the chain makes: the matrix of colours that ended the chain, of a pane drawn
    /// over what is there with no lens, whose shader reads no filter.
    pub(crate) coloring: Option<Box<crate::record::image_source::ImageColoring>>,
    pub(crate) blend: BlendMode,
    /// How the pane bends what it shows, if it is one of glass. It is then drawn over what is there,
    /// whatever `blend` says.
    pub(crate) lens: Option<PaneLens>,
    /// Grouped filters read the backdrop where the first of them in an item
    /// list and pass stands.
    pub(crate) group: Option<flui_layer::BackdropGroupKey>,
    /// Whether the pane was recorded with a group. Others of it may stand before it in a list its layer is
    /// put into later, where a key the painter made is on no other pane.
    pub(crate) is_group_given: bool,
    /// The pass of a partial frame the filter was recorded in
    /// (`FramePainter::begin_region_pass`); `0` in a frame of one pass.
    pub(crate) region_pass: u32,
    /// Whether it is the last item of a rect of a partial frame. What follows is drawn in the pass
    /// of another rect, whose attachment may hold no pixel of this one.
    pub(crate) ends_a_rect: bool,
    /// The pixels it reads or writes, or more, once a list drawn after it has asked for them
    /// (`FramePainter::go_beneath`).
    pub(crate) read: Option<PixelBox>,
    /// The frame graph stages the lowering declared for this op (ADR-0429);
    /// `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<StageId>,
}

impl BackdropOp {
    /// Whether both read the backdrop the first pane of one group captures.
    pub(crate) fn is_in_the_group_of(&self, leader: &Self) -> bool {
        self.group == leader.group && self.region_pass == leader.region_pass
    }

    /// The box of the pixels the filter writes; `None` where its clips leave none.
    pub(crate) fn written(&self) -> Option<Rect<f64>> {
        let own = self.within_own_clips()?;
        (self.layer_clip_bounds)
            .map_or(Some(own), |shown| own.intersect(&shown))
            .filter(|written| !written.is_empty())
    }

    /// The box of the filter in the layer that holds it: under the clips in that layer, whatever the
    /// clips around the layer show of it. `None` where its clips leave none.
    pub(crate) fn within_own_clips(&self) -> Option<Rect<f64>> {
        let shown = [
            self.scissor.map(crate::pixel_space::RootRect::bounds),
            // Replay reports a clip whose bounds are refused.
            self.clip.chain.root_pixels().ok().flatten(),
        ];
        (shown.into_iter().flatten())
            .try_fold(self.output_bounds, |written, shown| {
                written.intersect(&shown)
            })
            .filter(|written| !written.is_empty())
    }

    /// Whether the pane takes the backdrop its group shares, being the first of it, of an attachment
    /// that holds `shown`: one that its clips leave no pixel of captures nothing, nor does one whose clip
    /// replay refuses.
    pub(crate) fn captures_in(&self, shown: Rect<f64>) -> bool {
        self.clip.chain.root_pixels().is_ok()
            && (self.written().and_then(|written| written.intersect(&shown)))
                .is_some_and(|written| !written.is_empty())
    }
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
    /// The part of [`Self::bounds`] the composite may change a pixel of: less than the whole
    /// where the layer is wider than its content for a backdrop filter in it to read.
    pub(crate) content: Rect<f64>,
    /// Blend mode to apply when compositing this layer onto its parent.
    ///
    /// Stored on the pending layer so the flush path can read it without
    /// coupling it to the record path.  `SrcOver` for plain opacity layers;
    /// the paint's mode, Porter-Duff or advanced, for `saveLayer` with an
    /// explicit one.
    pub(crate) blend: BlendMode,
    /// The last of its filters, where the quad that shows it applies them (`record::layer_share`).
    pub(crate) coloring: Option<Box<crate::record::image_source::ImageColoring>>,
    /// Color-filter chain applied to the rendered layer before compositing.
    ///
    /// Forwarded from [`SavedLayer::filters`](crate::record::compositor::SavedLayer::filters) at restore time. Empty chain =
    /// plain premultiplied composite (the common fast path). Folded left-to-right
    /// in `flush_opacity_layer`, each filter into the step the frame graph
    /// bound to it (ADR-0429).
    pub(crate) filters: LayerFilterChain,
    /// The SDF clip applied to this layer's COMPOSITE: a
    /// `Clip::AntiAliasWithSaveLayer` layer's clip, or the clip a
    /// destination-replacing layer's region needs beyond its rectangle.
    ///
    /// Forwarded from [`SavedLayer::composite_clip`](crate::record::compositor::SavedLayer::composite_clip) at restore time and
    /// attached to the composite's `TextureInstance` in `flush_opacity_layer`,
    /// so the clip's coverage multiplies the finished group exactly once.
    pub(crate) composite_clip: Option<GroupClip>,
    /// Which half of a layer with a native view in it this is, if one.
    pub(crate) half: Option<super::compositor::GroupHalf>,
    /// Its numbers where a segment draws its quads (`record::content_place`), so that its own turn draws
    /// nothing into the attachment: its own, and those of the layers inside others that share its target.
    pub(crate) shown_as: SmallVec<[ShownContent; 1]>,
    /// The target it draws in, once the frame is recorded, of a layer that may draw with others.
    pub(crate) shared: Option<SharedTarget>,
    /// The frame graph stages the lowering declared for the layer
    /// (ADR-0429); `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<StageId>,
}
