//! Destination-sensitive primitive replay with independent geometric coverage.
use super::{
    GpuReplay, GradientMesh, PreparedResidentMeshes, PreparedTess, scissor_texels,
    set_clamped_scissor,
};
use crate::{
    device::{
        RenderTarget,
        samples::{PassDepth, Samples, SingleCoverage, StrokeDepth},
    },
    error::Result,
    pipelines::effects::GradientKind,
    pipelines::variants::needs_portable,
    pixel_space::{AttachmentOrigin, TexelRect},
    record::command_ir::{DrawRun, DrawSegment, RecordedRun, ScissorRect},
    replay::portable_coverage::PreparedCoverage,
    replay::{
        pipeline_set::PipelineSet,
        sample_pass::{PassGpu, RenderTargetPass as _, TessellatedEdges},
    },
    resources::GpuResources,
};
use flui_painting::paint::BlendMode;
use std::sync::Arc;

// Decoded image pipelines have one color output. Even on dual-source devices,
// destination-sensitive image coverage uses the shared portable compositor.
pub(super) fn image_needs_portable(mode: BlendMode) -> bool {
    crate::pipelines::variants::coverage_must_not_fold(mode)
}

pub(super) fn run_needs_portable(
    device: &wgpu::Device,
    segment: &DrawSegment,
    run: &RecordedRun,
) -> bool {
    match &run.kind {
        DrawRun::CachedImage(range) => {
            run.clip.has_antialias()
                && segment.cached_images[range.clone()]
                    .iter()
                    .any(|draw| image_needs_portable(draw.mode))
        }
        DrawRun::Tess(range) => {
            run.clip.has_antialias()
                && segment.tess_batches[range.clone()]
                    .iter()
                    .any(|batch| needs_portable(device, batch.pipeline_key.blend_mode()))
        }
        DrawRun::ResidentMesh(range) => {
            run.clip.has_antialias()
                && segment.resident_mesh_batches[range.clone()]
                    .iter()
                    .any(|batch| needs_portable(device, batch.pipeline_key.blend_mode()))
        }
        DrawRun::LinearGradient(range) => {
            gradient_needs_portable(device, range, &segment.linear_gradient_runs)
        }
        DrawRun::RadialGradient(range) => {
            gradient_needs_portable(device, range, &segment.radial_gradient_runs)
        }
        DrawRun::SweepGradient(range) => {
            gradient_needs_portable(device, range, &segment.sweep_gradient_runs)
        }
        _ => false,
    }
}

fn gradient_needs_portable(
    device: &wgpu::Device,
    range: &std::ops::Range<usize>,
    runs: &[crate::record::command_ir::GradientRun],
) -> bool {
    // All gradient shaders apply SDF edge AA, including zero-radius rectangles.
    // Neither corner radii nor the clip chain can rule out partial coverage;
    // Paint::anti_alias is not carried by gradient instances.
    crate::record::command_ir::spans_within(runs, range.clone())
        .any(|(_, run)| needs_portable(device, run.blend))
}

// Bounds come from the geometry sent to the vertex stage, scaled by the same
// requested viewport. Scissor is a conservative intersection, never coverage.
struct CoverageCrop {
    region: TexelRect,
    scissor: TexelRect,
}

fn crop(
    points: impl Iterator<Item = [f32; 2]>,
    uniform: (u32, u32),
    viewport: (u32, u32),
    scissor: ScissorRect,
    origin: AttachmentOrigin,
) -> Option<CoverageCrop> {
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for point in points {
        let x =
            (f64::from(point[0]) - origin.x as f64) * f64::from(viewport.0) / f64::from(uniform.0);
        let y =
            (f64::from(point[1]) - origin.y as f64) * f64::from(viewport.1) / f64::from(uniform.1);
        bounds[0] = bounds[0].min(x);
        bounds[1] = bounds[1].min(y);
        bounds[2] = bounds[2].max(x);
        bounds[3] = bounds[3].max(y);
    }
    let cut = scissor_texels(scissor, viewport, origin)?;
    let left = (bounds[0].floor() - 1.0).max(f64::from(cut.x()));
    let top = (bounds[1].floor() - 1.0).max(f64::from(cut.y()));
    let right = (bounds[2].ceil() + 1.0).min(f64::from(cut.right()));
    let bottom = (bounds[3].ceil() + 1.0).min(f64::from(cut.bottom()));
    if right <= left || bottom <= top {
        return None;
    }
    let scissor = TexelRect::try_new(
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom - top) as u32,
    )?;
    // Preserve the attachment's 2x2 derivative quads at rounded SDF edges.
    // Alignment may extend before the original scissor, which stays separate.
    let x = scissor.x() & !1;
    let y = scissor.y() & !1;
    Some(CoverageCrop {
        region: TexelRect::try_new(x, y, right as u32 - x, bottom as u32 - y)?,
        scissor,
    })
}

fn mapping_binding(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    region: TexelRect,
    viewport: (u32, u32),
    resources: &mut GpuResources,
) -> wgpu::BindGroup {
    let data = [
        region.x() as f32,
        region.y() as f32,
        region.width() as f32,
        region.height() as f32,
        viewport.0 as f32,
        viewport.1 as f32,
        0.0,
        0.0,
    ];
    let slice = resources
        .uniform_pool_mut()
        .alloc(bytemuck::cast_slice(&data));
    resources.count_bind_group_creation();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Primitive crop mapping"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: slice.as_binding_resource(),
        }],
    })
}

fn image_isolation_binding(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    clip_table: &crate::record::clip_table::ClipTable,
    region: TexelRect,
    viewport: (u32, u32),
    resources: &mut GpuResources,
) -> wgpu::BindGroup {
    let data = [
        region.x() as f32,
        region.y() as f32,
        region.width() as f32,
        region.height() as f32,
        viewport.0 as f32,
        viewport.1 as f32,
        0.0,
        0.0,
    ];
    let none_entry = crate::record::clip_table::GpuClipEntry::NONE;
    let clip_bytes = if clip_table.is_unclipped_only() {
        bytemuck::bytes_of(&none_entry)
    } else {
        clip_table.as_bytes()
    };
    let clip_slice = resources.uniform_pool_mut().alloc_padded(
        clip_bytes,
        crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
    );
    let mapping_slice = resources
        .uniform_pool_mut()
        .alloc_padded(bytemuck::cast_slice(&data), 32);
    resources.count_bind_group_creation();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Image isolation clip and crop mapping"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: clip_slice.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: mapping_slice.as_binding_resource(),
            },
        ],
    })
}

fn isolation_pass<'a>(
    encoder: &'a mut crate::device::encoder::FrameEncoder,
    resources: &mut GpuResources,
    scratch: &'a PreparedCoverage,
    crop: &CoverageCrop,
    single_coverage: SingleCoverage,
) -> crate::device::encoder::CountedPass<'a> {
    let depth_view = if single_coverage == SingleCoverage::Required {
        match resources.take_sample_attachment(
            crop.region.width(),
            crop.region.height(),
            wgpu::TextureFormat::Depth16Unorm,
            Samples::One,
        ) {
            Ok(view) => Some(view),
            Err(refused) => {
                tracing::debug!(
                    requested = refused.requested,
                    limit = refused.limit,
                    "the memory ledger's hard limit refused an isolation stroke depth attachment"
                );
                None
            }
        }
    } else {
        None
    };
    let color_attachments = [
        Some(wgpu::RenderPassColorAttachment {
            view: scratch.source_view(),
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        }),
        Some(wgpu::RenderPassColorAttachment {
            view: scratch.coverage_view(),
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        }),
    ];
    let mut pass = if let Some(ref view) = depth_view {
        encoder.begin_stroke_depth_pass(&wgpu::RenderPassDescriptor {
            label: Some("Isolate paint and geometric coverage"),
            color_attachments: &color_attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    } else {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Isolate paint and geometric coverage"),
            color_attachments: &color_attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    };
    if pass.stroke_depth() == StrokeDepth::Present {
        let z = SingleCoverage::depth_for_step(1);
        pass.set_viewport(
            0.0,
            0.0,
            crop.region.width() as f32,
            crop.region.height() as f32,
            z,
            z,
        );
    }
    pass.set_scissor(crop.scissor.addressed_from(crop.region));
    pass
}

impl GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "Shares frame-owned buffers and mutable GPU resources with the ordered replay visitor"
    )]
    pub(super) fn flush_coverage_run(
        &mut self,
        segment: &DrawSegment,
        run: &DrawRun,
        clip: Option<&crate::record::clip_chain::ClipChain>,
        tess: Option<&PreparedTess>,
        resident_meshes: Option<&PreparedResidentMeshes>,
        path_cache: Option<&crate::record::path_cache::PathCache>,
        buffers: &[Option<wgpu::Buffer>; 9],
        gradient_mesh: Option<&GradientMesh>,
        stops: Option<&wgpu::BindGroup>,
        clip_table_binding: &crate::resources::uniform_pool::DynamicUniformBinding,
        viewport: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: RenderTarget<'_>,
        partial_rect: Option<flui_layer::DamageRect>,
    ) -> Result<()> {
        if let DrawRun::CachedImage(range) = run {
            for draw in &segment.cached_images[range.clone()] {
                let crate::record::command_ir::CachedImageDraw {
                    key,
                    generation,
                    instance,
                    scissor,
                    mode,
                    filter,
                } = draw;
                let Some(crop) = crop(
                    instance.corners().into_iter(),
                    self.uniform_size,
                    viewport,
                    *scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                // The draw's own tile: a tiled image's entry holds one view per
                // tile, and its `view` is the first tile's.
                let Some((texture, range)) = resources
                    .texture_cache_mut()
                    .get_at(key, *generation)
                    .and_then(|cached| {
                        let view = cached.tile_view(key.tile())?.clone();
                        Some((view, cached.range.clone()))
                    })
                else {
                    continue;
                };
                let scratch =
                    PreparedCoverage::prepare(device, resources, target, crop.region, encoder)?;
                let bytes = bytemuck::bytes_of(instance);
                if let Err(err) =
                    resources.reserve_prepared(crate::device::domain::PreparedCost::objects(2))
                {
                    scratch.release(resources.layer_texture_pool_mut());
                    return Err(err);
                }
                let buffer = resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(
                        device,
                        encoder.untallied(),
                        "Isolated image quad",
                        bytes,
                    )
                    .clone();
                resources.count_bind_group_creation();
                let texture_binding = crate::pipelines::textures::texture_bind_group(
                    device,
                    &pipelines.texture_bind_group_layout,
                    "Isolated image source",
                    (self.image_sampler.bind(), &texture),
                    range
                        .as_ref()
                        .unwrap_or_else(|| resources.texture_cache().sdr_range()),
                );
                let filter_binding = match filter
                    .map(|filter| {
                        filter.prepare_bind_group(device, &pipelines.image_filter_layout, resources)
                    })
                    .transpose()
                {
                    Ok(binding) => binding,
                    Err(err) => {
                        scratch.release(resources.layer_texture_pool_mut());
                        return Err(err);
                    }
                };
                let (mapping_layout, pipeline) =
                    pipelines.image_isolation(device, filter_binding.is_some());
                let mapping = image_isolation_binding(
                    device,
                    mapping_layout,
                    &segment.clip_table,
                    crop.region,
                    viewport,
                    resources,
                );
                {
                    let mut pass = isolation_pass(
                        encoder,
                        resources,
                        &scratch,
                        &crop,
                        SingleCoverage::NotNeeded,
                    );
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    pass.set_bind_group(1, &texture_binding, &[]);
                    pass.set_bind_group(2, &mapping, &[]);
                    if let Some(binding) = &filter_binding {
                        pass.set_bind_group(3, binding, &[]);
                    }
                    pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
                    pass.set_vertex_buffer(1, buffer.slice(..));
                    pass.set_index_buffer(
                        self.unit_quad_index_buffer.slice(..),
                        wgpu::IndexFormat::Uint16,
                    );
                    pass.draw_indexed(0..6, 0, 0..1);
                }
                scratch.composite(
                    pipelines.portable_coverage(device),
                    device,
                    resources,
                    encoder,
                    target,
                    *mode,
                    Some(crop.scissor),
                )?;
            }
            return Ok(());
        }
        if let DrawRun::Tess(range) = run {
            let Some(tess) = tess else {
                return Ok(());
            };
            for index in range.clone() {
                let batch = &segment.tess_batches[index];
                let mode = batch.pipeline_key.blend_mode();
                if !needs_portable(device, mode) {
                    self.flush_tessellated_geometry(
                        segment,
                        index..index + 1,
                        clip,
                        Some(tess),
                        viewport,
                        device,
                        pipelines,
                        resources,
                        encoder,
                        target,
                        wgpu::LoadOp::Load,
                        partial_rect,
                    )?;
                    continue;
                }
                let points = segment.indices
                    [batch.index_start as usize..(batch.index_start + batch.index_count) as usize]
                    .iter()
                    .map(|index| segment.vertices[*index as usize].position);
                let Some(crop) = crop(
                    points,
                    self.uniform_size,
                    viewport,
                    batch.scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                let region = crop.region;
                let scratch =
                    PreparedCoverage::prepare(device, resources, target, region, encoder)?;
                let mapping = mapping_binding(
                    device,
                    pipelines.shape_cache_mut().isolation_bind_group_layout(),
                    region,
                    viewport,
                    resources,
                );
                {
                    let mut pass =
                        isolation_pass(encoder, resources, &scratch, &crop, batch.single_coverage);
                    let stroke_depth = pass.stroke_depth();
                    pipelines.ensure_shape_isolation(device, stroke_depth);
                    pass.set_pipeline(pipelines.shape_cache_mut().isolation(stroke_depth));
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    let clip_slot = tess.batch_clip_slots[index] as usize;
                    tess.clip_bindings[clip_slot].bind(1, &mut pass);
                    pass.set_bind_group(2, &mapping, &[]);
                    pass.set_vertex_buffer(0, tess.vertex_buffer.slice(..));
                    pass.set_index_buffer(tess.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(
                        batch.index_start..batch.index_start + batch.index_count,
                        0,
                        0..1,
                    );
                }
                scratch.composite(
                    pipelines.portable_coverage(device),
                    device,
                    resources,
                    encoder,
                    target,
                    mode,
                    Some(crop.scissor),
                )?;
            }
            return Ok(());
        }
        if let DrawRun::ResidentMesh(range) = run {
            let (Some(resident), Some(path_cache_ref)) = (resident_meshes, path_cache) else {
                return Ok(());
            };
            for index in range.clone() {
                let batch = &segment.resident_mesh_batches[index];
                let mode = batch.pipeline_key.blend_mode();
                if !needs_portable(device, mode) {
                    self.flush_resident_meshes(
                        segment,
                        index..index + 1,
                        clip,
                        Some(resident),
                        path_cache,
                        viewport,
                        device,
                        pipelines,
                        resources,
                        encoder,
                        target,
                        wgpu::LoadOp::Load,
                        partial_rect,
                    )?;
                    continue;
                }
                let Some((positions, _)) = path_cache_ref.cpu_mesh(batch.slot, batch.generation)
                else {
                    continue;
                };
                let inst_start = batch.instance_start as usize;
                let inst_end = inst_start.saturating_add(batch.instance_count as usize);
                let points = segment.resident_mesh_instances[inst_start..inst_end]
                    .iter()
                    .flat_map(|inst| {
                        let [m00, m01, m10, m11, tx, ty] = inst.affine;
                        positions
                            .iter()
                            .map(move |&[x, y]| [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty])
                    });
                let Some(crop) = crop(
                    points,
                    self.uniform_size,
                    viewport,
                    batch.scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                let region = crop.region;
                let scratch =
                    PreparedCoverage::prepare(device, resources, target, region, encoder)?;
                let clip_slot = resident.batch_clip_slots[index] as usize;
                if let Some(mesh) = path_cache_ref.resident_mesh(batch.slot, batch.generation)
                    && let Some(instance_buffer) = resident.instance_buffer.as_ref()
                {
                    let mapping = mapping_binding(
                        device,
                        pipelines
                            .resident_shape_cache_mut()
                            .isolation_bind_group_layout(),
                        region,
                        viewport,
                        resources,
                    );
                    let mut pass =
                        isolation_pass(encoder, resources, &scratch, &crop, batch.single_coverage);
                    let stroke_depth = pass.stroke_depth();
                    pipelines.ensure_resident_shape_isolation(device, stroke_depth);
                    pass.set_pipeline(pipelines.resident_shape_cache_mut().isolation(stroke_depth));
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    resident.clip_bindings[clip_slot].bind(1, &mut pass);
                    pass.set_bind_group(2, &mapping, &[]);
                    pass.set_vertex_buffer(0, mesh.positions.slice(..));
                    pass.set_vertex_buffer(1, instance_buffer.slice(..));
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(
                        0..mesh.index_count,
                        0,
                        batch.instance_start..batch.instance_start + batch.instance_count,
                    );
                } else if let Some(fallback) = resident.fallback.as_ref()
                    && let Some((index_start, index_count)) = fallback.ranges[index]
                {
                    let mapping = mapping_binding(
                        device,
                        pipelines.shape_cache_mut().isolation_bind_group_layout(),
                        region,
                        viewport,
                        resources,
                    );
                    let mut pass =
                        isolation_pass(encoder, resources, &scratch, &crop, batch.single_coverage);
                    let stroke_depth = pass.stroke_depth();
                    pipelines.ensure_shape_isolation(device, stroke_depth);
                    pass.set_pipeline(pipelines.shape_cache_mut().isolation(stroke_depth));
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    resident.clip_bindings[clip_slot].bind(1, &mut pass);
                    pass.set_bind_group(2, &mapping, &[]);
                    pass.set_vertex_buffer(0, fallback.vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        fallback.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pass.draw_indexed(index_start..index_start + index_count, 0, 0..1);
                } else {
                    continue;
                }
                scratch.composite(
                    pipelines.portable_coverage(device),
                    device,
                    resources,
                    encoder,
                    target,
                    mode,
                    Some(crop.scissor),
                )?;
            }
            return Ok(());
        }
        let (kind, range, runs, buffer) = match run {
            DrawRun::LinearGradient(range) => (
                GradientKind::Linear,
                range,
                &segment.linear_gradient_runs,
                &buffers[4],
            ),
            DrawRun::RadialGradient(range) => (
                GradientKind::Radial,
                range,
                &segment.radial_gradient_runs,
                &buffers[5],
            ),
            DrawRun::SweepGradient(range) => (
                GradientKind::Sweep,
                range,
                &segment.sweep_gradient_runs,
                &buffers[6],
            ),
            _ => return Ok(()),
        };
        let (Some(buffer), Some(stops)) = (buffer, stops) else {
            return Ok(());
        };
        for (piece, run) in crate::record::command_ir::spans_within(runs, range.clone()) {
            let (start, end) = (piece.start, piece.end);
            // Isolation is per instance: a shared mode does not make overlapping
            // operations one operator. Native runs retain their instancing.
            if !needs_portable(device, run.blend) {
                let edges = TessellatedEdges::from_present(run.mesh.is_some());
                let stroke_depth =
                    StrokeDepth::from_present(run.single_coverage == SingleCoverage::Required);
                if edges == TessellatedEdges::Present
                    && let Some(rect) = partial_rect
                {
                    if let Some(partial_four) = target.prepare_partial_four_sample(
                        encoder,
                        PassGpu {
                            device,
                            pipelines,
                            resources,
                        },
                        "Native gradient between coverage operations",
                        rect,
                        stroke_depth,
                        wgpu::LoadOp::Load,
                    )? {
                        let pass_vp = partial_four.att_size();
                        let rect_origin = partial_four.origin_in(self.attachment_origin);
                        let prev_origin =
                            std::mem::replace(&mut self.attachment_origin, rect_origin);
                        let prev_uniform_size = std::mem::replace(&mut self.uniform_size, pass_vp);
                        let bg_res = if let Some(clip) = clip {
                            let footprint = crate::replay::clip::MaskFootprint::from_scissor(
                                run.scissor,
                                pass_vp,
                                self.attachment_origin,
                            );
                            // Matches `scissor_covers_clip` in `ordered.rs`:
                            // linear, radial and sweep gradient runs enforce
                            // integral-rect clips through their scissor regions.
                            self.prepare_clip_binding(
                                segment, clip, true, footprint, pass_vp, device, pipelines,
                                resources, encoder,
                            )
                        } else {
                            self.prepare_unclipped_binding(device, pipelines, resources)
                        };
                        let rect_bg = match bg_res {
                            Ok(bg) => bg,
                            Err(err) => {
                                self.attachment_origin = prev_origin;
                                self.uniform_size = prev_uniform_size;
                                partial_four.abort(resources);
                                return Err(err);
                            }
                        };
                        {
                            let mut pass = partial_four
                                .open_pass(encoder, "Native gradient between coverage operations");
                            let samples = pass.samples();
                            let depth =
                                PassDepth::for_draw(pass.stroke_depth(), run.single_coverage);
                            pipelines.ensure_gradient(device, kind, run.blend, samples, depth);
                            pass.set_pipeline(
                                pipelines.gradients.get(kind, run.blend, samples, depth),
                            );
                            pass.set_bind_group(0, &rect_bg, &[]);
                            pass.set_bind_group(1, stops, &[]);
                            clip_table_binding.bind(2, &mut pass);
                            pass.set_vertex_buffer(1, buffer.slice(..));
                            let indices =
                                self.bind_gradient_geometry(&mut pass, run, gradient_mesh);
                            let (min_d, max_d) = if depth == PassDepth::SingleCoverage {
                                let z = SingleCoverage::depth_for_step(1);
                                (z, z)
                            } else {
                                (0.0, 1.0)
                            };
                            pass.set_viewport(
                                0.0,
                                0.0,
                                pass_vp.0 as f32,
                                pass_vp.1 as f32,
                                min_d,
                                max_d,
                            );
                            if set_clamped_scissor(
                                &mut pass,
                                run.scissor,
                                pass_vp,
                                self.attachment_origin,
                            ) {
                                pass.draw_indexed(indices, 0, start as u32..end as u32);
                            }
                        }
                        partial_four.finish(
                            target
                                .texture
                                .expect("BUG: partial four-sample pass requires a texture"),
                            encoder,
                            resources,
                        );
                        self.attachment_origin = prev_origin;
                        self.uniform_size = prev_uniform_size;
                        continue;
                    }
                    let mut pass = target.begin_single_sample_pass_with_depth(
                        encoder,
                        resources,
                        "Native gradient between coverage operations",
                        wgpu::LoadOp::Load,
                        stroke_depth,
                    );
                    let samples = pass.samples();
                    let depth = PassDepth::for_draw(pass.stroke_depth(), run.single_coverage);
                    pipelines.ensure_gradient(device, kind, run.blend, samples, depth);
                    pass.set_pipeline(pipelines.gradients.get(kind, run.blend, samples, depth));
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    pass.set_bind_group(1, stops, &[]);
                    clip_table_binding.bind(2, &mut pass);
                    pass.set_vertex_buffer(1, buffer.slice(..));
                    let indices = self.bind_gradient_geometry(&mut pass, run, gradient_mesh);
                    let (min_d, max_d) = if depth == PassDepth::SingleCoverage {
                        let z = SingleCoverage::depth_for_step(1);
                        (z, z)
                    } else {
                        (0.0, 1.0)
                    };
                    pass.set_viewport(0.0, 0.0, viewport.0 as f32, viewport.1 as f32, min_d, max_d);
                    if set_clamped_scissor(&mut pass, run.scissor, viewport, self.attachment_origin)
                    {
                        pass.draw_indexed(indices, 0, start as u32..end as u32);
                    }
                    continue;
                }
                let mut pass = target.begin_pass(
                    encoder,
                    PassGpu {
                        device,
                        pipelines,
                        resources,
                    },
                    "Native gradient between coverage operations",
                    edges,
                    stroke_depth,
                    wgpu::LoadOp::Load,
                )?;
                let samples = pass.samples();
                let depth = PassDepth::for_draw(pass.stroke_depth(), run.single_coverage);
                pipelines.ensure_gradient(device, kind, run.blend, samples, depth);
                pass.set_pipeline(pipelines.gradients.get(kind, run.blend, samples, depth));
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_bind_group(1, stops, &[]);
                clip_table_binding.bind(2, &mut pass);
                pass.set_vertex_buffer(1, buffer.slice(..));
                let indices = self.bind_gradient_geometry(&mut pass, run, gradient_mesh);
                let (min_d, max_d) = if depth == PassDepth::SingleCoverage {
                    let z = SingleCoverage::depth_for_step(1);
                    (z, z)
                } else {
                    (0.0, 1.0)
                };
                pass.set_viewport(0.0, 0.0, viewport.0 as f32, viewport.1 as f32, min_d, max_d);
                if set_clamped_scissor(&mut pass, run.scissor, viewport, self.attachment_origin) {
                    pass.draw_indexed(indices, 0, start as u32..end as u32);
                }
                continue;
            }
            for index in start..end {
                let corners = match kind {
                    GradientKind::Linear => {
                        segment.linear_gradient_batch.instances[index].device_corners()
                    }
                    GradientKind::Radial => {
                        segment.radial_gradient_batch.instances[index].device_corners()
                    }
                    GradientKind::Sweep => {
                        segment.sweep_gradient_batch.instances[index].device_corners()
                    }
                };
                let Some(crop) = crop(
                    corners.into_iter(),
                    self.uniform_size,
                    viewport,
                    run.scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                let region = crop.region;
                let scratch =
                    PreparedCoverage::prepare(device, resources, target, region, encoder)?;
                pipelines.ensure_gradient_isolation(device, kind, StrokeDepth::Absent);
                let mapping = image_isolation_binding(
                    device,
                    pipelines.gradients.isolation_bind_group_layout(),
                    &segment.clip_table,
                    region,
                    viewport,
                    resources,
                );
                {
                    let mut pass =
                        isolation_pass(encoder, resources, &scratch, &crop, run.single_coverage);
                    let stroke_depth = pass.stroke_depth();
                    pipelines.ensure_gradient_isolation(device, kind, stroke_depth);
                    pass.set_pipeline(pipelines.gradients.isolation(kind, stroke_depth));
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    pass.set_bind_group(1, stops, &[]);
                    pass.set_bind_group(2, &mapping, &[]);
                    pass.set_vertex_buffer(1, buffer.slice(..));
                    let indices = self.bind_gradient_geometry(&mut pass, run, gradient_mesh);
                    pass.draw_indexed(indices, 0, index as u32..index as u32 + 1);
                }
                scratch.composite(
                    pipelines.portable_coverage(device),
                    device,
                    resources,
                    encoder,
                    target,
                    run.blend,
                    Some(crop.scissor),
                )?;
            }
        }
        Ok(())
    }

    /// Bind the geometry `run`'s instances are drawn over in a fresh pass —
    /// its mesh, or the unit quad — and return the index range to draw.
    fn bind_gradient_geometry(
        &self,
        pass: &mut crate::device::encoder::CountedPass<'_>,
        run: &crate::record::command_ir::GradientRun,
        mesh: Option<&GradientMesh>,
    ) -> std::ops::Range<u32> {
        if let Some(range) = &run.mesh {
            mesh.expect("BUG: a segment with a mesh run uploads its gradient mesh")
                .bind(pass);
            return range.clone();
        }
        pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
        pass.set_index_buffer(
            self.unit_quad_index_buffer.slice(..),
            wgpu::IndexFormat::Uint16,
        );
        0..6
    }
}
