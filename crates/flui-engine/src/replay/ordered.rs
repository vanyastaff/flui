//! Ordered replay of one sealed segment: `flush_segment` walks the segment's
//! typed runs in recorded order and replays each over the immutable arena
//! slices, keeping contiguous geometry runs in one render pass and starting a
//! fresh pass state (`QuadReplayState`) at every barrier.

use super::{
    Arc, DrawRun, DrawSegment, GpuResources, GradientKind, GradientMesh, PipelineSet, ScissorRect,
    clamp_scissor_to_attachment,
};
use crate::{record::command_ir::spans_within, replay::clip::MaskFootprint};

// Render-pass state is local: barriers start a fresh cache. Pipeline families
// share group zero, while glyph and gradient group one have distinct layouts.
#[derive(Default)]
struct QuadReplayState {
    scissor: Option<(u32, u32, u32, u32)>,
    secondary: Option<u8>,
    gradient_pipeline: Option<(GradientKind, flui_painting::paint::BlendMode)>,
    vertex_slot: Option<usize>,
    /// Slot 0 and the index buffer hold a gradient mesh, not the unit quad.
    mesh_bound: bool,
}

impl QuadReplayState {
    fn scissor(
        &mut self,
        pass: &mut crate::frame::encoder::CountedPass<'_>,
        rect: ScissorRect,
        w: u32,
        h: u32,
        origin: (i64, i64),
    ) -> bool {
        let rect = match rect {
            Some((x, y, rw, rh)) => clamp_scissor_to_attachment(x, y, rw, rh, w, h, origin),
            None => Some((0, 0, w, h)),
        };
        let Some(rect) = rect else {
            return false;
        };
        if self.scissor != Some(rect) {
            pass.set_scissor_rect(rect.0, rect.1, rect.2, rect.3);
            self.scissor = Some(rect);
        }
        true
    }
}

/// One distinct clip of a segment: the attachment pixels its draws can write,
/// then the binding prepared over them.
#[derive(Default)]
struct ClipUse {
    footprint: Option<MaskFootprint>,
    binding: Option<wgpu::BindGroup>,
}

/// Whether `run` enforces every captured clip through its scissor regions.
/// Only these instanced families do; composites and other routes keep their
/// mask.
fn scissor_covers_clip(run: &DrawRun) -> bool {
    matches!(
        run,
        DrawRun::Rect(_)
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
        target: crate::frame::render_target::RenderTarget<'_>,
        mut initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::EngineResult<()> {
        segment.recording_result()?;
        let view = target.view;
        {
            for run in &segment.runs {
                let check = |mode| -> crate::error::EngineResult<()> {
                    if super::coverage::needs_portable(device, mode) {
                        let texture = target
                            .texture
                            .ok_or(crate::error::EngineError::UnsupportedCoverageBlend { mode })?;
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
                                    crate::error::EngineError::UnsupportedCoverageBlend {
                                        mode: *mode,
                                    },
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
                        for batch in segment.linear_gradient_runs.iter().filter(|batch| {
                            (batch.start as usize) < range.end
                                && (batch.start + batch.count) as usize > range.start
                        }) {
                            check(batch.blend)?;
                        }
                    }
                    DrawRun::RadialGradient(range) => {
                        for batch in segment.radial_gradient_runs.iter().filter(|batch| {
                            (batch.start as usize) < range.end
                                && (batch.start + batch.count) as usize > range.start
                        }) {
                            check(batch.blend)?;
                        }
                    }
                    DrawRun::SweepGradient(range) => {
                        for batch in segment.sweep_gradient_runs.iter().filter(|batch| {
                            (batch.start as usize) < range.end
                                && (batch.start + batch.count) as usize > range.start
                        }) {
                            check(batch.blend)?;
                        }
                    }
                    _ => {}
                }
            }
        }
        self.prepare_viewport_binding(device, pipelines, resources)?;
        let stops = bytemuck::cast_slice(&segment.current_gradient_stops);
        let stop_binding = if stops.is_empty() {
            None
        } else {
            let max_rows = device.limits().max_texture_dimension_2d;
            let Some(rows) = crate::pipelines::set::gradient_stop_rows(stops.len(), max_rows)
            else {
                return Err(crate::error::EngineError::PreparedResourceLimit {
                    resource: "gradient stop bytes",
                    requested: stops.len(),
                    limit: max_rows as usize * crate::pipelines::set::GRADIENT_STOP_ROW_BYTES,
                });
            };
            resources.reserve_prepared(crate::device::domain::PreparedCost {
                gpu_bytes: rows as usize * crate::pipelines::set::GRADIENT_STOP_ROW_BYTES,
                cpu_bytes: stops.len(),
                objects: 2,
            })?;
            Some(pipelines.prepare_gradient_bind_group(device, queue, stops))
        };
        // Upload each typed arena once. Runs address the complete arena, so
        // alternating pipeline families neither copy nor re-upload instances.
        let arenas: [&[u8]; 8] = [
            bytemuck::cast_slice(&segment.rect_batch.instances),
            bytemuck::cast_slice(&segment.circle_batch.instances),
            bytemuck::cast_slice(&segment.arc_batch.instances),
            bytemuck::cast_slice(&segment.shadow_batch.instances),
            bytemuck::cast_slice(&segment.linear_gradient_batch.instances),
            bytemuck::cast_slice(&segment.radial_gradient_batch.instances),
            bytemuck::cast_slice(&segment.sweep_gradient_batch.instances),
            bytemuck::cast_slice(&segment.glyph_batch.instances),
        ];
        let buffers = arenas.map(|bytes| {
            (!bytes.is_empty()).then(|| {
                resources
                    .buffer_pool_mut()
                    .get_vertex_buffer(device, queue, "Ordered Typed Arena", bytes)
                    .clone()
            })
        });
        for (kind, runs) in [
            (GradientKind::Linear, &segment.linear_gradient_runs),
            (GradientKind::Radial, &segment.radial_gradient_runs),
            (GradientKind::Sweep, &segment.sweep_gradient_runs),
        ] {
            for run in runs {
                if !super::coverage::needs_portable(device, run.blend) {
                    pipelines.gradients.ensure(device, kind, run.blend);
                }
            }
        }
        let tess =
            Self::prepare_tessellated_geometry(segment, device, queue, pipelines, resources)?;
        let gradient_mesh = GradientMesh::prepare(segment, device, queue, resources);
        // Resolve each distinct snapshot once for this attachment before opening a content pass.
        // Bound hash-table capacity rounding and load-factor slack, including
        // control bytes and bucket alignment, before either collection grows.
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
            .ok_or(crate::error::EngineError::PreparedResourceLimit {
                resource: "clip binding metadata bytes",
                requested: usize::MAX,
                limit: usize::MAX - 1,
            })?;
        resources.reserve_prepared(crate::device::domain::PreparedCost {
            gpu_bytes: 0,
            cpu_bytes: metadata_bytes,
            objects: 0,
        })?;
        let mut bindings = Vec::new();
        #[expect(
            clippy::mutable_key_type,
            reason = "Hash and equality use immutable Arc identity; budget atomics are not key state"
        )]
        let mut uses =
            rustc_hash::FxHashMap::<(crate::record::clip_chain::ClipChain, bool), ClipUse>::default(
            );
        bindings
            .try_reserve_exact(segment.runs.len())
            .map_err(
                |source| crate::error::EngineError::PreparedResourceAllocation {
                    resource: "clip run bindings",
                    source,
                },
            )?;
        uses.try_reserve(segment.runs.len()).map_err(|source| {
            crate::error::EngineError::PreparedResourceAllocation {
                resource: "clip snapshot bindings",
                source,
            }
        })?;
        // A mask is read only by fragments that pass their draw's scissor, so
        // each distinct clip is resolved over the pixels its draws can write in
        // this attachment, never over pixels no draw reaches (a partial frame's
        // damage, a clip's enclosing rectangle).
        for run in &segment.runs {
            let footprint =
                MaskFootprint::of_run(segment, &run.kind, viewport_size, self.attachment_origin);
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
            bindings.push(binding);
        }
        // A destination-reading route must see initialized pixels before it
        // copies its backdrop. Ordinary geometry can own the clear in its
        // first content pass, including the complete pooled attachment.
        let first_owns_load = segment.runs.first().is_some_and(|run| {
            !super::coverage::run_needs_portable(device, segment, run)
                && match run.kind {
                    DrawRun::Tess(_) => tess.is_some(),
                    DrawRun::CachedImage(_) | DrawRun::ExternalImage(_) => false,
                    _ => true,
                }
        });
        if !first_owns_load && matches!(initial_load, wgpu::LoadOp::Clear(_)) {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Ordered destination initialization"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: initial_load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            initial_load = wgpu::LoadOp::Load;
        }
        let mut cursor = 0;
        while cursor < segment.runs.len() {
            self.viewport_bind_group = bindings[cursor].clone();
            let run = &segment.runs[cursor].kind;
            if super::coverage::run_needs_portable(device, segment, &segment.runs[cursor]) {
                self.flush_coverage_run(
                    segment,
                    run,
                    tess.as_ref(),
                    &buffers,
                    gradient_mesh.as_ref(),
                    stop_binding.as_ref(),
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
                DrawRun::CachedImage(range) => self.flush_segment_cached_images(
                    segment,
                    range.clone(),
                    viewport_size,
                    device,
                    queue,
                    pipelines,
                    resources,
                    encoder,
                    view,
                )?,
                DrawRun::ExternalImage(range) => self.flush_segment_external_images(
                    segment,
                    range.clone(),
                    viewport_size,
                    device,
                    queue,
                    pipelines,
                    resources,
                    encoder,
                    view,
                )?,
                _ => {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Ordered Geometry Runs"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: if cursor == 0 {
                                    initial_load
                                } else {
                                    wgpu::LoadOp::Load
                                },
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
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
                    while cursor < segment.runs.len() {
                        if super::coverage::run_needs_portable(
                            device,
                            segment,
                            &segment.runs[cursor],
                        ) {
                            break;
                        }
                        pass.set_bind_group(0, &bindings[cursor], &[]);
                        let run = &segment.runs[cursor].kind;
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
                        let (slot, kind) = match run {
                            DrawRun::Rect(_) => (0, None),
                            DrawRun::Circle(_) => (1, None),
                            DrawRun::Arc(_) => (2, None),
                            DrawRun::Shadow(_) => (3, None),
                            DrawRun::LinearGradient(_) => (4, Some(GradientKind::Linear)),
                            DrawRun::RadialGradient(_) => (5, Some(GradientKind::Radial)),
                            DrawRun::SweepGradient(_) => (6, Some(GradientKind::Sweep)),
                            DrawRun::Glyph(_) => (7, None),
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
                                    viewport_size,
                                    pipelines,
                                    &mut pass,
                                    &mut state,
                                );
                            } else {
                                self.replay_instanced_run(
                                    segment,
                                    run,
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
    }

    fn replay_instanced_run(
        &self,
        segment: &DrawSegment,
        run: &DrawRun,
        viewport_size: (u32, u32),
        pipelines: &PipelineSet,
        pass: &mut crate::frame::encoder::CountedPass<'_>,
        state: &mut QuadReplayState,
    ) {
        let (pipeline, regions, range): (
            &wgpu::RenderPipeline,
            &[crate::record::command_ir::ScissorRegion],
            &std::ops::Range<usize>,
        ) = match run {
            DrawRun::Rect(r) => (&pipelines.instanced_rect, &segment.rect_scissors, r),
            DrawRun::Circle(r) => (&pipelines.instanced_circle, &segment.circle_scissors, r),
            DrawRun::Arc(r) => (&pipelines.instanced_arc, &segment.arc_scissors, r),
            DrawRun::Shadow(r) => (&pipelines.shadow, &segment.shadow_scissors, r),
            DrawRun::Glyph(r) => (&pipelines.instanced_glyph, &segment.glyph_scissors, r),
            _ => return,
        };
        pass.set_pipeline(pipeline);
        state.gradient_pipeline = None;
        if matches!(run, DrawRun::Glyph(_)) {
            let Some(binding) = &self.glyph_bind_group else {
                return;
            };
            if state.secondary != Some(1) {
                pass.set_bind_group(1, binding, &[]);
                state.secondary = Some(1);
            }
        } else {
            // A pipeline without group one is a layout barrier for its reuse.
            state.secondary = None;
        }
        let (w, h) = viewport_size;
        for (piece, region) in spans_within(regions, range.clone()) {
            if state.scissor(pass, region.scissor, w, h, self.attachment_origin) {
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
                pass.set_pipeline(pipelines.gradients.get(kind, run.blend));
                state.gradient_pipeline = Some((kind, run.blend));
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
            if state.scissor(pass, run.scissor, w, h, origin) {
                pass.draw_indexed(indices, 0, piece.start as u32..piece.end as u32);
            }
        }
    }
}
