//! Ordered replay of one sealed segment: `flush_segment` walks the segment's
//! typed runs in recorded order and replays each over the immutable arena
//! slices, keeping contiguous geometry runs in one render pass and starting a
//! fresh pass state (`QuadReplayState`) at every barrier.

use super::{
    Arc, DrawRun, DrawSegment, GpuResources, GradientKind, GradientMesh, PipelineSet, ScissorRect,
    scissor_texels,
};
use crate::{
    frame::{PassGpu, TessellatedEdges},
    pipelines::variants::Samples,
    pixel_space::{AttachmentOrigin, TexelRect},
    record::command_ir::spans_within,
    replay::clip::MaskFootprint,
};

// Render-pass state is local: barriers start a fresh cache. Pipeline families
// share group zero, while the clipped shape (empty), glyph and gradient group
// one have distinct layouts.
#[derive(Default)]
struct QuadReplayState {
    scissor: Option<TexelRect>,
    /// What group 1 holds: `0` the clipped shape layout's empty group, `1` the
    /// glyph atlas, `2` a gradient's stops; `None` when unknown.
    secondary: Option<u8>,
    instanced_pipeline: Option<u8>,
    gradient_pipeline: Option<(GradientKind, flui_painting::paint::BlendMode)>,
    /// What slot 1 holds: `0..=8` the typed arena of that index, `9` the
    /// external images' instances, `10` the cached images'.
    vertex_slot: Option<usize>,
    /// Slot 0 and the index buffer hold a gradient mesh, not the unit quad.
    mesh_bound: bool,
    /// Prefix layout family under which group 2 (`clip_table`) is currently bound:
    /// `1` = shape (`[viewport, empty, clip_table]`, `PipelineSet::shape_group_one`),
    /// `2` = glyph (`[viewport, glyph_atlas, clip_table]`),
    /// `3` = gradient (`[viewport, gradient_stops, clip_table]`),
    /// `4` = texture (`[viewport, texture, clip_table]`).
    clip_table_family: Option<u8>,
}

impl QuadReplayState {
    fn scissor(
        &mut self,
        pass: &mut crate::frame::encoder::CountedPass<'_>,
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

/// One distinct clip of a segment: the attachment pixels its draws can write,
/// then the binding prepared over them.
#[derive(Default)]
pub(crate) struct ClipUse {
    footprint: Option<MaskFootprint>,
    binding: Option<wgpu::BindGroup>,
}

const MAX_RETAINED_GRADIENT_STOPS: usize = 16;

/// Per-frame monotonic pool of `Rgba32Float` gradient-stop textures and bind
/// groups, rewound and truncated to [`MAX_RETAINED_GRADIENT_STOPS`] at frame end.
pub(crate) struct GradientStopPool {
    slots: Vec<(u32, wgpu::Texture, wgpu::BindGroup)>,
    cursor: usize,
    scratch: Vec<u8>,
}

impl GradientStopPool {
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            cursor: 0,
            scratch: Vec::new(),
        }
    }

    pub(crate) fn prepare_bind_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        stops_bytes: &[u8],
        rows: u32,
    ) -> wgpu::BindGroup {
        let total_bytes = rows as usize * crate::pipelines::effects::GRADIENT_STOP_ROW_BYTES;
        self.scratch.clear();
        self.scratch.extend_from_slice(stops_bytes);
        self.scratch.resize(total_bytes, 0);

        let slot_idx = self.cursor;
        self.cursor += 1;
        let needs_create = match self.slots.get(slot_idx) {
            Some((existing_rows, _, _)) => *existing_rows < rows,
            None => true,
        };
        if needs_create {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Pooled Gradient Stops"),
                size: wgpu::Extent3d {
                    width: crate::pipelines::effects::GRADIENT_STOP_TEXTURE_WIDTH,
                    height: rows,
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
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Pooled Gradient Stops Bind Group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            if slot_idx < self.slots.len() {
                self.slots[slot_idx] = (rows, texture, binding);
            } else {
                self.slots.push((rows, texture, binding));
            }
        }
        let (_, ref texture, ref binding) = self.slots[slot_idx];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.scratch,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(crate::pipelines::effects::GRADIENT_STOP_ROW_BYTES as u32),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width: crate::pipelines::effects::GRADIENT_STOP_TEXTURE_WIDTH,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        binding.clone()
    }

    pub(crate) fn finish_frame(&mut self) {
        self.cursor = 0;
        self.slots.truncate(MAX_RETAINED_GRADIENT_STOPS);
    }

    pub(crate) fn reclaim_critical(&mut self) {
        self.slots.clear();
        self.slots.shrink_to_fit();
        self.cursor = 0;
        self.scratch.clear();
        self.scratch.shrink_to_fit();
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn dirty_for_test(&mut self) {
        self.cursor = 3;
        self.scratch.extend_from_slice(&[0_u8; 4096]);
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn scratch_capacity(&self) -> usize {
        self.scratch.capacity()
    }
}

#[cfg(all(test, feature = "testing"))]
mod gradient_pool_tests {
    use super::{GradientStopPool, MAX_RETAINED_GRADIENT_STOPS};

    #[test]
    fn gradient_stop_pool_rewinds_truncates_and_reclaims() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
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

        let mut pool = GradientStopPool::new();
        let stops = [0_u8; 32];
        for _ in 0..(MAX_RETAINED_GRADIENT_STOPS + 4) {
            let _ = pool.prepare_bind_group(&device, &queue, &layout, &stops, 1);
        }
        assert_eq!(pool.slots.len(), MAX_RETAINED_GRADIENT_STOPS + 4);
        assert_eq!(pool.cursor(), MAX_RETAINED_GRADIENT_STOPS + 4);

        pool.finish_frame();
        assert_eq!(pool.cursor(), 0);
        assert_eq!(pool.slots.len(), MAX_RETAINED_GRADIENT_STOPS);

        let first = pool.prepare_bind_group(&device, &queue, &layout, &stops, 1);
        pool.finish_frame();
        let reused = pool.prepare_bind_group(&device, &queue, &layout, &stops, 1);
        assert_eq!(first, reused, "same-row slot reuses its bind group");

        let grown = {
            pool.finish_frame();
            pool.prepare_bind_group(&device, &queue, &layout, &stops, 2)
        };
        assert_ne!(
            first, grown,
            "larger row count replaces the undersized slot"
        );

        pool.reclaim_critical();
        assert_eq!(pool.cursor(), 0);
        assert_eq!(pool.slots.capacity(), 0);
        assert_eq!(pool.scratch_capacity(), 0);
    }
}

/// The run after the last that the ordered pass opened at `start` draws: the
/// first run from `start` on that takes the portable isolation, or a cached
/// image run the pass cannot draw (its images unprepared or filtered).
fn pass_end(
    device: &wgpu::Device,
    segment: &DrawSegment,
    start: usize,
    cached_images_prepared: bool,
) -> usize {
    segment.runs[start..]
        .iter()
        .position(|run| {
            super::coverage::run_needs_portable(device, segment, run)
                || matches!(&run.kind, DrawRun::CachedImage(range)
                    if !cached_images_prepared
                        || segment.cached_images[range.clone()]
                            .iter()
                            .any(|draw| draw.filter.is_some()))
        })
        .map_or(segment.runs.len(), |offset| start + offset)
}

/// Builds what the runs in `runs` bind in a four-sample pass beyond the
/// four-sample run pipelines `RenderTarget::begin_pass` ensured: their
/// gradient, texture composite and Y'CbCr pipelines at `Four`.
fn ensure_four_sample_runs(
    device: &wgpu::Device,
    segment: &DrawSegment,
    runs: std::ops::Range<usize>,
    pipelines: &mut PipelineSet,
) {
    for run in &segment.runs[runs] {
        match &run.kind {
            DrawRun::LinearGradient(range) => {
                for (_, span) in spans_within(&segment.linear_gradient_runs, range.clone()) {
                    pipelines.ensure_gradient(
                        device,
                        GradientKind::Linear,
                        span.blend,
                        Samples::Four,
                    );
                }
            }
            DrawRun::RadialGradient(range) => {
                for (_, span) in spans_within(&segment.radial_gradient_runs, range.clone()) {
                    pipelines.ensure_gradient(
                        device,
                        GradientKind::Radial,
                        span.blend,
                        Samples::Four,
                    );
                }
            }
            DrawRun::SweepGradient(range) => {
                for (_, span) in spans_within(&segment.sweep_gradient_runs, range.clone()) {
                    pipelines.ensure_gradient(
                        device,
                        GradientKind::Sweep,
                        span.blend,
                        Samples::Four,
                    );
                }
            }
            DrawRun::CachedImage(range) => {
                for draw in &segment.cached_images[range.clone()] {
                    pipelines.ensure_texture_composite(device, draw.mode, Samples::Four);
                }
            }
            DrawRun::ExternalImage(range) => {
                if segment.external_images[range.clone()]
                    .iter()
                    .any(|(lease, _, _, _)| lease.chroma().is_some())
                {
                    let _ = pipelines.external_yuv(device, Samples::Four);
                }
            }
            DrawRun::Rect(_)
            | DrawRun::EllipticalRect(_)
            | DrawRun::Circle(_)
            | DrawRun::Arc(_)
            | DrawRun::Shadow(_)
            | DrawRun::Tess(_)
            | DrawRun::Glyph(_) => {}
        }
    }
}

/// Whether `run` enforces every captured clip through its scissor regions.
/// Only these instanced families do; composites and other routes keep their
/// mask.
fn scissor_covers_clip(run: &DrawRun) -> bool {
    matches!(
        run,
        DrawRun::Rect(_)
            | DrawRun::EllipticalRect(_)
            | DrawRun::Circle(_)
            | DrawRun::Arc(_)
            | DrawRun::Glyph(_)
            | DrawRun::Shadow(_)
            | DrawRun::LinearGradient(_)
            | DrawRun::RadialGradient(_)
            | DrawRun::SweepGradient(_)
    )
}

// Ordered replay over immutable typed arena slices.
impl super::GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue, pipelines, resources and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
    )]
    pub(crate) fn flush_segment(
        &mut self,
        segment: &DrawSegment,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: crate::frame::RenderTarget<'_>,
        mut initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<()> {
        segment.recording_result()?;
        {
            for run in &segment.runs {
                let check = |mode| -> crate::error::Result<()> {
                    if crate::pipelines::variants::needs_portable(device, mode) {
                        let texture = target
                            .texture
                            .ok_or(crate::error::Error::UnsupportedCoverageBlend { mode })?;
                        crate::replay::portable_coverage::PortableCoveragePipeline::validate_device_limits(
                            device,
                            texture.format(),
                        )?;
                    }
                    Ok(())
                };
                match &run.kind {
                    DrawRun::CachedImage(range) if run.clip.has_antialias() => {
                        for draw in &segment.cached_images[range.clone()] {
                            let mode = &draw.mode;
                            if super::coverage::image_needs_portable(*mode) {
                                let texture = target.texture.ok_or(
                                    crate::error::Error::UnsupportedCoverageBlend { mode: *mode },
                                )?;
                                crate::replay::portable_coverage::PortableCoveragePipeline::validate_device_limits(device, texture.format())?;
                            }
                        }
                    }
                    DrawRun::Tess(range) if run.clip.has_antialias() => {
                        for batch in &segment.tess_batches[range.clone()] {
                            check(batch.pipeline_key.blend_mode())?;
                        }
                    }
                    DrawRun::LinearGradient(range) => {
                        for (_, batch) in spans_within(&segment.linear_gradient_runs, range.clone())
                        {
                            check(batch.blend)?;
                        }
                    }
                    DrawRun::RadialGradient(range) => {
                        for (_, batch) in spans_within(&segment.radial_gradient_runs, range.clone())
                        {
                            check(batch.blend)?;
                        }
                    }
                    DrawRun::SweepGradient(range) => {
                        for (_, batch) in spans_within(&segment.sweep_gradient_runs, range.clone())
                        {
                            check(batch.blend)?;
                        }
                    }
                    _ => {}
                }
            }
        }
        if self.try_flush_segment_early_z(
            segment,
            viewport_size,
            device,
            queue,
            pipelines,
            resources,
            encoder,
            target,
            initial_load,
        )? {
            return Ok(());
        }
        self.prepare_viewport_binding(device, pipelines, resources)?;
        let stops = bytemuck::cast_slice(&segment.current_gradient_stops);
        let stop_binding = if stops.is_empty() {
            None
        } else {
            let max_rows = device.limits().max_texture_dimension_2d;
            let Some(rows) = crate::pipelines::effects::gradient_stop_rows(stops.len(), max_rows)
            else {
                return Err(crate::error::Error::PreparedResourceLimit {
                    resource: "gradient stop bytes",
                    requested: stops.len(),
                    limit: max_rows as usize * crate::pipelines::effects::GRADIENT_STOP_ROW_BYTES,
                });
            };
            resources.reserve_prepared(crate::device::domain::PreparedCost {
                gpu_bytes: rows as usize * crate::pipelines::effects::GRADIENT_STOP_ROW_BYTES,
                cpu_bytes: stops.len(),
                objects: 2,
            })?;
            Some(self.prepare_pooled_gradient_bind_group(device, queue, pipelines, stops, rows))
        };
        // Upload each typed arena once. Runs address the complete arena, so
        // alternating pipeline families neither copy nor re-upload instances.
        let arenas: [&[u8]; 9] = [
            bytemuck::cast_slice(&segment.rect_batch.instances),
            bytemuck::cast_slice(&segment.circle_batch.instances),
            bytemuck::cast_slice(&segment.arc_batch.instances),
            bytemuck::cast_slice(&segment.shadow_batch.instances),
            bytemuck::cast_slice(&segment.linear_gradient_batch.instances),
            bytemuck::cast_slice(&segment.radial_gradient_batch.instances),
            bytemuck::cast_slice(&segment.sweep_gradient_batch.instances),
            bytemuck::cast_slice(&segment.glyph_batch.instances),
            bytemuck::cast_slice(&segment.elliptical_rect_batch.instances),
        ];
        let buffers = arenas.map(|bytes| {
            (!bytes.is_empty()).then(|| {
                resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(
                        device,
                        encoder.untallied(),
                        "Ordered Typed Arena",
                        bytes,
                    )
                    .clone()
            })
        });
        for (kind, runs) in [
            (GradientKind::Linear, &segment.linear_gradient_runs),
            (GradientKind::Radial, &segment.radial_gradient_runs),
            (GradientKind::Sweep, &segment.sweep_gradient_runs),
        ] {
            for run in runs {
                if !crate::pipelines::variants::needs_portable(device, run.blend) {
                    pipelines.ensure_gradient(device, kind, run.blend, Samples::One);
                }
            }
        }
        let tess =
            self.prepare_tessellated_geometry(segment, device, encoder, pipelines, resources)?;
        let gradient_mesh = GradientMesh::prepare(segment, device, encoder, resources);
        // Resolve each distinct snapshot once for this attachment before opening a content pass.
        let all_unclipped = segment.runs.iter().all(|run| run.clip.is_empty());
        let mut reused_bindings = std::mem::take(&mut self.clips.segment_bindings);
        reused_bindings.clear();
        if !all_unclipped {
            let bucket_count = segment
                .runs
                .len()
                .checked_mul(8)
                .and_then(|v| v.checked_add(6))
                .map(|v| v / 7)
                .and_then(|v| v.max(4).checked_next_power_of_two());
            let metadata_bytes = bucket_count
                .and_then(|buckets| {
                    buckets
                        .checked_mul(
                            std::mem::size_of::<(crate::record::clip_chain::ClipChain, bool)>()
                                + std::mem::size_of::<ClipUse>()
                                + 32,
                        )
                        .and_then(|table| {
                            segment
                                .runs
                                .len()
                                .checked_mul(std::mem::size_of::<wgpu::BindGroup>())
                                .and_then(|bindings| table.checked_add(bindings))
                        })
                })
                .ok_or(crate::error::Error::PreparedResourceLimit {
                    resource: "clip binding metadata bytes",
                    requested: usize::MAX,
                    limit: usize::MAX - 1,
                })?;
            resources.reserve_prepared(crate::device::domain::PreparedCost {
                gpu_bytes: 0,
                cpu_bytes: metadata_bytes,
                objects: 0,
            })?;
            #[expect(
                clippy::mutable_key_type,
                reason = "Hash and equality use immutable Arc identity; budget atomics are not key state"
            )]
            let mut uses = std::mem::take(&mut self.clips.segment_uses);
            uses.clear();
            let compile_res = (|| -> crate::error::Result<()> {
                if reused_bindings.capacity() < segment.runs.len() {
                    reused_bindings
                        .try_reserve_exact(segment.runs.len() - reused_bindings.len())
                        .map_err(|source| crate::error::Error::PreparedResourceAllocation {
                            resource: "clip run bindings",
                            source,
                        })?;
                }
                if uses.capacity() < segment.runs.len() {
                    uses.try_reserve(segment.runs.len() - uses.len())
                        .map_err(|source| crate::error::Error::PreparedResourceAllocation {
                            resource: "clip snapshot bindings",
                            source,
                        })?;
                }
                for run in &segment.runs {
                    let footprint = MaskFootprint::from_run(
                        segment,
                        &run.kind,
                        viewport_size,
                        self.attachment_origin,
                    );
                    let used = uses
                        .entry((run.clip.clone(), scissor_covers_clip(&run.kind)))
                        .or_default();
                    used.footprint = MaskFootprint::union(used.footprint, footprint);
                }
                for run in &segment.runs {
                    let covers = scissor_covers_clip(&run.kind);
                    let used = uses
                        .get_mut(&(run.clip.clone(), covers))
                        .expect("BUG: the footprint pass visits every run");
                    let binding = if let Some(binding) = &used.binding {
                        binding.clone()
                    } else {
                        let binding = self.prepare_clip_binding(
                            segment,
                            &run.clip,
                            covers,
                            used.footprint,
                            viewport_size,
                            device,
                            pipelines,
                            resources,
                            encoder,
                        )?;
                        used.binding = Some(binding.clone());
                        binding
                    };
                    reused_bindings.push(binding);
                }
                Ok(())
            })();
            uses.clear();
            self.clips.segment_uses = uses;
            if let Err(err) = compile_res {
                reused_bindings.clear();
                self.clips.segment_bindings = reused_bindings;
                return Err(err);
            }
        }
        let run_result = (|| -> crate::error::Result<()> {
            let bindings = (!all_unclipped).then_some(&reused_bindings);
            let external_images_buffer = self
                .prepare_segment_external_images(segment, device, encoder, pipelines, resources)?;
            let has_inline_cached_images = segment.runs.iter().any(|run| match &run.kind {
                DrawRun::CachedImage(range) => {
                    !super::coverage::run_needs_portable(device, segment, run)
                        && segment.cached_images[range.clone()]
                            .iter()
                            .all(|draw| draw.filter.is_none())
                }
                _ => false,
            });
            let cached_images = if has_inline_cached_images {
                self.prepare_segment_cached_images(segment, device, encoder, pipelines, resources)
            } else {
                None
            };
            // A destination-reading route must see initialized pixels before it
            // copies its backdrop. Ordinary geometry can own the clear in its
            // first content pass, including the complete pooled attachment.
            let first_owns_load = segment.runs.first().is_some_and(|run| {
                !super::coverage::run_needs_portable(device, segment, run)
                    && match &run.kind {
                        DrawRun::Tess(_) => tess.is_some(),
                        DrawRun::CachedImage(range) => {
                            cached_images.is_some()
                                && segment.cached_images[range.clone()]
                                    .iter()
                                    .all(|draw| draw.filter.is_none())
                        }
                        DrawRun::ExternalImage(_) => external_images_buffer.is_some(),
                        _ => true,
                    }
            });
            if !first_owns_load && matches!(initial_load, wgpu::LoadOp::Clear(_)) {
                let _clear = target.begin_single_sample_pass(
                    encoder,
                    "Ordered destination initialization",
                    initial_load,
                );
                initial_load = wgpu::LoadOp::Load;
            }
            let effective_clip_table = if segment.clip_table.is_unclipped_only() {
                self.identity_clip_table_bind_group.clone()
            } else {
                let uniform_slice = resources.uniform_pool_mut().alloc_padded(
                    segment.clip_table.as_bytes(),
                    crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
                );
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Segment Clip Table Bind Group"),
                    layout: &pipelines.clip_table_bind_group_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_slice.as_binding_resource(),
                    }],
                })
            };
            let mut cursor = 0;
            while cursor < segment.runs.len() {
                if let Some(bindings) = bindings {
                    self.viewport_bind_group = bindings[cursor].clone();
                }
                let run = &segment.runs[cursor].kind;
                if super::coverage::run_needs_portable(device, segment, &segment.runs[cursor]) {
                    self.flush_coverage_run(
                        segment,
                        run,
                        tess.as_ref(),
                        &buffers,
                        gradient_mesh.as_ref(),
                        stop_binding.as_ref(),
                        &effective_clip_table,
                        viewport_size,
                        device,
                        pipelines,
                        resources,
                        encoder,
                        target,
                    )?;
                    cursor += 1;
                    continue;
                }
                match run {
                    DrawRun::CachedImage(range)
                        if cached_images.is_none()
                            || segment.cached_images[range.clone()]
                                .iter()
                                .any(|draw| draw.filter.is_some()) =>
                    {
                        self.flush_segment_cached_images(
                            segment,
                            range.clone(),
                            &effective_clip_table,
                            target,
                            &mut crate::replay::ReplayContext {
                                viewport_size,
                                surface_format: pipelines.surface_format(),
                                device,
                                queue,
                                pipelines,
                                resources,
                                encoder,
                            },
                        )?;
                    }
                    DrawRun::ExternalImage(_) if external_images_buffer.is_none() => {}
                    _ => {
                        let pass_load = if cursor == 0 {
                            initial_load
                        } else {
                            wgpu::LoadOp::Load
                        };
                        let pass_end = pass_end(device, segment, cursor, cached_images.is_some());
                        let edges = TessellatedEdges::from_present(
                            tess.is_some()
                                && segment.runs[cursor..pass_end]
                                    .iter()
                                    .any(|run| segment.run_draws_tessellated_edges(&run.kind)),
                        );
                        let mut pass = target.begin_pass(
                            encoder,
                            PassGpu {
                                device,
                                pipelines,
                                resources,
                            },
                            "Ordered Geometry Runs",
                            edges,
                            pass_load,
                        )?;
                        let samples = pass.samples();
                        if samples == Samples::Four {
                            ensure_four_sample_runs(device, segment, cursor..pass_end, pipelines);
                        }
                        pass.set_viewport(
                            0.0,
                            0.0,
                            viewport_size.0 as f32,
                            viewport_size.1 as f32,
                            0.0,
                            1.0,
                        );
                        pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                        let mut state = QuadReplayState::default();
                        let mut last_clip_cursor = cursor;
                        while cursor < pass_end {
                            let run = &segment.runs[cursor].kind;
                            if let Some(bindings) = bindings
                                && cursor != last_clip_cursor
                                && (segment.runs[cursor].clip
                                    != segment.runs[last_clip_cursor].clip
                                    || scissor_covers_clip(&segment.runs[cursor].kind)
                                        != scissor_covers_clip(
                                            &segment.runs[last_clip_cursor].kind,
                                        ))
                            {
                                pass.set_bind_group(0, &bindings[cursor], &[]);
                                last_clip_cursor = cursor;
                            }
                            if let DrawRun::Tess(range) = run {
                                if let Some(tess) = tess.as_ref() {
                                    self.replay_tessellated_geometry(
                                        segment,
                                        range.clone(),
                                        tess,
                                        viewport_size,
                                        device,
                                        pipelines,
                                        &mut pass,
                                    );
                                    // Tessellation changes indices, vertex inputs, clip uniforms,
                                    // pipeline and scissor. The next quad must restore them all.
                                    state = QuadReplayState::default();
                                }
                                cursor += 1;
                                continue;
                            }
                            if let DrawRun::CachedImage(range) = run {
                                if let Some(prepared_images) = cached_images.as_ref() {
                                    if state.vertex_slot.is_none() || state.mesh_bound {
                                        pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
                                        pass.set_index_buffer(
                                            self.unit_quad_index_buffer.slice(..),
                                            wgpu::IndexFormat::Uint16,
                                        );
                                        state.mesh_bound = false;
                                    }
                                    if state.vertex_slot != Some(10) {
                                        pass.set_vertex_buffer(
                                            1,
                                            prepared_images.instance_buffer.slice(..),
                                        );
                                        state.vertex_slot = Some(10);
                                    }
                                    if state.clip_table_family != Some(4) {
                                        pass.set_bind_group(2, &effective_clip_table, &[]);
                                        state.clip_table_family = Some(4);
                                    }
                                    self.replay_cached_images_in_pass(
                                        segment,
                                        range.clone(),
                                        viewport_size,
                                        pipelines,
                                        &mut pass,
                                    );
                                    state.instanced_pipeline = None;
                                    state.gradient_pipeline = None;
                                    state.secondary = None;
                                    state.scissor = None;
                                }
                                cursor += 1;
                                continue;
                            }
                            if let DrawRun::ExternalImage(range) = run {
                                if let Some(ext_buffer) = external_images_buffer.as_ref() {
                                    if state.vertex_slot.is_none() || state.mesh_bound {
                                        pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
                                        pass.set_index_buffer(
                                            self.unit_quad_index_buffer.slice(..),
                                            wgpu::IndexFormat::Uint16,
                                        );
                                        state.mesh_bound = false;
                                    }
                                    if state.vertex_slot != Some(9) {
                                        pass.set_vertex_buffer(1, ext_buffer.slice(..));
                                        state.vertex_slot = Some(9);
                                    }
                                    if state.clip_table_family != Some(4) {
                                        pass.set_bind_group(2, &effective_clip_table, &[]);
                                        state.clip_table_family = Some(4);
                                    }
                                    self.replay_external_images_in_pass(
                                        segment,
                                        range.clone(),
                                        viewport_size,
                                        pipelines,
                                        &mut pass,
                                    );
                                    state.instanced_pipeline = None;
                                    state.gradient_pipeline = None;
                                    state.secondary = None;
                                    state.scissor = None;
                                }
                                cursor += 1;
                                continue;
                            }
                            let (slot, kind) = match run {
                                DrawRun::Rect(_) => (0, None),
                                DrawRun::Circle(_) => (1, None),
                                DrawRun::Arc(_) => (2, None),
                                DrawRun::Shadow(_) => (3, None),
                                DrawRun::LinearGradient(_) => (4, Some(GradientKind::Linear)),
                                DrawRun::RadialGradient(_) => (5, Some(GradientKind::Radial)),
                                DrawRun::SweepGradient(_) => (6, Some(GradientKind::Sweep)),
                                DrawRun::Glyph(_) => (7, None),
                                DrawRun::EllipticalRect(_) => (8, None),
                                _ => break,
                            };
                            if let Some(buffer) = &buffers[slot] {
                                if state.vertex_slot != Some(slot) {
                                    if state.vertex_slot.is_none() || state.mesh_bound {
                                        pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
                                        pass.set_index_buffer(
                                            self.unit_quad_index_buffer.slice(..),
                                            wgpu::IndexFormat::Uint16,
                                        );
                                        state.mesh_bound = false;
                                    }
                                    pass.set_vertex_buffer(1, buffer.slice(..));
                                    state.vertex_slot = Some(slot);
                                }
                                if let Some(kind) = kind {
                                    self.replay_gradient_run(
                                        segment,
                                        kind,
                                        run,
                                        gradient_mesh.as_ref(),
                                        stop_binding.as_ref(),
                                        &effective_clip_table,
                                        viewport_size,
                                        pipelines,
                                        &mut pass,
                                        &mut state,
                                    );
                                } else {
                                    self.replay_instanced_run(
                                        segment,
                                        run,
                                        segment.runs[cursor].clip.is_empty()
                                            && segment.clip_table.is_unclipped_only(),
                                        &effective_clip_table,
                                        viewport_size,
                                        pipelines,
                                        &mut pass,
                                        &mut state,
                                    );
                                }
                            }
                            cursor += 1;
                        }
                        continue;
                    }
                }
                cursor += 1;
            }
            Ok(())
        })();
        reused_bindings.clear();
        self.clips.segment_bindings = reused_bindings;
        if !all_unclipped
            && let Ok(unclipped_bg) = self.prepare_unclipped_binding(device, pipelines, resources)
        {
            self.viewport_bind_group = unclipped_bg;
        }
        run_result
    }

    pub(super) fn prepare_pooled_gradient_bind_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipelines: &PipelineSet,
        stops_bytes: &[u8],
        rows: u32,
    ) -> wgpu::BindGroup {
        self.gradient_stops.prepare_bind_group(
            device,
            queue,
            &pipelines.gradient_bind_group_layout,
            stops_bytes,
            rows,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "segment, run, unclipped flag, viewport, pipelines, pass and state are disjoint borrows"
    )]
    fn replay_instanced_run(
        &self,
        segment: &DrawSegment,
        run: &DrawRun,
        unclipped: bool,
        clip_table_binding: &wgpu::BindGroup,
        viewport_size: (u32, u32),
        pipelines: &PipelineSet,
        pass: &mut crate::frame::encoder::CountedPass<'_>,
        state: &mut QuadReplayState,
    ) {
        let runs = pipelines.runs(pass.samples());
        let (pipeline_id, pipeline, regions, range): (
            u8,
            &wgpu::RenderPipeline,
            &[crate::record::command_ir::ScissorRegion],
            &std::ops::Range<usize>,
        ) = match (run, unclipped) {
            (DrawRun::Rect(r), true) => (11, &runs.rect_unclipped, &segment.rect_scissors, r),
            (DrawRun::Rect(r), false) => (1, &runs.rect, &segment.rect_scissors, r),
            (DrawRun::Circle(r), true) => (12, &runs.circle_unclipped, &segment.circle_scissors, r),
            (DrawRun::Circle(r), false) => (2, &runs.circle, &segment.circle_scissors, r),
            (DrawRun::EllipticalRect(r), _) => (
                6,
                &runs.elliptical_rect,
                &segment.elliptical_rect_scissors,
                r,
            ),
            (DrawRun::Arc(r), _) => (3, &runs.arc, &segment.arc_scissors, r),
            (DrawRun::Shadow(r), _) => (4, &runs.shadow, &segment.shadow_scissors, r),
            (DrawRun::Glyph(r), true) => (15, &runs.glyph_unclipped, &segment.glyph_scissors, r),
            (DrawRun::Glyph(r), false) => (5, &runs.glyph, &segment.glyph_scissors, r),
            _ => return,
        };
        if state.instanced_pipeline != Some(pipeline_id) {
            pass.set_pipeline(pipeline);
            state.instanced_pipeline = Some(pipeline_id);
            state.gradient_pipeline = None;
        }
        let target_family = match (run, unclipped) {
            (DrawRun::Rect(_) | DrawRun::Circle(_), false)
            | (DrawRun::Arc(_) | DrawRun::EllipticalRect(_), _) => Some(1),
            (DrawRun::Glyph(_), false) => Some(2),
            _ => None,
        };
        if let Some(family) = target_family {
            if state.clip_table_family != Some(family) {
                pass.set_bind_group(2, clip_table_binding, &[]);
                state.clip_table_family = Some(family);
            }
        } else {
            state.clip_table_family = None;
        }
        if matches!(run, DrawRun::Glyph(_)) {
            let Some(binding) = &self.glyph_bind_group else {
                return;
            };
            if state.secondary != Some(1) {
                pass.set_bind_group(1, binding, &[]);
                state.secondary = Some(1);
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
        let (w, h) = viewport_size;
        for (piece, region) in spans_within(regions, range.clone()) {
            if state.scissor(pass, region.scissor, (w, h), self.attachment_origin) {
                pass.draw_indexed(0..6, 0, piece.start as u32..piece.end as u32);
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the pass and the replay state are `&mut` borrows disjoint from `self`, and pipelines and stops are separate shared borrows"
    )]
    fn replay_gradient_run(
        &self,
        segment: &DrawSegment,
        kind: GradientKind,
        draw: &DrawRun,
        mesh: Option<&GradientMesh>,
        stops: Option<&wgpu::BindGroup>,
        clip_table_binding: &wgpu::BindGroup,
        viewport_size: (u32, u32),
        pipelines: &PipelineSet,
        pass: &mut crate::frame::encoder::CountedPass<'_>,
        state: &mut QuadReplayState,
    ) {
        let origin = self.attachment_origin;
        let (range, runs) = match draw {
            DrawRun::LinearGradient(range) => (range, &segment.linear_gradient_runs),
            DrawRun::RadialGradient(range) => (range, &segment.radial_gradient_runs),
            DrawRun::SweepGradient(range) => (range, &segment.sweep_gradient_runs),
            _ => return,
        };
        let (w, h) = viewport_size;
        for (piece, run) in spans_within(runs, range.clone()) {
            if state.gradient_pipeline != Some((kind, run.blend)) {
                pass.set_pipeline(pipelines.gradients.get(kind, run.blend, pass.samples()));
                state.gradient_pipeline = Some((kind, run.blend));
                state.instanced_pipeline = None;
            }
            if state.clip_table_family != Some(3) {
                pass.set_bind_group(2, clip_table_binding, &[]);
                state.clip_table_family = Some(3);
            }
            if state.secondary != Some(2)
                && let Some(stops) = stops
            {
                pass.set_bind_group(1, stops, &[]);
                state.secondary = Some(2);
            }
            // A mesh run draws its one instance over its own triangles; a quad
            // run draws over the unit quad, rebinding it after a mesh.
            let indices = if let Some(range) = &run.mesh {
                if !state.mesh_bound {
                    mesh.expect("BUG: a segment with a mesh run uploads its gradient mesh")
                        .bind(pass);
                    state.mesh_bound = true;
                }
                range.clone()
            } else {
                if state.mesh_bound {
                    pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
                    pass.set_index_buffer(
                        self.unit_quad_index_buffer.slice(..),
                        wgpu::IndexFormat::Uint16,
                    );
                    state.mesh_bound = false;
                }
                0..6
            };
            if state.scissor(pass, run.scissor, (w, h), origin) {
                pass.draw_indexed(indices, 0, piece.start as u32..piece.end as u32);
            }
        }
    }
}
