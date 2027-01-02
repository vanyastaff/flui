//! Ordered replay of one sealed segment: `flush_segment` walks the segment's
//! typed runs in their order and replays each over the immutable arena
//! slices, keeping contiguous geometry runs in one render pass and starting a
//! fresh pass state (`QuadReplayState`) at every barrier.

use std::ops::Range;

use flui_foundation::MemoryHolderKind;
use flui_layer::DamageRect;
use smallvec::SmallVec;

use super::clip_stretch::{ClipStretch, clip_stretches};
use super::run_clip::{reads_a_mask, run_clip};
use super::{
    DrawRun, DrawSegment, GpuResources, GradientKind, MeshBuffers, OpenPass, ScissorRect,
    beneath::quads_of_one_copy,
    coverage::run_needs_portable,
    early_z::OrdinaryInputs,
    path_meshes::{PreparedResidentMeshes, PreparedTess},
    scissor_texels,
    shader_fills::{PreparedFill, keeps_coverage_apart},
};
use crate::{
    device::{
        RenderTarget,
        encoder::CountedPass,
        samples::{DepthUse, PassDepth, SingleCoverage},
    },
    error::Result,
    pipelines::{
        runs::RunPipeline,
        variants::{BlendKey, needs_portable},
    },
    pixel_space::{AttachmentOrigin, TexelRect},
    record::{
        clip_chain::ClipForm,
        command_ir::{FillPass, PathFill, RecordedRun, ResidentMeshDraw, TessEdges, spans_within},
        effects::{LinearGradientInstance, RadialGradientInstance, SweepGradientInstance},
        instancing::PlacedGlyphInstance,
        path_cache::PathCache,
    },
    replay::clip::{ClipBinding, MaskFootprint},
    replay::edge_rects::{EdgeRects, EdgeShape},
    replay::portable_coverage::PortableCoveragePipeline,
    replay::sample_pass::{
        PartialFourSample, PassGpu, RenderTargetPass as _, TessellatedEdges, serves_four_samples,
    },
    replay::{GpuReplay, ReplayContext, quad},
    resources::{
        glyph_atlas::GlyphBindings,
        memory::{DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder},
        uniform_pool::{DynamicUniformBinding, RingBlock},
    },
    shaders::keys::BlendSources,
};

// Render-pass state is local: barriers start a fresh cache. Pipeline families
// share group zero, while the clipped shape (empty), glyph and gradient group
// one have distinct layouts.
#[derive(Default)]
pub(super) struct QuadReplayState {
    scissor: Option<TexelRect>,
    /// What group 1 holds: `0` the clipped shape layout's empty group, `1` the
    /// glyph atlas, `2` a gradient's stops, `3` the glyph atlas beside the
    /// stops; `None` when unknown.
    secondary: Option<u8>,
    instanced_pipeline: Option<RunPipeline>,
    gradient_pipeline: Option<(GradientKind, BlendKey, PassDepth)>,
    /// What slot 1 holds: `0..=8` the typed arena of that index, `9` the
    /// external images' instances, `10` the cached images'.
    vertex_slot: Option<usize>,
    /// Slot 0 and the index buffer hold a gradient mesh, not `quad::QuadMeshes`.
    mesh_bound: bool,
    /// Prefix layout family under which group 2 (`clip_table`) is currently bound:
    /// `1` = shape (`[viewport, empty, clip_table]`, `PipelineSet::shape_group_one`),
    /// `2` = glyph (`[viewport, glyph_atlas, clip_table]`),
    /// `3` = gradient (`[viewport, gradient_stops, clip_table]`),
    /// `4` = texture (`[viewport, texture, clip_table]`),
    /// `5` = glyphs in gradients (`[viewport, glyph_atlas with stops, clip_table]`).
    clip_table_family: Option<u8>,
}

impl QuadReplayState {
    fn scissor(
        &mut self,
        pass: &mut crate::device::encoder::CountedPass<'_>,
        rect: ScissorRect,
        size: (u32, u32),
        origin: AttachmentOrigin,
    ) -> bool {
        let Some(rect) = scissor_texels(rect, size, origin) else {
            return false;
        };
        if self.scissor != Some(rect) {
            pass.set_scissor(rect);
            self.scissor = Some(rect);
        }
        true
    }
}

/// Which triangles of a segment a pass draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Triangles {
    /// Each batch.
    All,
    /// Those of [`TessEdges::OnPixels`], which one sample draws whole. The pass leaves the rest
    /// to its rects (ADR-0482).
    OnPixels,
}

impl Triangles {
    /// Whether the pass draws the batches of `edges`.
    pub(super) fn hold(self, edges: TessEdges) -> bool {
        self == Self::All || edges == TessEdges::OnPixels
    }
}

/// A segment and what one flush uploaded for it: everything its runs read,
/// whichever pass replays them.
#[derive(Clone, Copy)]
pub(super) struct PreparedSegment<'a> {
    pub(super) segment: &'a DrawSegment,
    pub(super) tess: Option<&'a PreparedTess>,
    /// Which batches of `tess` the pass draws.
    pub(super) triangles: Triangles,
    pub(super) resident_meshes: Option<&'a PreparedResidentMeshes<'a>>,
    /// What the tiles of fills draw from: the uploads of `resident_meshes`.
    /// A pass that leaves the edges of triangles to its rects drops that
    /// field and keeps this one, since a fill's tiles have no such edge.
    pub(super) path_tiles: Option<&'a PreparedResidentMeshes<'a>>,
    cached_images: Option<&'a super::PreparedImages>,
    external_images: Option<&'a super::PreparedImages>,
    pub(super) buffers: &'a [Option<wgpu::Buffer>; 9],
    pub(super) gradient_mesh: Option<&'a MeshBuffers>,
    pub(super) textured_mesh: Option<&'a MeshBuffers>,
    /// What each fill of a shader binds, by its place in the segment.
    pub(super) shader_fills: &'a [PreparedFill],
    /// The tiles of the paths such a fill draws.
    pub(super) path_cache: Option<&'a PathCache>,
    pub(super) stop_binding: Option<&'a wgpu::BindGroup>,
    /// The glyph atlas and the stops in one group, for a segment that draws
    /// glyphs in gradients.
    glyph_gradient_binding: Option<&'a wgpu::BindGroup>,
    pub(super) effective_clip_table: &'a DynamicUniformBinding,
}

impl PreparedSegment<'_> {
    /// Whether `run`, which does not isolate its coverage, draws in a pass it
    /// may share with other runs: what it draws from was uploaded.
    fn draws_in_a_shared_pass(&self, run: &RecordedRun) -> bool {
        match &run.kind {
            DrawRun::Tess(_) => self.tess.is_some(),
            DrawRun::ResidentMesh(_) => self.resident_meshes.is_some(),
            DrawRun::PathTiles(_) => self.path_tiles.is_some(),
            DrawRun::CachedImage(_) => self.cached_images.is_some(),
            DrawRun::ExternalImage(_) | DrawRun::ReadingImage(_) => self.external_images.is_some(),
            _ => true,
        }
    }

    /// Whether `run` draws edges of triangles that were uploaded.
    fn draws_tessellated_edges(&self, run: &DrawRun) -> bool {
        let uploaded = match run {
            DrawRun::Tess(_) => self.tess.is_some(),
            DrawRun::ResidentMesh(_) => self.resident_meshes.is_some(),
            DrawRun::PathTiles(_) => self.path_tiles.is_some(),
            _ => self.gradient_mesh.is_some(),
        };
        uploaded && self.segment.run_draws_tessellated_edges(run)
    }
}

/// The clip binding of each run of a segment where the segment's own target is
/// the attachment. They are resolved when the first pass over that target
/// needs one: a partial frame may draw every run over its rect alone, at an
/// origin of its own.
struct RootClips {
    /// One a run once `resolved`; none for a segment that reads no mask.
    bindings: Vec<wgpu::BindGroup>,
    /// Whether a run reads a coverage mask ([`reads_a_mask`]).
    masked: bool,
    resolved: bool,
}

impl RootClips {
    /// The clips of `segment`, unresolved, in the room of `bindings`.
    fn of(
        device: &wgpu::Device,
        segment: &DrawSegment,
        mut bindings: Vec<wgpu::BindGroup>,
    ) -> Self {
        bindings.clear();
        Self {
            bindings,
            masked: (segment.runs.iter()).any(|run| reads_a_mask(device, segment, run)),
            resolved: false,
        }
    }

    /// The bindings of the runs from `run` on, once resolved; `None` when no
    /// run reads a mask.
    fn per_run_from(&self, run: usize) -> Option<&[wgpu::BindGroup]> {
        self.masked.then(|| &self.bindings[run..])
    }
}

/// One distinct clip a segment's runs read a mask for: the attachment pixels
/// its draws can write, then the binding prepared over them.
#[derive(Default)]
pub(crate) struct ClipUse {
    footprint: Option<MaskFootprint>,
    binding: Option<ClipBinding>,
}

/// Gradient stops stored per row of the ramp texture (`1024` `Rgba32Float`
/// texels at two texels per stop, matching `GRADIENT_STOP_ROW_TEXELS` in
/// `shaders/gradients/stops.wgsl`).
pub(crate) const GRADIENT_STOPS_PER_ROW: u32 =
    crate::shaders::keys::GRADIENT_STOP_TEXTURE_WIDTH / 2;

fn ramp_bytes(rows: u32) -> u64 {
    u64::from(rows) * (crate::shaders::keys::GRADIENT_STOP_ROW_BYTES as u64)
}

/// The ramp texture of a frame and the groups its stops are read through.
struct Ramp {
    rows: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
    /// The stops beside the glyph atlas, once glyphs were drawn in a gradient:
    /// it goes with the ramp, or with the pages of the atlas.
    with_glyphs: Option<StopsWithGlyphs>,
}

/// The one group a run of glyphs in gradients reads both the atlas and the
/// stops through (ADR-0509 §5).
struct StopsWithGlyphs {
    /// The group of the atlas's pages as they were.
    atlas: wgpu::BindGroup,
    group: wgpu::BindGroup,
}

/// One transient `Rgba32Float` ramp texture packing every gradient segment's
/// stops across the frame, grown by powers of two and evicted through the
/// memory ledger (`ADR-0461`).
pub(crate) struct GradientStopRamp {
    ramp: Option<Ramp>,
    retired: Vec<(u32, wgpu::Texture)>,
    cursor_rows: u32,
    now: DrawTick,
    last_used: DrawTick,
    dropped: DroppedBytes,
    scratch: Vec<u8>,
    linear_scratch: Vec<LinearGradientInstance>,
    radial_scratch: Vec<RadialGradientInstance>,
    sweep_scratch: Vec<SweepGradientInstance>,
    glyph_scratch: Vec<PlacedGlyphInstance>,
    path_scratch: Vec<ResidentMeshDraw>,
}

impl GradientStopRamp {
    pub(crate) fn new() -> Self {
        Self {
            ramp: None,
            retired: Vec::new(),
            cursor_rows: 0,
            now: DrawTick::default(),
            last_used: DrawTick::default(),
            dropped: DroppedBytes::default(),
            scratch: Vec::new(),
            linear_scratch: Vec::new(),
            radial_scratch: Vec::new(),
            sweep_scratch: Vec::new(),
            glyph_scratch: Vec::new(),
            path_scratch: Vec::new(),
        }
    }

    pub(crate) fn held_bytes(&self) -> u64 {
        let active = self.ramp.as_ref().map_or(0, |ramp| ramp_bytes(ramp.rows));
        let retired: u64 = self.retired.iter().map(|(rows, _)| ramp_bytes(*rows)).sum();
        active.saturating_add(retired)
    }

    fn ensure_capacity(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        needed_rows: u32,
        max_rows: u32,
    ) -> crate::error::Result<()> {
        if needed_rows == 0 {
            return Ok(());
        }
        let existing_rows = self.ramp.as_ref().map_or(0, |ramp| ramp.rows);
        if existing_rows >= needed_rows {
            return Ok(());
        }
        let target_rows = needed_rows
            .checked_next_power_of_two()
            .unwrap_or(max_rows)
            .min(max_rows);
        resources.reserve_prepared(crate::device::domain::PreparedCost::objects(2))?;
        encoder.count_texture_creations(1);
        encoder.count_bind_group_creations(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Frame Gradient Stop Ramp"),
            size: wgpu::Extent3d {
                width: crate::shaders::keys::GRADIENT_STOP_TEXTURE_WIDTH,
                height: target_rows,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Frame Gradient Stop Ramp Bind Group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        if let Some(old) = self.ramp.take() {
            if self.cursor_rows > 0 {
                self.retired.push((old.rows, old.texture));
            } else {
                self.dropped
                    .add(MemoryClass::Transient, ramp_bytes(old.rows));
            }
        }
        self.ramp = Some(Ramp {
            rows: target_rows,
            texture,
            view,
            group,
            with_glyphs: None,
        });
        Ok(())
    }

    /// Pre-allocates the frame's ramp capacity when `submit` knows the total
    /// stop rows across its draw items, so a cold multi-segment frame creates
    /// one texture and one bind group instead of stepping powers of two.
    pub(crate) fn reserve_frame_rows(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        total_rows: u32,
        max_rows: u32,
    ) -> crate::error::Result<()> {
        if total_rows == 0 {
            return Ok(());
        }
        self.ensure_capacity(
            device,
            layout,
            resources,
            encoder,
            total_rows.min(max_rows),
            max_rows,
        )
    }

    /// Packs `stops` at the next free row of the frame's ramp texture and
    /// returns the group they are read through and the place of the first.
    pub(crate) fn prepare_segment(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        stops: &[u8],
    ) -> crate::error::Result<(wgpu::BindGroup, u32)> {
        let max_rows = device.limits().max_texture_dimension_2d;
        let Some(rows) = crate::pipelines::effects::gradient_stop_rows(stops.len(), max_rows)
        else {
            return Err(crate::error::Error::PreparedResourceLimit {
                resource: "gradient stop bytes",
                requested: stops.len(),
                limit: max_rows as usize * crate::shaders::keys::GRADIENT_STOP_ROW_BYTES,
            });
        };
        self.last_used = self.now;
        if self
            .cursor_rows
            .checked_add(rows)
            .is_none_or(|end| end > max_rows)
        {
            if let Some(old) = self.ramp.take() {
                self.retired.push((old.rows, old.texture));
            }
            self.cursor_rows = 0;
        }
        let base_row = self.cursor_rows;
        let end_row = base_row + rows;
        self.ensure_capacity(device, layout, resources, encoder, end_row, max_rows)?;
        self.cursor_rows = end_row;

        let total_bytes = rows as usize * crate::shaders::keys::GRADIENT_STOP_ROW_BYTES;
        self.scratch.clear();
        self.scratch.extend_from_slice(stops);
        self.scratch.resize(total_bytes, 0);

        let ramp = self
            .ramp
            .as_ref()
            .expect("BUG: ensure_capacity populates the gradient stop ramp");
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &ramp.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: base_row,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &self.scratch,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(crate::shaders::keys::GRADIENT_STOP_ROW_BYTES as u32),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width: crate::shaders::keys::GRADIENT_STOP_TEXTURE_WIDTH,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        Ok((ramp.group.clone(), base_row * GRADIENT_STOPS_PER_ROW))
    }

    /// The group a run of glyphs in gradients reads `atlas` and the stops
    /// [`Self::prepare_segment`] packed last through, made once for a ramp and
    /// the pages of an atlas.
    pub(crate) fn group_with_glyphs(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        atlas: &GlyphBindings,
    ) -> crate::error::Result<wgpu::BindGroup> {
        self.release_glyph_pages_but(atlas);
        let ramp = self
            .ramp
            .as_mut()
            .expect("BUG: a segment with glyphs in gradients packed their stops");
        if let Some(held) = &ramp.with_glyphs {
            return Ok(held.group.clone());
        }
        resources.reserve_prepared(crate::device::domain::PreparedCost::objects(1))?;
        encoder.count_bind_group_creations(1);
        let group = atlas.with_stops(device, layout, &ramp.view);
        ramp.with_glyphs = Some(StopsWithGlyphs {
            atlas: atlas.group().clone(),
            group: group.clone(),
        });
        Ok(group)
    }

    /// Drops the group held over the pages of a glyph atlas that are not
    /// `atlas`'s, so that it keeps no page alive the atlas let go.
    pub(crate) fn release_glyph_pages_but(&mut self, atlas: &GlyphBindings) {
        if let Some(ramp) = &mut self.ramp {
            ramp.with_glyphs
                .take_if(|held| held.atlas != *atlas.group());
        }
    }

    /// The bytes of the linear, radial and sweep instances and of the glyphs of
    /// `segment`, `base_stop` added to the place of the stops each reads:
    /// those of the segment where nothing moves, staged into reusable scratch
    /// buffers otherwise.
    pub(super) fn rebased_arenas<'a>(
        &'a mut self,
        segment: &'a DrawSegment,
        base_stop: u32,
    ) -> [&'a [u8]; 4] {
        let glyphs = &segment.placed_glyph_batch.instances;
        if base_stop == 0 {
            return [
                bytemuck::cast_slice(&segment.linear_gradient_batch.instances),
                bytemuck::cast_slice(&segment.radial_gradient_batch.instances),
                bytemuck::cast_slice(&segment.sweep_gradient_batch.instances),
                bytemuck::cast_slice(glyphs),
            ];
        }
        self.linear_scratch.clear();
        self.linear_scratch.extend(
            segment
                .linear_gradient_batch
                .instances
                .iter()
                .map(|inst| inst.with_stop_offset(inst.stop_offset + base_stop)),
        );
        self.radial_scratch.clear();
        self.radial_scratch.extend(
            segment
                .radial_gradient_batch
                .instances
                .iter()
                .map(|inst| inst.with_stop_offset(inst.stop_offset + base_stop)),
        );
        self.sweep_scratch.clear();
        self.sweep_scratch.extend(
            segment
                .sweep_gradient_batch
                .instances
                .iter()
                .map(|inst| inst.with_stop_offset(inst.stop_offset + base_stop)),
        );
        self.glyph_scratch.clear();
        if segment.draws_glyphs_in_gradients() {
            self.glyph_scratch
                .extend(glyphs.iter().map(|glyph| glyph.with_stops_after(base_stop)));
        }
        [
            bytemuck::cast_slice(&self.linear_scratch),
            bytemuck::cast_slice(&self.radial_scratch),
            bytemuck::cast_slice(&self.sweep_scratch),
            if self.glyph_scratch.is_empty() {
                bytemuck::cast_slice(glyphs)
            } else {
                bytemuck::cast_slice(&self.glyph_scratch)
            },
        ]
    }

    /// The instances of the paths of `segment`, `base_stop` added to the place of the header
    /// that each in a gradient reads.
    pub(super) fn rebased_paths<'a>(
        &'a mut self,
        segment: &'a DrawSegment,
        base_stop: u32,
    ) -> &'a [u8] {
        let paths: &[ResidentMeshDraw] = &segment.resident_mesh_instances;
        let batches = &segment.resident_mesh_batches;
        if base_stop == 0 || batches.iter().all(|batch| batch.fill == PathFill::Color) {
            return bytemuck::cast_slice(paths);
        }
        self.path_scratch.clear();
        self.path_scratch
            .extend(paths.iter().map(|draw| draw.with_stops_after(base_stop)));
        bytemuck::cast_slice(&self.path_scratch)
    }

    pub(crate) fn finish_frame(&mut self) {
        self.cursor_rows = 0;
        let retired: u64 = self
            .retired
            .drain(..)
            .map(|(rows, _)| ramp_bytes(rows))
            .sum();
        self.dropped.add(MemoryClass::Transient, retired);
    }

    /// Releases CPU scratch buffers; the ramp texture itself is evicted by the
    /// memory ledger (`MemoryHolder`).
    pub(crate) fn release_scratch(&mut self) {
        self.finish_frame();
        self.retired.shrink_to_fit();
        self.scratch.clear();
        self.scratch.shrink_to_fit();
        self.linear_scratch.clear();
        self.linear_scratch.shrink_to_fit();
        self.radial_scratch.clear();
        self.radial_scratch.shrink_to_fit();
        self.sweep_scratch.clear();
        self.sweep_scratch.shrink_to_fit();
        self.glyph_scratch.clear();
        self.glyph_scratch.shrink_to_fit();
        self.path_scratch.clear();
        self.path_scratch.shrink_to_fit();
        if let Some(ramp) = &mut self.ramp {
            ramp.with_glyphs = None;
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn dirty_for_test(&mut self) {
        self.cursor_rows = 3;
        self.scratch.extend_from_slice(&[0_u8; 4096]);
        self.linear_scratch.reserve(16);
    }

    /// Whether the group of [`Self::group_with_glyphs`] is held.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn holds_glyph_pages(&self) -> bool {
        let ramp = self.ramp.as_ref();
        ramp.is_some_and(|ramp| ramp.with_glyphs.is_some())
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn cursor(&self) -> usize {
        self.cursor_rows as usize
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn scratch_capacity(&self) -> usize {
        self.scratch.capacity()
            + self.linear_scratch.capacity()
            + self.radial_scratch.capacity()
            + self.sweep_scratch.capacity()
            + self.glyph_scratch.capacity()
            + self.path_scratch.capacity()
    }
}

impl MemoryHolder for GradientStopRamp {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.held_bytes();
        report.held(MemoryHolderKind::Uniforms, MemoryClass::Transient, bytes);
        report.dropped(MemoryHolderKind::Uniforms, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        (class == MemoryClass::Transient && self.ramp.is_some() && self.cursor_rows == 0)
            .then_some(self.last_used)
            .filter(|tick| *tick < now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, _need: u64) -> EvictionResult {
        if class != MemoryClass::Transient
            || self.ramp.is_none()
            || self.cursor_rows != 0
            || self.last_used >= before
        {
            return EvictionResult::default();
        }
        let bytes = self.held_bytes();
        self.dropped.add(MemoryClass::Transient, bytes);
        self.ramp = None;
        self.retired.clear();
        self.retired.shrink_to_fit();
        EvictionResult { bytes }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Transient)
            .then_some(crate::resources::texture_pool::IDLE_EVICTION_DRAWS)
    }
}

#[cfg(all(test, feature = "testing"))]
mod gradient_ramp_tests {
    use super::{GRADIENT_STOPS_PER_ROW, GradientStopRamp, ramp_bytes};
    use crate::{
        device::domain::{DeviceDomain, SubmissionSerial},
        device::encoder::FrameEncoder,
        resources::{
            GpuResources,
            memory::{MemoryClass, MemoryHolder, MemoryLedger, evict_to},
        },
    };

    #[test]
    fn gradient_stop_ramp_packs_rows_grows_by_powers_of_two_and_evicts_via_ledger() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = DeviceDomain::new(
            std::sync::Arc::clone(&device),
            std::sync::Arc::clone(&queue),
        );
        let mut resources = GpuResources::new(domain);
        let mut ledger = MemoryLedger::default();
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0513 §1: the test binds a texture with a layout of its own"
        )]
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Gradient Stop Test Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let mut ramp = GradientStopRamp::new();
        ramp.begin_draw(ledger.tick());
        let stops = [0_u8; 32];

        let mut cold_enc = FrameEncoder::new(&device, None);
        ramp.reserve_frame_rows(&device, &layout, &mut resources, &mut cold_enc, 20, 4096)
            .expect("20 rows fit");
        let mut first_bg = None;
        for index in 0..20_u32 {
            let (bg, base_stop) = ramp
                .prepare_segment(
                    &device,
                    &queue,
                    &layout,
                    &mut resources,
                    &mut cold_enc,
                    &stops,
                )
                .expect("segment row packed");
            assert_eq!(base_stop, index * GRADIENT_STOPS_PER_ROW);
            if let Some(ref first) = first_bg {
                assert_eq!(&bg, first, "all segments in a frame share one bind group");
            } else {
                first_bg = Some(bg);
            }
        }
        assert_eq!(cold_enc.work().texture_creations, 1);
        assert_eq!(cold_enc.work().bind_group_creations, 1);
        assert_eq!(ramp.cursor(), 20);
        ramp.finish_frame();
        assert_eq!(ramp.cursor(), 0);
        assert_eq!(
            ledger.measure(&mut [&mut ramp]).transient,
            ramp_bytes(32),
            "20 rows round up to 32 power-of-two rows in the ledger"
        );

        // Warm frame with 20 segments creates zero textures and zero bind groups.
        let mut warm_enc = FrameEncoder::new(&device, None);
        for index in 0..20_u32 {
            let (bg, base_stop) = ramp
                .prepare_segment(
                    &device,
                    &queue,
                    &layout,
                    &mut resources,
                    &mut warm_enc,
                    &stops,
                )
                .expect("warm segment row packed");
            assert_eq!(base_stop, index * GRADIENT_STOPS_PER_ROW);
            assert_eq!(Some(bg), first_bg);
        }
        assert_eq!(warm_enc.work().texture_creations, 0);
        assert_eq!(warm_enc.work().bind_group_creations, 0);
        ramp.finish_frame();

        // Next draw that does not touch the ramp allows the ledger to evict it.
        ledger.advance_tick();
        ramp.begin_draw(ledger.tick());
        let eviction_result = evict_to(&mut ledger, &mut [&mut ramp], 0);
        assert_eq!(eviction_result.bytes, ramp_bytes(32));
        let done = SubmissionSerial::default();
        ledger.sweep(done, done);
        assert_eq!(ledger.measure(&mut [&mut ramp]).transient, 0);

        ramp.dirty_for_test();
        assert!(ramp.scratch_capacity() > 0);
        ramp.release_scratch();
        assert_eq!(ramp.cursor(), 0);
        assert_eq!(ramp.scratch_capacity(), 0);
        assert_eq!(ramp.oldest(MemoryClass::Transient, ledger.tick()), None);
    }
}

/// The run after the last that the ordered pass opened at `start` draws: the
/// first run from `start` on that is drawn in passes of its own, one
/// that asks for another kind of pass than those before it ([`PassKind`]), or
/// a run whose `SingleCoverage::Required` draws would push the pass past
/// `u16::MAX` (`65_535`) depth steps (ADR-0481 §2).
pub(crate) fn pass_end(device: &wgpu::Device, segment: &DrawSegment, start: usize) -> usize {
    let mut steps = 0_usize;
    let mut pass = PassKind::Any;
    for (offset, run) in segment.runs[start..].iter().enumerate() {
        if super::coverage::run_needs_portable(device, segment, run) {
            return start + offset;
        }
        // What it reads is what the pass before it leaves.
        if offset > 0 && run.takes_a_copy() {
            return start + offset;
        }
        let asked = PassKind::of(segment, run);
        let run_steps = usize::from(run.single_coverage_steps);
        let another = if offset == 0 {
            Some(asked)
        } else {
            pass.beside(asked)
                .filter(|_| steps + run_steps <= SingleCoverage::MAX_STEPS_PER_PASS)
        };
        let Some(both) = another else {
            return start + offset;
        };
        pass = both;
        steps += run_steps;
    }
    segment.runs.len()
}

/// The kind of pass a run asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PassKind {
    /// Any: its pipelines are there for one sample and for four.
    Any,
    /// Four samples, or a step of a depth attachment, for the edges of
    /// triangles.
    Edges,
    /// One sample and no depth attachment, for the fills of shaders
    /// ([`FillPass::Shared`]).
    Fills,
    /// One sample and a depth attachment, for the strokes of shaders
    /// ([`FillPass::Stepped`]) and for nothing beside them.
    SteppedFills,
}

impl PassKind {
    fn of(segment: &DrawSegment, run: &RecordedRun) -> Self {
        match segment.fill_pass(&run.kind) {
            Some(FillPass::Stepped) => Self::SteppedFills,
            Some(FillPass::Shared | FillPass::Own) => Self::Fills,
            None if run.single_coverage_steps > 0
                || segment.run_draws_tessellated_edges(&run.kind) =>
            {
                Self::Edges
            }
            None => Self::Any,
        }
    }

    /// The kind of a pass that serves both; `None` where none does.
    fn beside(self, next: Self) -> Option<Self> {
        match (self, next) {
            (kind, same) if kind == same => Some(kind),
            (Self::SteppedFills, _) | (_, Self::SteppedFills) => None,
            (Self::Any, kind) | (kind, Self::Any) => Some(kind),
            _ => None,
        }
    }
}

/// The shader of a gradient `run` and the place of its instances among
/// [`PreparedSegment::buffers`]; `None` for a run of another family.
pub(super) fn gradient_arena(run: &DrawRun) -> Option<(GradientKind, usize)> {
    match run {
        DrawRun::LinearGradient(_) => Some((GradientKind::Linear, 3)),
        DrawRun::RadialGradient(_) => Some((GradientKind::Radial, 4)),
        DrawRun::SweepGradient(_) => Some((GradientKind::Sweep, 5)),
        _ => None,
    }
}

/// The place of the instances of `run` among [`PreparedSegment::buffers`];
/// `None` for a run that draws from no typed arena.
fn arena_slot(run: &DrawRun) -> Option<usize> {
    match run {
        DrawRun::Rect(_) => Some(0),
        DrawRun::Arc(_) => Some(1),
        DrawRun::Shadow(_) => Some(2),
        DrawRun::PlacedGlyph(_) | DrawRun::GradientGlyph(_) => Some(6),
        DrawRun::EllipticalRect(_) => Some(7),
        DrawRun::Glyph(_) => Some(8),
        gradient => gradient_arena(gradient).map(|(_, slot)| slot),
    }
}

/// Refuses `segment` before any of it draws when a run isolates its coverage
/// and `target` or the device cannot hold the isolation.
fn check_coverage_blends(
    segment: &DrawSegment,
    target: RenderTarget<'_>,
    device: &wgpu::Device,
) -> Result<()> {
    let check = |mode, isolates: bool| -> Result<()> {
        if isolates {
            let texture = target
                .texture
                .ok_or(crate::error::Error::UnsupportedCoverageBlend { mode })?;
            PortableCoveragePipeline::validate_device_limits(device, texture.format())?;
        }
        Ok(())
    };
    for run in &segment.runs {
        let antialiased = run.is_cut_smoothly();
        match &run.kind {
            DrawRun::CachedImage(range) => {
                for draw in &segment.cached_images[range.clone()] {
                    let is_partial = antialiased || draw.instance.has_smooth_sides();
                    check(draw.mode, is_partial && needs_portable(device, draw.mode))?;
                }
            }
            DrawRun::Tess(range) if antialiased => {
                for batch in &segment.tess_batches[range.clone()] {
                    let mode = batch.pipeline_key.blend_mode();
                    check(mode, needs_portable(device, mode))?;
                }
            }
            DrawRun::ResidentMesh(range) if antialiased => {
                for batch in &segment.resident_mesh_batches[range.clone()] {
                    let mode = batch.pipeline_key.blend_mode();
                    check(mode, needs_portable(device, mode))?;
                }
            }
            // A fill is recorded as tiles only under a mode their coverage is exact under
            // (`PipelineKey::for_tiles`).
            DrawRun::PathTiles(_) => {}
            // What lies under its quads is copied from the target.
            DrawRun::ReadingImage(_) if target.texture.is_none() => {
                return Err(crate::error::Error::CompositeBackdropUnavailable);
            }
            DrawRun::ShaderFill(range) => {
                for fill in &segment.shader_fills[range.clone()] {
                    check(fill.blend, keeps_coverage_apart(fill))?;
                }
            }
            gradient => {
                for (_, span) in segment.gradient_spans(gradient) {
                    let is_partial = span.covers_in_part(run);
                    check(span.blend, is_partial && needs_portable(device, span.blend))?;
                }
            }
        }
    }
    Ok(())
}

/// The runs of a segment that share one pass, and how that pass opens.
struct PassRuns {
    runs: Range<usize>,
    depth_use: DepthUse,
    /// A clear when the pass is the first to write its target, or the rect of
    /// a partial frame still waits for its clear.
    load: wgpu::LoadOp<wgpu::Color>,
}

/// The label of every pass that draws a segment's runs in their order.
const PASS_LABEL: &str = "Ordered Geometry Runs";

// Ordered replay over immutable typed arena slices.
impl GpuReplay {
    /// Draws `segment` onto `target`, an attachment of `ctx.viewport_size`,
    /// in the early-Z pass when it serves every run and else in the ordered
    /// one. `initial_load` is the load of the first pass; a damage rect of a
    /// partial frame takes its own (`ctx.partial_rect`).
    pub(crate) fn flush_segment(
        &mut self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
        initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> Result<()> {
        segment.recording_result()?;
        check_coverage_blends(segment, target, ctx.device)?;
        // Early-Z never admits a segment with tessellated edges, so a partial
        // rect with no tessellated edges always draws at one sample and clears
        // its rect in place first (ADR-0464 §4).
        if !segment
            .runs
            .iter()
            .any(|run| segment.run_draws_tessellated_edges(&run.kind))
        {
            ctx.clear_waiting_rect(target);
        }
        let one_sample_load = if ctx.partial_rect.is_some() {
            wgpu::LoadOp::Load
        } else {
            initial_load
        };
        if self.try_flush_segment_early_z(segment, ctx, target, one_sample_load)? {
            return Ok(());
        }
        self.prepare_viewport_binding(ctx.device, ctx.pipelines, ctx.resources)?;
        // Asked before anything of the segment is uploaded.
        // Opaque boxes hide what is painted up to the first run that reads what is under it: that is
        // most of a page, whose draws the run order brings before such a run where they do not meet it.
        let first_reading = segment.runs.iter().position(RecordedRun::takes_a_copy);
        let hidden = 0..first_reading.unwrap_or(segment.runs.len());
        let occluder_depth = self.take_occluder_depth(segment, hidden.clone(), ctx);
        let (stop_binding, base_stop) = self.prepare_gradient_stops(segment, ctx)?;
        let glyph_gradient_binding = self.prepare_glyph_gradients(segment, ctx)?;
        // The compact instances of a pass with occluders spare the arenas they are made from.
        let occluded = occluder_depth.map(|depth| {
            self.prepare_occluder_pass(segment, hidden.clone(), depth, base_stop, ctx)
        });
        let by_occluders = occluded.as_ref().map(|_| &hidden);
        let buffers = self.upload_arenas(segment, base_stop, by_occluders, ctx);
        let tess = self.prepare_tessellated_geometry(segment, ctx)?;
        let resident_meshes =
            self.prepare_resident_meshes(segment, (stop_binding.as_ref(), base_stop), ctx)?;
        let gradient_mesh = MeshBuffers::of_gradients(segment, ctx);
        let textured_mesh = MeshBuffers::textured(segment, ctx);
        let external_images = self.prepare_segment_external_images(segment, ctx)?;
        let draws_images_in_a_pass = segment.runs.iter().any(|run| {
            matches!(run.kind, DrawRun::CachedImage(_))
                && !run_needs_portable(ctx.device, segment, run)
        });
        let cached_images = if draws_images_in_a_pass {
            self.prepare_segment_cached_images(segment, ctx)?
        } else {
            None
        };
        let effective_clip_table = if segment.clip_table.is_unclipped_only() {
            DynamicUniformBinding::identity(self.identity_clip_table_bind_group.clone())
        } else {
            ctx.resources.uniform_pool_mut().alloc_block(
                RingBlock::ClipTable,
                segment.clip_table.as_bytes(),
                &ctx.pipelines.clip_table_bind_group_layout,
            )
        };
        let shader_fills =
            self.prepare_shader_fills(segment, (stop_binding.as_ref(), base_stop), ctx)?;
        let inputs = PreparedSegment {
            segment,
            tess: tess.as_ref(),
            triangles: Triangles::All,
            resident_meshes: resident_meshes.as_ref(),
            path_tiles: resident_meshes.as_ref(),
            cached_images: cached_images.as_ref(),
            external_images: external_images.as_ref(),
            buffers: &buffers,
            gradient_mesh: gradient_mesh.as_ref(),
            textured_mesh: textured_mesh.as_ref(),
            shader_fills: &shader_fills,
            path_cache: ctx.path_cache,
            stop_binding: stop_binding.as_ref(),
            glyph_gradient_binding: glyph_gradient_binding.as_ref(),
            effective_clip_table: &effective_clip_table,
        };
        let mut root = RootClips::of(
            ctx.device,
            segment,
            std::mem::take(&mut self.clips.segment_bindings),
        );
        let flushed = match &occluded {
            Some(pass) => self
                .bind_root_clip(&mut root, segment, 0, ctx)
                .and_then(|()| {
                    ctx.clear_waiting_rect(target);
                    self.draw_occluder_pass(
                        segment,
                        pass,
                        stop_binding.as_ref(),
                        Some(OrdinaryInputs {
                            prepared: &inputs,
                            bindings: root.per_run_from(0),
                        }),
                        ctx,
                        target,
                        one_sample_load,
                    );
                    let load = wgpu::LoadOp::Load;
                    self.flush_prepared_runs(&inputs, hidden.end, &mut root, ctx, target, load)
                }),
            None => self.flush_prepared_runs(&inputs, 0, &mut root, ctx, target, initial_load),
        };
        self.finish_shader_fills(shader_fills);
        self.external_images.finish_segment();
        let masked = root.masked;
        root.bindings.clear();
        self.clips.segment_bindings = root.bindings;
        if masked
            && let Ok(unclipped_bg) =
                self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        {
            self.viewport_bind_group = unclipped_bg;
        }
        flushed
    }

    /// Writes the stops of `segment`'s gradients into the frame's ramp: the
    /// group they are read through, `None` for a segment with none, and the
    /// place of its first stop in the ramp.
    pub(super) fn prepare_gradient_stops(
        &mut self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<(Option<wgpu::BindGroup>, u32)> {
        let stops = bytemuck::cast_slice(&segment.current_gradient_stops);
        if stops.is_empty() {
            return Ok((None, 0));
        }
        let (binding, base_stop) = self.gradient_stops.prepare_segment(
            ctx.device,
            ctx.queue,
            &ctx.pipelines.gradient_bind_group_layout,
            ctx.resources,
            ctx.encoder,
            stops,
        )?;
        Ok((Some(binding), base_stop))
    }

    /// The group the glyphs `segment` draws in gradients read the atlas and
    /// the stops through, which [`Self::prepare_gradient_stops`] has written;
    /// `None` for a segment with none.
    fn prepare_glyph_gradients(
        &mut self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<wgpu::BindGroup>> {
        let Some(atlas) = self
            .glyph_bindings
            .as_ref()
            .filter(|_| segment.draws_glyphs_in_gradients())
        else {
            return Ok(None);
        };
        let binding = self.gradient_stops.group_with_glyphs(
            ctx.device,
            &ctx.pipelines.glyph_gradient_bind_group_layout,
            ctx.resources,
            ctx.encoder,
            atlas,
        )?;
        Ok(Some(binding))
    }

    /// Uploads each typed arena of `segment` once. Runs address the complete
    /// arena, so alternating pipeline families neither copy nor re-upload
    /// instances. What only the runs `by_occluders` draw is left out where the pass has instances of its
    /// own for it.
    fn upload_arenas(
        &mut self,
        segment: &DrawSegment,
        base_stop: u32,
        by_occluders: Option<&Range<usize>>,
        ctx: &mut ReplayContext<'_>,
    ) -> [Option<wgpu::Buffer>; 9] {
        let [linear_bytes, radial_bytes, sweep_bytes, glyph_bytes] =
            self.gradient_stops.rebased_arenas(segment, base_stop);
        let arenas: [&[u8]; 9] = [
            bytemuck::cast_slice(&segment.rect_batch.instances),
            bytemuck::cast_slice(&segment.arc_batch.instances),
            bytemuck::cast_slice(&segment.shadow_batch.instances),
            linear_bytes,
            radial_bytes,
            sweep_bytes,
            glyph_bytes,
            bytemuck::cast_slice(&segment.elliptical_rect_batch.instances),
            bytemuck::cast_slice(&segment.glyph_batch.instances),
        ];
        std::array::from_fn(|slot| {
            let bytes = arenas[slot];
            let is_of = |run: &DrawRun| arena_slot(run) == Some(slot);
            let is_drawn = by_occluders.is_none_or(|hidden| {
                self.early_z.draws_from_arena(segment, is_of)
                    || (segment.runs[hidden.end..].iter()).any(|run| is_of(&run.kind))
            });
            (is_drawn && !bytes.is_empty()).then(|| {
                ctx.resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(
                        ctx.device,
                        ctx.encoder.untallied(),
                        "Ordered Typed Arena",
                        bytes,
                    )
                    .clone()
            })
        })
    }

    /// Draws the runs of `inputs.segment` from `first` on in the order they lie in: those one pass
    /// can hold in it, and each that reads its target or isolates its coverage
    /// in passes of its own.
    fn flush_prepared_runs(
        &mut self,
        inputs: &PreparedSegment<'_>,
        first: usize,
        root: &mut RootClips,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
        mut initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> Result<()> {
        let segment = inputs.segment;
        // A destination-reading route must see initialized pixels before it
        // copies its backdrop. Ordinary geometry can own the clear in its
        // first content pass, including the complete pooled attachment.
        let first_owns_load = segment.runs.get(first).is_some_and(|run| {
            !run_needs_portable(ctx.device, segment, run)
                && !run.takes_a_copy()
                && inputs.draws_in_a_shared_pass(run)
        });
        if !first_owns_load
            && !ctx.clear_waiting_rect(target)
            && matches!(initial_load, wgpu::LoadOp::Clear(_))
        {
            let _clear = target.begin_single_sample_pass(
                ctx.encoder,
                "Ordered destination initialization",
                initial_load,
            );
            initial_load = wgpu::LoadOp::Load;
        }
        let mut cursor = first;
        while cursor < segment.runs.len() {
            let run = &segment.runs[cursor];
            if run_needs_portable(ctx.device, segment, run) {
                self.bind_root_clip(root, segment, cursor, ctx)?;
                ctx.clear_waiting_rect(target);
                self.flush_coverage_run(inputs, cursor, ctx, target)?;
                cursor += 1;
                continue;
            }
            match &run.kind {
                DrawRun::ExternalImage(_) | DrawRun::ReadingImage(_)
                    if inputs.external_images.is_none() =>
                {
                    cursor += 1;
                }
                _ => {
                    let end = pass_end(ctx.device, segment, cursor);
                    if run.takes_a_copy()
                        && let Some(copy) = inputs
                            .external_images
                            .and_then(|images| images.beneath.as_ref())
                    {
                        ctx.clear_waiting_rect(target);
                        self.copy_beneath(
                            &segment.external_images[quads_of_one_copy(&segment.runs[cursor..])],
                            copy,
                            target,
                            ctx,
                        )?;
                    }
                    let load = if cursor == first {
                        initial_load
                    } else {
                        wgpu::LoadOp::Load
                    };
                    self.flush_pass_runs(inputs, cursor..end, root, ctx, target, load)?;
                    cursor = end;
                }
            }
        }
        Ok(())
    }

    /// Draws `runs` in one pass over `target`, their edges at four samples
    /// over the rects that hold them (ADR-0482), over the rect of a partial
    /// frame (ADR-0454 §3), or over the whole target. `load` is the pass's own
    /// outside a partial frame.
    fn flush_pass_runs(
        &mut self,
        inputs: &PreparedSegment<'_>,
        runs: Range<usize>,
        root: &mut RootClips,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> Result<()> {
        let segment = inputs.segment;
        let edges = TessellatedEdges::from_present(
            segment.runs[runs.clone()]
                .iter()
                .any(|run| inputs.draws_tessellated_edges(&run.kind)),
        );
        let has_paths = inputs.tess.is_some()
            || inputs.resident_meshes.is_some()
            || inputs.gradient_mesh.is_some();
        let depth_use = DepthUse::from_present(
            has_paths
                && segment.runs[runs.clone()]
                    .iter()
                    .any(|run| run.single_coverage_steps > 0),
        );
        let start = runs.start;
        let pass_runs = PassRuns {
            runs,
            depth_use,
            load: match ctx.partial_rect.as_deref() {
                Some(rect) if rect.needs_clear => wgpu::LoadOp::Clear(rect.clear.wgpu()),
                Some(_) => wgpu::LoadOp::Load,
                None => load,
            },
        };
        if edges == TessellatedEdges::Present {
            if let Some(rects) = self.bounded_edges(inputs, &pass_runs, ctx, target) {
                self.bind_root_clip(root, segment, start, ctx)?;
                let bindings = root.per_run_from(start);
                return self.replay_bounded_pass(inputs, &pass_runs, &rects, bindings, ctx, target);
            }
            if let Some(rect) = ctx.partial_rect.as_deref_mut()
                && let Some(rect_pass) = target.prepare_partial_four_sample(
                    ctx.encoder,
                    PassGpu {
                        device: ctx.device,
                        pipelines: ctx.pipelines,
                        resources: ctx.resources,
                    },
                    PASS_LABEL,
                    rect.rect,
                    depth_use,
                    pass_runs.load,
                )?
            {
                rect.needs_clear = false;
                return self.replay_rect_pass(inputs, pass_runs.runs, rect_pass, ctx, target);
            }
        }
        self.bind_root_clip(root, segment, start, ctx)?;
        ctx.clear_waiting_rect(target);
        let pass = if ctx.partial_rect.is_some() {
            // Its rect was refused four samples, or has no edge that needs them.
            target.begin_single_sample_pass_with_depth(
                ctx.encoder,
                ctx.resources,
                PASS_LABEL,
                wgpu::LoadOp::Load,
                depth_use,
            )
        } else {
            target.begin_pass(
                ctx.encoder,
                PassGpu {
                    device: ctx.device,
                    pipelines: ctx.pipelines,
                    resources: ctx.resources,
                },
                PASS_LABEL,
                edges,
                depth_use,
                load,
            )?
        };
        self.draw_pass_runs(
            inputs,
            pass_runs.runs,
            root.per_run_from(start),
            OpenPass {
                pass,
                size: ctx.viewport_size,
                device: ctx.device,
                pipelines: ctx.pipelines,
            },
        );
        Ok(())
    }

    /// Binds the clip of `segment.runs[run]` for a pass over the segment's own
    /// target, resolving every run's the first time.
    fn bind_root_clip(
        &mut self,
        root: &mut RootClips,
        segment: &DrawSegment,
        run: usize,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        if !root.masked {
            return Ok(());
        }
        if !root.resolved {
            self.compile_run_bindings(segment, 0..segment.runs.len(), ctx, &mut root.bindings)?;
            root.resolved = true;
        }
        self.viewport_bind_group = root.bindings[run].clone();
        Ok(())
    }

    /// The clip binding of each run of `runs_range` for the current
    /// `self.attachment_origin` and `ctx.viewport_size`. Each distinct clip
    /// whose runs read a mask ([`reads_a_mask`]) is resolved once, over the union
    /// of their [`MaskFootprint`]s; every other run draws with none.
    fn compile_run_bindings(
        &mut self,
        segment: &DrawSegment,
        runs_range: Range<usize>,
        ctx: &mut ReplayContext<'_>,
        out: &mut Vec<wgpu::BindGroup>,
    ) -> Result<()> {
        let runs = &segment.runs[runs_range];
        out.clear();
        #[expect(
            clippy::mutable_key_type,
            reason = "Hash and equality use immutable Arc identity; budget atomics are not key state"
        )]
        let mut uses = std::mem::take(&mut self.clips.segment_uses);
        uses.clear();
        let compile_res = (|| -> Result<()> {
            if out.capacity() < runs.len() {
                out.try_reserve_exact(runs.len() - out.len())
                    .map_err(|source| crate::error::Error::PreparedResourceAllocation {
                        resource: "clip run bindings",
                        source,
                    })?;
            }
            if uses.capacity() < runs.len() {
                uses.try_reserve(runs.len() - uses.len())
                    .map_err(|source| crate::error::Error::PreparedResourceAllocation {
                        resource: "clip snapshot bindings",
                        source,
                    })?;
            }
            for run in runs {
                if !reads_a_mask(ctx.device, segment, run) {
                    continue;
                }
                let footprint = MaskFootprint::from_run(
                    segment,
                    &run.kind,
                    ctx.viewport_size,
                    self.attachment_origin,
                );
                let used = uses.entry(run.clip.clone()).or_default();
                used.footprint = MaskFootprint::union(used.footprint, footprint);
            }
            self.clips.start_masks();
            // In the order of the runs, so that a frame drawn twice lays its masks out alike.
            for run in runs {
                if let Some(used) = uses
                    .get_mut(&run.clip)
                    .filter(|used| used.binding.is_none())
                {
                    used.binding = Some(self.ask_clip_binding(&run.clip, used.footprint, ctx)?);
                }
            }
            let drawn = self.draw_clip_masks(ctx)?;
            for run in runs {
                if !reads_a_mask(ctx.device, segment, run) {
                    out.push(self.prepare_unclipped_binding(
                        ctx.device,
                        ctx.pipelines,
                        ctx.resources,
                    )?);
                    continue;
                }
                let binding = uses
                    .get(&run.clip)
                    .and_then(|used| used.binding.clone())
                    .expect("BUG: the footprint pass visits every run that reads a mask");
                out.push(binding.drawn(&drawn));
            }
            Ok(())
        })();
        uses.clear();
        self.clips.segment_uses = uses;
        compile_res
    }

    /// The rects `pass.runs` bounds its four samples to, or `None` when the
    /// pass opens at four samples over the target or a partial frame's rect
    /// (ADR-0482).
    fn bounded_edges(
        &self,
        inputs: &PreparedSegment<'_>,
        pass: &PassRuns,
        ctx: &ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Option<EdgeRects> {
        let size = ctx.viewport_size;
        if self.edges.shape == EdgeShape::Whole || self.uniform_size != size {
            return None;
        }
        // Checked before any pass opens: a target no rect can be copied from
        // or into draws whole, and counts its downgrade there.
        let copies = if matches!(pass.load, wgpu::LoadOp::Load) {
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST
        } else {
            wgpu::TextureUsages::COPY_DST
        };
        if !target.texture?.usage().contains(copies)
            || !serves_four_samples(ctx.pipelines.surface_format(), ctx.device.features())
        {
            return None;
        }
        let whole = match ctx.partial_rect.as_deref() {
            Some(partial) => partial.rect,
            None => DamageRect::try_enclosing(
                flui_foundation::geometry::Rect::from_ltrb(
                    0.0,
                    0.0,
                    f64::from(size.0),
                    f64::from(size.1),
                ),
                size,
            )
            .ok()??,
        };
        EdgeRects::plan(
            self.edges,
            inputs.segment,
            pass.runs.clone(),
            size,
            whole,
            self.attachment_origin,
        )
    }

    /// Replays `pass.runs` at one sample over the target, then at four over
    /// each of `rects` (ADR-0482). `bindings` are the runs' clip bindings at
    /// this target's origin.
    ///
    /// Every rect's seed is copied before the one-sample pass, so a rect
    /// blends its runs once, over what the target held before them.
    fn replay_bounded_pass(
        &mut self,
        inputs: &PreparedSegment<'_>,
        pass: &PassRuns,
        rects: &EdgeRects,
        bindings: Option<&[wgpu::BindGroup]>,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let mut prepared = SmallVec::<[PartialFourSample; EdgeRects::MAX]>::new();
        let mut refused = false;
        for &rect in rects.rects() {
            match target.prepare_partial_four_sample(
                ctx.encoder,
                PassGpu {
                    device: ctx.device,
                    pipelines: ctx.pipelines,
                    resources: ctx.resources,
                },
                PASS_LABEL,
                rect,
                pass.depth_use,
                pass.load,
            ) {
                Ok(Some(rect_pass)) => prepared.push(rect_pass),
                Ok(None) => refused = true,
                Err(err) => return Err(err),
            }
        }
        let load = if ctx.clear_waiting_rect(target) {
            wgpu::LoadOp::Load
        } else {
            pass.load
        };
        // The one-sample pass leaves the edges to the rects, unless the
        // ledger refused one: that rect's edges draw here, aliased.
        let draws_outside_rects = refused
            || inputs.segment.runs[pass.runs.clone()]
                .iter()
                .any(|run| match &run.kind {
                    DrawRun::Tess(range) => inputs.segment.tess_batches[range.clone()]
                        .iter()
                        .any(|batch| Triangles::OnPixels.hold(batch.edges)),
                    DrawRun::ResidentMesh(_) => false,
                    _ => true,
                });
        if draws_outside_rects || !matches!(load, wgpu::LoadOp::Load) {
            let base = PreparedSegment {
                triangles: if refused {
                    Triangles::All
                } else {
                    Triangles::OnPixels
                },
                resident_meshes: inputs.resident_meshes.filter(|_| refused),
                gradient_mesh: inputs.gradient_mesh.filter(|_| refused),
                ..*inputs
            };
            let depth = if refused {
                pass.depth_use
            } else {
                DepthUse::Absent
            };
            let open = OpenPass {
                pass: target.begin_single_sample_pass_with_depth(
                    ctx.encoder,
                    ctx.resources,
                    PASS_LABEL,
                    load,
                    depth,
                ),
                size: ctx.viewport_size,
                device: ctx.device,
                pipelines: ctx.pipelines,
            };
            self.draw_pass_runs(&base, pass.runs.clone(), bindings, open);
        }
        for rect_pass in prepared {
            self.replay_rect_pass(inputs, pass.runs.clone(), rect_pass, ctx, target)?;
        }
        Ok(())
    }

    /// Replays `inputs.segment.runs[runs]` in `rect_pass`, whose texel (0, 0)
    /// is its rect's corner in the target, and copies the rect back into the
    /// target (ADR-0454 §3).
    fn replay_rect_pass(
        &mut self,
        inputs: &PreparedSegment<'_>,
        runs: Range<usize>,
        rect_pass: PartialFourSample,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let origin = rect_pass.origin_in(self.attachment_origin);
        self.over_attachment(origin, rect_pass.att_size(), ctx, |replay, ctx| {
            let mut bindings = std::mem::take(&mut replay.clips.rect_bindings);
            let bound = replay.bind_rect_clips(inputs.segment, runs.clone(), ctx, &mut bindings);
            if bound.is_ok() {
                let open = OpenPass {
                    pass: rect_pass.open_pass(ctx.encoder, PASS_LABEL),
                    size: ctx.viewport_size,
                    device: ctx.device,
                    pipelines: ctx.pipelines,
                };
                let per_run = (!bindings.is_empty()).then_some(bindings.as_slice());
                replay.draw_pass_runs(inputs, runs, per_run, open);
            }
            bindings.clear();
            replay.clips.rect_bindings = bindings;
            bound?;
            rect_pass.finish(
                target
                    .texture
                    .expect("BUG: a rect-sized four-sample pass was prepared from a texture"),
                ctx.encoder,
            );
            Ok(())
        })
    }

    /// Binds the first of `runs` for a pass over the current attachment, and
    /// leaves in `out` one binding a run when any of them is clipped.
    fn bind_rect_clips(
        &mut self,
        segment: &DrawSegment,
        runs: Range<usize>,
        ctx: &mut ReplayContext<'_>,
        out: &mut Vec<wgpu::BindGroup>,
    ) -> Result<()> {
        out.clear();
        self.prepare_viewport_binding(ctx.device, ctx.pipelines, ctx.resources)?;
        if (segment.runs[runs.clone()].iter()).any(|run| reads_a_mask(ctx.device, segment, run)) {
            self.compile_run_bindings(segment, runs, ctx, out)?;
            if let Some(first) = out.first() {
                self.viewport_bind_group = first.clone();
            }
        }
        Ok(())
    }

    /// Draws `inputs.segment.runs[runs]` in `open`, a pass that has just
    /// opened, the first under `self.viewport_bind_group` and each after it
    /// under its own of `bindings`, one a run.
    fn draw_pass_runs(
        &self,
        inputs: &PreparedSegment<'_>,
        runs: Range<usize>,
        bindings: Option<&[wgpu::BindGroup]>,
        mut open: OpenPass<'_, '_>,
    ) {
        open.pass.set_viewport(open.size);
        open.pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        let mut state = QuadReplayState::default();
        let start = runs.start;
        let mut bound = start;
        for index in runs {
            let recorded = &inputs.segment.runs[index];
            if let Some(bindings) = bindings
                && bindings[index - start] != bindings[bound - start]
            {
                open.pass.set_bind_group(0, &bindings[index - start], &[]);
                bound = index;
            }
            self.replay_run(inputs, recorded, &recorded.kind, &mut open, &mut state);
        }
    }

    /// Draws `run`, all of `recorded` or a part of it, in `open` by the pipelines of its samples
    /// and depth. `state` is what the runs before it in the pass left bound.
    pub(super) fn replay_run(
        &self,
        inputs: &PreparedSegment<'_>,
        recorded: &RecordedRun,
        run: &DrawRun,
        open: &mut OpenPass<'_, '_>,
        state: &mut QuadReplayState,
    ) {
        let PreparedSegment {
            segment,
            tess,
            resident_meshes,
            path_tiles,
            cached_images,
            external_images,
            buffers,
            effective_clip_table,
            ..
        } = *inputs;
        match run {
            DrawRun::Tess(range) => {
                if let Some(tess) = tess {
                    self.replay_tessellated_geometry(
                        segment,
                        range.clone(),
                        tess,
                        inputs.triangles,
                        open,
                    );
                    // Tessellation changes indices, vertex inputs, clip uniforms,
                    // pipeline and scissor. The next quad must restore them all.
                    *state = QuadReplayState::default();
                }
            }
            DrawRun::ResidentMesh(range) => {
                if let Some(resident) = resident_meshes {
                    self.replay_resident_meshes(segment, range.clone(), resident, open);
                    *state = QuadReplayState::default();
                }
            }
            DrawRun::PathTiles(range) => {
                if let Some(tiles) = path_tiles {
                    self.replay_resident_meshes(segment, range.clone(), tiles, open);
                    *state = QuadReplayState::default();
                }
            }
            DrawRun::ShaderFill(range) => {
                self.replay_shader_fills(inputs, range.clone(), open);
                // A fill binds what is its own at every slot but the clip's.
                *state = QuadReplayState::default();
            }
            DrawRun::CachedImage(range) => {
                if let Some(images) = cached_images {
                    self.bind_images(
                        10,
                        &images.instance_buffer,
                        effective_clip_table,
                        &mut open.pass,
                        state,
                    );
                    self.replay_cached_images_in_pass(
                        segment,
                        images,
                        range.clone(),
                        recorded.form,
                        open,
                    );
                }
            }
            DrawRun::ExternalImage(range) | DrawRun::ReadingImage(range) => {
                if let Some(images) = external_images {
                    self.bind_images(
                        9,
                        &images.instance_buffer,
                        effective_clip_table,
                        &mut open.pass,
                        state,
                    );
                    self.replay_external_images_in_pass(
                        segment,
                        images,
                        range.clone(),
                        recorded.form,
                        open,
                    );
                }
            }
            DrawRun::Rect(_)
            | DrawRun::EllipticalRect(_)
            | DrawRun::Arc(_)
            | DrawRun::Shadow(_)
            | DrawRun::Glyph(_)
            | DrawRun::PlacedGlyph(_)
            | DrawRun::GradientGlyph(_)
            | DrawRun::LinearGradient(_)
            | DrawRun::RadialGradient(_)
            | DrawRun::SweepGradient(_) => {
                let Some(slot) = arena_slot(run) else {
                    return;
                };
                let Some(buffer) = &buffers[slot] else {
                    return;
                };
                self.bind_instances(slot, buffer, &mut open.pass, state);
                if let Some((kind, _)) = gradient_arena(run) {
                    self.replay_gradient_run(inputs, kind, run, recorded.form, open, state);
                } else {
                    let form = run_clip(open.device, segment, recorded);
                    if form == ClipForm::Slot {
                        for ClipStretch { draws, slots } in clip_stretches(segment, run) {
                            let run = run.with_range(draws);
                            self.replay_instanced_run(inputs, &run, !slots, open, state);
                        }
                        return;
                    }
                    // Under no clip or a scissor its draws name no slot.
                    let unclipped = form != ClipForm::Mask;
                    self.replay_instanced_run(inputs, run, unclipped, open, state);
                }
            }
        }
    }

    /// [`Self::bind_instances`] and the clip table for a run of images, whose
    /// draws set their own pipelines, textures and scissors.
    fn bind_images(
        &self,
        slot: usize,
        instances: &wgpu::Buffer,
        clip_table: &DynamicUniformBinding,
        pass: &mut CountedPass<'_>,
        state: &mut QuadReplayState,
    ) {
        self.bind_instances(slot, instances, pass, state);
        if state.clip_table_family != Some(4) {
            clip_table.bind(2, pass);
            state.clip_table_family = Some(4);
        }
        state.instanced_pipeline = None;
        state.gradient_pipeline = None;
        state.secondary = None;
        state.scissor = None;
    }

    /// Binds `buffer`, which holds what `slot` names (see
    /// [`QuadReplayState::vertex_slot`]), as the instances of a quad or a box.
    fn bind_instances(
        &self,
        slot: usize,
        buffer: &wgpu::Buffer,
        pass: &mut CountedPass<'_>,
        state: &mut QuadReplayState,
    ) {
        if state.vertex_slot == Some(slot) {
            return;
        }
        if state.vertex_slot.is_none() || state.mesh_bound {
            self.quads.bind(pass);
            state.mesh_bound = false;
        }
        pass.set_vertex_buffer(1, buffer.slice(..));
        state.vertex_slot = Some(slot);
    }

    fn replay_instanced_run(
        &self,
        inputs: &PreparedSegment<'_>,
        run: &DrawRun,
        unclipped: bool,
        open: &mut OpenPass<'_, '_>,
        state: &mut QuadReplayState,
    ) {
        let OpenPass {
            pass,
            size,
            device,
            pipelines,
            ..
        } = open;
        let segment = inputs.segment;
        let (kind, regions, range) = match (run, unclipped) {
            (DrawRun::Rect(r), true) => (RunPipeline::RectUnclipped, &segment.rect_scissors, r),
            (DrawRun::Rect(r), false) => (RunPipeline::Rect, &segment.rect_scissors, r),
            (DrawRun::EllipticalRect(r), _) => (
                RunPipeline::EllipticalRect,
                &segment.elliptical_rect_scissors,
                r,
            ),
            (DrawRun::Arc(r), _) => (RunPipeline::Arc, &segment.arc_scissors, r),
            (DrawRun::Shadow(r), true) => {
                (RunPipeline::ShadowUnclipped, &segment.shadow_scissors, r)
            }
            (DrawRun::Shadow(r), false) => (RunPipeline::Shadow, &segment.shadow_scissors, r),
            (DrawRun::Glyph(r), true) => (RunPipeline::GlyphUnclipped, &segment.glyph_scissors, r),
            (DrawRun::Glyph(r), false) => (RunPipeline::Glyph, &segment.glyph_scissors, r),
            (DrawRun::PlacedGlyph(r), true) => (
                RunPipeline::PlacedGlyphUnclipped,
                &segment.placed_glyph_scissors,
                r,
            ),
            (DrawRun::PlacedGlyph(r), false) => {
                (RunPipeline::PlacedGlyph, &segment.placed_glyph_scissors, r)
            }
            (DrawRun::GradientGlyph(r), _) => (
                RunPipeline::GlyphGradient,
                &segment.placed_glyph_scissors,
                r,
            ),
            _ => return,
        };
        let kind = if segment.takes_stripes {
            kind.in_stripes()
        } else {
            kind
        };
        if state.instanced_pipeline != Some(kind) {
            let (samples, depth_use) = (pass.samples(), pass.depth_use());
            pass.set_pipeline(pipelines.run_pipeline(device, kind, samples, depth_use));
            state.instanced_pipeline = Some(kind);
            state.gradient_pipeline = None;
        }
        let target_family = match (run, unclipped) {
            (DrawRun::Rect(_) | DrawRun::Shadow(_), false)
            | (DrawRun::Arc(_) | DrawRun::EllipticalRect(_), _) => Some(1),
            (DrawRun::Glyph(_) | DrawRun::PlacedGlyph(_), false) => Some(2),
            (DrawRun::GradientGlyph(_), _) => Some(5),
            _ => None,
        };
        if let Some(family) = target_family {
            if state.clip_table_family != Some(family) {
                inputs.effective_clip_table.bind(2, pass);
                state.clip_table_family = Some(family);
            }
        } else {
            state.clip_table_family = None;
        }
        let glyphs = match run {
            DrawRun::Glyph(_) | DrawRun::PlacedGlyph(_) => {
                Some((1, self.glyph_bindings.as_ref().map(GlyphBindings::group)))
            }
            DrawRun::GradientGlyph(_) => Some((3, inputs.glyph_gradient_binding)),
            _ => None,
        };
        if let Some((secondary, binding)) = glyphs {
            let Some(binding) = binding else {
                return;
            };
            if state.secondary != Some(secondary) {
                pass.set_bind_group(1, binding, &[]);
                state.secondary = Some(secondary);
            }
        } else if target_family == Some(1) {
            if state.secondary != Some(0) {
                pass.set_bind_group(1, &pipelines.shape_group_one, &[]);
                state.secondary = Some(0);
            }
        } else {
            // A pipeline without group one is a layout barrier for its reuse.
            state.secondary = None;
        }
        let mesh = match run {
            DrawRun::Rect(_) | DrawRun::EllipticalRect(_) => self.quads.of_box(),
            _ => quad::QUAD,
        };
        for (piece, region) in spans_within(regions, range.clone()) {
            if state.scissor(pass, region.scissor, *size, self.attachment_origin) {
                pass.draw_indexed(mesh.clone(), 0, piece.start as u32..piece.end as u32);
            }
        }
    }

    pub(super) fn replay_gradient_run(
        &self,
        inputs: &PreparedSegment<'_>,
        kind: GradientKind,
        draw: &DrawRun,
        form: ClipForm,
        open: &mut OpenPass<'_, '_>,
        state: &mut QuadReplayState,
    ) {
        let OpenPass {
            pass,
            size,
            device,
            pipelines,
            ..
        } = open;
        let mesh = inputs.gradient_mesh;
        let sources = BlendSources::of(device);
        let (samples, pass_depth) = (pass.samples(), pass.depth_use());
        for (piece, run) in inputs.segment.gradient_spans(draw) {
            // A bounded pass lends its one-sample pass no mesh: the rects
            // draw it (ADR-0482).
            if run.mesh().is_some() && mesh.is_none() {
                continue;
            }
            let depth = PassDepth::for_draw(pass_depth, run.single_coverage);
            let blend = BlendKey::of_draw(run.blend, form, sources);
            if state.gradient_pipeline != Some((kind, blend, depth)) {
                pass.set_pipeline(pipelines.gradient(device, kind, blend, samples, depth));
                state.gradient_pipeline = Some((kind, blend, depth));
                state.instanced_pipeline = None;
            }
            if state.clip_table_family != Some(3) {
                inputs.effective_clip_table.bind(2, pass);
                state.clip_table_family = Some(3);
            }
            if state.secondary != Some(2)
                && let Some(stops) = inputs.stop_binding
            {
                pass.set_bind_group(1, stops, &[]);
                state.secondary = Some(2);
            }
            // A mesh run draws its one instance over its own triangles; any other
            // run draws a box, rebinding the quads after a mesh.
            let indices = if let Some(range) = run.mesh() {
                if !state.mesh_bound {
                    mesh.expect("BUG: a mesh run with no mesh is skipped above")
                        .bind(pass);
                    state.mesh_bound = true;
                }
                range.clone()
            } else {
                if state.mesh_bound {
                    self.quads.bind(pass);
                    state.mesh_bound = false;
                }
                self.quads.of_gradient(&run.form)
            };
            if state.scissor(pass, run.scissor, *size, self.attachment_origin) {
                pass.step_single_coverage(depth, *size);
                pass.draw_indexed(indices, 0, piece.start as u32..piece.end as u32);
            }
        }
    }
}
