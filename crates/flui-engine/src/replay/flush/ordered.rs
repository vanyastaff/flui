//! Ordered replay of one sealed segment: `flush_segment` walks the segment's
//! typed runs in recorded order and replays each over the immutable arena
//! slices, keeping contiguous geometry runs in one render pass and starting a
//! fresh pass state (`QuadReplayState`) at every barrier.

use super::{
    Arc, DrawRun, DrawSegment, GpuResources, GradientKind, GradientMesh, PipelineSet, ScissorRect,
    scissor_texels,
};
use std::ops::Range;

use flui_foundation::MemoryHolderKind;
use flui_layer::DamageRect;
use smallvec::SmallVec;

use crate::{
    device::samples::{PassDepth, Samples, SingleCoverage, StrokeDepth},
    pixel_space::{AttachmentOrigin, TexelRect},
    record::{
        command_ir::spans_within,
        effects::{LinearGradientInstance, RadialGradientInstance, SweepGradientInstance},
    },
    replay::clip::MaskFootprint,
    replay::edge_rects::{EdgeRects, EdgeShape},
    replay::sample_pass::{
        PartialFourSample, PassGpu, RenderTargetPass as _, TessellatedEdges, serves_four_samples,
    },
    resources::{
        memory::{DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder},
        uniform_pool::{DynamicUniformBinding, RingBlock},
    },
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
    gradient_pipeline: Option<(GradientKind, flui_painting::paint::BlendMode, PassDepth)>,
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

/// A segment and what one flush uploaded for it: everything its runs read,
/// whichever pass replays them.
#[derive(Clone, Copy)]
struct PreparedSegment<'a> {
    segment: &'a DrawSegment,
    tess: Option<&'a super::PreparedTess>,
    resident_meshes: Option<&'a super::PreparedResidentMeshes>,
    path_cache: Option<&'a crate::record::path_cache::PathCache>,
    cached_images: Option<&'a super::PreparedCachedImages>,
    external_images_buffer: Option<&'a wgpu::Buffer>,
    buffers: &'a [Option<wgpu::Buffer>; 9],
    gradient_mesh: Option<&'a super::GradientMesh>,
    stop_binding: Option<&'a wgpu::BindGroup>,
    effective_clip_table: &'a DynamicUniformBinding,
}

/// One distinct clip of a segment: the attachment pixels its draws can write,
/// then the binding prepared over them.
#[derive(Default)]
pub(crate) struct ClipUse {
    footprint: Option<MaskFootprint>,
    binding: Option<wgpu::BindGroup>,
}

/// Gradient stops stored per row of the ramp texture (`1024` `Rgba32Float`
/// texels at two texels per stop, matching `GRADIENT_STOP_ROW_TEXELS` in
/// `shaders/gradients/stops.wgsl`).
pub(crate) const GRADIENT_STOPS_PER_ROW: u32 =
    crate::shaders::keys::GRADIENT_STOP_TEXTURE_WIDTH / 2;

fn ramp_bytes(rows: u32) -> u64 {
    u64::from(rows) * (crate::shaders::keys::GRADIENT_STOP_ROW_BYTES as u64)
}

/// One transient `Rgba32Float` ramp texture packing every gradient segment's
/// stops across the frame, grown by powers of two and evicted through the
/// memory ledger (`ADR-0461`).
pub(crate) struct GradientStopRamp {
    ramp: Option<(u32, wgpu::Texture, wgpu::BindGroup)>,
    retired: Vec<(u32, wgpu::Texture)>,
    cursor_rows: u32,
    now: DrawTick,
    last_used: DrawTick,
    dropped: DroppedBytes,
    scratch: Vec<u8>,
    linear_scratch: Vec<LinearGradientInstance>,
    radial_scratch: Vec<RadialGradientInstance>,
    sweep_scratch: Vec<SweepGradientInstance>,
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
        }
    }

    fn held_bytes(&self) -> u64 {
        let active = self
            .ramp
            .as_ref()
            .map_or(0, |(rows, _, _)| ramp_bytes(*rows));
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
        let existing_rows = self.ramp.as_ref().map_or(0, |(rows, _, _)| *rows);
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
        let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Frame Gradient Stop Ramp Bind Group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        if let Some((old_rows, old_texture, _)) = self.ramp.take() {
            if self.cursor_rows > 0 {
                self.retired.push((old_rows, old_texture));
            } else {
                self.dropped
                    .add(MemoryClass::Transient, ramp_bytes(old_rows));
            }
        }
        self.ramp = Some((target_rows, texture, binding));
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

    /// Packs `stops_bytes` (`rows` rows) at the next free row of the frame's
    /// ramp texture and returns `(bind_group, base_stop_offset)`.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue, layout, resources and encoder are disjoint borrows held as separate locals by segment flushers"
    )]
    pub(crate) fn prepare_segment(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        stops_bytes: &[u8],
        rows: u32,
    ) -> crate::error::Result<(wgpu::BindGroup, u32)> {
        self.last_used = self.now;
        let max_rows = device.limits().max_texture_dimension_2d;
        if self
            .cursor_rows
            .checked_add(rows)
            .is_none_or(|end| end > max_rows)
        {
            if let Some((old_rows, old_texture, _)) = self.ramp.take() {
                self.retired.push((old_rows, old_texture));
            }
            self.cursor_rows = 0;
        }
        let base_row = self.cursor_rows;
        let end_row = base_row + rows;
        self.ensure_capacity(device, layout, resources, encoder, end_row, max_rows)?;
        self.cursor_rows = end_row;

        let total_bytes = rows as usize * crate::shaders::keys::GRADIENT_STOP_ROW_BYTES;
        self.scratch.clear();
        self.scratch.extend_from_slice(stops_bytes);
        self.scratch.resize(total_bytes, 0);

        let (_, texture, binding) = self
            .ramp
            .as_ref()
            .expect("BUG: ensure_capacity populates the gradient stop ramp");
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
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
        Ok((binding.clone(), base_row * GRADIENT_STOPS_PER_ROW))
    }

    /// Returns the linear, radial and sweep instance bytes for `segment` with
    /// `base_stop` added to every `stop_offset`: zero-copy when `base_stop` is
    /// zero, staged into reusable scratch buffers otherwise.
    pub(super) fn rebased_arenas<'a>(
        &'a mut self,
        segment: &'a DrawSegment,
        base_stop: u32,
    ) -> (&'a [u8], &'a [u8], &'a [u8]) {
        if base_stop == 0 {
            return (
                bytemuck::cast_slice(&segment.linear_gradient_batch.instances),
                bytemuck::cast_slice(&segment.radial_gradient_batch.instances),
                bytemuck::cast_slice(&segment.sweep_gradient_batch.instances),
            );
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
        (
            bytemuck::cast_slice(&self.linear_scratch),
            bytemuck::cast_slice(&self.radial_scratch),
            bytemuck::cast_slice(&self.sweep_scratch),
        )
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
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn dirty_for_test(&mut self) {
        self.cursor_rows = 3;
        self.scratch.extend_from_slice(&[0_u8; 4096]);
        self.linear_scratch.reserve(16);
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

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, _need: u64) -> Evicted {
        if class != MemoryClass::Transient
            || self.ramp.is_none()
            || self.cursor_rows != 0
            || self.last_used >= before
        {
            return Evicted::default();
        }
        let bytes = self.held_bytes();
        self.dropped.add(MemoryClass::Transient, bytes);
        self.ramp = None;
        self.retired.clear();
        self.retired.shrink_to_fit();
        Evicted { bytes }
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
                    1,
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
                    1,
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
        let evicted = evict_to(&mut ledger, &mut [&mut ramp], 0);
        assert_eq!(evicted.bytes, ramp_bytes(32));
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
/// first run from `start` on that takes the portable isolation, a cached
/// image run the pass cannot draw (its images unprepared or filtered), or a
/// run whose `SingleCoverage::Required` draws would push the pass past
/// `u16::MAX` (`65_535`) depth steps (ADR-0481 §2).
pub(crate) fn pass_end(
    device: &wgpu::Device,
    segment: &DrawSegment,
    start: usize,
    cached_images_prepared: bool,
) -> usize {
    let mut steps = 0_usize;
    for (offset, run) in segment.runs[start..].iter().enumerate() {
        let is_barrier = super::coverage::run_needs_portable(device, segment, run)
            || matches!(&run.kind, DrawRun::CachedImage(range)
                if !cached_images_prepared
                    || segment.cached_images[range.clone()]
                        .iter()
                        .any(|draw| draw.filter.is_some()));
        if is_barrier {
            return start + offset;
        }
        let run_steps = usize::from(run.single_coverage_steps);
        if offset > 0 && steps.saturating_add(run_steps) > SingleCoverage::MAX_STEPS_PER_PASS {
            return start + offset;
        }
        steps = steps.saturating_add(run_steps);
    }
    segment.runs.len()
}

/// Builds what the runs in `runs` bind in a pass at `(samples, stroke_depth)`:
/// its run pipelines, gradient, texture composite and Y'CbCr pipelines.
fn ensure_pass_runs(
    device: &wgpu::Device,
    segment: &DrawSegment,
    runs: std::ops::Range<usize>,
    pipelines: &mut PipelineSet,
    samples: Samples,
    stroke_depth: StrokeDepth,
) {
    pipelines.ensure_runs_for(device, samples, stroke_depth);
    for run in &segment.runs[runs] {
        match &run.kind {
            DrawRun::LinearGradient(range) => {
                for (_, span) in spans_within(&segment.linear_gradient_runs, range.clone()) {
                    pipelines.ensure_gradient(
                        device,
                        GradientKind::Linear,
                        span.blend,
                        samples,
                        PassDepth::for_draw(stroke_depth, span.single_coverage),
                    );
                }
            }
            DrawRun::RadialGradient(range) => {
                for (_, span) in spans_within(&segment.radial_gradient_runs, range.clone()) {
                    pipelines.ensure_gradient(
                        device,
                        GradientKind::Radial,
                        span.blend,
                        samples,
                        PassDepth::for_draw(stroke_depth, span.single_coverage),
                    );
                }
            }
            DrawRun::SweepGradient(range) => {
                for (_, span) in spans_within(&segment.sweep_gradient_runs, range.clone()) {
                    pipelines.ensure_gradient(
                        device,
                        GradientKind::Sweep,
                        span.blend,
                        samples,
                        PassDepth::for_draw(stroke_depth, span.single_coverage),
                    );
                }
            }
            DrawRun::CachedImage(range) => {
                for draw in &segment.cached_images[range.clone()] {
                    pipelines.ensure_texture_composite(device, draw.mode, samples, stroke_depth);
                }
            }
            DrawRun::ExternalImage(range) => {
                if segment.external_images[range.clone()]
                    .iter()
                    .any(|(lease, _, _, _)| lease.chroma().is_some())
                {
                    let _ = pipelines.external_yuv(device, samples, stroke_depth);
                }
            }
            DrawRun::Rect(_)
            | DrawRun::EllipticalRect(_)
            | DrawRun::Circle(_)
            | DrawRun::Arc(_)
            | DrawRun::Shadow(_)
            | DrawRun::Tess(_)
            | DrawRun::ResidentMesh(_)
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
        replay_resources: &mut crate::replay::ReplayResources,
        path_cache: Option<&crate::record::path_cache::PathCache>,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: crate::device::RenderTarget<'_>,
        mut initial_load: wgpu::LoadOp<wgpu::Color>,
        mut partial_rect: Option<&mut crate::replay::items::PartialRectState>,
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
                    DrawRun::ResidentMesh(range) if run.clip.has_antialias() => {
                        for batch in &segment.resident_mesh_batches[range.clone()] {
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
        // Early-Z never admits a segment with tessellated edges, so a partial
        // rect with no tessellated edges always draws at one sample and clears
        // its rect in place first (ADR-0464 §4).
        let segment_has_tessellated = segment
            .runs
            .iter()
            .any(|run| segment.run_draws_tessellated_edges(&run.kind));
        if !segment_has_tessellated
            && let Some(pr) = partial_rect.as_deref_mut()
            && pr.needs_clear
        {
            self.draw_background_clear_for_rect(
                device,
                pipelines,
                resources,
                viewport_size,
                encoder,
                target,
                pr.rect,
                pr.clear,
            );
            pr.needs_clear = false;
        }
        let early_z_load = if partial_rect.is_some() {
            wgpu::LoadOp::Load
        } else {
            initial_load
        };
        if self.try_flush_segment_early_z(
            segment,
            viewport_size,
            device,
            queue,
            pipelines,
            resources,
            encoder,
            target,
            early_z_load,
        )? {
            return Ok(());
        }
        self.prepare_viewport_binding(device, pipelines, resources)?;
        let stops = bytemuck::cast_slice(&segment.current_gradient_stops);
        let (stop_binding, base_stop) = if stops.is_empty() {
            (None, 0)
        } else {
            let max_rows = device.limits().max_texture_dimension_2d;
            let Some(rows) = crate::pipelines::effects::gradient_stop_rows(stops.len(), max_rows)
            else {
                return Err(crate::error::Error::PreparedResourceLimit {
                    resource: "gradient stop bytes",
                    requested: stops.len(),
                    limit: max_rows as usize * crate::shaders::keys::GRADIENT_STOP_ROW_BYTES,
                });
            };
            let (binding, base_stop) = self.gradient_stops.prepare_segment(
                device,
                queue,
                &pipelines.gradient_bind_group_layout,
                resources,
                encoder,
                stops,
                rows,
            )?;
            (Some(binding), base_stop)
        };
        // Upload each typed arena once. Runs address the complete arena, so
        // alternating pipeline families neither copy nor re-upload instances.
        let buffers = {
            let (linear_bytes, radial_bytes, sweep_bytes) =
                self.gradient_stops.rebased_arenas(segment, base_stop);
            let arenas: [&[u8]; 9] = [
                bytemuck::cast_slice(&segment.rect_batch.instances),
                bytemuck::cast_slice(&segment.circle_batch.instances),
                bytemuck::cast_slice(&segment.arc_batch.instances),
                bytemuck::cast_slice(&segment.shadow_batch.instances),
                linear_bytes,
                radial_bytes,
                sweep_bytes,
                bytemuck::cast_slice(&segment.glyph_batch.instances),
                bytemuck::cast_slice(&segment.elliptical_rect_batch.instances),
            ];
            arenas.map(|bytes| {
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
            })
        };
        for (kind, runs) in [
            (GradientKind::Linear, &segment.linear_gradient_runs),
            (GradientKind::Radial, &segment.radial_gradient_runs),
            (GradientKind::Sweep, &segment.sweep_gradient_runs),
        ] {
            for run in runs {
                if !crate::pipelines::variants::needs_portable(device, run.blend) {
                    pipelines.ensure_gradient(
                        device,
                        kind,
                        run.blend,
                        Samples::One,
                        PassDepth::None,
                    );
                }
            }
        }
        let tess =
            self.prepare_tessellated_geometry(segment, device, encoder, pipelines, resources)?;
        let resident_meshes = self
            .prepare_resident_meshes(segment, path_cache, device, encoder, pipelines, resources)?;
        let gradient_mesh = GradientMesh::prepare(segment, device, encoder, resources);
        // Resolve each distinct snapshot once for this attachment before opening a content pass.
        // When `partial_rect` is present, a four-sample pass draws at the rect's
        // origin rather than `AttachmentOrigin::ROOT`, so `ROOT` clip bindings
        // are deferred until a pass actually draws at `ROOT` (single-sample,
        // downgraded, portable-coverage, or filtered-image passes).
        let all_unclipped = segment.runs.iter().all(|run| run.clip.is_empty());
        let mut reused_bindings = std::mem::take(&mut self.clips.segment_bindings);
        reused_bindings.clear();
        let mut root_bindings_ready = if !all_unclipped && partial_rect.is_none() {
            if let Err(err) = self.compile_run_bindings(
                segment,
                0..segment.runs.len(),
                viewport_size,
                device,
                pipelines,
                resources,
                encoder,
                &mut reused_bindings,
            ) {
                reused_bindings.clear();
                self.clips.segment_bindings = reused_bindings;
                return Err(err);
            }
            true
        } else {
            all_unclipped
        };
        let run_result = (|| -> crate::error::Result<()> {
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
                        DrawRun::ResidentMesh(_) => resident_meshes.is_some(),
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
            if !first_owns_load {
                if let Some(pr) = partial_rect.as_deref_mut()
                    && pr.needs_clear
                {
                    self.draw_background_clear_for_rect(
                        device,
                        pipelines,
                        resources,
                        viewport_size,
                        encoder,
                        target,
                        pr.rect,
                        pr.clear,
                    );
                    pr.needs_clear = false;
                } else if matches!(initial_load, wgpu::LoadOp::Clear(_)) {
                    let _clear = target.begin_single_sample_pass(
                        encoder,
                        "Ordered destination initialization",
                        initial_load,
                    );
                    initial_load = wgpu::LoadOp::Load;
                }
            }
            let effective_clip_table = if segment.clip_table.is_unclipped_only() {
                DynamicUniformBinding::identity(self.identity_clip_table_bind_group.clone())
            } else {
                resources.uniform_pool_mut().alloc_block(
                    RingBlock::ClipTable,
                    segment.clip_table.as_bytes(),
                    &pipelines.clip_table_bind_group_layout,
                )
            };
            let inputs = PreparedSegment {
                segment,
                tess: tess.as_ref(),
                resident_meshes: resident_meshes.as_ref(),
                path_cache,
                cached_images: cached_images.as_ref(),
                external_images_buffer: external_images_buffer.as_ref(),
                buffers: &buffers,
                gradient_mesh: gradient_mesh.as_ref(),
                stop_binding: stop_binding.as_ref(),
                effective_clip_table: &effective_clip_table,
            };
            let mut cursor = 0;
            while cursor < segment.runs.len() {
                let run = &segment.runs[cursor].kind;
                if super::coverage::run_needs_portable(device, segment, &segment.runs[cursor]) {
                    if !root_bindings_ready {
                        self.compile_run_bindings(
                            segment,
                            0..segment.runs.len(),
                            viewport_size,
                            device,
                            pipelines,
                            resources,
                            encoder,
                            &mut reused_bindings,
                        )?;
                        root_bindings_ready = true;
                    }
                    if !all_unclipped {
                        self.viewport_bind_group = reused_bindings[cursor].clone();
                    }
                    if let Some(pr) = partial_rect.as_deref_mut()
                        && pr.needs_clear
                    {
                        self.draw_background_clear_for_rect(
                            device,
                            pipelines,
                            resources,
                            viewport_size,
                            encoder,
                            target,
                            pr.rect,
                            pr.clear,
                        );
                        pr.needs_clear = false;
                    }
                    let rect_clip = (!segment.runs[cursor].clip.is_empty())
                        .then_some(&segment.runs[cursor].clip);
                    self.flush_coverage_run(
                        segment,
                        run,
                        rect_clip,
                        tess.as_ref(),
                        resident_meshes.as_ref(),
                        path_cache,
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
                        partial_rect.as_deref().map(|pr| pr.rect),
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
                        if !root_bindings_ready {
                            self.compile_run_bindings(
                                segment,
                                0..segment.runs.len(),
                                viewport_size,
                                device,
                                pipelines,
                                resources,
                                encoder,
                                &mut reused_bindings,
                            )?;
                            root_bindings_ready = true;
                        }
                        if !all_unclipped {
                            self.viewport_bind_group = reused_bindings[cursor].clone();
                        }
                        if let Some(pr) = partial_rect.as_deref_mut()
                            && pr.needs_clear
                        {
                            self.draw_background_clear_for_rect(
                                device,
                                pipelines,
                                resources,
                                viewport_size,
                                encoder,
                                target,
                                pr.rect,
                                pr.clear,
                            );
                            pr.needs_clear = false;
                        }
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
                                replay_resources,
                                path_cache,
                                encoder,
                            },
                        )?;
                    }
                    DrawRun::ExternalImage(_) if external_images_buffer.is_none() => {}
                    _ => {
                        let pass_start = cursor;
                        let pass_end = pass_end(device, segment, cursor, cached_images.is_some());
                        let edges = TessellatedEdges::from_present(
                            segment.runs[cursor..pass_end]
                                .iter()
                                .any(|run| match &run.kind {
                                    DrawRun::Tess(_) => {
                                        tess.is_some()
                                            && segment.run_draws_tessellated_edges(&run.kind)
                                    }
                                    DrawRun::ResidentMesh(_) => {
                                        resident_meshes.is_some()
                                            && segment.run_draws_tessellated_edges(&run.kind)
                                    }
                                    _ => {
                                        gradient_mesh.is_some()
                                            && segment.run_draws_tessellated_edges(&run.kind)
                                    }
                                }),
                        );
                        let stroke_depth = StrokeDepth::from_present(
                            (tess.is_some()
                                || resident_meshes.is_some()
                                || gradient_mesh.is_some())
                                && segment.runs[cursor..pass_end]
                                    .iter()
                                    .any(|run| run.single_coverage_steps > 0),
                        );
                        let run_load = match partial_rect.as_deref() {
                            Some(pr) if pr.needs_clear => wgpu::LoadOp::Clear(pr.clear.wgpu()),
                            None if cursor == 0 => initial_load,
                            Some(_) | None => wgpu::LoadOp::Load,
                        };
                        if edges == TessellatedEdges::Present
                            && let Some(rects) = self.bounded_edges(
                                &inputs,
                                pass_start..pass_end,
                                partial_rect.as_deref().map(|pr| pr.rect),
                                viewport_size,
                                run_load,
                                target,
                                device,
                                pipelines,
                            )
                        {
                            if !root_bindings_ready {
                                self.compile_run_bindings(
                                    segment,
                                    0..segment.runs.len(),
                                    viewport_size,
                                    device,
                                    pipelines,
                                    resources,
                                    encoder,
                                    &mut reused_bindings,
                                )?;
                                root_bindings_ready = true;
                            }
                            if !all_unclipped {
                                self.viewport_bind_group = reused_bindings[cursor].clone();
                            }
                            let partial_clear = partial_rect.as_deref_mut().and_then(|pr| {
                                std::mem::take(&mut pr.needs_clear).then_some((pr.rect, pr.clear))
                            });
                            self.replay_bounded_pass(
                                &inputs,
                                pass_start..pass_end,
                                &rects,
                                stroke_depth,
                                run_load,
                                partial_clear,
                                (!all_unclipped).then_some(reused_bindings.as_slice()),
                                viewport_size,
                                device,
                                pipelines,
                                resources,
                                encoder,
                                target,
                            )?;
                            cursor = pass_end;
                            continue;
                        }
                        if edges == TessellatedEdges::Present
                            && let Some(pr) = partial_rect.as_deref_mut()
                        {
                            if let Some(partial_four) = target.prepare_partial_four_sample(
                                encoder,
                                PassGpu {
                                    device,
                                    pipelines,
                                    resources,
                                },
                                "Ordered Geometry Runs",
                                pr.rect,
                                stroke_depth,
                                run_load,
                            )? {
                                pr.needs_clear = false;
                                self.replay_rect_pass(
                                    &inputs,
                                    pass_start..pass_end,
                                    partial_four,
                                    device,
                                    pipelines,
                                    resources,
                                    encoder,
                                    target,
                                )?;
                                cursor = pass_end;
                                continue;
                            }
                            if !root_bindings_ready {
                                self.compile_run_bindings(
                                    segment,
                                    0..segment.runs.len(),
                                    viewport_size,
                                    device,
                                    pipelines,
                                    resources,
                                    encoder,
                                    &mut reused_bindings,
                                )?;
                                root_bindings_ready = true;
                            }
                            if !all_unclipped {
                                self.viewport_bind_group = reused_bindings[cursor].clone();
                            }
                            if pr.needs_clear {
                                self.draw_background_clear_for_rect(
                                    device,
                                    pipelines,
                                    resources,
                                    viewport_size,
                                    encoder,
                                    target,
                                    pr.rect,
                                    pr.clear,
                                );
                                pr.needs_clear = false;
                            }
                            let mut pass = target.begin_single_sample_pass_with_depth(
                                encoder,
                                resources,
                                "Ordered Geometry Runs",
                                wgpu::LoadOp::Load,
                                stroke_depth,
                            );
                            if pass.stroke_depth() == StrokeDepth::Present {
                                ensure_pass_runs(
                                    device,
                                    segment,
                                    cursor..pass_end,
                                    pipelines,
                                    pass.samples(),
                                    pass.stroke_depth(),
                                );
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
                            self.replay_ordered_pass_runs(
                                &inputs,
                                &mut cursor,
                                0,
                                pass_end,
                                (!all_unclipped).then_some(reused_bindings.as_slice()),
                                viewport_size,
                                device,
                                pipelines,
                                &mut pass,
                            );
                            continue;
                        }
                        if !root_bindings_ready {
                            self.compile_run_bindings(
                                segment,
                                0..segment.runs.len(),
                                viewport_size,
                                device,
                                pipelines,
                                resources,
                                encoder,
                                &mut reused_bindings,
                            )?;
                            root_bindings_ready = true;
                        }
                        if !all_unclipped {
                            self.viewport_bind_group = reused_bindings[cursor].clone();
                        }
                        if let Some(pr) = partial_rect.as_deref_mut()
                            && pr.needs_clear
                        {
                            self.draw_background_clear_for_rect(
                                device,
                                pipelines,
                                resources,
                                viewport_size,
                                encoder,
                                target,
                                pr.rect,
                                pr.clear,
                            );
                            pr.needs_clear = false;
                        }
                        let pass_load = if partial_rect.is_some() {
                            wgpu::LoadOp::Load
                        } else if cursor == 0 {
                            initial_load
                        } else {
                            wgpu::LoadOp::Load
                        };
                        let mut pass = target.begin_pass(
                            encoder,
                            PassGpu {
                                device,
                                pipelines,
                                resources,
                            },
                            "Ordered Geometry Runs",
                            edges,
                            stroke_depth,
                            pass_load,
                        )?;
                        let samples = pass.samples();
                        let granted_depth = pass.stroke_depth();
                        if samples == Samples::Four || granted_depth == StrokeDepth::Present {
                            ensure_pass_runs(
                                device,
                                segment,
                                cursor..pass_end,
                                pipelines,
                                samples,
                                granted_depth,
                            );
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
                        self.replay_ordered_pass_runs(
                            &inputs,
                            &mut cursor,
                            0,
                            pass_end,
                            (!all_unclipped).then_some(reused_bindings.as_slice()),
                            viewport_size,
                            device,
                            pipelines,
                            &mut pass,
                        );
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

    /// Resolves each distinct `(clip, scissor_covers_clip)` snapshot once over
    /// `runs_range` for the current `self.attachment_origin` and
    /// `attachment_size`, unioning each snapshot's [`MaskFootprint`] so runs
    /// sharing a clip compile at most one coverage mask.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's GPU state"
    )]
    fn compile_run_bindings(
        &mut self,
        segment: &DrawSegment,
        runs_range: std::ops::Range<usize>,
        attachment_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        out: &mut Vec<wgpu::BindGroup>,
    ) -> crate::error::Result<()> {
        let runs = &segment.runs[runs_range];
        out.clear();
        #[expect(
            clippy::mutable_key_type,
            reason = "Hash and equality use immutable Arc identity; budget atomics are not key state"
        )]
        let mut uses = std::mem::take(&mut self.clips.segment_uses);
        uses.clear();
        let compile_res = (|| -> crate::error::Result<()> {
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
                let footprint = MaskFootprint::from_run(
                    segment,
                    &run.kind,
                    attachment_size,
                    self.attachment_origin,
                );
                let used = uses
                    .entry((run.clip.clone(), scissor_covers_clip(&run.kind)))
                    .or_default();
                used.footprint = MaskFootprint::union(used.footprint, footprint);
            }
            for run in runs {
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
                        attachment_size,
                        device,
                        pipelines,
                        resources,
                        encoder,
                    )?;
                    used.binding = Some(binding.clone());
                    binding
                };
                out.push(binding);
            }
            Ok(())
        })();
        uses.clear();
        self.clips.segment_uses = uses;
        compile_res
    }

    /// The rects `segment.runs[runs]` bounds its four samples to, or `None`
    /// when the pass opens at four samples over `whole` (ADR-0482).
    #[expect(
        clippy::too_many_arguments,
        reason = "device and pipelines are independent borrows of the frame's GPU state"
    )]
    fn bounded_edges(
        &self,
        inputs: &PreparedSegment<'_>,
        runs: Range<usize>,
        whole: Option<DamageRect>,
        viewport_size: (u32, u32),
        load: wgpu::LoadOp<wgpu::Color>,
        target: crate::device::RenderTarget<'_>,
        device: &wgpu::Device,
        pipelines: &PipelineSet,
    ) -> Option<EdgeRects> {
        if self.edges.shape == EdgeShape::Whole || self.uniform_size != viewport_size {
            return None;
        }
        // Checked before any pass opens: a target no rect can be copied from
        // or into draws whole, and counts its downgrade there.
        let copies = if matches!(load, wgpu::LoadOp::Load) {
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST
        } else {
            wgpu::TextureUsages::COPY_DST
        };
        if !target.texture?.usage().contains(copies)
            || !serves_four_samples(pipelines.surface_format(), device.features())
        {
            return None;
        }
        let whole = match whole {
            Some(rect) => rect,
            None => DamageRect::try_enclosing(
                flui_foundation::geometry::Rect::from_ltrb(
                    0.0,
                    0.0,
                    f64::from(viewport_size.0),
                    f64::from(viewport_size.1),
                ),
                viewport_size,
            )
            .ok()??,
        };
        EdgeRects::plan(
            self.edges,
            inputs.segment,
            runs,
            inputs.path_cache,
            viewport_size,
            whole,
            self.attachment_origin,
        )
    }

    /// Replays `inputs.segment.runs[runs]` at one sample over the target, then
    /// at four over each of `rects` (ADR-0482). `clear` is the colour a partial
    /// frame's rect still waits for; `bindings` are the segment's clip
    /// bindings at this target's origin.
    ///
    /// Every rect's seed is copied before the one-sample pass, so a rect
    /// blends its runs once, over what the target held before them.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's GPU state"
    )]
    fn replay_bounded_pass(
        &mut self,
        inputs: &PreparedSegment<'_>,
        runs: Range<usize>,
        rects: &EdgeRects,
        stroke_depth: StrokeDepth,
        load: wgpu::LoadOp<wgpu::Color>,
        partial_clear: Option<(DamageRect, crate::device::clear::ClearColor)>,
        bindings: Option<&[wgpu::BindGroup]>,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: crate::device::RenderTarget<'_>,
    ) -> crate::error::Result<()> {
        const LABEL: &str = "Ordered Geometry Runs";
        let mut prepared = SmallVec::<[PartialFourSample; EdgeRects::MAX]>::new();
        let mut refused = false;
        for &rect in rects.rects() {
            let gpu = PassGpu {
                device,
                pipelines,
                resources,
            };
            match target.prepare_partial_four_sample(encoder, gpu, LABEL, rect, stroke_depth, load)
            {
                Ok(Some(rect_pass)) => prepared.push(rect_pass),
                Ok(None) => refused = true,
                // The attachment fit and its scratch did not: the one-sample
                // pass draws this rect's edges too.
                Err(crate::error::Error::PreparedResourceLimit { .. }) => {
                    encoder.count_sample_downgrade();
                    refused = true;
                }
                Err(err) => {
                    for rect_pass in prepared {
                        rect_pass.abort(resources);
                    }
                    return Err(err);
                }
            }
        }
        if let Some((rect, clear)) = partial_clear {
            self.draw_background_clear_for_rect(
                device,
                pipelines,
                resources,
                viewport_size,
                encoder,
                target,
                rect,
                clear,
            );
        }
        let base_load = if partial_clear.is_some() {
            wgpu::LoadOp::Load
        } else {
            load
        };
        // The one-sample pass leaves the edges to the rects, unless the
        // ledger refused one: that rect's edges draw here, aliased.
        let draws_outside_rects = refused
            || inputs.segment.runs[runs.clone()]
                .iter()
                .any(|run| !matches!(run.kind, DrawRun::Tess(_) | DrawRun::ResidentMesh(_)));
        if draws_outside_rects || !matches!(base_load, wgpu::LoadOp::Load) {
            let base = PreparedSegment {
                tess: inputs.tess.filter(|_| refused),
                resident_meshes: inputs.resident_meshes.filter(|_| refused),
                gradient_mesh: inputs.gradient_mesh.filter(|_| refused),
                ..*inputs
            };
            let base_depth = if refused {
                stroke_depth
            } else {
                StrokeDepth::Absent
            };
            let mut pass = target.begin_single_sample_pass_with_depth(
                encoder, resources, LABEL, base_load, base_depth,
            );
            if pass.stroke_depth() == StrokeDepth::Present {
                ensure_pass_runs(
                    device,
                    inputs.segment,
                    runs.clone(),
                    pipelines,
                    pass.samples(),
                    pass.stroke_depth(),
                );
            }
            let (width, height) = viewport_size;
            pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
            pass.set_bind_group(0, &self.viewport_bind_group, &[]);
            let mut cursor = runs.start;
            self.replay_ordered_pass_runs(
                &base,
                &mut cursor,
                0,
                runs.end,
                bindings,
                viewport_size,
                device,
                pipelines,
                &mut pass,
            );
        }
        let mut rect_passes = prepared.into_iter();
        while let Some(rect_pass) = rect_passes.next() {
            if let Err(err) = self.replay_rect_pass(
                inputs,
                runs.clone(),
                rect_pass,
                device,
                pipelines,
                resources,
                encoder,
                target,
            ) {
                for rect_pass in rect_passes {
                    rect_pass.abort(resources);
                }
                return Err(err);
            }
        }
        Ok(())
    }

    /// Replays `inputs.segment.runs[runs]` in `rect_pass`, whose texel (0, 0)
    /// is its rect's corner in the target, and copies the rect back into the
    /// target (ADR-0454 §3).
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's GPU state"
    )]
    fn replay_rect_pass(
        &mut self,
        inputs: &PreparedSegment<'_>,
        runs: Range<usize>,
        rect_pass: PartialFourSample,
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: crate::device::RenderTarget<'_>,
    ) -> crate::error::Result<()> {
        let size = rect_pass.att_size();
        let origin = rect_pass.origin_in(self.attachment_origin);
        let target_origin = std::mem::replace(&mut self.attachment_origin, origin);
        let target_size = std::mem::replace(&mut self.uniform_size, size);
        let mut bindings = std::mem::take(&mut self.clips.rect_bindings);
        let unclipped = self.prepare_rect_bindings(
            inputs.segment,
            runs.clone(),
            size,
            device,
            pipelines,
            resources,
            encoder,
            &mut bindings,
        );
        let result = match unclipped {
            Ok(unclipped) => {
                {
                    let mut pass = rect_pass.open_pass(encoder, "Ordered Geometry Runs");
                    ensure_pass_runs(
                        device,
                        inputs.segment,
                        runs.clone(),
                        pipelines,
                        pass.samples(),
                        pass.stroke_depth(),
                    );
                    pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
                    pass.set_bind_group(0, bindings.first().unwrap_or(&unclipped), &[]);
                    let mut cursor = runs.start;
                    self.replay_ordered_pass_runs(
                        inputs,
                        &mut cursor,
                        runs.start,
                        runs.end,
                        (!bindings.is_empty()).then_some(bindings.as_slice()),
                        size,
                        device,
                        pipelines,
                        &mut pass,
                    );
                }
                rect_pass.finish(
                    target
                        .texture
                        .expect("BUG: a rect-sized four-sample pass was prepared from a texture"),
                    encoder,
                    resources,
                );
                Ok(())
            }
            Err(err) => {
                rect_pass.abort(resources);
                Err(err)
            }
        };
        bindings.clear();
        self.clips.rect_bindings = bindings;
        self.attachment_origin = target_origin;
        self.uniform_size = target_size;
        result
    }

    /// The unclipped binding of a pass over `size` texels at the current
    /// `self.attachment_origin` and `self.uniform_size`, and in `out` one
    /// binding a run of `runs` when any of them is clipped.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's GPU state"
    )]
    fn prepare_rect_bindings(
        &mut self,
        segment: &DrawSegment,
        runs: Range<usize>,
        size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        out: &mut Vec<wgpu::BindGroup>,
    ) -> crate::error::Result<wgpu::BindGroup> {
        out.clear();
        let unclipped = self.prepare_unclipped_binding(device, pipelines, resources)?;
        if segment.runs[runs.clone()]
            .iter()
            .any(|run| !run.clip.is_empty())
        {
            self.compile_run_bindings(
                segment, runs, size, device, pipelines, resources, encoder, out,
            )?;
        }
        Ok(unclipped)
    }

    /// Replays `segment.runs[*cursor..pass_end]` inside an already-opened
    /// render pass sized to `viewport_size`.
    #[expect(
        clippy::too_many_arguments,
        reason = "shares prepared segment arenas and pass state with `flush_segment`"
    )]
    fn replay_ordered_pass_runs(
        &self,
        inputs: &PreparedSegment<'_>,
        cursor: &mut usize,
        bindings_base: usize,
        pass_end: usize,
        bindings: Option<&[wgpu::BindGroup]>,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        pass: &mut crate::device::encoder::CountedPass<'_>,
    ) {
        let PreparedSegment {
            segment,
            tess,
            resident_meshes,
            path_cache,
            cached_images,
            external_images_buffer,
            buffers,
            gradient_mesh,
            stop_binding,
            effective_clip_table,
        } = *inputs;
        let mut state = QuadReplayState::default();
        let mut last_clip_cursor = *cursor;
        let mut stroke_step = 0_u16;
        while *cursor < pass_end {
            let run = &segment.runs[*cursor].kind;
            if let Some(bindings) = bindings
                && *cursor != last_clip_cursor
                && (segment.runs[*cursor].clip != segment.runs[last_clip_cursor].clip
                    || scissor_covers_clip(&segment.runs[*cursor].kind)
                        != scissor_covers_clip(&segment.runs[last_clip_cursor].kind))
            {
                pass.set_bind_group(0, &bindings[*cursor - bindings_base], &[]);
                last_clip_cursor = *cursor;
            }
            if let DrawRun::Tess(range) = run {
                if let Some(tess) = tess {
                    self.replay_tessellated_geometry(
                        segment,
                        range.clone(),
                        tess,
                        viewport_size,
                        device,
                        pipelines,
                        pass,
                        &mut stroke_step,
                    );
                    // Tessellation changes indices, vertex inputs, clip uniforms,
                    // pipeline and scissor. The next quad must restore them all.
                    state = QuadReplayState::default();
                }
                *cursor += 1;
                continue;
            }
            if let DrawRun::ResidentMesh(range) = run {
                if let Some(resident) = resident_meshes {
                    self.replay_resident_meshes(
                        segment,
                        range.clone(),
                        resident,
                        path_cache,
                        viewport_size,
                        device,
                        pipelines,
                        pass,
                        &mut stroke_step,
                    );
                    state = QuadReplayState::default();
                }
                *cursor += 1;
                continue;
            }
            if let DrawRun::CachedImage(range) = run {
                if let Some(prepared_images) = cached_images {
                    if state.vertex_slot.is_none() || state.mesh_bound {
                        pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
                        pass.set_index_buffer(
                            self.unit_quad_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint16,
                        );
                        state.mesh_bound = false;
                    }
                    if state.vertex_slot != Some(10) {
                        pass.set_vertex_buffer(1, prepared_images.instance_buffer.slice(..));
                        state.vertex_slot = Some(10);
                    }
                    if state.clip_table_family != Some(4) {
                        effective_clip_table.bind(2, pass);
                        state.clip_table_family = Some(4);
                    }
                    self.replay_cached_images_in_pass(
                        segment,
                        range.clone(),
                        viewport_size,
                        pipelines,
                        pass,
                    );
                    state.instanced_pipeline = None;
                    state.gradient_pipeline = None;
                    state.secondary = None;
                    state.scissor = None;
                }
                *cursor += 1;
                continue;
            }
            if let DrawRun::ExternalImage(range) = run {
                if let Some(ext_buffer) = external_images_buffer {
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
                        effective_clip_table.bind(2, pass);
                        state.clip_table_family = Some(4);
                    }
                    self.replay_external_images_in_pass(
                        segment,
                        range.clone(),
                        viewport_size,
                        pipelines,
                        pass,
                    );
                    state.instanced_pipeline = None;
                    state.gradient_pipeline = None;
                    state.secondary = None;
                    state.scissor = None;
                }
                *cursor += 1;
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
                        gradient_mesh,
                        stop_binding,
                        effective_clip_table,
                        viewport_size,
                        pipelines,
                        pass,
                        &mut state,
                        &mut stroke_step,
                    );
                } else {
                    self.replay_instanced_run(
                        segment,
                        run,
                        segment.runs[*cursor].clip.is_empty()
                            && segment.clip_table.is_unclipped_only(),
                        effective_clip_table,
                        viewport_size,
                        pipelines,
                        pass,
                        &mut state,
                    );
                }
            }
            *cursor += 1;
        }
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
        clip_table_binding: &DynamicUniformBinding,
        viewport_size: (u32, u32),
        pipelines: &PipelineSet,
        pass: &mut crate::device::encoder::CountedPass<'_>,
        state: &mut QuadReplayState,
    ) {
        let runs = pipelines.runs(pass.samples(), pass.stroke_depth());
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
                clip_table_binding.bind(2, pass);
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
        clip_table_binding: &DynamicUniformBinding,
        viewport_size: (u32, u32),
        pipelines: &PipelineSet,
        pass: &mut crate::device::encoder::CountedPass<'_>,
        state: &mut QuadReplayState,
        stroke_step: &mut u16,
    ) {
        let origin = self.attachment_origin;
        let (range, runs) = match draw {
            DrawRun::LinearGradient(range) => (range, &segment.linear_gradient_runs),
            DrawRun::RadialGradient(range) => (range, &segment.radial_gradient_runs),
            DrawRun::SweepGradient(range) => (range, &segment.sweep_gradient_runs),
            _ => return,
        };
        let (w, h) = viewport_size;
        let pass_depth = pass.stroke_depth();
        let mut custom_depth_vp = false;
        for (piece, run) in spans_within(runs, range.clone()) {
            // A bounded pass lends its one-sample pass no mesh: the rects
            // draw it (ADR-0482).
            if run.mesh.is_some() && mesh.is_none() {
                continue;
            }
            let depth = PassDepth::for_draw(pass_depth, run.single_coverage);
            if state.gradient_pipeline != Some((kind, run.blend, depth)) {
                pass.set_pipeline(
                    pipelines
                        .gradients
                        .get(kind, run.blend, pass.samples(), depth),
                );
                state.gradient_pipeline = Some((kind, run.blend, depth));
                state.instanced_pipeline = None;
            }
            if state.clip_table_family != Some(3) {
                clip_table_binding.bind(2, pass);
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
                    mesh.expect("BUG: a mesh run with no mesh is skipped above")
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
                if depth == PassDepth::SingleCoverage {
                    *stroke_step = stroke_step
                        .checked_add(1)
                        .expect("BUG: pass_end caps single-coverage steps at u16::MAX");
                    let z = SingleCoverage::depth_for_step(*stroke_step);
                    pass.set_viewport(0.0, 0.0, w as f32, h as f32, z, z);
                    custom_depth_vp = true;
                } else if custom_depth_vp {
                    pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
                    custom_depth_vp = false;
                }
                pass.draw_indexed(indices, 0, piece.start as u32..piece.end as u32);
            }
        }
        if custom_depth_vp {
            pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        }
    }
}
